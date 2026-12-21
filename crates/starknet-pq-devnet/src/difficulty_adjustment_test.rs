use num_traits::ToPrimitive;
use starknet_pq_ledger_core::{GasAmount, GasPrice};
use std::collections::HashMap;
use std::num::NonZeroU64;

use starknet_pq_p2p::block::BlockHeader;
use starknet_pq_p2p::hash::{Address, Digest};
use starknet_pq_p2p::storage::BlockStatus;
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::compact_target::{CompactTarget, FullTarget};
use starknet_pq_pow::work::Work;

use super::*;

/// A genesis timestamp far from every other: a rule that read it would show.
const GENESIS_TIMESTAMP: u64 = 5;
/// When the first block of a test chain is mined.
const START: u64 = 1_000_000;

/// A chain of headers the rule is asked about, as a node would hold it.
struct Chain {
    adjustment: DifficultyAdjustment,
    headers: HashMap<BlockHash, StoredHeader>,
    head: StoredHeader,
}

impl Chain {
    /// A chain of the genesis block alone, at `target`.
    fn new(adjustment: DifficultyAdjustment, target: CompactTarget) -> Self {
        let genesis = StoredHeader {
            header: BlockHeader {
                parent_hash: BlockHash::default(),
                height: Height::GENESIS,
                tx_list_commitment: Digest::default(),
                release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
                gas_used: GasAmount(0),
                base_price: GasPrice(1),
                reward_address: Address::default(),
                timestamp: GENESIS_TIMESTAMP,
                difficulty_target: target,
            },
            height: Height::GENESIS,
            total_work: Work::ZERO,
            status: BlockStatus::Stored,
        };
        let mut headers = HashMap::new();
        headers.insert(genesis.header.hash(), genesis);
        Self {
            adjustment,
            headers,
            head: genesis,
        }
    }

    /// The target the rule gives the next block; `None` if the rule reads a header the chain
    /// does not hold.
    fn next_target_if_known(&self) -> Option<CompactTarget> {
        self.adjustment
            .next_target(&self.head, &|hash| self.headers.get(&hash).copied())
    }

    /// The target the rule gives the next block of a chain that holds all its headers.
    fn next_target(&self) -> CompactTarget {
        self.next_target_if_known()
            .expect("the chain holds all its headers")
    }

    /// Adds a block stamped `timestamp` with the target the rule gives it, and returns that
    /// target.
    fn mine(&mut self, timestamp: u64) -> CompactTarget {
        let target = self.next_target();
        let header = BlockHeader {
            parent_hash: self.head.header.hash(),
            height: self.head.height.plus(1),
            timestamp,
            difficulty_target: target,
            ..self.head.header
        };
        self.head = StoredHeader {
            header,
            height: self.head.height.plus(1),
            total_work: self.head.total_work,
            status: BlockStatus::Stored,
        };
        self.headers.insert(header.hash(), self.head);
        target
    }

    /// Adds blocks up to `height`, the first of them at `first_timestamp` and each
    /// `interval_secs` after the one before, and returns their targets.
    fn mine_to(
        &mut self,
        height: u64,
        first_timestamp: u64,
        interval_secs: u64,
    ) -> Vec<CompactTarget> {
        let mut timestamp = first_timestamp;
        let mut targets = Vec::new();
        while self.head.height.0 < height {
            targets.push(self.mine(timestamp));
            timestamp += interval_secs;
        }
        targets
    }
}

/// A period of 10 blocks at 60 seconds a block.
const ADJUSTMENT: DifficultyAdjustment = DifficultyAdjustment {
    block_interval_secs: 60,
    period_blocks: 10,
};
/// The starting target of most tests, in the units of [`target`]: 2^200.
const START_UNITS: u64 = 1 << 8;

/// The target `units * 2^192`. `units` is below 2^23, so the compact form holds it exactly.
fn target(units: u64) -> CompactTarget {
    assert!(units < 1 << 23);
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&units.to_be_bytes());
    FullTarget::from_be_bytes(bytes)
        .to_compact_rounded_down()
        .expect("between the hardest target and the easiest")
}

fn start_target() -> CompactTarget {
    target(START_UNITS)
}

