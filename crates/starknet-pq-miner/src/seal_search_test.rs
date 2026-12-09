use starknet_pq_p2p::compact_target::CompactTarget;
use starknet_pq_p2p::hash::{Address, BlockHash, Digest};
use starknet_pq_p2p::seal::ChainId;

use super::*;

const CHAIN_ID: ChainId = ChainId(0x5350);
const MAX_NONCES: u32 = 4_096;

fn header(target: CompactTarget) -> BlockHeader {
    BlockHeader {
        parent_hash: BlockHash(Digest([1; 32])),
        tx_list_commitment: Digest([2; 32]),
        release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
        gas: 5,
        base_price: 1,
        reward_address: Address::from([4; 32]),
        timestamp: 1_762_000_000,
        difficulty_target: target,
    }
}

fn job(header: &BlockHeader, extra_nonce: u64) -> BitcoinJob {
    BitcoinJob::new(&header.hash(), extra_nonce).unwrap()
}

/// The first header nonce of `job` that meets `target`.
fn first_qualifying_nonce(job: &BitcoinJob, target: CompactTarget) -> u32 {
    (0u32..)
        .find(|&nonce| target.full().is_met_by(&job.seal(nonce).pow_digest()))
        .expect("a target this easy is met within the range")
}

#[test]
fn the_easiest_target_is_met_by_one_nonce_in_two() {
    let header = header(CompactTarget::EASIEST);
    let mut search = SealSearch::new(header);
    assert_eq!(search.header(), &header);
    let first = first_qualifying_nonce(&job(&header, 0), CompactTarget::EASIEST);
    let result = search.grind(MAX_NONCES);
    assert_eq!(
        result,
        GrindResult {
            seal: Some(job(&header, 0).seal(first)),
            num_hashes: u64::from(first) + 1,
        }
    );
    let seal = result.seal.unwrap();
    assert_eq!(
        seal.check(&header.hash(), CHAIN_ID, CompactTarget::EASIEST),
        Ok(())
    );
    // Of the first 4096 nonces about half meet it: within six standard deviations of 2048.
    let num_met = (0..MAX_NONCES)
        .filter(|&nonce| {
            let digest = job(&header, 0).seal(nonce).pow_digest();
            CompactTarget::EASIEST.full().is_met_by(&digest)
        })
        .count();
    assert!((1_856..=2_240).contains(&num_met), "{num_met}");
}

#[test]
fn an_impossible_target_exhausts_the_range_and_the_search_goes_on_from_there() {
    let mut search = SealSearch::new(header(CompactTarget::HARDEST));
    assert_eq!(
        search.grind(100),
        GrindResult {
            seal: None,
            num_hashes: 100,
        }
    );
    assert_eq!(search.nonces_tried_in_job, 100);
    assert_eq!(search.grind(50).num_hashes, 50);
    assert_eq!(search.nonces_tried_in_job, 150);
}

#[test]
fn a_real_target_is_met_at_the_first_qualifying_nonce_in_order() {
    // One nonce in 16 qualifies on average, so a chunk holds many; the search must stop at
    // the first, and go on after it.
    let target = CompactTarget::from_bits(0x200f_ffff).unwrap();
    let header = header(target);
    let job = job(&header, 0);
    let mut qualifying =
        (0u32..).filter(|&nonce| target.full().is_met_by(&job.seal(nonce).pow_digest()));
    let first = qualifying.next().unwrap();
    let second = qualifying.next().unwrap();

    let mut search = SealSearch::new(header);
    let result = search.grind(MAX_NONCES);
    assert_eq!(result.num_hashes, u64::from(first) + 1);
    let seal = result.seal.unwrap();
    assert_eq!(seal, job.seal(first));
    assert_eq!(seal.check(&header.hash(), CHAIN_ID, target), Ok(()));

    let result = search.grind(MAX_NONCES);
    assert_eq!(result.seal, Some(job.seal(second)));
    assert_eq!(result.num_hashes, u64::from(second - first));
}

#[test]
fn a_job_out_of_nonces_is_followed_by_the_next_extra_nonce() {
    let mut search = SealSearch::new(header(CompactTarget::HARDEST));
    search.nonces_tried_in_job = NONCES_PER_JOB - 2;
    // The chunk is cut at the end of the job.
    assert_eq!(search.grind(5).num_hashes, 2);
    assert_eq!(search.extra_nonce, 1);
    assert_eq!(search.nonces_tried_in_job, 0);
    assert_eq!(search.grind(5).num_hashes, 5);

    // A header whose first job meets the easiest target at its last nonce: half of all do.
    let easy = (0u64..)
        .map(|gas| BlockHeader {
            gas,
            ..header(CompactTarget::EASIEST)
        })
        .find(|header| {
            let last = job(header, 0).seal(u32::MAX);
            CompactTarget::EASIEST.full().is_met_by(&last.pow_digest())
        })
        .expect("half of all headers do");
    let mut search = SealSearch::new(easy);
    search.nonces_tried_in_job = NONCES_PER_JOB - 1;
    assert_eq!(search.grind(5).seal, Some(job(&easy, 0).seal(u32::MAX)));
    let first = first_qualifying_nonce(&job(&easy, 1), CompactTarget::EASIEST);
    assert_eq!(search.grind(5).seal, Some(job(&easy, 1).seal(first)));
}

#[test]
fn an_extra_nonce_that_holds_the_magic_is_skipped() {
    let header = header(CompactTarget::EASIEST);
    // Little-endian, this extra nonce is the magic followed by four zero bytes.
    let magic_extra_nonce = u64::from(u32::from_le_bytes([0xfa, 0xbe, 0x6d, 0x6d]));
    assert_eq!(
        BitcoinJob::new(&header.hash(), magic_extra_nonce),
        Err(BitcoinJobError::MagicInExtraNonce)
    );
    let (job_after, extra_nonce) = job_from_extra_nonce(&header, magic_extra_nonce);
    assert_eq!(extra_nonce, magic_extra_nonce + 1);
    assert_eq!(job_after, Some(job(&header, magic_extra_nonce + 1)));
}

#[test]
fn a_search_without_a_job_is_hopeless_and_computes_nothing() {
    let mut search = SealSearch::new(header(CompactTarget::EASIEST));
    assert!(!search.is_hopeless());
    search.job = None;
    assert!(search.is_hopeless());
    assert_eq!(
        search.grind(MAX_NONCES),
        GrindResult {
            seal: None,
            num_hashes: 0,
        }
    );
}
