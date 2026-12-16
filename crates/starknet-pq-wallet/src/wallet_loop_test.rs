use std::cell::RefCell;
use std::collections::HashMap;

use ledger_core::{
    AccountDefinition, AccountDelays, AccountRecord, Amount, BoundedVec, ConfigInForce,
    ConfigRowError, DefinitionChange, Digest, GasPrice, KeyHash, NetworkId, Nonce, PendingNotDue,
    RecoveryDelay, SignerSet, SigningKey, Transfer, Transfers,
};
use starknet_pq_p2p::node::Refusal;
use starknet_pq_p2p::transfer_status::{DelayedState, DropReason};
use starknet_pq_p2p::tx_execution::TxFailure;
use starknet_pq_p2p::units::Height;

use super::*;
use crate::wallet::{Order, Payment, WalletAccount, WalletConfig};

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
        SubmitOutcome::InvalidSignature,
        SubmitOutcome::NeverIncludable(TxFailure::DisabledScheme),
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

    // Neither ended: the first waits, and the node holds no request of the second yet.
    node.statuses
        .insert(transfers[0], Ok(status_of(DelayedState::Waiting)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (2, 0, 0));

    // The first is released in `END_BLOCK`. A config change canceled the second, which no
    // block has dropped yet: it still waits.
    let released = DelayedState::Released {
        block_hash: END_BLOCK,
        height: Height(1),
    };
    node.statuses.insert(transfers[0], Ok(status_of(released)));
    node.statuses
        .insert(transfers[1], Ok(status_of(DelayedState::Waiting)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (1, 1, 0));

    // The release phase of `END_BLOCK` drops the second.
    let dropped = DelayedState::Dropped {
        reason: DropReason::Canceled,
        block_hash: END_BLOCK,
        height: Height(1),
    };
    node.statuses.insert(transfers[1], Ok(status_of(dropped)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (0, 1, 1));

    // The node's status index breaks its rules for the second: it stays as the wallet saw it.
    node.statuses
        .insert(transfers[1], Err(DelayedStatusError::NoRequest));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (0, 1, 1));

    // A reorg took `END_BLOCK` out: the first waits again.
    node.statuses
        .insert(transfers[0], Ok(status_of(DelayedState::Waiting)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (1, 0, 1));

    // Each refresh asked about both transfers in one call.
    assert_eq!(node.asked.into_inner(), vec![transfers.to_vec(); 5]);
}

#[tokio::test]
async fn test_a_refresh_carries_a_pending_change_through_to_the_hold() {
    // After setup the account sent a cancel at nonce 1. A block
    // stamped 1_010 includes it, and the node's tip shows it pending until 1_012.
    let mut wallet = Wallet::new(vec![delayed_account(), single_key_account(2)], CONFIG);
    wallet.observe(0, record(1), 1_000);
    wallet.observe_config(
        0,
        ConfigInForce {
            definition: delayed_account().definition().clone(),
            cancel_count: 1,
            pending_change: None,
        },
    );

    let cancel = Order::Cancel {
        price: GasPrice(3),
        priority: GasPrice(1),
    };
    wallet.send(0, cancel, 1_000).unwrap();
    let wallet = Arc::new(Mutex::new(wallet));
    let address = lock(&wallet).address(0);
    let definition = delayed_account().definition().clone();
    let mut node = ScriptedNode {
        record: record(2),
        ..ScriptedNode::default()
    };
    let cancel_pending = ConfigInForce {
        definition: definition.clone(),
        cancel_count: 2,
        pending_change: Some(PendingNotDue {
            signer_set: SignerSet::Owner,
            own_due_time: 1_012,
            spacing_end: 1_012,
        }),
    };
    node.configs.insert(address, Ok(cancel_pending));
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert!(!lock(&wallet).may_send(0));
    assert_eq!(
        lock(&wallet).prepare(0, payment()).err(),
        Some(OrderError::ChangePending)
    );
    // The other account, which the node holds no config of, is not held.
    assert!(lock(&wallet).may_send(1));
    // The account's row then gives no config in force: the wallet keeps the config it saw, and
    // the hold with it.
    node.configs.insert(
        address,
        Err(ConfigRowError::GuardianChangeWithoutRecoveryDelay),
    );
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert_eq!(
        lock(&wallet).prepare(0, payment()).err(),
        Some(OrderError::ChangePending)
    );

    // The node's tip shows the cancel due: nothing is pending, and the account pays again.
    let cancel_due = ConfigInForce {
        definition,
        cancel_count: 2,
        pending_change: None,
    };
    node.configs.insert(address, Ok(cancel_due));
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert!(lock(&wallet).may_send(0));
    assert!(lock(&wallet).prepare(0, payment()).is_ok());
}

#[tokio::test]
async fn test_a_refresh_takes_in_the_config_in_force_the_node_shows() {
    // Account 0 guards account 1, which its guardian recovers to the key of seed 7.
    let guardian = single_key_account(1);
    let key = SigningKey::slh_blake2s_128s(&[3; 48]);
    let definition = AccountDefinition::new(
        vec![key.public_key().key_hash()],
        1,
        AccountDelays::new(2, 2, RecoveryDelay::After(5)).unwrap(),
        vec![],
        Some(guardian.address()),
    )
    .unwrap();
    let recovery_key = SigningKey::slh_blake2s_128s(&[7; 48]);
    let recovery_key_hash = recovery_key.public_key().key_hash();
    let recovered = definition
        .with_change(&DefinitionChange {
            key_hashes: Some(BoundedVec::new(vec![recovery_key_hash]).unwrap()),
            ..DefinitionChange::default()
        })
        .unwrap();
    let address = key.address();
    let key_hash = key.public_key().key_hash();
    let account = WalletAccount::with_guardian(key, definition, &guardian)
        .unwrap()
        .with_recovery_key(recovery_key)
        .unwrap();
    let wallet = Arc::new(Mutex::new(Wallet::new(vec![guardian, account], CONFIG)));
    let mut node = ScriptedNode {
        record: record(5),
        ..ScriptedNode::default()
    };

    // The recovery is in force at the node's tip: the recovery key signs.
    let recovered = ConfigInForce {
        definition: recovered,
        cancel_count: 1,
        pending_change: None,
    };
    node.configs.insert(address, Ok(recovered));
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert_eq!(owner_of_payment(&wallet), Some(recovery_key_hash));
    // The account's row gives no config in force: the wallet keeps the one it saw.
    node.configs.insert(
        address,
        Err(ConfigRowError::GuardianChangeWithoutRecoveryDelay),
    );
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert_eq!(owner_of_payment(&wallet), Some(recovery_key_hash));
    // The node holds no config of the account: its original key signs.
    node.configs.remove(&address);
    refresh(&node, &wallet, &mut None).await.unwrap();
    assert_eq!(owner_of_payment(&wallet), Some(key_hash));
}

/// The hash of the key that signs a payment of `wallet`'s account 1 for its owner.
fn owner_of_payment(wallet: &SharedWallet) -> Option<KeyHash> {
    let unsigned = lock(wallet).prepare(1, payment()).unwrap();
    unsigned
        .sign()
        .unwrap()
        .transaction
        .signer_key_hashes()
        .owner
}

#[test]
fn test_an_urgent_order_goes_first_until_it_fails_and_the_others_take_turns() {
    /// Orders whose only urgent one is `account`'s at `nonce`.
    struct UrgentAt {
        account: usize,
        nonce: u64,
    }
    impl OrderSource for UrgentAt {
        fn next_order(&mut self, _account: usize, _nonce: u64) -> Order {
            Order::Cancel {
                price: GasPrice(3),
                priority: GasPrice(1),
            }
        }
        fn is_urgent(&self, account: usize, nonce: u64) -> bool {
            account == self.account && nonce == self.nonce
        }
    }
    let mut wallet = Wallet::new((1..=3).map(single_key_account), CONFIG);
    for account in 0..3 {
        wallet.observe(account, record(5), 1_000);
    }
    let in_turn = |account| {
        Some(Sender {
            account,
            urgent: false,
        })
    };
    // No order is urgent: the turn goes on from `next_account`.
    let none_urgent = |_: usize, _: u64| Order::Cancel {
        price: GasPrice(3),
        priority: GasPrice(1),
    };
    assert_eq!(
        next_sender(&wallet, &none_urgent, 1, &NONE_FAILED),
        in_turn(1)
    );
    assert_eq!(
        next_sender(&wallet, &none_urgent, 2, &NONE_FAILED),
        in_turn(2)
    );
    // An account that may not send is passed over, wrapping around.
    wallet.send(2, payment(), 1_000).unwrap();
    assert_eq!(
        next_sender(&wallet, &none_urgent, 2, &NONE_FAILED),
        in_turn(0)
    );

    // Account 1's order at nonce 5 is urgent: it goes before account 0, whose turn it is.
    let urgent = UrgentAt {
        account: 1,
        nonce: 5,
    };
    assert_eq!(
        next_sender(&wallet, &urgent, 0, &NONE_FAILED),
        Some(Sender {
            account: 1,
            urgent: true,
        })
    );
    // An urgent order at another nonce, or of an account that may not send, waits its turn.
    let other_nonce = UrgentAt {
        account: 1,
        nonce: 6,
    };
    assert_eq!(
        next_sender(&wallet, &other_nonce, 0, &NONE_FAILED),
        in_turn(0)
    );
    let busy = UrgentAt {
        account: 2,
        nonce: 5,
    };
    assert_eq!(next_sender(&wallet, &busy, 0, &NONE_FAILED), in_turn(0));

    // Account 1's urgent order was not sent at nonce 5: there it waits its turn like any
    // other. One that failed at an earlier nonce goes first again.
    let failed_at_5 = [None, Some(5), None];
    assert_eq!(next_sender(&wallet, &urgent, 0, &failed_at_5), in_turn(0));
    assert_eq!(next_sender(&wallet, &urgent, 1, &failed_at_5), in_turn(1));
    assert_eq!(
        next_sender(&wallet, &urgent, 0, &[None, Some(4), None]),
        Some(Sender {
            account: 1,
            urgent: true,
        })
    );

    // None may send: no sender.
    wallet.send(0, payment(), 1_000).unwrap();
    wallet.send(1, payment(), 1_000).unwrap();
    assert_eq!(next_sender(&wallet, &urgent, 0, &NONE_FAILED), None);
}

/// The block of the test's release phase.
const END_BLOCK: BlockHash = BlockHash(Digest([0xe1; 32]));

/// The node's answers as a test sets them, with the questions it was asked.
#[derive(Default)]
struct ScriptedNode {
    /// The record of every account, whatever its address.
    record: AccountRecord,
    /// The config in force of each account at the node's tip, with its pending change while
    /// that change is not due, or the error of a row that gives none; an account not here has
    /// its initial config.
    configs: HashMap<Address, Result<ConfigInForce, ConfigRowError>>,
    /// What the node's status index says of each transfer, or the error of an index that
    /// breaks its rules; a transfer not here is one whose request the current chain does not
    /// hold.
    statuses: HashMap<TxHash, Result<DelayedStatus, DelayedStatusError>>,
    /// The transfers of each `delayed_statuses` call, in order.
    asked: RefCell<Vec<Vec<TxHash>>>,
}

impl NodeReads for ScriptedNode {
    async fn tip_hash(&self) -> Result<BlockHash, ServiceStopped> {
        Ok(BlockHash(Digest([0x7e; 32])))
    }

    async fn account(&self, address: Address) -> Result<AccountReading, ServiceStopped> {
        Ok(AccountReading {
            record: self.record.clone(),
            config_in_force: self
                .configs
                .get(&address)
                .cloned()
                .unwrap_or_else(|| Ok(ConfigInForce::initial(address))),
        })
    }

    async fn delayed_statuses(
        &self,
        tx_hashes: Vec<TxHash>,
    ) -> Result<Vec<Result<Option<DelayedStatus>, DelayedStatusError>>, ServiceStopped> {
        let statuses = tx_hashes
            .iter()
            .map(|tx_hash| self.statuses.get(tx_hash).copied().transpose())
            .collect();
        self.asked.borrow_mut().push(tx_hashes);
        Ok(statuses)
    }
}

/// A wallet of [`delayed_account`], which paid at nonces 0 and 1, both payments included.
/// Returns it with the hashes of the two transfers.
fn wallet_with_two_delayed_transfers() -> (SharedWallet, [TxHash; 2]) {
    let mut wallet = Wallet::new(vec![delayed_account()], CONFIG);
    wallet.observe_config(
        0,
        ConfigInForce {
            definition: delayed_account().definition().clone(),
            cancel_count: 1,
            pending_change: None,
        },
    );
    let mut transfers = [TxHash::default(); 2];
    for (nonce, transfer) in (0u64..).zip(&mut transfers) {
        wallet.observe(0, record(nonce), 1_000);
        *transfer = wallet.send(0, payment(), 1_000).unwrap().tx_hash();
    }
    wallet.observe(0, record(2), 1_001);
    (Arc::new(Mutex::new(wallet)), transfers)
}

/// The account of key 1 whose transfers and owner's changes wait 2 seconds.
fn delayed_account() -> WalletAccount {
    let key = SigningKey::slh_blake2s_128s(&[1; 48]);
    let definition = AccountDefinition::new(
        vec![key.public_key().key_hash()],
        1,
        AccountDelays::without_recovery(2).unwrap(),
        vec![],
        None,
    )
    .unwrap();
    WalletAccount::new(key, definition).unwrap()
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

/// What the status index says of a transfer in `state`, with the release time of its request.
fn status_of(state: DelayedState) -> DelayedStatus {
    DelayedStatus {
        state,
        release_time: 1_005,
    }
}

/// No order of the test's three accounts failed.
const NONE_FAILED: [Option<u64>; 3] = [None; 3];

const CONFIG: WalletConfig = WalletConfig {
    network: NetworkId(5),
    rebroadcast_after_secs: 30,
    keep_nonces: 2,
};

/// A payment of 100 at a price of 3 and a priority of 1.
fn payment() -> Payment {
    Payment {
        transfers: Transfers::new(vec![Transfer {
            recipient: SigningKey::slh_blake2s_128s(&[9; 48]).address(),
            amount: Amount(100),
        }])
        .unwrap(),
        price: GasPrice(3),
        priority: GasPrice(1),
        metadata: None,
    }
}

/// The account of key `seed` that signs alone and pays at once.
fn single_key_account(seed: u8) -> WalletAccount {
    let key = SigningKey::slh_blake2s_128s(&[seed; 48]);
    let definition = AccountDefinition::single_key(key.public_key().key_hash());
    WalletAccount::new(key, definition).unwrap()
}
