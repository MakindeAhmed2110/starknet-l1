use crate::{
    AccountPolicy, AccountPolicyState, Address, AlertTransitionError, Amount, BalanceError,
    BoundedVec, CancelCount, Delay, DelayedTransfer, GasPrice, LogicalKey, MAX_BLOCK_TIMESTAMP,
    NetworkId, Nonce, PolicyBody, PolicyPayload, PreparationError, PreparedAction, PublicKey,
    ReleaseDecision, RoleLists, SchemeSet, SignatureScheme, SignerError, TransactionVersion,
    Transfer, Transfers, Triplet, TripletIndex, WatcherState, balance_after, prepare_action,
    release_decision,
};

#[test]
fn test_transfer_uses_the_longer_delay_at_the_last_valid_block_timestamp() {
    let sender = configure(Delay::SixHours, vec![Address::from([2; 32])]);
    let mut watcher = WatcherState::default();
    watcher
        .transition(Delay::TwoHours, MAX_BLOCK_TIMESTAMP)
        .unwrap();
    let payment = transfer(&[7]);
    assert_eq!(
        prepare(&payment, Some(&sender), MAX_BLOCK_TIMESTAMP, &watcher),
        Ok(PreparedAction::Queue {
            release_time: MAX_BLOCK_TIMESTAMP + 21_600,
            cancel_count: CancelCount(1),
        })
    );
    let timestamp = MAX_BLOCK_TIMESTAMP + 1;
    assert_eq!(
        prepare(&payment, Some(&sender), timestamp, &watcher),
        Err(PreparationError::InvalidTimestamp { timestamp })
    );
}

#[test]
fn test_only_an_immediate_payment_needs_the_principal_at_inclusion() {
    let idle = WatcherState::default();
    let payment = transfer(&[30, 20]);
    let immediate = prepare(&payment, None, 101, &idle).unwrap();
    assert_eq!(immediate, PreparedAction::Pay { total: Amount(50) });
    assert_eq!(
        balance_after(Amount(5), immediate.amount_due_now(), Amount(5)),
        Err(BalanceError::NotCovered)
    );

    let sender = configure(Delay::Zero, vec![Address::from([2; 32])]);
    let mut watcher = idle;
    watcher.transition(Delay::TwoHours, 100).unwrap();
    let queued = prepare(&payment, Some(&sender), 101, &watcher).unwrap();
    assert_eq!(
        queued,
        PreparedAction::Queue {
            release_time: 7301,
            cancel_count: CancelCount(1)
        }
    );
    assert_eq!(
        balance_after(Amount(5), queued.amount_due_now(), Amount(5)),
        Ok(Amount(0))
    );
    assert_eq!(
        prepare(&transfer(&[u128::MAX, 1]), Some(&sender), 101, &watcher),
        Err(PreparationError::AmountOverflow)
    );
}

#[test]
fn test_an_increase_extends_a_due_entry_from_its_request_time_and_a_change_cancels_it() {
    let sender = configure(Delay::TenMinutes, vec![Address::from([2; 32])]);
    let mut watcher = WatcherState::default();
    let payment = transfer(&[7]);
    let queued = prepare(&payment, Some(&sender), 101, &watcher).unwrap();
    assert_eq!(
        queued,
        PreparedAction::Queue {
            release_time: 701,
            cancel_count: CancelCount(1)
        }
    );
    let PolicyPayload::Transfer(_, transfers) = &payment.payload else {
        unreachable!()
    };
    let entry = DelayedTransfer::new(
        payment.action_hash(NetworkId(1)),
        payment.sender,
        101,
        1,
        0,
        transfers.clone(),
    )
    .unwrap();
    watcher.transition(Delay::TwoHours, 700).unwrap();
    assert_eq!(
        release_decision(&entry, &sender, 701, |_| &watcher),
        ReleaseDecision::Reschedule { release_time: 7301 }
    );
    assert_eq!(
        release_decision(&entry, &sender, 7301, |_| &watcher),
        ReleaseDecision::AttemptPayment
    );

    let change = body(PolicyPayload::ChangeConfig(
        index(),
        policy(Delay::Zero, vec![]),
    ));
    let PreparedAction::ChangeConfig(next) =
        prepare(&change, Some(&sender), 701, &watcher).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(
        release_decision(&entry, &next, 7301, |_| panic!("cancellation wins")),
        ReleaseDecision::Canceled
    );
    assert_eq!(
        prepare(&payment, Some(&next), 7900, &watcher),
        Err(PreparationError::PendingChange)
    );
    assert_eq!(
        prepare(&payment, Some(&next), 7901, &watcher),
        Ok(PreparedAction::Pay { total: Amount(7) })
    );
}

