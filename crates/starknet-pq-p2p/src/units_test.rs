use super::*;
use ledger_core::{DecodeError, decode_exact};
use proptest::prelude::*;

#[test]
fn target_easiest_accepts_every_hash_and_has_unit_work() {
    assert!(Target::EASIEST.is_met_by(&Digest([0xff; 32])));
    assert_eq!(Target::EASIEST.work(), Work::from(1));
}

#[test]
fn target_compares_first_16_bytes_big_endian() {
    let target = Target(0x0100_0000_0000_0000_0000_0000_0000_0000);
    let mut hash = Digest([0xff; 32]);
    hash.0[..16].copy_from_slice(&target.0.to_be_bytes());
    assert!(target.is_met_by(&hash));
    hash.0[15] = 1;
    assert!(!target.is_met_by(&hash));
    let mut zero_prefix = Digest([0xff; 32]);
    zero_prefix.0[..16].fill(0);
    assert!(target.is_met_by(&zero_prefix));
}

#[test]
fn full_target_is_the_target_over_128_one_bits() {
    let target = Target(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
    let mut bytes = [0xff; 32];
    bytes[..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    assert_eq!(target.full().to_be_bytes(), bytes);
    assert_eq!(Target(0).full().to_be_bytes()[..16], [0; 16]);
    assert_eq!(Target::EASIEST.full().to_be_bytes(), [0xff; 32]);
}

proptest! {
    /// Comparing the whole hash with the full target accepts the hashes that comparing the
    /// first 16 bytes with the target accepted.
    #[test]
    fn whole_hash_check_is_the_first_16_bytes_check(
        target in any::<u128>(),
        hash in any::<[u8; 32]>(),
        equal_prefix in any::<bool>(),
    ) {
        let mut hash = hash;
        if equal_prefix {
            hash[..16].copy_from_slice(&target.to_be_bytes());
        }
        let mut prefix = [0u8; 16];
        prefix.copy_from_slice(&hash[..16]);
        prop_assert_eq!(
            Target(target).is_met_by(&Digest(hash)),
            u128::from_be_bytes(prefix) <= target
        );
    }
}

#[test]
fn work_halves_as_target_doubles() {
    assert_eq!(Target(u128::MAX / 2).work(), Work::from(2));
    assert_eq!(Target(u128::MAX / 4).work(), Work::from(4));
    assert_eq!(Target(1).work(), Work::from(1 << 127));
    // The hardest target takes 2^128 hashes, one more than a `u128` holds.
    let mut two_to_the_128 = [0u8; WORK_BYTES];
    two_to_the_128[15] = 1;
    assert_eq!(Target(0).work(), Work::from_be_bytes(two_to_the_128));
    assert_eq!(
        Work::from(u128::MAX).plus(Work::from(1)),
        Work::from_be_bytes(two_to_the_128)
    );
}

#[test]
fn work_adds_exactly_up_to_256_bits() {
    let mut largest = [0xff; WORK_BYTES];
    assert_eq!(
        Work::from_be_bytes(largest).plus(Work::ZERO),
        Work::from_be_bytes(largest)
    );
    largest[WORK_BYTES - 1] = 0xfe;
    assert_eq!(
        Work::from_be_bytes(largest).plus(Work::from(1)),
        Work::from_be_bytes([0xff; WORK_BYTES])
    );
    assert_eq!(Work::from(7).plus(Work::from(8)), Work::from(15));
    assert_eq!(Work::default(), Work::ZERO);
    assert_eq!(Work::ZERO, Work::from(0));
}

#[test]
#[should_panic(expected = "a chain's work fits 256 bits")]
fn work_past_256_bits_is_a_broken_invariant() {
    let _ = Work::from_be_bytes([0xff; WORK_BYTES]).plus(Work::from(1));
}

#[test]
fn work_is_ordered_as_a_number_and_prints_in_decimal() {
    let mut two_to_the_128 = [0u8; WORK_BYTES];
    two_to_the_128[15] = 1;
    assert!(Work::from(u128::MAX) < Work::from_be_bytes(two_to_the_128));
    assert!(Work::from(2) > Work::from(1));
    assert_eq!(Work::from(1234).to_string(), "1234");
    assert_eq!(
        Work::from_be_bytes(two_to_the_128).to_string(),
        "340282366920938463463374607431768211456"
    );
}

#[test]
fn work_encodes_as_32_little_endian_bytes() {
    let mut bytes = [0u8; WORK_BYTES];
    bytes[0] = 0x02;
    bytes[1] = 0x01;
    assert_eq!(Work::from(0x0102).encode(), bytes.to_vec());
    let mut big_endian = [0u8; WORK_BYTES];
    big_endian[0] = 0xab;
    big_endian[WORK_BYTES - 1] = 0xcd;
    let work = Work::from_be_bytes(big_endian);
    assert_eq!(work.to_be_bytes(), big_endian);
    let encoded = work.encode();
    assert_eq!(encoded[0], 0xcd);
    assert_eq!(encoded[WORK_BYTES - 1], 0xab);
    assert_eq!(decode_exact::<Work>(&encoded), Ok(work));
    assert_eq!(
        decode_exact::<Work>(&encoded[..WORK_BYTES - 1]),
        Err(DecodeError::UnexpectedEnd {
            needed: 32,
            remaining: 31,
        })
    );
    let mut longer = encoded.clone();
    longer.push(0);
    assert_eq!(
        decode_exact::<Work>(&longer),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

proptest! {
    /// The work of a target of 128 bits is the number the `u128` computation gave, wherever
    /// that one fit.
    #[test]
    fn work_of_a_target_is_2_to_the_128_over_the_target_plus_one(target in 1..u128::MAX) {
        let hashes = ((u128::MAX - target) / (target + 1)) + 1;
        prop_assert_eq!(Target(target).work(), Work::from(hashes));
    }

    #[test]
    fn work_round_trips(bytes in any::<[u8; WORK_BYTES]>()) {
        let work = Work::from_be_bytes(bytes);
        prop_assert_eq!(work.to_be_bytes(), bytes);
        prop_assert_eq!(decode_exact::<Work>(&work.encode()), Ok(work));
    }

    #[test]
    fn work_adds_as_numbers(first in any::<u128>(), second in any::<u128>()) {
        let sum = Work::from(first).plus(Work::from(second));
        let (low, carried) = first.overflowing_add(second);
        let mut bytes = [0u8; WORK_BYTES];
        bytes[15] = u8::from(carried);
        bytes[16..].copy_from_slice(&low.to_be_bytes());
        prop_assert_eq!(sum, Work::from_be_bytes(bytes));
    }
}

#[test]
fn height_arithmetic_saturates() {
    assert_eq!(Height(5) + 3, Height(8));
    assert_eq!(Height(5) - Height(3), 2);
    assert_eq!(Height(3) - Height(5), 0);
    assert_eq!(Height(3).minus(4), None);
    assert_eq!(Height(3).minus(3), Some(Height::GENESIS));
    assert_eq!(Height(u64::MAX).plus(1), Height(u64::MAX));
}

#[test]
fn units_round_trip() {
    assert_eq!(decode_exact::<Height>(&Height(7).encode()), Ok(Height(7)));
    assert_eq!(
        decode_exact::<Work>(&Work::from(9).encode()),
        Ok(Work::from(9))
    );
    assert_eq!(decode_exact::<Target>(&Target(11).encode()), Ok(Target(11)));
    assert_eq!(
        decode_exact::<NetworkId>(&NetworkId(3).encode()),
        Ok(NetworkId(3))
    );
    assert_eq!(
        decode_exact::<ProtocolVersion>(&ProtocolVersion::V10.encode()),
        Ok(ProtocolVersion::V10)
    );
}
