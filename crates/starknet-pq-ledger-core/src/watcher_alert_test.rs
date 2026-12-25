use crate::{AlertTransitionError, Delay, MAX_BLOCK_TIMESTAMP, WatcherAlert};

#[test]
fn test_each_positive_change_starts_a_full_wait_and_only_a_clear_ends_it() {
    let low = WatcherAlert::transition(None, Delay::TwoHours, 17).unwrap();
    let high = WatcherAlert::transition(low, Delay::SixHours, 117).unwrap();
    let deadline = 117 + 21_600;
    for level in [Delay::TwoHours, Delay::Zero] {
        assert_eq!(
            WatcherAlert::transition(high, level, deadline - 1),
            Err(AlertTransitionError::TooEarly {
                lowering_allowed_at: deadline
            })
        );
    }
    let lowered = WatcherAlert::transition(high, Delay::TwoHours, deadline).unwrap();
    let alert = lowered.unwrap();
    assert_eq!(alert.level(), Delay::TwoHours);
    assert_eq!(alert.level_set_at(), deadline);
    assert_eq!(alert.lowering_allowed_at(), deadline + 7_200);
    assert_eq!(
        WatcherAlert::transition(lowered, Delay::TwoHours, deadline + 100_000),
        Err(AlertTransitionError::Unchanged {
            level: Delay::TwoHours
        })
    );
    let cleared = WatcherAlert::transition(lowered, Delay::Zero, deadline + 7_200).unwrap();
    assert_eq!(cleared, None);
    let raised = WatcherAlert::transition(cleared, Delay::TwoHours, deadline + 7_200)
        .unwrap()
        .unwrap();
    assert_eq!(raised.level_set_at(), deadline + 7_200);
}

#[test]
fn test_idle_clear_invalid_level_and_invalid_timestamps_are_rejected() {
    assert_eq!(
        WatcherAlert::transition(None, Delay::Zero, 0),
        Err(AlertTransitionError::Unchanged { level: Delay::Zero })
    );
    assert_eq!(
        WatcherAlert::transition(None, Delay::OneWeek, MAX_BLOCK_TIMESTAMP + 1),
        Err(AlertTransitionError::InvalidTimestamp {
            timestamp: MAX_BLOCK_TIMESTAMP + 1
        })
    );
    let active = WatcherAlert::transition(None, Delay::TwoHours, MAX_BLOCK_TIMESTAMP).unwrap();
    assert_eq!(
        WatcherAlert::transition(active, Delay::SixHours, 0),
        Err(AlertTransitionError::InvalidTimestamp { timestamp: 0 })
    );
    assert_eq!(
        WatcherAlert::transition(active, Delay::FourWeeks, MAX_BLOCK_TIMESTAMP),
        Err(AlertTransitionError::InvalidLevel {
            level: Delay::FourWeeks
        })
    );
    let highest = WatcherAlert::transition(active, Delay::TwoWeeks, MAX_BLOCK_TIMESTAMP)
        .unwrap()
        .unwrap();
    assert_eq!(
        highest.lowering_allowed_at(),
        MAX_BLOCK_TIMESTAMP + 1_209_600
    );
}
