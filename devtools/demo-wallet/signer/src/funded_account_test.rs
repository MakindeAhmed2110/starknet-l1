use ledger_core::SignatureScheme;

use super::{FundedDelays, funded_seed};
use crate::wallet_account::WalletAccount;

const SLH_SHA2: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;
const SLH_SHA2_128F: SignatureScheme = SignatureScheme::SlhDsaSha2_128f;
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

/// Shared with the devnet genesis tests to catch drift in either implementation.
const PINNED_FUNDED_ADDRESSES: &[(u64, SignatureScheme, u64, &str)] =
    include!("../../../../crates/starknet-pq-devnet/src/funded_addresses.in");

#[test]
fn test_gives_the_devnet_s_pinned_addresses() {
    for &(network, scheme, index, address_hex) in PINNED_FUNDED_ADDRESSES {
        // `Display`: 64 lowercase hex digits, no `0x`.
        let hex = WalletAccount::funded(network, index, &[scheme], devnet_delays(10))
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