#[test]
fn the_first_period_keeps_the_genesis_target() {
    let mut chain = Chain::new(ADJUSTMENT, start_target());
    // Whatever the blocks' times: a second apart here, where a minute is asked for.
    let targets = chain.mine_to(10, START, 1);
    assert_eq!(targets, vec![start_target(); 10]);
}

#[test]
fn the_first_period_is_measured_from_its_first_block_not_from_genesis() {
    let mut chain = Chain::new(ADJUSTMENT, start_target());
    // Blocks 1 to 10 are 30 seconds apart: 9 intervals took 270 seconds where 540 were
    // expected. Measured from genesis the period would have taken eleven days.
    chain.mine_to(10, START, 30);
    assert_eq!(chain.next_target(), target(START_UNITS / 2));
}

#[test]
fn a_later_period_is_measured_from_the_last_block_of_the_one_before() {
    let mut chain = Chain::new(ADJUSTMENT, start_target());
    // The first period is on time: its target stands.
    chain.mine_to(10, START, 60);
    let block_10 = START + 9 * 60;
    assert_eq!(chain.next_target(), start_target());
    // Blocks 11 to 20 follow block 10 at 90 seconds each: 10 intervals took 900 seconds
    // where 600 were expected.
    let targets = chain.mine_to(20, block_10 + 90, 90);
    assert_eq!(targets, vec![start_target(); 10]);
    let eased = target(START_UNITS / 2 * 3);
    assert_eq!(chain.next_target(), eased);
    // The new target holds for the whole third period, and its on-time blocks keep it.
    let block_20 = block_10 + 10 * 90;
    let targets = chain.mine_to(30, block_20 + 60, 60);
    assert_eq!(targets, vec![eased; 10]);
    assert_eq!(chain.next_target(), eased);
}

#[test]
fn only_the_ends_of_a_period_count() {
    let mut chain = Chain::new(ADJUSTMENT, start_target());
    chain.mine_to(10, START, 60);
    let block_10 = START + 9 * 60;
    // Nine blocks in a burst, out of order even, and the tenth 600 seconds after block 10.
    for timestamp in [7, 3, 9, 1, 8, 2, 6, 4, 5] {
        chain.mine(block_10 + timestamp);
    }
    chain.mine(block_10 + 600);
    assert_eq!(chain.next_target(), start_target());
}

#[test]
fn one_adjustment_moves_the_target_by_at_most_four() {
    // A period 100 times too slow eases the target four times, not a hundred.
    let mut slow = Chain::new(ADJUSTMENT, start_target());
    slow.mine_to(10, START, 6_000);
    assert_eq!(slow.next_target(), target(START_UNITS * 4));
    // Just inside the limit: 9 intervals in 2159 seconds where 540 were expected. The target
    // is a multiple of 540, so the scaled one is exact.
    let mut nearly = Chain::new(ADJUSTMENT, target(540));
    nearly.mine_to(9, START, 60);
    nearly.mine(START + 2_159);
    assert_eq!(nearly.next_target(), target(2_159));

    // A period that took no time tightens it four times.
    let mut burst = Chain::new(ADJUSTMENT, start_target());
    burst.mine_to(10, START, 0);
    assert_eq!(burst.next_target(), target(START_UNITS / 4));
    // So does one whose last block is stamped before its first.
    let mut backwards = Chain::new(ADJUSTMENT, start_target());
    backwards.mine_to(9, START, 60);
    backwards.mine(START - 1_000);
    assert_eq!(backwards.next_target(), target(START_UNITS / 4));
}

