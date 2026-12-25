use proptest::prelude::*;
use starknet_pq_ledger_core::{DecodeError, Encode, decode_exact};

use crate::range_digests_reply::{
    DigestListing, DigestListingError, MAX_RANGE_DIGESTS_PER_REPLY, RangeDigestsReply,
};
use starknet_pq_authorization_proof::{MAX_AUTHORIZATION_PROOF_BYTES, ProofBytes, ProofOutput};

fn proof(bytes: &[u8]) -> ProofBytes {
    ProofBytes::new(bytes.to_vec()).expect("under the cap")
}

#[test]
fn a_reply_is_its_digests_then_the_proof() {
    assert_eq!(RangeDigestsReply::Nothing.encode(), vec![0, 0, 0, 0]);
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&[0, 0, 0, 0]),
        Ok(RangeDigestsReply::Nothing)
    );

    let digests = vec![ProofOutput([1; 32]), ProofOutput([2; 32])];
    let listing = DigestListing::new(digests.clone(), 255, proof(&[7, 8, 9])).expect("a listing");
    assert_eq!(listing.digests(), digests);
    assert_eq!(
        (listing.format(), listing.proof()),
        (255, &proof(&[7, 8, 9]))
    );
    let expected = [
        2u32.encode(),
        vec![1; 32],
        vec![2; 32],
        vec![255],
        3u32.encode(),
        vec![7, 8, 9],
    ]
    .concat();
    let reply = RangeDigestsReply::Digests(listing);
    assert_eq!(reply.encode(), expected);
    assert_eq!(decode_exact::<RangeDigestsReply>(&expected), Ok(reply));
}

#[test]
fn a_listing_holds_a_digest_and_no_more_than_a_reply() {
    assert_eq!(
        DigestListing::new(vec![], 0, proof(&[1])),
        Err(DigestListingError::NoDigests)
    );
    let at_the_cap = vec![ProofOutput([1; 32]); MAX_RANGE_DIGESTS_PER_REPLY];
    let mut over = at_the_cap.clone();
    over.push(ProofOutput([1; 32]));
    assert_eq!(
        DigestListing::new(at_the_cap, 0, proof(&[1])).map(|listing| listing.digests().len()),
        Ok(MAX_RANGE_DIGESTS_PER_REPLY)
    );
    assert_eq!(
        DigestListing::new(over, 0, proof(&[1])),
        Err(DigestListingError::TooManyDigests {
            num_digests: MAX_RANGE_DIGESTS_PER_REPLY + 1
        })
    );
}

#[test]
fn a_count_over_the_cap_and_an_empty_proof_are_refused_before_their_items_are_read() {
    let over_digests = u32::try_from(MAX_RANGE_DIGESTS_PER_REPLY + 1).unwrap();
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&over_digests.encode()),
        Err(DecodeError::LengthOverCap {
            type_name: "RangeDigests.digests",
            len: u64::from(over_digests),
            cap: MAX_RANGE_DIGESTS_PER_REPLY,
        })
    );
    let digest = [1u32.encode(), vec![1; 32], vec![255]].concat();
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&[digest.clone(), 0u32.encode()].concat()),
        Err(DecodeError::Empty {
            type_name: "RangeDigests.proof"
        })
    );
    let over_proof = u32::try_from(MAX_AUTHORIZATION_PROOF_BYTES + 1).unwrap();
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&[digest, over_proof.encode()].concat()),
        Err(DecodeError::LengthOverCap {
            type_name: "RangeDigests.proof",
            len: u64::from(over_proof),
            cap: MAX_AUTHORIZATION_PROOF_BYTES,
        })
    );
}

#[test]
fn a_truncated_or_extended_reply_is_refused() {
    let reply = RangeDigestsReply::Digests(
        DigestListing::new(vec![ProofOutput([1; 32])], 0, proof(&[7])).expect("a listing"),
    );
    let encoded = reply.encode();
    for len in 0..encoded.len() {
        assert!(
            matches!(
                decode_exact::<RangeDigestsReply>(&encoded[..len]),
                Err(DecodeError::UnexpectedEnd { .. })
            ),
            "a prefix of {len} bytes"
        );
    }
    let mut extended = encoded;
    extended.push(0);
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&extended),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
    // "Nothing" is the count alone: bytes after it are not a reply.
    assert_eq!(
        decode_exact::<RangeDigestsReply>(&[0, 0, 0, 0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

proptest! {
    #[test]
    fn any_reply_round_trips(
        digests in proptest::collection::vec(any::<[u8; 32]>(), 0..5),
        format in any::<u8>(),
        proof_bytes in proptest::collection::vec(any::<u8>(), 1..40),
    ) {
        let digests = digests.into_iter().map(ProofOutput).collect();
        let reply = match DigestListing::new(digests, format, proof(&proof_bytes)) {
            Ok(listing) => RangeDigestsReply::Digests(listing),
            Err(error) => {
                prop_assert_eq!(error, DigestListingError::NoDigests);
                RangeDigestsReply::Nothing
            }
        };
        prop_assert_eq!(decode_exact::<RangeDigestsReply>(&reply.encode()), Ok(reply));
    }

    /// Every byte string is refused or is the one encoding of the reply it decodes to.
    #[test]
    fn any_bytes_are_refused_or_are_a_reply_s_one_encoding(
        mut bytes in proptest::collection::vec(any::<u8>(), 0..120),
        num_digests in 0u8..3,
    ) {
        // A small count of digests, so that some strings do decode.
        if bytes.len() >= 4 {
            bytes[..4].copy_from_slice(&u32::from(num_digests).to_le_bytes());
        }
        if let Ok(reply) = decode_exact::<RangeDigestsReply>(&bytes) {
            prop_assert_eq!(reply.encode(), bytes);
        }
    }
}
