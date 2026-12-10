use crate::encoding::{DecodeError, Encode, decode_exact};
use crate::signer_set::{BySignerSet, SignerSet};
use crate::transaction::Nonce;

#[test]
fn test_each_signer_set_is_one_byte() {
    for (signer_set, byte) in [
        (SignerSet::Owner, 0),
        (SignerSet::Both, 1),
        (SignerSet::Guardian, 2),
    ] {
        assert_eq!(signer_set.encode(), [byte]);
        assert_eq!(decode_exact::<SignerSet>(&[byte]), Ok(signer_set));
    }
}

#[test]
fn test_a_byte_that_names_no_signer_set_is_rejected() {
    for tag in [3, 4, u8::MAX] {
        assert_eq!(
            decode_exact::<SignerSet>(&[tag]),
            Err(DecodeError::UnknownTag {
                type_name: "SignerSet",
                tag
            })
        );
    }
}

#[test]
fn test_an_empty_or_padded_signer_set_is_rejected() {
    assert_eq!(
        decode_exact::<SignerSet>(&[]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    assert_eq!(
        decode_exact::<SignerSet>(&[1, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_both_is_stronger_than_the_owner_which_is_stronger_than_the_guardian() {
    assert_eq!(SignerSet::Guardian.strength(), 1);
    assert_eq!(SignerSet::Owner.strength(), 2);
    assert_eq!(SignerSet::Both.strength(), 3);
    assert_eq!(
        SignerSet::ALL,
        [SignerSet::Guardian, SignerSet::Owner, SignerSet::Both]
    );
}

#[test]
fn test_a_signer_set_displays_as_its_name() {
    assert_eq!(SignerSet::Owner.to_string(), "owner");
    assert_eq!(SignerSet::Both.to_string(), "both");
    assert_eq!(SignerSet::Guardian.to_string(), "guardian");
}

/// One of each form, with values that tell the owner's from the custodian's.
fn each_form() -> [(BySignerSet<u8>, SignerSet); 3] {
    [
        (BySignerSet::Owner(7), SignerSet::Owner),
        (
            BySignerSet::Both {
                owner: 7,
                custodian: 9,
            },
            SignerSet::Both,
        ),
        (BySignerSet::Guardian(9), SignerSet::Guardian),
    ]
}

#[test]
fn test_values_by_signer_set_name_their_set_and_give_each_signers_value() {
    let expected = [
        (Some(&7), None, vec![&7]),
        (Some(&7), Some(&9), vec![&7, &9]),
        (None, Some(&9), vec![&9]),
    ];
    for ((values, signer_set), (owner, custodian, in_order)) in
        each_form().into_iter().zip(expected)
    {
        assert_eq!(values.signer_set(), signer_set);
        assert_eq!(values.owner(), owner);
        assert_eq!(values.custodian(), custodian);
        assert_eq!(values.iter().collect::<Vec<_>>(), in_order);
    }
}

#[test]
fn test_mapping_values_by_signer_set_keeps_the_set_and_converts_the_owners_first() {
    let expected = [
        (BySignerSet::Owner(70), vec![7]),
        (
            BySignerSet::Both {
                owner: 70,
                custodian: 90,
            },
            vec![7, 9],
        ),
        (BySignerSet::Guardian(90), vec![9]),
    ];
    for ((values, _), (mapped, order)) in each_form().into_iter().zip(expected) {
        let mut seen = Vec::new();
        assert_eq!(
            values.map(|value| {
                seen.push(value);
                u16::from(value) * 10
            }),
            mapped
        );
        assert_eq!(seen, order);
        assert_eq!(
            values.try_map(|value| Ok::<_, ()>(u16::from(value) * 10)),
            Ok(mapped)
        );
        assert_eq!(values.as_ref().map(|value| *value), values);
    }
}

#[test]
fn test_a_fallible_map_of_values_by_signer_set_gives_the_first_error() {
    // The owner's value fails first where both would.
    let both = BySignerSet::Both {
        owner: 7_u8,
        custodian: 9,
    };
    assert_eq!(both.try_map(Err::<u8, u8>), Err(7));
    // The custodian's alone fails after the owner's converted.
    assert_eq!(
        both.try_map(|value| if value == 9 { Err(value) } else { Ok(value) }),
        Err(9)
    );
    assert_eq!(BySignerSet::Guardian(9_u8).try_map(Err::<u8, u8>), Err(9));
}

/// One of each form with nonces 7 for the owner and 9 for the custodian, and each nonce's
/// eight bytes.
fn each_form_of_nonces() -> ([BySignerSet<Nonce>; 3], Vec<u8>, Vec<u8>) {
    let forms = each_form().map(|(values, _)| values.map(|value| Nonce(u64::from(value))));
    (forms, Nonce(7).encode(), Nonce(9).encode())
}

#[test]
fn test_values_by_signer_set_encode_as_the_sets_byte_then_the_owners_then_the_custodians() {
    let (forms, seven, nine) = each_form_of_nonces();
    assert_eq!((seven.len(), nine.len()), (8, 8));
    let encodings = [
        [&[0][..], &seven].concat(),
        [&[1][..], &seven, &nine].concat(),
        [&[2][..], &nine].concat(),
    ];
    for (values, bytes) in forms.into_iter().zip(encodings) {
        assert_eq!(values.encode(), bytes);
        assert_eq!(decode_exact::<BySignerSet<Nonce>>(&bytes), Ok(values));
    }
}

#[test]
fn test_values_that_are_not_those_of_their_signer_set_do_not_decode() {
    let (_, seven, nine) = each_form_of_nonces();
    // A byte that names no signer set.
    assert_eq!(
        decode_exact::<BySignerSet<Nonce>>(&[&[3][..], &seven].concat()),
        Err(DecodeError::UnknownTag {
            type_name: "SignerSet",
            tag: 3
        })
    );
    // One value short: both without the custodian's, and each single form without its own.
    for short in [[&[1][..], &seven].concat(), vec![0], vec![2]] {
        assert_eq!(
            decode_exact::<BySignerSet<Nonce>>(&short),
            Err(DecodeError::UnexpectedEnd {
                needed: 8,
                remaining: 0
            })
        );
    }
    // One value too many: a single form with a second value, and both with a third.
    for long in [
        [&[0][..], &seven, &nine].concat(),
        [&[2][..], &nine, &seven].concat(),
        [&[1][..], &seven, &nine, &seven].concat(),
    ] {
        assert_eq!(
            decode_exact::<BySignerSet<Nonce>>(&long),
            Err(DecodeError::TrailingBytes { num_bytes: 8 })
        );
    }
}
