use proptest::prelude::*;
use starknet_pq_ledger_core::{DecodeError, Encode, decode_exact};
use starknet_pq_ledger_core::{LedgerHash, LedgerHasher, hash_pair};

use super::*;
use crate::block::BlockHeader;
use crate::block::test_support::header;
use crate::hash::BlockHash;
use crate::merkle::{SiblingSide, tx_list_root};
use crate::tx_list_entry::test_support::entry_of_hash;

fn tx_hash(byte: u8) -> TxHash {
    TxHash::from([byte; 32])
}

fn final_release(byte: u8, outcome: ReleaseOutcome) -> FinalRelease {
    FinalRelease {
        tx_hash: tx_hash(byte),
        outcome,
    }
}

fn five_outcomes() -> Vec<FinalRelease> {
    vec![
        final_release(1, ReleaseOutcome::Released),
        final_release(2, ReleaseOutcome::Dropped),
        final_release(3, ReleaseOutcome::Dropped),
        final_release(4, ReleaseOutcome::Released),
        final_release(5, ReleaseOutcome::Released),
    ]
}

fn leaf(outcome: &FinalRelease) -> Digest {
    LedgerHasher::hash(RELEASE_LEAF_TAG, &outcome.encode())
}

fn node(left: Digest, right: Digest) -> Digest {
    hash_pair(RELEASE_NODE_TAG, &left, &right)
}

#[test]
fn test_final_release_is_a_hash_and_one_outcome_byte() {
    let mut bytes = vec![7; 32];
    assert_eq!(
        decode_exact::<FinalRelease>(&bytes),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    for (tag, result) in [(0, ReleaseOutcome::Released), (1, ReleaseOutcome::Dropped)] {
        bytes.truncate(32);
        bytes.push(tag);
        let release = final_release(7, result);
        assert_eq!(release.encode(), bytes);
        assert_eq!(decode_exact::<FinalRelease>(&bytes), Ok(release));
    }
    bytes[32] = 2;
    assert_eq!(
        decode_exact::<FinalRelease>(&bytes),
        Err(DecodeError::UnknownTag {
            type_name: "ReleaseOutcome",
            tag: 2
        })
    );
}

#[test]
fn test_an_entry_refuses_a_cut_hash_or_an_unknown_effect() {
    assert_eq!(
        decode_exact::<ReleaseListEntry>(&[0; 31]),
        Err(DecodeError::UnexpectedEnd {
            needed: 32,
            remaining: 31
        })
    );
    let mut bytes = vec![7; 32];
    bytes.push(4);
    assert_eq!(
        decode_exact::<ReleaseListEntry>(&bytes),
        Err(DecodeError::UnknownTag {
            type_name: "ReleaseEffect",
            tag: 4
        })
    );
}

#[test]
fn test_reschedules_and_drop_reasons_stay_local() {
    let entry = |byte, effect| ReleaseListEntry {
        tx_hash: tx_hash(byte),
        effect,
    };
    let rescheduled = entry(2, ReleaseEffect::Rescheduled { release_time: 17 });
    assert_eq!(
        release_commitment(&outcomes_of(&[rescheduled])),
        release_commitment(&[])
    );
    let entries = [
        entry(3, ReleaseEffect::DroppedCanceled),
        rescheduled,
        entry(1, ReleaseEffect::Released),
        entry(4, ReleaseEffect::DroppedInsufficientFunds),
    ];
    assert_eq!(
        outcomes_of(&entries),
        [
            final_release(3, ReleaseOutcome::Dropped),
            final_release(1, ReleaseOutcome::Released),
            final_release(4, ReleaseOutcome::Dropped),
        ]
    );
}

proptest! {
    #[test]
    fn test_any_entry_round_trips(
        tx_hash_bytes in any::<[u8; 32]>(),
        effect_number in 0..4_u8,
        release_time in any::<u64>(),
    ) {
        let effect = match effect_number {
            0 => ReleaseEffect::Released,
            1 => ReleaseEffect::Rescheduled { release_time },
            2 => ReleaseEffect::DroppedCanceled,
            _ => ReleaseEffect::DroppedInsufficientFunds,
        };
        let entry = ReleaseListEntry { tx_hash: TxHash::from(tx_hash_bytes), effect };
        prop_assert_eq!(decode_exact::<ReleaseListEntry>(&entry.encode()), Ok(entry));
    }

    /// Any byte string either is refused or decodes to an outcome that encodes to it: an
    /// outcome has one encoding.
    #[test]
    fn test_any_bytes_decode_to_an_outcome_only_as_its_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 30..45),
    ) {
        if let Ok(outcome) = decode_exact::<FinalRelease>(&bytes) {
            prop_assert_eq!(outcome.encode(), bytes);
        }
    }

    /// The same of an entry.
    #[test]
    fn test_any_bytes_decode_to_an_entry_only_as_its_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 30..45),
    ) {
        if let Ok(entry) = decode_exact::<ReleaseListEntry>(&bytes) {
            prop_assert_eq!(entry.encode(), bytes);
        }
    }
}

