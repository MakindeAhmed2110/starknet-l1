use starknet_pq_p2p::compact_target::CompactTarget;
use starknet_pq_p2p::hash::{Address, Digest};
use starknet_pq_p2p::seal::ChainId;

use super::*;

const CHAIN_ID: ChainId = ChainId(0x5350);
const SEED: u64 = 7;

/// The candidate of the producer `producer` under `target`.
fn candidate(producer: u8, target: CompactTarget) -> (PeerId, BlockHeader) {
    (
        PeerId(u64::from(producer)),
        BlockHeader {
            parent_hash: BlockHash(Digest([1; 32])),
            tx_list_commitment: Digest([2; 32]),
            release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
            gas: 0,
            base_price: 1,
            reward_address: Address::from([producer; 32]),
            timestamp: 1_762_000_000,
            difficulty_target: target,
        },
    )
}

fn candidates(target: CompactTarget) -> Vec<(PeerId, BlockHeader)> {
    vec![
        candidate(1, target),
        candidate(2, target),
        candidate(3, target),
    ]
}

#[test]
fn a_sealer_without_candidates_has_no_job_and_computes_nothing() {
    let mut sealer = Sealer::new(SEED);
    assert_eq!(sealer.job(), None);
    assert_eq!(
        sealer.grind(100),
        SealerStep {
            found: None,
            num_hashes: 0,
        }
    );
    sealer.refresh();
    sealer.set_candidates(Vec::new());
    assert_eq!(sealer.job(), None);
    assert_eq!(sealer.jobs_started(), 0);
}

#[test]
fn the_draws_of_a_seed_are_fixed_and_follow_the_generator() {
    let impossible = candidates(CompactTarget::HARDEST);
    let mut sealer = Sealer::new(SEED);
    let mut generator = SplitMix64::new(SEED);
    sealer.set_candidates(impossible.clone());
    let mut drawn = vec![sealer.job().unwrap().0];
    for _ in 0..7 {
        sealer.refresh();
        drawn.push(sealer.job().unwrap().0);
    }
    let expected: Vec<PeerId> = (0..8)
        .map(|_| impossible[usize::try_from(generator.below(3)).unwrap()].0)
        .collect();
    assert_eq!(drawn, expected);
    // The sequence for this seed, written out: a change of the generator or of the draw shows.
    assert_eq!(
        drawn,
        [1, 1, 1, 1, 2, 1, 2, 1].map(PeerId).to_vec(),
        "seed {SEED}"
    );
    assert_eq!(sealer.jobs_started(), 8);
}

#[test]
fn every_candidate_is_drawn_about_as_often_as_any_other() {
    let mut sealer = Sealer::new(SEED);
    sealer.set_candidates(candidates(CompactTarget::HARDEST));
    let mut draws_by_producer = [0u32; 3];
    for _ in 0..3_000 {
        sealer.refresh();
        let (peer, _) = sealer.job().unwrap();
        draws_by_producer[usize::try_from(peer.0).unwrap() - 1] += 1;
    }
    // 1,000 each on average, with a standard deviation near 26.
    for draws in draws_by_producer {
        assert!((850..=1_150).contains(&draws), "{draws_by_producer:?}");
    }
}

/// The header nonce of `seal`: the last four bytes of its Bitcoin header, little-endian.
fn header_nonce(seal: &Seal) -> u32 {
    let bytes = seal.bitcoin_header[76..].try_into().expect("four bytes");
    u32::from_le_bytes(bytes)
}

#[test]
fn a_found_seal_is_the_drawn_candidate() {
    let mut sealer = Sealer::new(SEED);
    let easy = candidates(CompactTarget::EASIEST);
    sealer.set_candidates(easy.clone());
    let (peer, block_hash) = sealer.job().unwrap();
    let step = sealer.grind(100);
    let found = step.found.unwrap();
    // One hash in two meets the easiest target: the search stopped at the first that does.
    assert_eq!(step.num_hashes, u64::from(header_nonce(&found.seal)) + 1);
    assert_eq!((found.peer, found.block_hash), (peer, block_hash));
    assert_eq!(
        found
            .seal
            .check(&block_hash, CHAIN_ID, CompactTarget::EASIEST),
        Ok(())
    );
    let (_, header) = easy.iter().find(|(id, _)| *id == peer).unwrap();
    assert_eq!(header.hash(), block_hash);
}

#[test]
fn after_a_seal_the_sealer_waits_and_never_draws_that_candidate_again() {
    let mut sealer = Sealer::new(SEED);
    let easy = candidates(CompactTarget::EASIEST);
    sealer.set_candidates(easy.clone());
    let first = sealer.grind(100).found.unwrap();
    // The block is on its way: no second candidate on the same tip is sealed unasked.
    assert_eq!(sealer.job(), None);
    assert_eq!(sealer.grind(100).found, None);

    // The block did not come: at each refresh another candidate is sealed, never one twice.
    sealer.refresh();
    let second = sealer.grind(100).found.unwrap();
    sealer.refresh();
    let third = sealer.grind(100).found.unwrap();
    let mut sealed = vec![first.peer, second.peer, third.peer];
    sealed.sort();
    assert_eq!(sealed, vec![PeerId(1), PeerId(2), PeerId(3)]);
    sealer.refresh();
    assert_eq!(sealer.job(), None);

    // The same candidates again are still done; a new one is not.
    sealer.set_candidates(easy);
    assert_eq!(sealer.job(), None);
    let newer = candidate(4, CompactTarget::EASIEST);
    sealer.set_candidates(vec![newer]);
    assert_eq!(sealer.job(), Some((PeerId(4), newer.1.hash())));
}

#[test]
fn a_candidate_that_left_is_not_sealed() {
    let mut sealer = Sealer::new(SEED);
    sealer.set_candidates(vec![candidate(1, CompactTarget::HARDEST)]);
    assert_eq!(sealer.job().unwrap().0, PeerId(1));
    assert_eq!(sealer.grind(10).num_hashes, 10);
    // The tip changed: the list is empty, and the job is gone with it.
    sealer.set_candidates(Vec::new());
    assert_eq!(sealer.job(), None);
    assert_eq!(sealer.grind(10).num_hashes, 0);
    // A candidate sealed before the list emptied can be sealed if it comes back: the producer
    // announces it again only if it still wants it.
    let easy = candidate(2, CompactTarget::EASIEST);
    sealer.set_candidates(vec![easy]);
    assert!(sealer.grind(10).found.is_some());
    sealer.set_candidates(Vec::new());
    sealer.set_candidates(vec![easy]);
    assert_eq!(sealer.job(), Some((PeerId(2), easy.1.hash())));
}

#[test]
fn a_refresh_starts_the_search_of_the_drawn_candidate_over() {
    let mut sealer = Sealer::new(SEED);
    let only = candidate(1, CompactTarget::from_bits(0x200f_ffff).unwrap());
    sealer.set_candidates(vec![only]);
    let mut from_the_start = sealer.clone();
    // Nonces are spent, then the refresh draws the only candidate again: the search is
    // memoryless, so starting over loses nothing, and the first seal is the same one.
    let first_found = from_the_start.grind(4_096).found.unwrap();
    let mut interrupted = sealer.clone();
    interrupted.grind(1);
    interrupted.refresh();
    assert_eq!(interrupted.jobs_started(), 2);
    assert_eq!(interrupted.grind(4_096).found.unwrap(), first_found);
}
