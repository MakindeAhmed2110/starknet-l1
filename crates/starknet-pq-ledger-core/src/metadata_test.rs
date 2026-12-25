use proptest::prelude::*;

use super::*;
use crate::encoding::decode_exact;

/// Bytes that differ at every position, so a reordering or a shift shows.
fn counting_bytes() -> [u8; METADATA_BYTES] {
    core::array::from_fn(|index| u8::try_from(index).expect("32 positions fit a byte") + 1)
}

#[test]
fn test_metadata_encodes_as_its_32_bytes_with_no_length() {
    let bytes = counting_bytes();
    let metadata = Metadata(bytes);
    assert_eq!(METADATA_BYTES, 32);
    assert_eq!(metadata.encode(), bytes.to_vec());
    assert_eq!(decode_exact::<Metadata>(&bytes), Ok(metadata));
    assert_eq!(metadata.as_bytes(), &bytes);
}

#[test]
fn test_zeros_and_ones_are_metadata_like_any_other() {
    for byte in [0x00, 0xff] {
        let bytes = [byte; METADATA_BYTES];
        assert_eq!(decode_exact::<Metadata>(&bytes), Ok(Metadata(bytes)));
    }
}

#[test]
fn test_metadata_of_another_length_is_rejected() {
    let bytes = counting_bytes();
    assert_eq!(
        decode_exact::<Metadata>(&bytes[..METADATA_BYTES - 1]),
        Err(DecodeError::UnexpectedEnd {
            needed: METADATA_BYTES,
            remaining: METADATA_BYTES - 1,
        })
    );
    assert_eq!(
        decode_exact::<Metadata>(&[]),
        Err(DecodeError::UnexpectedEnd {
            needed: METADATA_BYTES,
            remaining: 0,
        })
    );
    let mut padded = bytes.to_vec();
    padded.push(0);
    assert_eq!(
        decode_exact::<Metadata>(&padded),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_metadata_debug_prints_lowercase_hex() {
    let mut bytes = [0u8; METADATA_BYTES];
    bytes[0] = 0xab;
    bytes[31] = 0x0f;
    assert_eq!(
        format!("{:?}", Metadata(bytes)),
        "Metadata(ab0000000000000000000000000000000000000000000000000000000000000f)"
    );
}

proptest! {
    #[test]
    fn test_metadata_round_trips(bytes in any::<[u8; METADATA_BYTES]>()) {
        let metadata = Metadata(bytes);
        prop_assert_eq!(decode_exact::<Metadata>(&metadata.encode()), Ok(metadata));
    }
}
