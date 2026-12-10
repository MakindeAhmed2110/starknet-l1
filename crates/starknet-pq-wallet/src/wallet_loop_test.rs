use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use ledger_core::{
    AccountDeclaration, AccountDefinition, AccountDelays, AccountRecord, Amount, Digest, NetworkId,
    Nonce, Salt, SigningKey, Transfer, Transfers,
};
use starknet_pq_p2p::node::Refusal;
use starknet_pq_p2p::transfer_status::{DelayedState, DropReason};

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

    // Neither ended: the first waits, and the node holds no request of the second yet.
    node.statuses
        .insert(transfers[0], Ok(status_of(DelayedState::Waiting)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (2, 0, 0));

    // The first is released in `END_BLOCK`. A config change canceled the second, which no
    // block has dropped yet: it still waits.
    let released = DelayedState::Released {
        block_hash: END_BLOCK,
    };
    let canceled = DelayedState::Dropped {
        reason: DropReason::Canceled,
        block_hash: None,
    };
    node.statuses.insert(transfers[0], Ok(status_of(released)));
    node.statuses.insert(transfers[1], Ok(status_of(canceled)));
    follow_releases(&node, &wallet).await.unwrap();
    assert_eq!(ends(&wallet), (1, 1, 0));

    // The release phase of `END_BLOCK` drops the second.
    let dropped = DelayedState::Dropped {
        reason: DropReason::Canceled,
        block_hash: Some(END_BLOCK),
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
async fn test_a_change_holds_its_account_by_the_tip_read_after_its_record() {
    // The account sent a cancel at nonce 0. The node's tip is stamped 1_000 when the wallet
    // starts its refresh, and a block stamped 1_010 that includes the cancel connects while
    // the wallet reads the account's record.
    let mut wallet = Wallet::new(vec![delayed_account()], CONFIG);
    wallet.observe(0, record(0), 1_000);
    let cancel = Order::Cancel {
        price: Amount(3),
        priority: Amount(1),
    };
    wallet.send(0, cancel, 1_000).unwrap();
    let wallet = Arc::new(Mutex::new(wallet));
    let node = ScriptedNode {
        tip_timestamp: Cell::new(1_000),
        record: record(1),
        connects_on_read: Some(1_010),
        ..ScriptedNode::default()
    };
    refresh(&node, &wallet, &mut None).await.unwrap();

    // The cancel is due 2 seconds after its block, at 1_012: the wallet holds the account
    // until its tip is stamped that late.
    let mut wallet = lock(&wallet);
    wallet.observe_tip(1_011);
    assert!(!wallet.may_send(0));
    wallet.observe_tip(1_012);
    assert!(wallet.may_send(0));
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
                price: Amount(3),
                priority: Amount(1),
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
        price: Amount(3),
        priority: Amount(1),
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
    /// The timestamp of the node's tip.
    tip_timestamp: Cell<u64>,
    /// The record of every account, whatever its address.
    record: AccountRecord,
    /// The timestamp of a block that connects as the wallet reads a record, if one does.
    connects_on_read: Option<u64>,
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

    async fn tip_timestamp(&self) -> Result<u64, ServiceStopped> {
        Ok(self.tip_timestamp.get())
    }

    async fn account(&self, _address: Address) -> Result<AccountRecord, ServiceStopped> {
        if let Some(timestamp) = self.connects_on_read {
            self.tip_timestamp.set(timestamp);
        }
        Ok(self.record.clone())
    }

    async fn delayed_statuses(
        &self,
        tx_ids: Vec<TxHash>,
    ) -> Result<Vec<Result<Option<DelayedStatus>, DelayedStatusError>>, ServiceStopped> {
        let statuses = tx_ids
            .iter()
            .map(|tx_id| self.statuses.get(tx_id).copied().transpose())
            .collect();
        self.asked.borrow_mut().push(tx_ids);
        Ok(statuses)
    }
}

/// A wallet of [`delayed_account`], which paid at nonces 0 and 1, both payments included.
/// Returns it with the IDs of the two transfers.
fn wallet_with_two_delayed_transfers() -> (SharedWallet, [TxHash; 2]) {
    let mut wallet = Wallet::new(vec![delayed_account()], CONFIG);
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
    let declaration = AccountDeclaration {
        definition,
        salt: Salt([1; 32]),
    };
    WalletAccount::new(key, declaration).unwrap()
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
        price: Amount(3),
        priority: Amount(1),
    }
}

/// The account of key `seed` that signs alone and pays at once.
fn single_key_account(seed: u8) -> WalletAccount {
    let key = SigningKey::slh_blake2s_128s(&[seed; 48]);
    let declaration = AccountDeclaration {
        definition: AccountDefinition::single_key(key.public_key().key_hash()),
        salt: Salt([seed; 32]),
    };
    WalletAccount::new(key, declaration).unwrap()
}