#[test]
fn test_alerts_require_opt_in_and_apply_to_the_previous_watcher_row() {
    let idle = WatcherState::default();
    let alert = body(PolicyPayload::Alert(Delay::TwoHours));
    assert_eq!(
        prepare(&alert, None, 10, &idle),
        Err(PreparationError::Signers(SignerError::WatcherDisabled))
    );
    let sender = configure(Delay::Zero, vec![]);
    let PreparedAction::Alert(raised) = prepare(&alert, Some(&sender), 10, &idle).unwrap() else {
        unreachable!()
    };
    assert_eq!(raised.current().unwrap().level_set_at(), 10);
    assert_eq!(
        prepare(&alert, Some(&sender), 11, &raised),
        Err(PreparationError::Alert(AlertTransitionError::Unchanged {
            level: Delay::TwoHours
        }))
    );
    let clear = body(PolicyPayload::Alert(Delay::Zero));
    assert_eq!(
        prepare(&clear, Some(&sender), 7209, &raised),
        Err(PreparationError::Alert(AlertTransitionError::TooEarly {
            lowering_allowed_at: 7210
        }))
    );
    let PreparedAction::Alert(cleared) = prepare(&clear, Some(&sender), 7210, &raised).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(cleared.current(), None);
    assert_eq!(cleared.history(), raised.history());
}

fn prepare(
    body: &PolicyBody,
    sender: Option<&AccountPolicyState>,
    timestamp: u64,
    watcher: &WatcherState,
) -> Result<PreparedAction, PreparationError> {
    let enabled = SchemeSet::single(SignatureScheme::SlhBlake2s128f);
    body.check(enabled).unwrap();
    let signers = RoleLists::new(
        BoundedVec::new(vec![key()]).unwrap(),
        BoundedVec::new(vec![]).unwrap(),
    )
    .unwrap();
    prepare_action(
        body,
        &signers,
        timestamp,
        |address| {
            assert_eq!(address, body.sender);
            sender
        },
        |_| watcher,
        enabled,
        &[],
    )
}

fn configure(delay: Delay, watchers: Vec<Address>) -> AccountPolicyState {
    let change = body(PolicyPayload::ChangeConfig(
        index(),
        policy(delay, watchers),
    ));
    let PreparedAction::ChangeConfig(row) =
        prepare(&change, None, 1, &WatcherState::default()).unwrap()
    else {
        unreachable!()
    };
    *row
}

fn policy(delay: Delay, watchers: Vec<Address>) -> AccountPolicy {
    AccountPolicy::new(
        BoundedVec::new(vec![LogicalKey::new(key(), None).unwrap()]).unwrap(),
        BoundedVec::new(vec![Triplet::new(false, 1, delay).unwrap()]).unwrap(),
        BoundedVec::new(vec![Triplet::INITIAL]).unwrap(),
        None,
        BoundedVec::new(watchers).unwrap(),
        None,
        Some(1),
    )
    .unwrap()
}

fn transfer(amounts: &[u128]) -> PolicyBody {
    let transfers = amounts
        .iter()
        .map(|&amount| Transfer {
            recipient: Address::from([3; 32]),
            amount: Amount(amount),
        })
        .collect();
    body(PolicyPayload::Transfer(
        index(),
        Transfers::new(transfers).unwrap(),
    ))
}

fn body(payload: PolicyPayload) -> PolicyBody {
    PolicyBody {
        version: TransactionVersion::V1,
        sender: key().address(),
        nonce: Nonce(0),
        price: GasPrice(1),
        priority: GasPrice(0),
        payload,
        metadata: None,
    }
}

fn key() -> PublicKey {
    PublicKey::new(SignatureScheme::SlhBlake2s128f, &[1; 32]).unwrap()
}

fn index() -> TripletIndex {
    TripletIndex::new(0).unwrap()
}
