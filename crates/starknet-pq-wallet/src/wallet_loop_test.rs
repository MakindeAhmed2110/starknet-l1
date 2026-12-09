use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use ledger_core::{
    AccountDeclaration, AccountDefinition, AccountDelays, AccountRecord, Amount, Digest, NetworkId,
    Nonce, Salt, SigningKey, Transfer, Transfers,
};
use starknet_pq_p2p::node::Refusal;
use starknet_pq_p2p::release_log::LoggedRelease;
use starknet_pq_p2p::release_outcome::ReleaseEffect;

use super::*;
use crate::wallet::{WalletAccount, WalletConfig};

#[test]
fn a_transaction_the_node_holds_stays_the_accounts_live_transaction() {
    for held in [
        SubmitOutcome::Placed(Placement::Pool),
        SubmitOutcome::Placed(Placement::Waiting),
        SubmitOutcome::AlreadyIncluded,
    ] {
        assert!(node_holds(held), "{held:?}");
    }
    for dropped in [
        SubmitOutcome::Placed(Placement::Refused(Refusal::BalanceNotCovered)),
        SubmitOutcome::Placed(Placement::Refused(Refusal::GasAboveMax)),
        SubmitOutcome::InvalidSignature,
        SubmitOutcome::NeverIncludable,
    ] {
        assert!(!node_holds(dropped), "{dropped:?}");
    }
}

#[test]
fn accounts_are_dealt_out_over_the_connected_peers() {
    let addr = |port: u16| SocketAddr::from(([10, 0, 0, 1], port));
    let peers = [
        (PeerId(7), addr(1)),
        (PeerId(3), addr(2)),
        (PeerId(9), addr(3)),
    ];
    let dealt: Vec<_> = (0..5).map(|account| peer_of(account, &peers)).collect();
    let expected = [7, 3, 9, 7, 3].map(|id| Some(PeerId(id)));
    assert_eq!(dealt, expected);
    // One peer left: every account goes to it. None: nobody to announce to.
    assert_eq!(peer_of(4, &peers[1..2]), Some(PeerId(3)));
    assert_eq!(peer_of(4, &[]), None);
}

#[tokio::test]
async fn test_the_loop_follows_its_delayed_transfers_in_one_round_trip_a_refresh() {
    let (wallet, transfers) = wallet_with_two_delayed_transfers();
    let mut node = ScriptedNode::default();

    // Neither ended: both wait.
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (2, 0, 0));

    // The first is released in `END_BLOCK`.
    let released = LoggedRelease {
        block_hash: END_BLOCK,
        effect: ReleaseEffect::Released,
    };
    node.last_releases.insert(transfers[0], released);
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (1, 1, 0));

    // The release log holds no outcome of it any more, and `END_BLOCK` is on the chain: it
    // stays released.
    node.last_releases.clear();
    node.chain.insert(END_BLOCK);
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (1, 1, 0));

    // A reorg took `END_BLOCK` out: it waits again.
    node.chain.clear();
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (2, 0, 0));

    // Each refresh asked about both transfers in one call, with the block the first ended in
    // once the wallet saw it end.
    let waiting = vec![(transfers[0], None), (transfers[1], None)];
    let ended = vec![(transfers[0], Some(END_BLOCK)), (transfers[1], None)];
    assert_eq!(
        node.asked.into_inner(),
        vec![waiting.clone(), waiting, ended.clone(), ended]
    );
}

/// The block of the test's release phase.
const END_BLOCK: BlockHash = BlockHash(Digest([0xe1; 32]));

/// The node's answers as a test sets them, with the questions it was asked.
#[derive(Default)]
struct ScriptedNode {
    /// The last outcome the release log holds of each transfer.
    last_releases: HashMap<TxHash, LoggedRelease>,
    /// The blocks of the current chain.
    chain: HashSet<BlockHash>,
    /// The transfers of each `release_reports` call, in order.
    asked: RefCell<Vec<AskedTransfers>>,
}

/// The transfers of one `release_reports` call, each with the block the wallet saw it end in.
type AskedTransfers = Vec<(TxHash, Option<BlockHash>)>;

impl ReleaseReads for ScriptedNode {
    async fn release_reports(
        &self,
        transfers: Vec<(TxHash, Option<BlockHash>)>,
    ) -> Result<Vec<ReleaseReport>, ServiceStopped> {
        let reports = transfers
            .iter()
            .map(|(tx_id, end_block)| ReleaseReport {
                last_release: self.last_releases.get(tx_id).copied(),
                end_on_chain: end_block.is_some_and(|block_hash| self.chain.contains(&block_hash)),
            })
            .collect();
        self.asked.borrow_mut().push(transfers);
        Ok(reports)
    }
}

/// A wallet of one account whose transfers wait 2 seconds, which paid at nonces 0 and 1, both
/// payments included. Returns it with the IDs of the two transfers.
fn wallet_with_two_delayed_transfers() -> (SharedWallet, [TxHash; 2]) {
    let key = SigningKey::slh_blake2s_128s(&[1; 48]);
    let definition = AccountDefinition::new(
        vec![key.public_key().key_hash()],
        1,
        AccountDelays::without_recovery(2).unwrap(),
        vec![],
        None,
    )
    .unwrap();
    let declaration = AccountDeclaration {
        definition,
        salt: Salt([1; 32]),
    };
    let account = WalletAccount::new(key, declaration).unwrap();
    let config = WalletConfig {
        network: NetworkId(5),
        rebroadcast_after_secs: 30,
        keep_nonces: 2,
    };
    let mut wallet = Wallet::new(vec![account], config);
    let recipient = SigningKey::slh_blake2s_128s(&[9; 48]).address();
    let mut transfers = [TxHash::default(); 2];
    for (nonce, transfer) in (0u64..).zip(&mut transfers) {
        wallet.observe(0, record(nonce), 1_000);
        let payment = Payment {
            transfers: Transfers::new(vec![Transfer {
                recipient,
                amount: Amount(100),
            }])
            .unwrap(),
            price: Amount(3),
            priority: Amount(1),
        };
        *transfer = wallet.pay(0, payment, 1_000).unwrap().tx_hash();
    }
    wallet.observe(0, record(2), 1_001);
    (Arc::new(Mutex::new(wallet)), transfers)
}

/// A record of 10,000,000 at `nonce`.
fn record(nonce: u64) -> AccountRecord {
    AccountRecord {
        balance: Amount(10_000_000),
        nonce: Nonce(nonce),
        ..AccountRecord::default()
    }
}

/// (waiting, released, dropped) of `wallet`'s stats.
fn ends(wallet: &SharedWallet) -> (u64, u64, u64) {
    let stats = stats(wallet);
    (stats.waiting, stats.released, stats.dropped)
}
