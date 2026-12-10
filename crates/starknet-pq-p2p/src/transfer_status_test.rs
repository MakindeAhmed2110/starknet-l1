use ledger_core::{DecodeError, Encode, decode_exact};
use proptest::prelude::*;

use super::*;

#[test]
fn test_a_request_encodes_as_its_kind_sender_cancel_count_and_release_time() {
    let entry = TransferStatusEntry::Requested(DelayedRequest {
        sender: Address::from([0xa1; 32]),
        cancel_count: 0x0102_0304_0506_0708,
        release_time: 1_800_000_000,
    });
    let mut expected = vec![0];
    expected.extend([0xa1; 32]);
    expected.extend([8, 7, 6, 5, 4, 3, 2, 1]);
    expected.extend(1_800_000_000_u64.to_le_bytes());
    assert_eq!(expected.len(), 49);
    assert_eq!(entry.encode(), expected);
    assert_eq!(decode_exact::<TransferStatusEntry>(&expected), Ok(entry));
}

#[test]
fn test_an_examination_encodes_as_its_kind_then_its_effect() {
    let examined = [
        (ReleaseEffect::Released, vec![1, 0]),
        (
            ReleaseEffect::Rescheduled {
                release_time: 1_800_000_060,
            },
            [vec![1, 1], 1_800_000_060_u64.to_le_bytes().to_vec()].concat(),
        ),
        (ReleaseEffect::DroppedCanceled, vec![1, 2]),
        (ReleaseEffect::DroppedInsufficientFunds, vec![1, 3]),
    ];
    for (effect, expected) in examined {
        let entry = TransferStatusEntry::Examined(effect);
        assert_eq!(entry.encode(), expected);
        assert_eq!(decode_exact::<TransferStatusEntry>(&expected), Ok(entry));
    }
}

#[test]
fn test_an_entry_of_an_unknown_kind_or_effect_or_cut_short_is_refused() {
    assert_eq!(
        decode_exact::<TransferStatusEntry>(&[2]),
        Err(DecodeError::UnknownTag {
            type_name: "TransferStatusEntry",
            tag: 2
        })
    );
    assert_eq!(
        decode_exact::<TransferStatusEntry>(&[1, 4]),
        Err(DecodeError::UnknownTag {
            type_name: "ReleaseEffect",
            tag: 4
        })
    );
    let request = TransferStatusEntry::Requested(DelayedRequest {
        sender: Address::from([0xa1; 32]),
        cancel_count: 3,
        release_time: 1_800_000_000,
    })
    .encode();
    let reschedule = TransferStatusEntry::Examined(ReleaseEffect::Rescheduled {
        release_time: 1_800_000_060,
    })
    .encode();
    // Each cut short, with the read that did not fit: the release time, the cancel count,
    // the reschedule's time, the effect and the kind.
    for (cut, needed, remaining) in [
        (&request[..48], 8, 7),
        (&request[..33], 8, 0),
        (&reschedule[..9], 8, 7),
        (&[1][..], 1, 0),
        (&[][..], 1, 0),
    ] {
        assert_eq!(
            decode_exact::<TransferStatusEntry>(cut),
            Err(DecodeError::UnexpectedEnd { needed, remaining }),
            "{cut:?}"
        );
    }
}

#[test]
fn test_a_transaction_without_entries_requested_no_transfer_that_waits() {
    assert_eq!(delayed_status(vec![], on_chain, no_count_is_read), Ok(None));
}

#[test]
fn test_a_requested_transfer_waits_for_its_release_time() {
    assert_eq!(
        delayed_status(vec![(block(2), requested(3))], on_chain, |sender| {
            assert_eq!(sender, sender_address());
            Some(3)
        }),
        Ok(Some(DelayedStatus {
            state: DelayedState::Waiting,
            release_time: RELEASE_TIME,
        }))
    );
}

#[test]
fn test_a_rescheduled_transfer_waits_for_its_last_release_time_in_chain_order() {
    // Given in another order than the chain's: the reschedule of block 5 is the last.
    let entries = vec![
        (block(5), rescheduled(RELEASE_TIME + 120)),
        (block(2), requested(3)),
        (block(4), rescheduled(RELEASE_TIME + 60)),
    ];
    assert_eq!(
        delayed_status(entries, on_chain, |_| Some(3)),
        Ok(Some(DelayedStatus {
            state: DelayedState::Waiting,
            release_time: RELEASE_TIME + 120,
        }))
    );
}

#[test]
fn test_the_block_that_released_or_dropped_a_transfer_ends_it() {
    let ends = [
        (
            ReleaseEffect::Released,
            DelayedState::Released {
                block_hash: block(6),
            },
        ),
        (
            ReleaseEffect::DroppedCanceled,
            DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash: Some(block(6)),
            },
        ),
        (
            ReleaseEffect::DroppedInsufficientFunds,
            DelayedState::Dropped {
                reason: DropReason::InsufficientFunds,
                block_hash: Some(block(6)),
            },
        ),
    ];
    for (effect, state) in ends {
        let entries = vec![
            (block(2), requested(3)),
            (block(4), rescheduled(RELEASE_TIME + 60)),
            (block(6), TransferStatusEntry::Examined(effect)),
        ];
        // Once a block ended it, the sender's cancel count tells nothing.
        assert_eq!(
            delayed_status(entries, on_chain, no_count_is_read),
            Ok(Some(DelayedStatus {
                state,
                release_time: RELEASE_TIME + 60,
            })),
            "{effect:?}"
        );
    }
}

