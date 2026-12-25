use serde::Deserialize;
use starknet_pq_ledger_core::SignatureScheme;

use super::{
    AccountIndex, AccountIndexError, BIP39_SEED_BYTES, MAX_ACCOUNT_INDEX, account_label,
    account_node_key, key_of_mnemonic_account, keygen_seed_source, slip21_node_key,
};
use crate::hex_bytes::{from_hex, to_hex};

/// The convention's vectors, which the document publishes for other wallets.
const VECTORS: &str = include_str!("../../../../docs/wallet_key_derivation_vectors.json");

/// One account of the vectors. Every byte string is `0x` and lowercase hex.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vector {
    mnemonic: String,
    passphrase: String,
    bip39_seed: String,
    scheme: String,
    account_index: u32,
    slip21_label: String,
    slip21_key: String,
    keygen_seed: String,
    public_key: String,
    address: String,
}

/// The mnemonic of every vector: BIP-39's test mnemonic of twelve words.
const TEST_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// SLIP-0021's own example: the keys it gives for the seed of the mnemonic "all" twelve times.
#[test]
fn test_slip21_node_keys_are_those_of_the_slip21_example() {
    let master_secret = from_hex(
        "0xc76c4ac4f4e4a00d6b274d5c39c700bb4a7ddc04fbc6f78e85ca75007b5b495f\
         74a9043eeb77bdd53aa6fc3a0e31462270316fa04b8c19114c8798706cd02ac8",
    )
    .unwrap();
    let node_key = |labels: &[&[u8]]| to_hex(&slip21_node_key(&master_secret, labels)[..]);
    assert_eq!(
        node_key(&[]),
        "0xdbf12b44133eaab506a740f6565cc117228cbf1dd70635cfa8ddfdc9af734756"
    );
    assert_eq!(
        node_key(&[b"SLIP-0021"]),
        "0x1d065e3ac1bbe5c7fad32cf2305f7d709dc070d672044a19e610c77cdf33de0d"
    );
    assert_eq!(
        node_key(&[b"SLIP-0021", b"Master encryption key"]),
        "0xea163130e35bbafdf5ddee97a17b39cef2be4b4f390180d65b54cf05c6a82fde"
    );
    assert_eq!(
        node_key(&[b"SLIP-0021", b"Authentication key"]),
        "0x47194e938ab24cc82bfa25f6486ed54bebe79c40ae2a5a32ea6db294d81861a6"
    );
}

/// An account's label, byte for byte: the prefix, the scheme's name, a colon, then the index in
/// decimal with no leading zero, with no `0x00` before it and nothing after.
#[test]
fn test_an_account_label_is_the_prefix_the_scheme_a_colon_and_the_decimal_index() {
    let label = |scheme, index| account_label(scheme, AccountIndex::new(index).unwrap());
    assert_eq!(
        label(SignatureScheme::SlhDsaSha2_128s, 0),
        b"Starknet L1 account:SLH-DSA-SHA2-128s:0"
    );
    assert_eq!(
        label(SignatureScheme::SlhDsaSha2_128f, 1),
        b"Starknet L1 account:SLH-DSA-SHA2-128f:1"
    );
    assert_eq!(
        label(SignatureScheme::SlhBlake2s128f, 10),
        b"Starknet L1 account:SLH-BLAKE2s-128f:10"
    );
    // 0x0102_0304: the digits are the number's, not its bytes'.
    assert_eq!(
        label(SignatureScheme::SlhBlake2s128f, 0x0102_0304),
        b"Starknet L1 account:SLH-BLAKE2s-128f:16909060"
    );
    assert_eq!(
        label(SignatureScheme::SlhBlake2s128s, MAX_ACCOUNT_INDEX),
        b"Starknet L1 account:SLH-BLAKE2s-128s:2147483647"
    );
}

