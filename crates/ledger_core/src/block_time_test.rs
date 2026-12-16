use crate::delay_bounds::MAX_DELAY_BOUND_SECONDS;
use crate::{MAX_BLOCK_TIMESTAMP, due};

#[test]
fn test_due_counts_exact_seconds_including_at_the_timestamp_limit() {
    assert_eq!(due(17, 0), 17);
    assert_eq!(due(17, 7_200), 7_217);
    assert_eq!(due(MAX_BLOCK_TIMESTAMP, MAX_DELAY_BOUND_SECONDS), u64::MAX);
}

#[test]
#[should_panic(expected = "MAX_BLOCK_TIMESTAMP leaves room for MAX_DELAY_BOUND_SECONDS")]
fn test_due_rejects_a_timestamp_outside_the_valid_range_on_overflow() {
    due(u64::MAX, 1);
}
