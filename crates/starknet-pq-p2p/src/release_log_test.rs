use proptest::prelude::*;

use super::*;

fn block_hash(index: u64) -> BlockHash {
    let mut bytes = [0xb0; 32];
    bytes[24..].copy_from_slice(&index.to_be_bytes());
    BlockHash::from(bytes)
}

fn tx_id(byte: u8) -> TxHash {
    TxHash::from([byte; 32])
}

fn outcome(byte: u8, effect: ReleaseEffect) -> ReleaseOutcome {
    ReleaseOutcome {
        tx_id: tx_id(byte),
        effect,
    }
}

fn logged(index: u64, effect: ReleaseEffect) -> LoggedRelease {
    LoggedRelease {
        block_hash: block_hash(index),
        effect,
    }
}

const RESCHEDULED: ReleaseEffect = ReleaseEffect::Rescheduled {
    release_time: 1_800_000_060,
};

#[test]
fn test_a_transfer_reads_its_outcomes_in_the_order_its_blocks_connected() {
    let mut log = ReleaseLog::default();
    assert_eq!(log.outcomes(tx_id(1)), &[]);

    log.connected(
        block_hash(1),
        &[
            outcome(1, RESCHEDULED),
            outcome(2, ReleaseEffect::DroppedCanceled),
        ],
    );
    log.connected(block_hash(2), &[]);
    log.connected(
        block_hash(3),
        &[
            outcome(1, ReleaseEffect::Released),
            outcome(3, ReleaseEffect::DroppedInsufficientFunds),
        ],
    );

    assert_eq!(log.num_blocks(), 3);
    assert_eq!(
        log.outcomes(tx_id(1)),
        &[logged(1, RESCHEDULED), logged(3, ReleaseEffect::Released)]
    );
    assert_eq!(
        log.outcomes(tx_id(2)),
        &[logged(1, ReleaseEffect::DroppedCanceled)]
    );
    assert_eq!(
        log.outcomes(tx_id(3)),
        &[logged(3, ReleaseEffect::DroppedInsufficientFunds)]
    );
    assert_eq!(log.outcomes(tx_id(4)), &[]);
}

#[test]
fn test_a_disconnected_block_takes_its_outcomes_and_a_reconnected_one_brings_them_back() {
    let mut log = ReleaseLog::default();
    log.connected(block_hash(1), &[outcome(1, RESCHEDULED)]);
    log.connected(block_hash(2), &[outcome(1, ReleaseEffect::Released)]);

    log.disconnected(block_hash(2));
    assert_eq!(log.num_blocks(), 1);
    assert_eq!(log.outcomes(tx_id(1)), &[logged(1, RESCHEDULED)]);

    log.disconnected(block_hash(1));
    assert_eq!(log.num_blocks(), 0);
    assert_eq!(log.outcomes(tx_id(1)), &[]);
    assert!(log.by_transfer.is_empty());

    log.connected(block_hash(1), &[outcome(1, RESCHEDULED)]);
    log.connected(
        block_hash(4),
        &[outcome(1, ReleaseEffect::DroppedInsufficientFunds)],
    );
    assert_eq!(
        log.outcomes(tx_id(1)),
        &[
            logged(1, RESCHEDULED),
            logged(4, ReleaseEffect::DroppedInsufficientFunds)
        ]
    );
}

/// A node that restarted keeps no block connected before: disconnecting one leaves the log as
/// it is.
#[test]
fn test_disconnecting_a_block_the_empty_log_does_not_keep_changes_nothing() {
    let mut log = ReleaseLog::default();
    log.disconnected(block_hash(7));
    assert_eq!(log.num_blocks(), 0);

    log.connected(block_hash(8), &[outcome(1, ReleaseEffect::Released)]);
    log.disconnected(block_hash(8));
    log.disconnected(block_hash(7));
    assert_eq!(log.num_blocks(), 0);
    assert!(log.by_transfer.is_empty());
}

