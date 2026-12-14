use proptest::prelude::*;

use crate::delay_bounds::MAX_DELAY_BOUND_SECONDS;
use crate::time_grid::{MAX_BLOCK_TIMESTAMP, TimeGrid, ZeroTimeGrid};

fn grid(seconds: u64) -> TimeGrid {
    TimeGrid::new(seconds).expect("the tests use grids above zero")
}

#[test]
fn test_a_grid_is_at_least_one_second() {
    assert_eq!(TimeGrid::new(0), Err(ZeroTimeGrid));
    assert_eq!(TimeGrid::new(1).map(TimeGrid::seconds), Ok(1));
    assert_eq!(TimeGrid::new(u64::MAX).map(TimeGrid::seconds), Ok(u64::MAX));
}

#[test]
fn test_no_delay_is_due_in_the_same_block_and_is_not_rounded() {
    // A time off the grid stays where it is, and so does the last a block is stamped.
    assert_eq!(grid(60).due(121, 0), 121);
    assert_eq!(grid(60).due(0, 0), 0);
    assert_eq!(grid(60).due(MAX_BLOCK_TIMESTAMP, 0), MAX_BLOCK_TIMESTAMP);
}

#[test]
fn test_a_delay_is_due_at_the_next_multiple_of_the_grid() {
    // On the grid already: not moved.
    assert_eq!(grid(60).due(120, 60), 180);
    assert_eq!(grid(60).due(100, 20), 120);
    // One second past a multiple goes to the next one, and so does one second before it.
    assert_eq!(grid(60).due(121, 60), 240);
    assert_eq!(grid(60).due(119, 60), 180);
    assert_eq!(grid(60).due(0, 1), 60);
    // A delay shorter than a cell still ends on the grid, never at the request.
    assert_eq!(grid(60).due(120, 1), 180);
    // A grid of one second rounds nothing.
    assert_eq!(grid(1).due(121, 60), 181);
}

#[test]
fn test_the_latest_block_the_longest_delay_and_the_widest_grid_are_due_within_a_u64() {
    // The largest of each input the rules allow: the due time is the one the bound was sized
    // for, the last multiple of the grid at or below `u64::MAX`.
    let widest = grid(MAX_DELAY_BOUND_SECONDS);
    let due = widest.due(MAX_BLOCK_TIMESTAMP, MAX_DELAY_BOUND_SECONDS);
    let unrounded = u128::from(MAX_BLOCK_TIMESTAMP) + u128::from(MAX_DELAY_BOUND_SECONDS);
    assert_eq!(
        u128::from(due),
        unrounded.next_multiple_of(u128::from(MAX_DELAY_BOUND_SECONDS))
    );
    assert_eq!(due, u64::MAX - u64::MAX % MAX_DELAY_BOUND_SECONDS);
    // A grid of one second rounds nothing.
    assert_eq!(
        grid(1).due(MAX_BLOCK_TIMESTAMP, MAX_DELAY_BOUND_SECONDS),
        u64::MAX - MAX_DELAY_BOUND_SECONDS
    );
}

#[test]
#[should_panic(expected = "a block's timestamp is at most MAX_BLOCK_TIMESTAMP")]
fn test_a_time_no_block_is_stamped_is_a_broken_bound() {
    let _ = grid(1).due(u64::MAX, 1);
}

#[test]
fn test_the_error_says_what_is_wrong() {
    assert_eq!(
        ZeroTimeGrid.to_string(),
        "a time grid of 0 s: a network's is at least 1"
    );
}

