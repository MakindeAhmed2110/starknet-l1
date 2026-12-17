//! Two transaction simulators of one devnet, each told to pay between a range of the funded
//! accounts of its own, both have their payments included, and leave the other accounts alone:
//! they neither spend from them nor pay them, so a person who uses one sees no nonce or balance
//! move but by what they sent.

use std::net::SocketAddr;
use std::ops::Range;
use std::time::{Duration, Instant};

use ledger_core::{GasPrice, NonZeroGasPrice};
use starknet_pq_devnet::chain_params::{ChainParams, FUNDED_BALANCE, reward_address};
use starknet_pq_devnet::devnet_producer::{DevnetConfig, DevnetProducer, launch};
use starknet_pq_devnet::local_miner::LocalMiner;
use starknet_pq_p2p::scheme_set::SchemeSet;
use starknet_pq_p2p::storage::AccountRecord;
use starknet_pq_p2p::transaction::{Amount, Nonce, SignatureScheme};
use starknet_pq_p2p::units::NetworkId;
use starknet_pq_producer::runner::RunError;

const WAIT: Duration = Duration::from_secs(120);
const NUM_FUNDED_ACCOUNTS: u64 = 8;
/// The accounts of the first transaction simulator. Account 0 is every guardian.
const FIRST_TX_SIMULATOR_ACCOUNTS: Range<u64> = 0..3;
/// The accounts of the second: account 3 has the long delay, and account 5 is the one its
/// guardian, account 0 of the other range, recovers.
const SECOND_TX_SIMULATOR_ACCOUNTS: Range<u64> = 3..6;
/// Transactions of each transaction simulator that must be included before the check: several
/// per account.
const TARGET_TX_SIMULATOR_TXS: u64 = 12;

const PARAMS: ChainParams = ChainParams {
    network: NetworkId(46),
    // Tests run unoptimized but for the hash itself: a block every few hundred milliseconds.
    difficulty: 100_000,
    // The scheme the devnet runs by default.
    min_price: NonZeroGasPrice::MIN,
    schemes: SchemeSet::single(SignatureScheme::SlhBlake2s128s),
    num_funded_accounts: NUM_FUNDED_ACCOUNTS,
    block_interval_secs: 10,
    difficulty_period_blocks: None,
};

/// A producer when `producer_id` is given; otherwise a transaction simulator paying between
/// `tx_simulator_accounts`.
fn config(
    peers: Vec<SocketAddr>,
    producer_id: Option<u64>,
    tx_simulator_accounts: Option<Range<u64>>,
) -> DevnetConfig {
    DevnetConfig {
        listen: SocketAddr::from(([127, 0, 0, 1], 0)),
        peers,
        peer_names: vec![],
        params: PARAMS,
        relay_txs: producer_id.is_some(),
        producer_id,
        payment_interval: producer_id.is_none().then_some(Duration::from_millis(50)),
        split_accounts: false,
        seed: 3,
        status_interval: Duration::from_secs(1),
        run_for: None,
        data_dir: None,
        metrics_listen: None,
        api_listen: None,
        mining_rpc: None,
        tx_simulator_accounts,
        verbose: false,
        proof_format: None,
        replace_proven_signatures: false,
    }
}

/// The transactions of `accounts` the chain of `producer` holds: the sum of their nonces.
async fn included_txs(producer: &DevnetProducer, accounts: Range<u64>) -> u64 {
    let mut included = 0;
    for index in accounts {
        let address = producer
            .accounts
            .address(usize::try_from(index).expect("the test funds eight accounts"));
        included += producer
            .handle()
            .account(address)
            .await
            .expect("the producer is running")
            .nonce
            .0;
    }
    included
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_tx_simulators_of_their_own_accounts_leave_the_others_untouched() {
    let producer = launch(&config(vec![], Some(1), None)).await.unwrap();
    let producer_addr = producer.handle().local_addr().unwrap();
    let miner = LocalMiner::launch(&producer, reward_address(1))
        .await
        .unwrap();
    let first = launch(&config(
        vec![producer_addr],
        None,
        Some(FIRST_TX_SIMULATOR_ACCOUNTS),
    ))
    .await
    .unwrap();
    let second = launch(&config(
        vec![producer_addr],
        None,
        Some(SECOND_TX_SIMULATOR_ACCOUNTS),
    ))
    .await
    .unwrap();

    // Wait until each simulator's accounts have had several transactions included each.
    let started = Instant::now();
    loop {
        let first_included = included_txs(&producer, FIRST_TX_SIMULATOR_ACCOUNTS).await;
        let second_included = included_txs(&producer, SECOND_TX_SIMULATOR_ACCOUNTS).await;
        if first_included >= TARGET_TX_SIMULATOR_TXS && second_included >= TARGET_TX_SIMULATOR_TXS {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "timed out waiting for the transaction simulators' payments: {first_included} of \
             the first included, {second_included} of the second"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Every block was valid: no simulator sent for another's account.
    let metrics = producer.handle().metrics().await.unwrap();
    assert_eq!(metrics.invalid_signatures, 0);
    assert_eq!(metrics.invalid_blocks, 0);
    // Every other funded account is exactly as the genesis made it.
    for index in SECOND_TX_SIMULATOR_ACCOUNTS.end..NUM_FUNDED_ACCOUNTS {
        let address = producer.accounts.address(usize::try_from(index).unwrap());
        assert_eq!(
            producer.handle().account(address).await.unwrap(),
            AccountRecord {
                balance: Amount(FUNDED_BALANCE),
                nonce: Nonce(0),
            },
            "funded account {index} is outside both transaction simulators'"
        );
    }
    second.shutdown().await;
    first.shutdown().await;
    miner.shutdown().await;
    producer.shutdown().await;
}

#[tokio::test]
async fn the_simulator_refuses_a_price_its_funded_accounts_cannot_afford() {
    let mut simulator = config(vec![], None, None);
    // The first cycle fits at 93,000 gas per order with just the owner. Counting
    // the guardian too raises the budget to 143,000 gas per order and puts it over.
    simulator.params.min_price = NonZeroGasPrice::new(GasPrice(1_200_000_000)).unwrap();
    let Err(error) = launch(&simulator).await else {
        panic!("the simulator started without enough funds for its first cycle");
    };
    assert!(
        matches!(&error, RunError::Io(io_error)
            if io_error.kind() == std::io::ErrorKind::InvalidInput),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "the funded balance cannot cover the first simulator cycle at this minimum price"
    );
}

#[tokio::test]
async fn a_tx_simulator_of_fewer_than_two_accounts_or_past_the_funded_ones_does_not_start() {
    for (tx_simulator_accounts, message) in [
        (
            4..5,
            "a transaction simulator needs two accounts to pay between, and has 1",
        ),
        (
            6..6,
            "a transaction simulator needs two accounts to pay between, and has 0",
        ),
        (
            7..9,
            "the transaction simulator's accounts 7..9 reach past the 8 funded accounts",
        ),
    ] {
        let config = config(vec![], None, Some(tx_simulator_accounts));
        let Err(error) = launch(&config).await else {
            panic!("the transaction simulator of {message:?} started");
        };
        assert!(
            matches!(&error, RunError::Io(io_error)
                if io_error.kind() == std::io::ErrorKind::InvalidInput),
            "{error}"
        );
        assert_eq!(error.to_string(), message);
    }
}
