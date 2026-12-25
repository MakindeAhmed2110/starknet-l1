use starknet_pq_ledger_core::{SignatureScheme, SigningKey};

use super::{SeedKeyError, key_from_seed_hex};
use crate::hex_bytes::{HexError, to_hex};

#[test]
fn test_gives_the_key_starknet_pq_ledger_core_gives_for_the_same_seed() {
    for scheme in SignatureScheme::ALL {
        let seed = vec![9u8; scheme.seed_bytes()];
        let key = key_from_seed_hex(scheme, &to_hex(&seed)).unwrap();
        let expected = SigningKey::from_seed(scheme, &seed).unwrap();
        assert_eq!(key.public_key(), expected.public_key(), "{}", scheme.name());
    }
}

#[test]
fn test_refuses_a_seed_of_another_length() {
    let scheme = SignatureScheme::SlhBlake2s128s;
    assert_eq!(
        key_from_seed_hex(scheme, &to_hex(&[1; 47])).err(),
        Some(SeedKeyError::Length {
            scheme: "SLH-BLAKE2s-128s",
            expected: 48,
            found: 47
        })
    );
    assert_eq!(
        key_from_seed_hex(scheme, &to_hex(&[1; 49])).err(),
        Some(SeedKeyError::Hex(HexError::TooLong { max_bytes: 48 }))
    );
    assert_eq!(
        key_from_seed_hex(SignatureScheme::SlhDsaSha2_128s, &to_hex(&[1; 49])).err(),
        Some(SeedKeyError::Hex(HexError::TooLong { max_bytes: 48 }))
    );
}

#[test]
fn test_refuses_what_is_not_hex() {
    let scheme = SignatureScheme::SlhDsaSha2_128s;
    assert_eq!(
        key_from_seed_hex(scheme, "zz").err(),
        Some(SeedKeyError::Hex(HexError::MissingPrefix))
    );
    assert_eq!(
        key_from_seed_hex(scheme, &format!("0x{}", "g".repeat(64))).err(),
        Some(SeedKeyError::Hex(HexError::NotHex { position: 0 }))
    );
}

#[test]
fn test_never_shows_the_seed_in_its_error() {
    let scheme = SignatureScheme::SlhBlake2s128s;
    let seed_hex = to_hex(&[0xab; 47]);
    let error = key_from_seed_hex(scheme, &seed_hex).err().unwrap();
    assert!(!error.to_string().contains("abab"));
    assert!(!format!("{error:?}").contains("abab"));
}
