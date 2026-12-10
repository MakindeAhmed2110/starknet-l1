use crate::compact_target::CompactTarget;
use proptest::prelude::*;

use super::*;
use crate::aux_pow::{AuxPowError, ChainId};

const TEST_CHAIN_ID: ChainId = ChainId(0x5350);

fn block_hash() -> BlockHash {
    BlockHash::from([0x11; 32])
}

fn job(extra_nonce: u64) -> BitcoinJob {
    BitcoinJob::new(&block_hash(), extra_nonce).unwrap()
}

#[test]
fn an_aux_pow_is_for_its_block() {
    let aux_pow = job(0).aux_pow(9);
    assert_eq!(
        aux_pow.check_commitment(&block_hash(), TEST_CHAIN_ID),
        Ok(())
    );
    assert_eq!(
        aux_pow.check(
            &BlockHash::from([0x12; 32]),
            TEST_CHAIN_ID,
            CompactTarget::EASIEST
        ),
        Err(AuxPowError::WrongAuxRoot)
    );
}

#[test]
fn a_tree_of_one_leaf_has_the_same_slot_for_every_chain() {
    let aux_pow = job(0).aux_pow(0);
    assert!(aux_pow.aux_branch.is_empty());
    assert_eq!(aux_pow.check_commitment(&block_hash(), ChainId(1)), Ok(()));
    assert_eq!(
        aux_pow.check_commitment(&block_hash(), ChainId(u32::MAX)),
        Ok(())
    );
}

#[test]
fn the_coinbase_is_a_bitcoin_coinbase_with_the_block_hash_in_its_script() {
    let aux_pow = job(0x0807_0605_0403_0201).aux_pow(0);
    let input_script = aux_pow.coinbase_tx.input_script();
    let mut block_hash_reversed = *block_hash().as_bytes();
    block_hash_reversed.reverse();
    let mut expected_script = vec![0x03, 0x00, 0x00, 0x00, 0xfa, 0xbe, 0x6d, 0x6d];
    expected_script.extend_from_slice(&block_hash_reversed);
    expected_script.extend_from_slice(&[1, 0, 0, 0]);
    expected_script.extend_from_slice(&[0, 0, 0, 0]);
    expected_script.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(input_script, expected_script);
    assert_eq!(aux_pow.coinbase_tx.len(), 117);
    assert!(aux_pow.coinbase_branch.is_empty());
}

#[test]
fn the_header_holds_the_coinbase_id_and_the_nonce() {
    let aux_pow = job(0).aux_pow(0x0403_0201);
    let coinbase_txid = Sha256dHash::of(aux_pow.coinbase_tx.as_slice());
    let mut expected_header = [0u8; BITCOIN_HEADER_BYTES];
    expected_header[..4].copy_from_slice(&[0x00, 0x00, 0x00, 0x20]);
    expected_header[36..68].copy_from_slice(&coinbase_txid.0);
    expected_header[76..].copy_from_slice(&[1, 2, 3, 4]);
    assert_eq!(aux_pow.bitcoin_header, expected_header);
}

#[test]
fn extra_nonces_give_different_headers_for_the_same_block() {
    let first = job(0).aux_pow(0);
    let second = job(1).aux_pow(0);
    assert_ne!(first.bitcoin_header, second.bitcoin_header);
    assert_eq!(
        second.check_commitment(&block_hash(), TEST_CHAIN_ID),
        Ok(())
    );
}

#[test]
fn an_extra_nonce_with_the_magic_is_refused() {
    for shift in [0, 8, 32] {
        let extra_nonce = u64::from(u32::from_le_bytes(MERGED_MINING_MAGIC)) << shift;
        assert_eq!(
            BitcoinJob::new(&block_hash(), extra_nonce),
            Err(BitcoinJobError::MagicInExtraNonce),
            "shifted by {shift} bits"
        );
    }
    // Three bytes of the magic are not the magic.
    let almost = u64::from(u32::from_le_bytes([0xfa, 0xbe, 0x6d, 0x00]));
    assert!(BitcoinJob::new(&block_hash(), almost).is_ok());
}

#[test]
fn grind_stops_at_the_first_nonce_that_meets_the_target() {
    // One nonce in 16 qualifies on average.
    let target = CompactTarget::from_bits(0x200f_ffff).unwrap();
    let job = job(0);
    let first_nonce = 1_000u32;
    let expected_nonce = (first_nonce..)
        .find(|&nonce| target.full().is_met_by(&job.aux_pow(nonce).pow_digest()))
        .unwrap();

    let result = job.grind(target, first_nonce, 4_096);
    assert_eq!(
        result.num_hashes,
        u64::from(expected_nonce - first_nonce) + 1
    );
    let aux_pow = result.aux_pow.unwrap();
    assert_eq!(aux_pow, job.aux_pow(expected_nonce));
    assert_eq!(aux_pow.check(&block_hash(), TEST_CHAIN_ID, target), Ok(()));
}

#[test]
fn grind_exhausts_its_range_on_an_impossible_target() {
    assert_eq!(
        job(0).grind(CompactTarget::HARDEST, 0, 100),
        GrindResult {
            aux_pow: None,
            num_hashes: 100,
        }
    );
    assert_eq!(job(0).grind(CompactTarget::EASIEST, 0, 0).aux_pow, None);
}

#[test]
fn grind_wraps_around_the_nonce_range() {
    let meets = |job: &BitcoinJob, nonce: u32| {
        let digest = job.aux_pow(nonce).pow_digest();
        CompactTarget::EASIEST.full().is_met_by(&digest)
    };
    // One hash in two meets the easiest target. A job whose last nonce does stops there.
    let met_at_last = (0u64..)
        .map(job)
        .find(|job| meets(job, u32::MAX))
        .expect("half of all jobs do");
    assert_eq!(
        met_at_last.grind(CompactTarget::EASIEST, u32::MAX, 2),
        GrindResult {
            aux_pow: Some(met_at_last.aux_pow(u32::MAX)),
            num_hashes: 1,
        }
    );
    // A job whose last nonce does not, and whose first does, goes on to the first.
    let met_after_wrapping = (0u64..)
        .map(job)
        .find(|job| !meets(job, u32::MAX) && meets(job, 0))
        .expect("a quarter of all jobs do");
    assert_eq!(
        met_after_wrapping.grind(CompactTarget::EASIEST, u32::MAX, 2),
        GrindResult {
            aux_pow: Some(met_after_wrapping.aux_pow(0)),
            num_hashes: 2,
        }
    );
    assert_eq!(
        met_at_last
            .grind(CompactTarget::HARDEST, u32::MAX, 2)
            .num_hashes,
        2
    );
}

proptest! {
    #[test]
    fn every_aux_pow_of_a_job_commits_to_its_block(
        block_hash in any::<[u8; 32]>(),
        extra_nonce in any::<u64>(),
        nonce in any::<u32>(),
    ) {
        let block_hash = BlockHash::from(block_hash);
        let Ok(job) = BitcoinJob::new(&block_hash, extra_nonce)
        else {
            // The magic in the block hash or the extra nonce: about one case in 2^27.
            return Ok(());
        };
        prop_assert_eq!(
            job.aux_pow(nonce).check_commitment(&block_hash, TEST_CHAIN_ID),
            Ok(())
        );
    }
}
