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