#[test]
fn the_limit_holds_where_the_expected_time_is_not_a_multiple_of_four() {
    // Whatever the period and the interval, a period that took no time tightens the target
    // by four times at most: the least time a period counts as is a quarter of the expected,
    // rounded up.
    for (period_blocks, block_interval_secs, least_secs, expected_secs) in [
        // The first period is one interval short: 7, 59 and 9 seconds expected.
        (8u64, 1u64, 2u64, 7u64),
        (60, 1, 15, 59),
        (10, 1, 3, 9),
        // 3 seconds expected: a whole second is a third.
        (4, 1, 1, 3),
        // 590 seconds expected at an interval of 10 seconds.
        (60, 10, 148, 590),
    ] {
        let adjustment = DifficultyAdjustment {
            block_interval_secs,
            period_blocks,
        };
        // A multiple of the expected time, so that the scaled target is exact.
        let mut burst = Chain::new(adjustment, target(expected_secs));
        burst.mine_to(period_blocks, START, 0);
        assert_eq!(
            burst.next_target(),
            target(least_secs),
            "period {period_blocks}, interval {block_interval_secs}"
        );
        assert!(least_secs * 4 >= expected_secs);
    }
    // Later periods cover a whole number of intervals: 8 seconds expected, 2 at least.
    let adjustment = DifficultyAdjustment {
        block_interval_secs: 1,
        period_blocks: 8,
    };
    let mut chain = Chain::new(adjustment, target(28));
    chain.mine_to(16, START, 1);
    // The first period took its 7 seconds; the second, blocks 9 to 16, took 8.
    assert_eq!(chain.next_target(), target(28));
    let block_16 = START + 15;
    chain.mine_to(24, block_16, 0);
    assert_eq!(chain.next_target(), target(7));
}

#[test]
fn the_target_stays_between_the_hardest_and_the_easiest() {
    // The easiest target cannot be eased.
    let mut easiest = Chain::new(ADJUSTMENT, CompactTarget::EASIEST);
    easiest.mine_to(10, START, 6_000);
    assert_eq!(easiest.next_target(), CompactTarget::EASIEST);
    // 2^253 eased four times is 2^255, above the easiest target; 2^254 eased four times does
    // not fit 256 bits. Both take the easiest.
    for bits in [0x2020_0000, 0x2040_0000] {
        let mut easy = Chain::new(ADJUSTMENT, CompactTarget::from_bits(bits).unwrap());
        easy.mine_to(10, START, 6_000);
        assert_eq!(
            easy.next_target(),
            CompactTarget::EASIEST,
            "from {bits:08x}"
        );
    }
    // 2^62 * 2^192 eased four times is the largest power of two below the easiest target.
    let mut below = Chain::new(ADJUSTMENT, CompactTarget::from_bits(0x2010_0000).unwrap());
    below.mine_to(10, START, 6_000);
    assert_eq!(
        below.next_target(),
        CompactTarget::from_bits(0x2040_0000).unwrap()
    );

    // 2^64, 2^65 and 3 * 2^64 tightened four times are below the hardest target, 2^64: they
    // take it.
    for bits in [0x0901_0000, 0x0902_0000, 0x0903_0000] {
        let mut hard = Chain::new(ADJUSTMENT, CompactTarget::from_bits(bits).unwrap());
        hard.mine_to(10, START, 0);
        assert_eq!(
            hard.next_target(),
            CompactTarget::HARDEST,
            "from {bits:08x}"
        );
    }
    // 2^66 tightened four times is the hardest target itself, and 2^67 twice it.
    let mut at = Chain::new(ADJUSTMENT, CompactTarget::from_bits(0x0904_0000).unwrap());
    at.mine_to(10, START, 0);
    assert_eq!(at.next_target(), CompactTarget::HARDEST);
    let mut above = Chain::new(ADJUSTMENT, CompactTarget::from_bits(0x0908_0000).unwrap());
    above.mine_to(10, START, 0);
    assert_eq!(
        above.next_target(),
        CompactTarget::from_bits(0x0902_0000).unwrap()
    );
}

#[test]
fn the_new_target_is_computed_in_full_and_rounded_down_to_compact() {
    // 0x7fffff units eased by half is 0xbffffe.8 units. The compact form holds 0x00bfff at
    // one byte higher, so the target is 0xbfff00 units: below the exact one, never above.
    let mut chain = Chain::new(ADJUSTMENT, target(0x7f_ffff));
    chain.mine_to(9, START, 60);
    chain.mine(START + 810);
    let mut bytes = [0u8; 32];
    bytes[..8].copy_from_slice(&0xbf_ff00u64.to_be_bytes());
    assert_eq!(chain.next_target().full(), FullTarget::from_be_bytes(bytes));
    assert_eq!(
        chain.next_target(),
        CompactTarget::from_bits(0x1c00_bfff).unwrap()
    );
}