proptest! {
    /// A due time is on the grid, never before the delay has passed, and late by less than
    /// one cell, for every time a block may carry.
    #[test]
    fn test_a_due_time_is_the_first_multiple_of_the_grid_at_or_after_the_delay(
        seconds in prop_oneof![Just(1_u64), Just(60), 1..=86_400_u64, 1..=MAX_DELAY_BOUND_SECONDS],
        time in prop_oneof![any::<u64>().prop_map(|time| time.min(MAX_BLOCK_TIMESTAMP)), Just(MAX_BLOCK_TIMESTAMP)],
        delay_seconds in 1..=MAX_DELAY_BOUND_SECONDS,
    ) {
        let unrounded = u128::from(time) + u128::from(delay_seconds);
        let expected = unrounded.next_multiple_of(u128::from(seconds));
        let due = grid(seconds).due(time, delay_seconds);
        prop_assert_eq!(u128::from(due), expected);
        prop_assert_eq!(due % seconds, 0);
        prop_assert!(u128::from(due) - unrounded < u128::from(seconds));
    }

    /// Every timestamp inside one grid cell gives the same due time: a cell is the times
    /// above one multiple of the grid up to the next.
    #[test]
    fn test_every_time_in_one_cell_is_due_at_the_same_time(
        seconds in 1..=3_600_u64,
        cell in 0..=1_000_000_u64,
        offsets in (any::<proptest::sample::Index>(), any::<proptest::sample::Index>()),
        delay_seconds in 1..=31_536_000_u64,
    ) {
        let cell_start = cell * seconds;
        let seconds_in_cell = usize::try_from(seconds).expect("a small grid");
        let time_in_cell =
            |offset: proptest::sample::Index| cell_start + 1 + offset.index(seconds_in_cell) as u64;
        let grid = grid(seconds);
        prop_assert_eq!(
            grid.due(time_in_cell(offsets.0), delay_seconds * seconds),
            grid.due(time_in_cell(offsets.1), delay_seconds * seconds)
        );
        prop_assert_eq!(
            grid.due(time_in_cell(offsets.0), delay_seconds * seconds),
            cell_start + seconds + delay_seconds * seconds
        );
    }

    /// A later request is never due earlier, and a delay of one cell from a due time, which
    /// is on the grid, adds exactly one cell.
    #[test]
    fn test_a_later_request_is_never_due_earlier(
        seconds in 1..=3_600_u64,
        time in 0..=u64::MAX / 2,
        later_by in 0..=86_400_u64,
        delay_seconds in 1..=31_536_000_u64,
    ) {
        let due = grid(seconds).due(time, delay_seconds);
        let due_later = grid(seconds).due(time + later_by, delay_seconds);
        prop_assert!(due_later >= due);
        let due_again = grid(seconds).due(due, seconds);
        prop_assert_eq!(due_again, due + seconds);
    }
}

#[test]
fn test_a_cell_runs_from_a_multiple_of_the_grid_to_the_second_before_the_next() {
    assert_eq!(grid(60).cell(0), 0);
    assert_eq!(grid(60).cell(59), 0);
    assert_eq!(grid(60).cell(60), 1);
    assert_eq!(grid(60).cell(119), 1);
    assert_eq!(grid(60).cell(120), 2);
    // A grid of one second has a cell for each second, the last one included.
    assert_eq!(grid(1).cell(121), 121);
    assert_eq!(grid(1).cell(u64::MAX), u64::MAX);
    assert_eq!(grid(u64::MAX).cell(u64::MAX - 1), 0);
    assert_eq!(grid(u64::MAX).cell(u64::MAX), 1);
}

proptest! {
    /// A rounded due time starts a cell: it is reached at every timestamp of its cell and at
    /// none of the cell before.
    #[test]
    fn test_a_rounded_due_time_is_the_first_time_of_its_cell(
        seconds in 1u64..10_000,
        time in 0u64..1_000_000_000,
        delay_seconds in 1u64..1_000_000,
    ) {
        let time_grid = grid(seconds);
        let due = time_grid.due(time, delay_seconds);
        prop_assert_eq!(time_grid.cell(due) * seconds, due);
        prop_assert_eq!(time_grid.cell(due - 1) + 1, time_grid.cell(due));
        prop_assert_eq!(time_grid.cell(due + seconds - 1), time_grid.cell(due));
    }
}