#[test]
fn test_the_commitment_of_no_outcome_is_the_constant_root_of_the_empty_list() {
    let empty = release_commitment(&[]);
    assert_eq!(empty, LedgerHasher::hash(RELEASE_EMPTY_TAG, &[]));
    assert_eq!(
        empty.to_string(),
        "53e0f026b68817cf0d19153f014b4a6edfdce94e53f863691a2e095bd0b31c9d"
    );
    // Its tags are its own: it is not the root of an empty transaction list.
    assert_ne!(empty, tx_list_root(&[]));
}

#[test]
fn test_the_commitment_of_one_outcome_is_its_leaf() {
    let released = final_release(1, ReleaseOutcome::Released);
    assert_eq!(release_commitment(&[released]), leaf(&released));
    assert_eq!(
        release_commitment(&[released]).to_string(),
        "a646d5ed4f0075962e6212dcbbbc45fd80e71eab4245da2f9d83e795ff19dc7b"
    );
    // The effect is under the root: the same transfer, dropped, has another.
    assert_ne!(
        release_commitment(&[final_release(1, ReleaseOutcome::Dropped)]),
        release_commitment(&[released])
    );
    // And it is no leaf of a transaction list.
    assert_ne!(
        release_commitment(&[released]),
        tx_list_root(&[entry_of_hash(tx_hash(1))])
    );
}

#[test]
fn test_the_commitment_of_an_odd_number_of_outcomes_carries_the_last_up() {
    let outcomes = five_outcomes();
    let leaves: Vec<Digest> = outcomes.iter().map(leaf).collect();
    let expected = node(
        node(node(leaves[0], leaves[1]), node(leaves[2], leaves[3])),
        leaves[4],
    );
    assert_eq!(release_commitment(&outcomes), expected);
    assert_eq!(
        release_commitment(&outcomes).to_string(),
        "b9e9f2188399403c30c0fdb278a85b2b13205fcebac262015020926b8e0032c2"
    );
    let three = &outcomes[..3];
    assert_eq!(
        release_commitment(three),
        node(node(leaves[0], leaves[1]), leaves[2])
    );
    assert_eq!(
        release_commitment(three).to_string(),
        "ff01f6eba7aaee96d93ad84f44b9b879bf63d994c81f650a129797ef34631a43"
    );
}

#[test]
fn test_the_commitment_covers_the_order_and_number_of_outcomes() {
    let outcomes = five_outcomes();
    let root = release_commitment(&outcomes);

    let mut swapped = outcomes.clone();
    swapped.swap(0, 4);
    assert_ne!(release_commitment(&swapped), root);

    let mut repeated = outcomes.clone();
    repeated.push(outcomes[4]);
    assert_ne!(release_commitment(&repeated), root);
}

#[test]
fn test_a_path_verifies_its_outcome_under_its_header_alone() {
    let outcomes = five_outcomes();
    let block_header = BlockHeader {
        release_commitment: release_commitment(&outcomes),
        ..header(BlockHash::default(), 0)
    };
    // A header of another block: one whose release phase examined no row.
    let other_header = header(BlockHash::default(), 0);
    for (outcome_index, outcome) in outcomes.iter().enumerate() {
        let path = ReleasePath::of(&outcomes, outcome_index).unwrap();
        assert!(path.verifies(outcome, block_header.release_commitment));
        // The same path proves no other outcome: neither another transfer, nor another
        // effect of this one.
        let other_outcome = outcomes[(outcome_index + 1) % outcomes.len()];
        assert!(!path.verifies(&other_outcome, block_header.release_commitment));
        let other_effect = FinalRelease {
            outcome: match outcome.outcome {
                ReleaseOutcome::Released => ReleaseOutcome::Dropped,
                ReleaseOutcome::Dropped => ReleaseOutcome::Released,
            },
            ..*outcome
        };
        assert!(!path.verifies(&other_effect, block_header.release_commitment));
        // Nor this outcome under another header.
        assert!(!path.verifies(outcome, other_header.release_commitment));
    }
    assert_eq!(ReleasePath::of(&outcomes, 5), None);
    assert_eq!(ReleasePath::of(&[], 0), None);
}

#[test]
fn test_a_path_holds_one_sibling_per_pairing_and_none_for_a_node_carried_up() {
    let outcomes = five_outcomes();
    let leaves: Vec<Digest> = outcomes.iter().map(leaf).collect();
    let sibling = |side, digest| PathSibling { side, digest };
    assert_eq!(
        ReleasePath::of(&outcomes, 1).unwrap().siblings,
        vec![
            sibling(SiblingSide::Left, leaves[0]),
            sibling(SiblingSide::Right, node(leaves[2], leaves[3])),
            sibling(SiblingSide::Right, leaves[4]),
        ]
    );
    // The last of five is carried up twice, and paired once, at the top.
    assert_eq!(
        ReleasePath::of(&outcomes, 4).unwrap().siblings,
        vec![sibling(
            SiblingSide::Left,
            node(node(leaves[0], leaves[1]), node(leaves[2], leaves[3])),
        )]
    );
    // The one outcome of a list of one is the root: its path is empty.
    assert_eq!(ReleasePath::of(&outcomes[..1], 0).unwrap().siblings, vec![]);
}
