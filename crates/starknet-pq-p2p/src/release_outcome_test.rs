use ledger_core::{DecodeError, Encode, decode_exact};
use proptest::prelude::*;

use super::*;
use crate::block::BlockHeader;
use crate::block::test_support::header;
use crate::hash::{BlockHash, ledger_hash};
use crate::merkle::{SiblingSide, tx_list_root};
use crate::tx_list_entry::test_support::entry_of_id;

fn tx_id(byte: u8) -> TxHash {
    TxHash::from([byte; 32])
}

fn outcome(byte: u8, effect: ReleaseEffect) -> ReleaseOutcome {
    ReleaseOutcome {
        tx_id: tx_id(byte),
        effect,
    }
}

/// One outcome of each effect, and a second release: five, an odd number.
fn five_outcomes() -> Vec<ReleaseOutcome> {
    vec![
        outcome(1, ReleaseEffect::Released),
        outcome(
            2,
            ReleaseEffect::Rescheduled {
                release_time: 1_800_000_060,
            },
        ),
        outcome(3, ReleaseEffect::DroppedCanceled),
        outcome(4, ReleaseEffect::DroppedInsufficientFunds),
        outcome(5, ReleaseEffect::Released),
    ]
}

fn leaf(outcome: &ReleaseOutcome) -> Digest {
    ledger_hash(RELEASE_LEAF_TAG, &[&outcome.encode()])
}

fn node(left: Digest, right: Digest) -> Digest {
    ledger_hash(RELEASE_NODE_TAG, &[left.as_bytes(), right.as_bytes()])
}

#[test]
fn test_an_outcome_encodes_as_the_id_the_effect_and_a_reschedule_s_time() {
    let mut released = vec![7; 32];
    released.push(0);
    assert_eq!(outcome(7, ReleaseEffect::Released).encode(), released);

    let mut rescheduled = vec![7; 32];
    rescheduled.push(1);
    rescheduled.extend_from_slice(&0x0102_0304_0506_0708_u64.to_le_bytes());
    assert_eq!(
        outcome(
            7,
            ReleaseEffect::Rescheduled {
                release_time: 0x0102_0304_0506_0708
            }
        )
        .encode(),
        rescheduled
    );
    assert_eq!(rescheduled.len(), 41);

    let mut dropped_canceled = vec![7; 32];
    dropped_canceled.push(2);
    assert_eq!(
        outcome(7, ReleaseEffect::DroppedCanceled).encode(),
        dropped_canceled
    );

    let mut dropped_for_funds = vec![7; 32];
    dropped_for_funds.push(3);
    assert_eq!(
        outcome(7, ReleaseEffect::DroppedInsufficientFunds).encode(),
        dropped_for_funds
    );
}