#[test]
fn test_a_waiting_transfer_whose_sender_changed_its_config_is_dropped_at_once() {
    let canceled = DelayedState::Dropped {
        reason: DropReason::Canceled,
        block_hash: None,
    };
    assert_eq!(
        delayed_status(vec![(block(2), requested(3))], on_chain, |_| Some(4)),
        Ok(Some(DelayedStatus {
            state: canceled,
            release_time: RELEASE_TIME,
        }))
    );
    let entries = vec![
        (block(2), requested(3)),
        (block(4), rescheduled(RELEASE_TIME + 60)),
    ];
    assert_eq!(
        delayed_status(entries, on_chain, |_| Some(4)),
        Ok(Some(DelayedStatus {
            state: canceled,
            release_time: RELEASE_TIME + 60,
        }))
    );
}

#[test]
fn test_entries_that_break_the_index_rules_are_a_broken_invariant() {
    let off_chain = BlockHash::from([0xee; 32]);
    let broken = [
        (
            vec![
                (block(2), requested(3)),
                (
                    off_chain,
                    TransferStatusEntry::Examined(ReleaseEffect::Released),
                ),
            ],
            DelayedStatusError::OffTheChain {
                block_hash: off_chain,
            },
        ),
        (
            vec![(
                block(3),
                TransferStatusEntry::Examined(ReleaseEffect::Released),
            )],
            DelayedStatusError::NoRequest,
        ),
        (
            vec![
                (block(3), requested(3)),
                (block(2), rescheduled(RELEASE_TIME + 60)),
            ],
            DelayedStatusError::NoRequest,
        ),
        (
            vec![(block(2), requested(3)), (block(3), requested(3))],
            DelayedStatusError::SecondRequest {
                block_hash: block(3),
            },
        ),
        (
            vec![
                (block(2), requested(3)),
                (
                    block(3),
                    TransferStatusEntry::Examined(ReleaseEffect::Released),
                ),
                (block(4), rescheduled(RELEASE_TIME + 60)),
            ],
            DelayedStatusError::AfterTheEnd {
                block_hash: block(4),
            },
        ),
    ];
    for (entries, error) in broken {
        assert_eq!(delayed_status(entries, on_chain, |_| Some(3)), Err(error));
    }
    assert_eq!(
        delayed_status(vec![(block(2), requested(3))], on_chain, |_| None),
        Err(DelayedStatusError::NoSenderConfig {
            sender: sender_address(),
        })
    );
}

proptest! {
    /// Any entry decodes back from its encoding.
    #[test]
    fn test_any_entry_round_trips(
        kind in 0..5_u8,
        sender_bytes in any::<[u8; 32]>(),
        cancel_count in any::<u64>(),
        time in any::<u64>(),
    ) {
        let entry = match kind {
            0 => TransferStatusEntry::Requested(DelayedRequest {
                sender: Address::from(sender_bytes),
                cancel_count,
                release_time: time,
            }),
            1 => TransferStatusEntry::Examined(ReleaseEffect::Released),
            2 => TransferStatusEntry::Examined(ReleaseEffect::Rescheduled { release_time: time }),
            3 => TransferStatusEntry::Examined(ReleaseEffect::DroppedCanceled),
            _ => TransferStatusEntry::Examined(ReleaseEffect::DroppedInsufficientFunds),
        };
        prop_assert_eq!(decode_exact::<TransferStatusEntry>(&entry.encode()), Ok(entry));
    }

    /// Any byte string either is refused or decodes to an entry that encodes to it: an entry
    /// has one encoding.
    #[test]
    fn test_any_bytes_decode_to_an_entry_only_as_its_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 0..52),
    ) {
        if let Ok(entry) = decode_exact::<TransferStatusEntry>(&bytes) {
            prop_assert_eq!(entry.encode(), bytes);
        }
    }
}

const RELEASE_TIME: u64 = 1_800_000_000;

fn sender_address() -> Address {
    Address::from([0xa1; 32])
}

/// The block of height `height` on the current chain, which has blocks 1 to 9.
fn block(height: u8) -> BlockHash {
    BlockHash::from([height; 32])
}

fn on_chain(block_hash: &BlockHash) -> Option<u64> {
    let height = block_hash.as_bytes()[0];
    (block_hash == &block(height) && (1..=9).contains(&height)).then_some(u64::from(height))
}

fn no_count_is_read(_sender: Address) -> Option<u64> {
    unreachable!("the status of a transfer a block ended does not read its sender's count")
}

fn requested(cancel_count: u64) -> TransferStatusEntry {
    TransferStatusEntry::Requested(DelayedRequest {
        sender: sender_address(),
        cancel_count,
        release_time: RELEASE_TIME,
    })
}

fn rescheduled(release_time: u64) -> TransferStatusEntry {
    TransferStatusEntry::Examined(ReleaseEffect::Rescheduled { release_time })
}
