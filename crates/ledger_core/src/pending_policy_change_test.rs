use crate::{
    AccountPolicy, BoundedVec, Delay, LogicalKey, MAX_BLOCK_TIMESTAMP, PendingPolicyChange,
    PolicyChangeError, PolicyRef, PublicKey, SignatureScheme, Triplet, TripletIndex,
};

#[test]
fn test_equal_delay_waits_five_minutes_across_roles_and_restarts_both_clocks() {
    let active = policy(Delay::TenMinutes);
    let request = |previous, index, now, watcher| {
        PendingPolicyChange::schedule(
            PolicyRef::Stored(&active),
            previous,
            policy(Delay::Zero),
            TripletIndex::new(index).unwrap(),
            now,
            watcher,
        )
    };
    let original = request(None, 0, 17, Delay::SixHours).unwrap();
    assert_eq!(
        request(Some(&original), 0, 16, Delay::Zero),
        Err(PolicyChangeError::InvalidTimestamp { requested_at: 16 })
    );
    for index in [0, 1] {
        assert_eq!(
            request(Some(&original), index, 316, Delay::Zero),
            Err(PolicyChangeError::TooEarly { allowed_at: 317 })
        );
    }
    let replacement = request(Some(&original), 1, 317, Delay::Zero).unwrap();
    assert_eq!(replacement.requested_at(), 317);
    assert_eq!(replacement.triplet_index().get(), 1);
    assert_eq!(replacement.initial_effective_delay(), Delay::TenMinutes);
    assert_eq!(replacement.initial_deadline(), 917);
    assert_eq!(replacement.proposal(), &policy(Delay::Zero));
    assert_eq!(
        request(Some(&replacement), 0, 616, Delay::Zero),
        Err(PolicyChangeError::TooEarly { allowed_at: 617 })
    );
}

#[test]
fn test_priority_ignores_watcher_holds_remaining_time_and_proposed_delays() {
    let active = policy(Delay::SixHours);
    let request = |previous, index, now, watcher| {
        PendingPolicyChange::schedule(
            PolicyRef::Stored(&active),
            previous,
            policy(Delay::EightWeeks),
            TripletIndex::new(index).unwrap(),
            now,
            watcher,
        )
    };
    let day = request(None, 2, 0, Delay::Zero).unwrap();
    let held = request(Some(&day), 1, 0, Delay::TwoDays).unwrap();
    assert_eq!(held.initial_deadline(), 172_800);
    assert_eq!(
        request(Some(&held), 2, 86_400, Delay::Zero),
        Err(PolicyChangeError::LongerDelay {
            previous: Delay::SixHours,
            proposed: Delay::OneDay
        })
    );
    let late = request(Some(&day), 1, 86_399, Delay::Zero).unwrap();
    assert_eq!(late.initial_deadline(), 86_399 + 21_600);
}

#[test]
fn test_longest_change_delay_fits_at_the_last_block_timestamp() {
    let scheduled = PendingPolicyChange::schedule(
        PolicyRef::Stored(&policy(Delay::EightWeeks)),
        None,
        policy(Delay::Zero),
        TripletIndex::new(0).unwrap(),
        MAX_BLOCK_TIMESTAMP,
        Delay::Zero,
    )
    .unwrap();
    assert_eq!(
        scheduled.initial_deadline(),
        MAX_BLOCK_TIMESTAMP + 4_838_400
    );
}

#[test]
fn test_initial_policy_has_only_one_immediate_change_row() {
    let schedule = |index, timestamp, watcher| {
        PendingPolicyChange::schedule(
            PolicyRef::Initial,
            None,
            policy(Delay::OneDay),
            TripletIndex::new(index).unwrap(),
            timestamp,
            watcher,
        )
    };
    assert_eq!(schedule(0, 17, Delay::Zero).unwrap().initial_deadline(), 17);
    assert_eq!(
        schedule(1, 17, Delay::Zero),
        Err(PolicyChangeError::MissingTriplet {
            index: 1,
            num_rows: 1
        })
    );
    assert_eq!(
        schedule(0, MAX_BLOCK_TIMESTAMP + 1, Delay::Zero),
        Err(PolicyChangeError::InvalidTimestamp {
            requested_at: MAX_BLOCK_TIMESTAMP + 1
        })
    );
    assert_eq!(
        schedule(0, 17, Delay::TenMinutes),
        Err(PolicyChangeError::InvalidWatcherDelay {
            watcher_delay: Delay::TenMinutes
        })
    );
}

fn policy(delay: Delay) -> AccountPolicy {
    let key = PublicKey::new(SignatureScheme::SlhDsaSha2_128s, &[1; 32]).unwrap();
    AccountPolicy::new(
        BoundedVec::new(vec![LogicalKey::new(key, None).unwrap()]).unwrap(),
        BoundedVec::new(vec![Triplet::INITIAL]).unwrap(),
        BoundedVec::new(vec![
            Triplet::new(false, 1, delay).unwrap(),
            Triplet::new(true, 0, delay).unwrap(),
            Triplet::new(true, 1, Delay::OneDay).unwrap(),
        ])
        .unwrap(),
        Some([2; 32].into()),
        BoundedVec::new(vec![[3; 32].into()]).unwrap(),
        None,
        None,
    )
    .unwrap()
}
