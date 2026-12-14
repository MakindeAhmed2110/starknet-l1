use ledger_core::{DomainTag, LedgerHash, LedgerHasher, Salt, SignatureScheme};

use super::{FundedDelays, funded_salt, funded_seed};
use crate::wallet_account::WalletAccount;

const SLH_SHA2: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;
const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;
const SLH_BLAKE2S_128F: SignatureScheme = SignatureScheme::SlhBlake2s128f;

/// The delays of a devnet, 3 minutes to 2 days, whose blocks come every `block_interval_secs`:
/// the one place the signer's tests name them.
pub(crate) const fn devnet_delays(block_interval_secs: u64) -> FundedDelays {
    FundedDelays {
        block_interval_secs,
        min_transfer_delay_secs: 180,
        max_transfer_delay_secs: 172_800,
    }
}

/// The address of each funded account, as `(network, scheme, index, address hex)`: the address
/// of its declaration, where the devnet's genesis state funds it, at a block interval of 10
/// seconds. One of odd index names account 0 as its guardian, one of index 3 modulo 4 has
/// the long delay, which the block interval sets, and account 5 has recovery on.
/// `starknet-pq-devnet`'s `chain_params_test.rs` pins the same table against the devnet's own
/// derivation, so a change there that this copy does not follow fails one of the two.
#[rustfmt::skip]
const PINNED_FUNDED_ADDRESSES: &[(u64, SignatureScheme, u64, &str)] = &[
    (1, SLH_SHA2, 0, "f6d2cf40c49688d4738112351a6838734907e44050fe74d0e823b5c5f039013f"),
    (1, SLH_SHA2, 1, "3a0e25ed500e252e1015e7b7acc4a93415f363a82df3859ae6d8153408108c66"),
    (1, SLH_SHA2, 2, "a1264431ef16f46e919e2f127e53ab5e5a0e8af370a7a30bcf7f6c6722ec8c4e"),
    (1, SLH_BLAKE2S, 0, "4296a205412632ca02b11055009e6dbe585af743d543bc0777ceb77c3bffe89d"),
    (1, SLH_BLAKE2S, 1, "0067c4a9db9d2609c166f8c5b94d3f805dc23f196f841cb27cb46ab6ca3b1400"),
    (1, SLH_BLAKE2S, 2, "4222b81c40be50033beb3f593c253768dc1a80003cac4cc850902fe5076da912"),
    (1, SLH_BLAKE2S, 3, "1319e0ed8e77ff3323fb6bbc15ebe8d9edf256416934630f63b320f1c2b2b223"),
    (1, SLH_BLAKE2S, 5, "c2e9357351eb8eda340f5476a359ab9f2902922e9a2f4ea390ab1e2758d8eba4"),
    (1, SLH_BLAKE2S, 500, "9cee7900f6bbf150d88210eb236a9302dbae7a1986f51d8ea8537bf867e4d5b7"),
    (1, SLH_BLAKE2S, 509, "701ae53050c059cbad5038687b84bf3447500f32c669b5b21360501be0b5853a"),
    (1, SLH_BLAKE2S, 511, "467f5678125a67ad645d11ae580d266247ffbe28e93b723aaea192600164be41"),
    (7, SLH_BLAKE2S, 0, "82412d62c006536513ef3b4c614969cb4600c0bbfe8e1fef40d1abc4a18b126c"),
    (7, SLH_BLAKE2S, 1, "fc9df7761bfd1778da24c887b645b81ad8a41e249a809f5c5dbf17ea0a748be2"),
    (1, SLH_BLAKE2S_128F, 0, "e52a1133f0807bee06d00dfd9ce8760351db1ad150f12a068fee45e06c75dc48"),
    (1, SLH_BLAKE2S_128F, 1, "2f98eca755cda5cd24d0e2afc31ca154f76886b3e492a297a18177f97e84be5a"),
    (1, SLH_BLAKE2S_128F, 2, "fe9fee59425f6e7c86c1be54f7c2038f87857dfd006179757fe04ad05eca6073"),
];

#[test]
fn test_gives_the_devnet_s_pinned_addresses() {
    for &(network, scheme, index, address_hex) in PINNED_FUNDED_ADDRESSES {
        // `Display`: 64 lowercase hex digits, no `0x`.
        let hex = WalletAccount::funded(network, index, scheme, devnet_delays(10))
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
fn test_the_long_delay_is_ten_block_intervals_within_the_transfer_delays() {
    let long_delay = |block_interval_secs, min_transfer_delay_secs| {
        FundedDelays {
            block_interval_secs,
            min_transfer_delay_secs,
            max_transfer_delay_secs: 172_800,
        }
        .long_delay_secs()
    };
    assert_eq!(long_delay(10, 2), 100);
    assert_eq!(long_delay(10, 180), 180);
    assert_eq!(long_delay(60, 180), 600);
    assert_eq!(long_delay(17_281, 2), 172_800);
    assert_eq!(long_delay(u64::MAX, 2), 172_800);
}

#[test]
fn test_the_salt_is_the_hash_of_the_network_and_the_index() {
    // `H("SNPQ/DEVNET-ACCOUNT-SALT/v0", network id, index)`, both as eight big-endian bytes.
    let mut preimage = Vec::new();
    preimage.extend_from_slice(&7u64.to_be_bytes());
    preimage.extend_from_slice(&3u64.to_be_bytes());
    let digest = LedgerHasher::hash(DomainTag::new("SNPQ/DEVNET-ACCOUNT-SALT/v0"), &preimage);
    assert_eq!(funded_salt(7, 3), Salt(*digest.as_bytes()));
}

#[test]
fn test_pins_every_scheme() {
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
fn test_has_the_scheme_s_seed_length() {
    for scheme in SignatureScheme::ALL {
        assert_eq!(funded_seed(1, 448, scheme).len(), scheme.seed_bytes());
    }
}
