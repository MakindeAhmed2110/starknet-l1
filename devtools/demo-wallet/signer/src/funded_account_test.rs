use ledger_core::{DomainTag, LedgerHash, LedgerHasher, Salt, SignatureScheme};

use super::{funded_salt, funded_seed};
use crate::wallet_account::WalletAccount;

const SLH_SHA2: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;
const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;
const SLH_BLAKE2S_128F: SignatureScheme = SignatureScheme::SlhBlake2s128f;

/// The address of each funded account, as `(network, scheme, index, address hex)`: the address
/// of its declaration, where the devnet's genesis state funds it, at a block interval of 10
/// seconds. One of odd index names account 0 as its guardian, one of index 3 modulo 4 has
/// the long delay, which the block interval sets, and account 5 has recovery on.
/// `starknet-pq-devnet`'s `chain_params_test.rs` pins the same table against the devnet's own
/// derivation, so a change there that this copy does not follow fails one of the two.
#[rustfmt::skip]
const PINNED_FUNDED_ADDRESSES: &[(u64, SignatureScheme, u64, &str)] = &[
    (1, SLH_SHA2, 0, "f6d2cf40c49688d4738112351a6838734907e44050fe74d0e823b5c5f039013f"),
    (1, SLH_SHA2, 1, "ddac5d50846d552a69cd4561ed69011e54dcb813f58da974d680268415c3ddfd"),
    (1, SLH_SHA2, 2, "a1264431ef16f46e919e2f127e53ab5e5a0e8af370a7a30bcf7f6c6722ec8c4e"),
    (1, SLH_BLAKE2S, 0, "4296a205412632ca02b11055009e6dbe585af743d543bc0777ceb77c3bffe89d"),
    (1, SLH_BLAKE2S, 1, "6b56f04e208252b47e3c02fa768b50b7c877427dbdc36335b7b94cdd5763699b"),
    (1, SLH_BLAKE2S, 2, "4222b81c40be50033beb3f593c253768dc1a80003cac4cc850902fe5076da912"),
    (1, SLH_BLAKE2S, 3, "4f5bfa25343f669eb92afb39e7a9fc37ce6e05afd2c8035e09a280f72bb33875"),
    (1, SLH_BLAKE2S, 5, "965ea0a8658d5aab6f713c1aa39f8f7f3f8b68df1b2933d21f157c7de016f668"),
    (1, SLH_BLAKE2S, 500, "9cee7900f6bbf150d88210eb236a9302dbae7a1986f51d8ea8537bf867e4d5b7"),
    (1, SLH_BLAKE2S, 509, "659ca1a7b3b54cfc04782e8d6ad2e6eb5c4c02f03ae9b6ac2da5de82dc2789eb"),
    (1, SLH_BLAKE2S, 511, "99141cd2b884908a1c8447abe338d4586de7f75fb73108767e03907dc0535711"),
    (7, SLH_BLAKE2S, 0, "82412d62c006536513ef3b4c614969cb4600c0bbfe8e1fef40d1abc4a18b126c"),
    (7, SLH_BLAKE2S, 1, "b4d855ab97620235869bdbda03981136924538119a942d6b28490b7e9677dc0a"),
    (1, SLH_BLAKE2S_128F, 0, "e52a1133f0807bee06d00dfd9ce8760351db1ad150f12a068fee45e06c75dc48"),
    (1, SLH_BLAKE2S_128F, 1, "eaeb4018901fdbe8fe582803106cb971e5deb8e0037148d3df92350a5696f00d"),
    (1, SLH_BLAKE2S_128F, 2, "fe9fee59425f6e7c86c1be54f7c2038f87857dfd006179757fe04ad05eca6073"),
];

#[test]
fn gives_the_devnet_s_pinned_addresses() {
    for &(network, scheme, index, address_hex) in PINNED_FUNDED_ADDRESSES {
        // `Display`: 64 lowercase hex digits, no `0x`.
        let hex = WalletAccount::funded(network, index, scheme, 10)
            .address()
            .to_string();
        assert_eq!(
            hex,
            address_hex,
            "network {network}, {}, account {index}",
            scheme.name()
        );
    }
}

#[test]
fn the_salt_is_the_hash_of_the_network_and_the_index() {
    // `H("SNPQ/DEVNET-ACCOUNT-SALT/v0", network id, index)`, both as eight big-endian bytes.
    let mut preimage = Vec::new();
    preimage.extend_from_slice(&7u64.to_be_bytes());
    preimage.extend_from_slice(&3u64.to_be_bytes());
    let digest = LedgerHasher::hash(DomainTag::new("SNPQ/DEVNET-ACCOUNT-SALT/v0"), &preimage);
    assert_eq!(funded_salt(7, 3), Salt(*digest.as_bytes()));
}

#[test]
fn pins_every_scheme() {
    for scheme in SignatureScheme::ALL {
        assert!(
            PINNED_FUNDED_ADDRESSES
                .iter()
                .any(|&(_, pinned, _, _)| pinned == scheme),
            "no pinned address for {}",
            scheme.name()
        );
    }
}

#[test]
fn has_the_scheme_s_seed_length() {
    for scheme in SignatureScheme::ALL {
        assert_eq!(funded_seed(1, 448, scheme).len(), scheme.seed_bytes());
    }
}
