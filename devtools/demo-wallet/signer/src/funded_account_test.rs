use starknet_pq_ledger_core::{Delay, PolicyRef, SignatureScheme};

use crate::wallet_account::WalletAccount;
use starknet_pq_devnet_accounts::funded_seed;

const SLH_SHA2: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;
const SLH_SHA2_128F: SignatureScheme = SignatureScheme::SlhDsaSha2_128f;
const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;
const SLH_BLAKE2S_128F: SignatureScheme = SignatureScheme::SlhBlake2s128f;

/// Shared with the devnet genesis tests to catch drift in either implementation.
const PINNED_FUNDED_ADDRESSES: &[(u64, SignatureScheme, u64, &str)] =
    include!("../../../../crates/starknet-pq-devnet/src/funded_addresses.in");

#[test]
fn test_gives_the_devnet_s_pinned_addresses() {
    for &(network, scheme, index, address_hex) in PINNED_FUNDED_ADDRESSES {
        // `Display`: 64 lowercase hex digits, no `0x`.
        let hex = WalletAccount::funded(network, index, &[scheme])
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
fn test_funded_accounts_use_the_devnet_rows() {
    for (index, delay) in [
        (1, Delay::TenMinutes),
        (3, Delay::ThirtyMinutes),
        (5, Delay::TenMinutes),
    ] {
        let account = WalletAccount::funded(1, index, &[SLH_BLAKE2S]);
        let policy = PolicyRef::Stored(account.policy());
        assert_eq!(policy.transfer_triplets()[0].delay(), delay);
        assert_eq!(policy.change_policy_triplets()[0].delay(), delay);
        assert_eq!(
            policy.change_policy_triplets().len(),
            if index == 5 { 2 } else { 1 }
        );
    }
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