#[test]
#[should_panic(expected = "the release log's last block is the tip that leaves the chain")]
fn test_disconnecting_a_block_other_than_the_last_one_kept_is_a_broken_invariant() {
    let mut log = ReleaseLog::default();
    log.connected(block_hash(1), &[]);
    log.connected(block_hash(2), &[]);
    log.disconnected(block_hash(1));
}

/// The log answers for the last `RELEASE_LOG_BLOCKS` blocks: with that many it answers for the
/// first, and the next block connected sets it aside, and only it.
#[test]
fn test_the_log_forgets_its_oldest_block_past_its_bound_and_nothing_else() {
    let mut log = ReleaseLog::default();
    log.connected(block_hash(0), &[outcome(1, RESCHEDULED)]);
    for index in 1..RELEASE_LOG_BLOCKS as u64 {
        log.connected(block_hash(index), &[]);
    }
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.outcomes(tx_id(1)), &[logged(0, RESCHEDULED)]);

    let next = RELEASE_LOG_BLOCKS as u64;
    log.connected(block_hash(next), &[outcome(1, ReleaseEffect::Released)]);
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.set_aside.len(), 1);
    assert_eq!(
        log.outcomes(tx_id(1)),
        &[logged(next, ReleaseEffect::Released)]
    );

    log.connected(block_hash(next + 1), &[]);
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(
        log.outcomes(tx_id(1)),
        &[logged(next, ReleaseEffect::Released)]
    );
}

/// A reorg that connects more blocks than it disconnected sets aside the oldest block the log
/// answered for. When the node undoes it, as it does when a block of the new branch fails, the
/// block comes back with its outcomes.
#[test]
fn test_an_undone_reorg_on_a_full_log_keeps_the_outcomes_of_its_oldest_block() {
    let bound = RELEASE_LOG_BLOCKS as u64;
    let mut log = ReleaseLog::default();
    log.connected(block_hash(0), &[outcome(1, ReleaseEffect::Released)]);
    for index in 1..bound {
        log.connected(block_hash(index), &[]);
    }

    let old_branch = [bound - 2, bound - 1];
    let new_branch = [bound, bound + 1, bound + 2];
    for index in old_branch.iter().rev() {
        log.disconnected(block_hash(*index));
    }
    for index in new_branch {
        log.connected(block_hash(index), &[]);
    }
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.outcomes(tx_id(1)), &[]);
    assert_eq!(log.set_aside.len(), 1);

    for index in new_branch.iter().rev() {
        log.disconnected(block_hash(*index));
    }
    for index in old_branch {
        log.connected(block_hash(index), &[]);
    }
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(
        log.outcomes(tx_id(1)),
        &[logged(0, ReleaseEffect::Released)]
    );
    assert!(log.set_aside.is_empty());
}

/// Blocks set aside come back newest first, each in front of the outcomes the log answers
/// with, and the log sets aside no more than `RELEASE_LOG_BLOCKS` of them: past that, the
/// oldest is forgotten, and a reorg that reaches it leaves the log answering for fewer.
#[test]
fn test_blocks_set_aside_come_back_in_order_up_to_their_bound() {
    let bound = RELEASE_LOG_BLOCKS as u64;
    let mut log = ReleaseLog::default();
    log.connected(block_hash(0), &[outcome(1, RESCHEDULED)]);
    log.connected(block_hash(1), &[outcome(1, RESCHEDULED)]);
    for index in 2..=2 * bound {
        log.connected(block_hash(index), &[outcome(1, ReleaseEffect::Released)]);
    }
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.set_aside.len(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.outcomes(tx_id(1)).len(), RELEASE_LOG_BLOCKS);

    for index in (bound + 2..=2 * bound).rev() {
        log.disconnected(block_hash(index));
    }
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert_eq!(log.set_aside.len(), 1);
    assert_eq!(
        log.outcomes(tx_id(1))[0],
        logged(2, ReleaseEffect::Released)
    );

    log.disconnected(block_hash(bound + 1));
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS);
    assert!(log.set_aside.is_empty());
    assert_eq!(log.outcomes(tx_id(1))[0], logged(1, RESCHEDULED));
    assert_eq!(
        log.outcomes(tx_id(1))[1],
        logged(2, ReleaseEffect::Released)
    );

    log.disconnected(block_hash(bound));
    assert_eq!(log.num_blocks(), RELEASE_LOG_BLOCKS - 1);
    assert_eq!(log.outcomes(tx_id(1))[0], logged(1, RESCHEDULED));
    assert_eq!(log.outcomes(tx_id(1)).len(), RELEASE_LOG_BLOCKS - 1);
}