#[test]
fn a_period_with_an_unknown_header_has_no_known_target() {
    let mut chain = Chain::new(ADJUSTMENT, start_target());
    chain.mine_to(10, START, 30);
    // With every header, the period's blocks came twice too fast.
    assert_eq!(chain.next_target_if_known(), Some(target(START_UNITS / 2)));
    // The node does not know block 4.
    let block_4 = chain
        .headers
        .values()
        .find(|stored| stored.height == Height(4))
        .unwrap()
        .header
        .hash();
    chain.headers.remove(&block_4);
    assert_eq!(chain.next_target_if_known(), None);
}

#[test]
fn a_period_of_one_block_keeps_the_target_after_genesis() {
    // A period of one block has no interval to measure after genesis.
    let every_block = DifficultyAdjustment {
        block_interval_secs: 60,
        period_blocks: 1,
    };
    let mut chain = Chain::new(every_block, start_target());
    chain.mine(START);
    assert_eq!(chain.next_target(), start_target());
    // After it, every block is a period of one interval.
    chain.mine(START + 30);
    assert_eq!(chain.next_target(), target(START_UNITS / 2));
}

// Mining simulated: block times drawn at random around what the difficulty and the hash rate
// give, to see the rule hold the interval.

/// SplitMix64 (Steele, Lea and Flood, 2014): a small generator with a fixed seed, so that the
/// simulation is the same on every run.
struct Random(u64);

impl Random {
    /// A value in `(0, 1]`.
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        ((mixed >> 11) + 1).to_f64().unwrap() / 2.0_f64.powi(53)
    }
}

/// A minute a block, adjusted every 60 blocks: the devnet's rule.
const MINUTE_BLOCKS: DifficultyAdjustment = DifficultyAdjustment {
    block_interval_secs: 60,
    period_blocks: 60,
};
/// Hashes a second of the simulated network.
const HASH_RATE: f64 = 2_000_000.0;

fn target_of(difficulty: f64) -> CompactTarget {
    let difficulty =
        NonZeroU64::new(difficulty.to_u64().unwrap()).expect("a difficulty of 1 or more");
    FullTarget::from_be_bytes([0xff; 32])
        .mul_div(1, difficulty)
        .expect("a quotient is no larger")
        .to_compact_rounded_down()
        .expect("between the hardest target and the easiest")
}

fn difficulty_of(target: CompactTarget) -> f64 {
    target
        .work()
        .to_be_bytes()
        .iter()
        .fold(0.0, |hashes, byte| hashes * 256.0 + f64::from(*byte))
}

/// Mines `num_periods` periods from a starting `difficulty` at the hash rate `hash_rate`
/// gives for each height: a block takes an exponentially distributed time whose mean is its
/// difficulty over the hash rate. Returns each period's mean block interval in seconds.
fn simulate(
    difficulty: f64,
    num_periods: usize,
    hash_rate: impl Fn(u64) -> f64,
    seed: u64,
) -> Vec<f64> {
    let mut chain = Chain::new(MINUTE_BLOCKS, target_of(difficulty));
    let mut random = Random(seed);
    let mut now = START.to_f64().unwrap();
    let mut period_intervals = Vec::new();
    for _ in 0..num_periods {
        let period_start = now;
        let mut period_target = None;
        for _ in 0..MINUTE_BLOCKS.period_blocks {
            let target = chain.next_target();
            // The target changes between periods only.
            assert_eq!(*period_target.get_or_insert(target), target);
            let height = chain.head.height.0 + 1;
            now += -random.unit().ln() * difficulty_of(target) / hash_rate(height);
            // A header's timestamp is in whole seconds.
            chain.mine(now.to_u64().unwrap());
        }
        period_intervals.push((now - period_start) / MINUTE_BLOCKS.period_blocks.to_f64().unwrap());
    }
    period_intervals
}

/// The seeds of the runs a figure is averaged over. One period's mean interval is off by an
/// eighth on a typical run; over this many runs, by a fiftieth.
const SEEDS: std::ops::Range<u64> = 1..41;