#[test]
fn test_an_outcome_decodes_from_its_encoding_and_refuses_an_unknown_effect_or_a_cut_one() {
    for outcome in five_outcomes() {
        assert_eq!(
            decode_exact::<ReleaseOutcome>(&outcome.encode()),
            Ok(outcome)
        );
    }
    // Effect 4 names no effect.
    let mut unknown_effect = vec![7; 32];
    unknown_effect.push(4);
    assert_eq!(
        decode_exact::<ReleaseOutcome>(&unknown_effect),
        Err(DecodeError::UnknownTag {
            type_name: "ReleaseEffect",
            tag: 4
        })
    );
    // A reschedule whose time is cut a byte short, an outcome with no effect, and no bytes.
    let rescheduled = outcome(
        7,
        ReleaseEffect::Rescheduled {
            release_time: 1_800_000_060,
        },
    )
    .encode();
    assert_eq!(
        decode_exact::<ReleaseOutcome>(&rescheduled[..40]),
        Err(DecodeError::UnexpectedEnd {
            needed: 8,
            remaining: 7
        })
    );
    assert_eq!(
        decode_exact::<ReleaseOutcome>(&[7; 32]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    assert_eq!(
        decode_exact::<ReleaseOutcome>(&[]),
        Err(DecodeError::UnexpectedEnd {
            needed: 32,
            remaining: 0
        })
    );
}

#[test]
fn test_an_entry_encodes_as_its_sender_then_its_outcome_and_refuses_a_cut_sender() {
    let released = ReleaseListEntry {
        sender: Address::from([0xa1; 32]),
        outcome: outcome(7, ReleaseEffect::Released),
    };
    let rescheduled = ReleaseListEntry {
        sender: Address::from([0xa2; 32]),
        outcome: outcome(
            8,
            ReleaseEffect::Rescheduled {
                release_time: 1_800_000_060,
            },
        ),
    };
    for entry in [released, rescheduled] {
        let mut expected = entry.sender.encode();
        expected.extend_from_slice(&entry.outcome.encode());
        assert_eq!(entry.encode(), expected);
        assert_eq!(decode_exact::<ReleaseListEntry>(&expected), Ok(entry));
    }
    assert_eq!(released.encode().len(), 65);
    assert_eq!(rescheduled.encode().len(), 73);
    // The commitment covers the outcomes alone, in order.
    assert_eq!(
        outcomes_of(&[released, rescheduled]),
        vec![released.outcome, rescheduled.outcome]
    );
    assert_eq!(outcomes_of(&[]), vec![]);
    // A sender cut a byte short, and an entry whose outcome names no effect.
    assert_eq!(
        decode_exact::<ReleaseListEntry>(&[0xa1; 31]),
        Err(DecodeError::UnexpectedEnd {
            needed: 32,
            remaining: 31
        })
    );
    let mut unknown_effect = released.encode();
    unknown_effect[64] = 4;
    assert_eq!(
        decode_exact::<ReleaseListEntry>(&unknown_effect),
        Err(DecodeError::UnknownTag {
            type_name: "ReleaseEffect",
            tag: 4
        })
    );
}

proptest! {
    /// Any outcome, and any entry of it, decodes back from its encoding.
    #[test]
    fn test_any_outcome_and_entry_round_trip(
        sender_bytes in any::<[u8; 32]>(),
        tx_id_bytes in any::<[u8; 32]>(),
        effect_number in 0..4_u8,
        release_time in any::<u64>(),
    ) {
        let effect = match effect_number {
            0 => ReleaseEffect::Released,
            1 => ReleaseEffect::Rescheduled { release_time },
            2 => ReleaseEffect::DroppedCanceled,
            _ => ReleaseEffect::DroppedInsufficientFunds,
        };
        let outcome = ReleaseOutcome {
            tx_id: TxHash::from(tx_id_bytes),
            effect,
        };
        prop_assert_eq!(decode_exact::<ReleaseOutcome>(&outcome.encode()), Ok(outcome));
        let entry = ReleaseListEntry {
            sender: Address::from(sender_bytes),
            outcome,
        };
        prop_assert_eq!(decode_exact::<ReleaseListEntry>(&entry.encode()), Ok(entry));
    }

    /// Any byte string either is refused or decodes to an outcome that encodes to it: an
    /// outcome has one encoding.
    #[test]
    fn test_any_bytes_decode_to_an_outcome_only_as_its_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 30..45),
    ) {
        if let Ok(outcome) = decode_exact::<ReleaseOutcome>(&bytes) {
            prop_assert_eq!(outcome.encode(), bytes);
        }
    }

    /// The same of an entry.
    #[test]
    fn test_any_bytes_decode_to_an_entry_only_as_its_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 62..77),
    ) {
        if let Ok(entry) = decode_exact::<ReleaseListEntry>(&bytes) {
            prop_assert_eq!(entry.encode(), bytes);
        }
    }
}

#[test]
fn test_the_commitment_of_no_outcome_is_the_constant_root_of_the_empty_list() {
    let empty = release_commitment(&[]);
    assert_eq!(empty, ledger_hash(RELEASE_EMPTY_TAG, &[]));
    assert_eq!(
        empty.to_string(),
        "53e0f026b68817cf0d19153f014b4a6edfdce94e53f863691a2e095bd0b31c9d"
    );
    // Its tags are its own: it is not the root of an empty transaction list.
    assert_ne!(empty, tx_list_root(&[]));
}

#[test]
fn test_the_commitment_of_one_outcome_is_its_leaf() {
    let released = outcome(1, ReleaseEffect::Released);
    assert_eq!(release_commitment(&[released]), leaf(&released));
    assert_eq!(
        release_commitment(&[released]).to_string(),
        "a646d5ed4f0075962e6212dcbbbc45fd80e71eab4245da2f9d83e795ff19dc7b"
    );
    // The effect is under the root: the same transfer, dropped, has another.
    assert_ne!(
        release_commitment(&[outcome(1, ReleaseEffect::DroppedCanceled)]),
        release_commitment(&[released])
    );
    // And it is no leaf of a transaction list.
    assert_ne!(
        release_commitment(&[released]),
        tx_list_root(&[entry_of_id(tx_id(1))])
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
        "2d420650144a2bdbc0629e0f12986d7eac6b6f4b0b3e5d36171cdb93cdac0757"
    );
    let three = &outcomes[..3];
    assert_eq!(
        release_commitment(three),
        node(node(leaves[0], leaves[1]), leaves[2])
    );
    assert_eq!(
        release_commitment(three).to_string(),
        "9a3143775198ace8c11c565169428b3857bf438132dcd3768a6f7b7026ea78ce"
    );
}

#[test]
fn test_the_commitment_covers_the_order_the_time_and_the_number_of_outcomes() {
    let outcomes = five_outcomes();
    let root = release_commitment(&outcomes);

    let mut swapped = outcomes.clone();
    swapped.swap(0, 4);
    assert_ne!(release_commitment(&swapped), root);

    let mut later = outcomes.clone();
    later[1].effect = ReleaseEffect::Rescheduled {
        release_time: 1_800_000_061,
    };
    assert_ne!(release_commitment(&later), root);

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
        let other_effect = ReleaseOutcome {
            effect: ReleaseEffect::Rescheduled { release_time: 9 },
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