proptest! {
    // Each case connects up to a few thousand blocks: 64 of them keep the test under a second.
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Through reorgs that disconnect and connect up to 32 blocks each, the log answers for
    /// the top `RELEASE_LOG_BLOCKS` blocks of the chain the node connected, as a model of that
    /// chain computes them: sixteen such reorgs reach below the top by no more than the
    /// blocks set aside.
    #[test]
    fn test_the_log_answers_for_the_top_blocks_of_the_chain_through_reorgs(
        num_first_blocks in 0..3 * RELEASE_LOG_BLOCKS,
        reorgs in proptest::collection::vec((0..=32usize, 0..=32usize), 0..=16),
    ) {
        let mut log = ReleaseLog::default();
        let mut chain = Vec::new();
        let mut next_index = 0;
        connect_new_blocks(&mut log, &mut chain, &mut next_index, num_first_blocks);
        prop_assert_eq!(log.num_blocks(), chain.len().min(RELEASE_LOG_BLOCKS));
        for (num_disconnected, num_connected) in reorgs {
            for _ in 0..num_disconnected.min(chain.len()) {
                let index = chain.pop().expect("the chain has a block left");
                log.disconnected(block_hash(index));
            }
            connect_new_blocks(&mut log, &mut chain, &mut next_index, num_connected);

            let top = &chain[chain.len().saturating_sub(RELEASE_LOG_BLOCKS)..];
            prop_assert_eq!(log.num_blocks(), top.len());
            let mut expected: HashMap<TxHash, Vec<LoggedRelease>> = HashMap::new();
            for index in top {
                for outcome in model_outcomes(*index) {
                    expected
                        .entry(outcome.tx_id)
                        .or_default()
                        .push(logged(*index, outcome.effect));
                }
            }
            prop_assert_eq!(&log.by_transfer, &expected);
        }
    }
}

/// Connects `num_blocks` new blocks on top of `chain`, each with its [`model_outcomes`].
fn connect_new_blocks(
    log: &mut ReleaseLog,
    chain: &mut Vec<u64>,
    next_index: &mut u64,
    num_blocks: usize,
) {
    for _ in 0..num_blocks {
        let index = *next_index;
        *next_index += 1;
        log.connected(block_hash(index), &model_outcomes(index));
        chain.push(index);
    }
}

/// The outcomes of the model chain's block `index`, drawn from `index` alone: up to two
/// transfers, each examined by a run of three or five consecutive blocks, with an effect each.
fn model_outcomes(index: u64) -> Vec<ReleaseOutcome> {
    const EFFECTS: [ReleaseEffect; 4] = [
        ReleaseEffect::Released,
        RESCHEDULED,
        ReleaseEffect::DroppedCanceled,
        ReleaseEffect::DroppedInsufficientFunds,
    ];
    [(0, index / 3), (1, index / 5)]
        .into_iter()
        .filter(|(kind, _)| (index * 7 + kind) % 5 < 3)
        .map(|(kind, transfer)| {
            let mut bytes = [0x7e; 32];
            bytes[0] = kind as u8;
            bytes[24..].copy_from_slice(&transfer.to_be_bytes());
            ReleaseOutcome {
                tx_id: TxHash::from(bytes),
                effect: EFFECTS[((index + kind) % 4) as usize],
            }
        })
        .collect()
}
