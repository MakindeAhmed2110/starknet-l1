use crate::{DecodeError, Delay, Encode, Triplet, TripletError, TripletIndex, decode_exact};

#[test]
fn test_each_role_combination_has_a_three_byte_encoding() {
    for (triplet, bytes) in [
        (Triplet::new(false, 1, Delay::Zero), [0, 1, 0]),
        (Triplet::new(true, 0, Delay::TwoHours), [1, 0, 3]),
        (Triplet::new(true, 12, Delay::EightWeeks), [1, 12, 11]),
    ] {
        let triplet = triplet.unwrap();
        assert_eq!(triplet.encode(), bytes);
        assert_eq!(decode_exact::<Triplet>(&bytes), Ok(triplet));
    }
}

#[test]
fn test_decoding_checks_the_same_signer_bounds_as_construction() {
    assert_eq!(
        TripletError::TooManyOwners { threshold: 13 }.to_string(),
        "owner threshold 13 exceeds the logical key limit of 12"
    );
    for (threshold, error) in [
        (0, TripletError::NoSigner),
        (13, TripletError::TooManyOwners { threshold: 13 }),
    ] {
        assert_eq!(Triplet::new(false, threshold, Delay::Zero), Err(error));
        assert_eq!(
            decode_exact::<Triplet>(&[0, threshold, 0]),
            Err(DecodeError::Invalid {
                type_name: "Triplet",
                reason: error.reason(),
            })
        );
    }
}

#[test]
fn test_malformed_triplets_fail_at_the_offending_field() {
    assert_eq!(
        decode_exact::<Triplet>(&[2, 1, 0]),
        Err(DecodeError::UnknownTag {
            type_name: "Triplet.guardian_required",
            tag: 2
        })
    );
    assert_eq!(
        decode_exact::<Triplet>(&[1, 1, 12]),
        Err(DecodeError::UnknownTag {
            type_name: "Delay",
            tag: 12
        })
    );
    for len in 0..3 {
        assert_eq!(
            decode_exact::<Triplet>(&[1, 1, 0][..len]),
            Err(DecodeError::UnexpectedEnd {
                needed: 1,
                remaining: 0
            })
        );
    }
    assert_eq!(
        decode_exact::<Triplet>(&[1, 1, 0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_triplet_indices_are_zero_based_and_fit_the_largest_list() {
    assert_eq!(
        decode_exact::<TripletIndex>(&[]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    assert_eq!(
        decode_exact::<TripletIndex>(&[0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
    for index in 0..=u8::MAX {
        let result = decode_exact::<TripletIndex>(&[index]);
        if index < 6 {
            let position = result.unwrap();
            assert_eq!(position.get(), index);
            assert_eq!(position.encode(), [index]);
        } else {
            assert_eq!(
                result,
                Err(DecodeError::Invalid {
                    type_name: "TripletIndex",
                    reason: "index exceeds the triplet list limit",
                })
            );
        }
    }
}