/// Every byte of a label is printable ASCII, at small and large indices of every scheme: a
/// signer that takes a label as text, or that a zero byte would end, reads it whole.
#[test]
fn test_every_byte_of_an_account_label_is_printable_ascii() {
    for scheme in SignatureScheme::ALL {
        for index in [0, 9, 10, 255, 256, 1 << 24, MAX_ACCOUNT_INDEX] {
            let label = account_label(scheme, AccountIndex::new(index).unwrap());
            let other_bytes: Vec<u8> = label
                .iter()
                .copied()
                .filter(|byte| !(0x20..=0x7e).contains(byte))
                .collect();
            assert_eq!(other_bytes, Vec::<u8>::new(), "{scheme} index {index}");
        }
    }
}

/// No scheme's name holds the colon that ends it in a label, which is what lets a label be read
/// one way, nor the slash that SLIP-0021 writes between the labels of a path.
#[test]
fn test_no_scheme_name_holds_a_colon_or_a_slash() {
    let names_with_a_separator: Vec<&str> = SignatureScheme::ALL
        .into_iter()
        .map(SignatureScheme::name)
        .filter(|name| name.contains([':', '/']))
        .collect();
    assert_eq!(names_with_a_separator, Vec::<&str>::new());
}

/// No label holds a slash, at small and large indices of every scheme: written as SLIP-0021
/// writes a path, with slashes between labels, an account's is one label and reads as one.
#[test]
fn test_no_account_label_holds_a_slash() {
    for scheme in SignatureScheme::ALL {
        for index in [0, 1, MAX_ACCOUNT_INDEX] {
            let label = account_label(scheme, AccountIndex::new(index).unwrap());
            assert_eq!(
                label.iter().filter(|byte| **byte == b'/').count(),
                0,
                "{scheme} index {index}"
            );
        }
    }
}

/// The node of an account is a child of the master node, at the account's label alone: a path
/// of the label's three parts as three labels gives another key, and so do slashes in place of
/// the colons and the index as 4 bytes in place of its digits.
#[test]
fn test_an_account_node_is_one_label_under_the_master_node() {
    let bip39_seed: [u8; BIP39_SEED_BYTES] = from_hex(bip39_seed_of_the_test_mnemonic(""))
        .unwrap()
        .try_into()
        .unwrap();
    let node_key = |labels: &[&[u8]]| to_hex(&slip21_node_key(&bip39_seed, labels)[..]);
    let scheme = SignatureScheme::SlhDsaSha2_128s;
    let account_index = AccountIndex::new(1).unwrap();
    assert_eq!(
        to_hex(&account_node_key(&bip39_seed, scheme, account_index)[..]),
        node_key(&[b"Starknet L1 account:SLH-DSA-SHA2-128s:1"])
    );
    assert_eq!(
        node_key(&[b"Starknet L1 account:SLH-DSA-SHA2-128s:1"]),
        "0x76372de3bf317ab6113600eef81c352cff3e920ec86b3009ca700c1946ec7f12"
    );
    assert_eq!(
        node_key(&[b"Starknet L1 account/SLH-DSA-SHA2-128s/1"]),
        "0x6cc316a3ed1c5e64fdbf919fe78dad8a5a3388cadfcde1b41bf97ca1275e7827"
    );
    assert_eq!(
        node_key(&[b"Starknet L1 account/SLH-DSA-SHA2-128s/\x00\x00\x00\x01"]),
        "0x0cad8536403262eae9dc1d1f246c58e0a4e8961de321fd66423b2b1d6c8c544a"
    );
    assert_eq!(
        node_key(&[b"Starknet L1 account", b"SLH-DSA-SHA2-128s", &[0, 0, 0, 1]]),
        "0xfc794d23099558701cb88e4034e35e672d6d05f2e752402ff7f3d0ae91ce5583"
    );
}