/// [`simulate`] for every seed, averaged per period.
fn simulate_runs(
    difficulty: f64,
    num_periods: usize,
    hash_rate: impl Fn(u64) -> f64 + Copy,
) -> Vec<f64> {
    let mut sums = vec![0.0; num_periods];
    for seed in SEEDS {
        let period_intervals = simulate(difficulty, num_periods, hash_rate, seed);
        for (sum, interval) in sums.iter_mut().zip(period_intervals) {
            *sum += interval;
        }
    }
    let num_runs = (SEEDS.end - SEEDS.start).to_f64().unwrap();
    sums.into_iter().map(|sum| sum / num_runs).collect()
}

/// The mean of the entries from `first_period` on.
fn mean_from(period_intervals: &[f64], first_period: usize) -> f64 {
    let settled = &period_intervals[first_period..];
    settled.iter().sum::<f64>() / settled.len().to_f64().unwrap()
}

fn assert_within(value: f64, low: f64, high: f64) {
    assert!(
        (low..=high).contains(&value),
        "{value} outside {low}..={high}"
    );
}

/// A minute a block settles at 61 seconds: `period_blocks / (period_blocks - 1)` of it.
fn assert_settled(interval: f64) {
    assert_within(interval, 60.0, 62.0);
}

#[test]
fn a_difficulty_that_starts_right_holds_the_interval() {
    let period_intervals = simulate_runs(HASH_RATE * 60.0, 40, |_| HASH_RATE);
    // The first period runs at the starting difficulty, a minute a block: within the fiftieth
    // or two that the average of this many runs is off by.
    assert_within(period_intervals[0], 57.0, 63.0);
    assert_settled(mean_from(&period_intervals, 5));
    // No period of a single run is further off than a period of 60 random blocks goes.
    for interval in simulate(HASH_RATE * 60.0, 40, |_| HASH_RATE, 1) {
        assert_within(interval, 35.0, 95.0);
    }
}

#[test]
fn a_difficulty_a_hundred_times_too_easy_is_corrected_in_four_periods() {
    let period_intervals = simulate_runs(HASH_RATE * 0.6, 24, |_| HASH_RATE);
    // Blocks start 0.6 seconds apart. Each of the first three adjustments tightens the
    // target four times, the most one does: 0.6, 2.4, 9.6, 38.4 seconds. The fourth takes
    // it the rest of the way.
    assert_within(period_intervals[0], 0.55, 0.65);
    assert_within(period_intervals[1], 2.2, 2.6);
    assert_within(period_intervals[2], 9.0, 10.2);
    assert_within(period_intervals[3], 36.0, 41.0);
    assert_settled(mean_from(&period_intervals, 6));
}

#[test]
fn a_difficulty_ten_times_too_hard_is_corrected_in_two_periods() {
    let period_intervals = simulate_runs(HASH_RATE * 600.0, 22, |_| HASH_RATE);
    // Ten minutes a block, then a quarter of that, then about a minute.
    assert_within(period_intervals[0], 570.0, 630.0);
    assert_within(period_intervals[1], 140.0, 160.0);
    assert_settled(mean_from(&period_intervals, 4));
}

#[test]
fn losing_a_third_of_the_hash_rate_is_absorbed_within_two_periods() {
    // From block 1231, halfway through the 21st period (blocks 1201 to 1260), two producers
    // of three are left.
    let hash_rate = |height: u64| {
        if height <= 1_230 {
            HASH_RATE
        } else {
            HASH_RATE * 2.0 / 3.0
        }
    };
    let period_intervals = simulate_runs(HASH_RATE * 60.0, 42, hash_rate);
    assert_settled(mean_from(&period_intervals[..20], 5));
    // The 21st period: 30 blocks at 61 seconds and 30 at half as much again, 76 on average.
    assert_within(period_intervals[20], 73.0, 79.0);
    // Its adjustment eases the target by that quarter, not by the half the loss calls for:
    // the 22nd period still runs slow, at about 73 seconds.
    assert_within(period_intervals[21], 70.0, 77.0);
    // The 22nd period ran entirely on the two producers, so its adjustment is right.
    assert_settled(mean_from(&period_intervals, 23));
}