/// Every step of every vector: the label, the node key, the keygen seed, the public key and the
/// address.
#[test]
fn test_every_vector_is_what_the_derivation_gives() {
    let vectors: Vec<Vector> = serde_json::from_str(VECTORS).unwrap();
    // Four accounts of each scheme, in this order: index 0, index 1, index 0 under a passphrase,
    // and the largest index.
    let expected_accounts: Vec<(&str, &str, u32)> = SignatureScheme::ALL
        .into_iter()
        .flat_map(|scheme| {
            [("", 0), ("", 1), ("TREZOR", 0), ("", MAX_ACCOUNT_INDEX)]
                .map(|(passphrase, account_index)| (scheme.name(), passphrase, account_index))
        })
        .collect();
    let accounts: Vec<(&str, &str, u32)> = vectors
        .iter()
        .map(|vector| {
            (
                vector.scheme.as_str(),
                vector.passphrase.as_str(),
                vector.account_index,
            )
        })
        .collect();
    assert_eq!(accounts, expected_accounts);
    for vector in vectors {
        let case = format!(
            "{} account {} passphrase {:?} of {:?}",
            vector.scheme, vector.account_index, vector.passphrase, vector.mnemonic
        );
        assert_eq!(vector.mnemonic, TEST_MNEMONIC, "{case}");
        assert_eq!(
            vector.bip39_seed,
            bip39_seed_of_the_test_mnemonic(&vector.passphrase),
            "{case}"
        );
        let scheme = scheme_named(&vector.scheme);
        let account_index = AccountIndex::new(vector.account_index).unwrap();
        let bip39_seed: [u8; BIP39_SEED_BYTES] =
            from_hex(&vector.bip39_seed).unwrap().try_into().unwrap();

        assert_eq!(
            to_hex(&account_label(scheme, account_index)),
            vector.slip21_label,
            "{case}"
        );
        let node_key = account_node_key(&bip39_seed, scheme, account_index);
        assert_eq!(to_hex(&node_key[..]), vector.slip21_key, "{case}");
        let keygen_seed_source = keygen_seed_source(&node_key, scheme);
        assert_eq!(
            to_hex(&keygen_seed_source[..scheme.seed_bytes()]),
            vector.keygen_seed,
            "{case}"
        );
        let key = key_of_mnemonic_account(&bip39_seed, scheme, account_index);
        assert_eq!(
            to_hex(key.public_key().as_bytes()),
            vector.public_key,
            "{case}"
        );
        assert_eq!(to_hex(key.address().0.as_bytes()), vector.address, "{case}");
    }
}

#[test]
fn test_takes_the_largest_account_index_and_refuses_the_next() {
    assert_eq!(MAX_ACCOUNT_INDEX, (1 << 31) - 1);
    assert_eq!(
        AccountIndex::new(MAX_ACCOUNT_INDEX).map(AccountIndex::get),
        Ok(MAX_ACCOUNT_INDEX)
    );
    assert_eq!(
        AccountIndex::new(MAX_ACCOUNT_INDEX + 1),
        Err(AccountIndexError { found: 1 << 31 })
    );
    assert_eq!(
        AccountIndex::new(u32::MAX),
        Err(AccountIndexError { found: u32::MAX })
    );
    assert_eq!(AccountIndex::new(0).map(AccountIndex::get), Ok(0));
}

/// The BIP-39 seed of [`TEST_MNEMONIC`] under `passphrase`, which this crate does not compute.
/// The one under `TREZOR` is among BIP-39's own test vectors; the one under no passphrase is
/// PBKDF2-HMAC-SHA512 as BIP-39 defines it, computed with Python's `hashlib`.
fn bip39_seed_of_the_test_mnemonic(passphrase: &str) -> &'static str {
    match passphrase {
        "" => {
            "0x5eb00bbddcf069084889a8ab9155568165f5c453ccb85e70811aaed6f6da5fc19a5ac40b389cd370d086206dec8aa6c43daea6690f20ad3d8d48b2d2ce9e38e4"
        }
        "TREZOR" => {
            "0xc55257c360c07c72029aebc1b53c05ed0362ada38ead3e3e9efa3708e53495531f09a6987599d18264c1e1c92f2cf141630c7a3c4ab7c81b2f001698e7463b04"
        }
        other => panic!("no seed is pinned for the passphrase {other:?}"),
    }
}

fn scheme_named(name: &str) -> SignatureScheme {
    SignatureScheme::ALL
        .into_iter()
        .find(|scheme| scheme.name() == name)
        .unwrap_or_else(|| panic!("no scheme is named {name}"))
}
