use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountDefinition, AccountDelays, RecoveryDelay, SignatureScheme, SignerKeyHashes, SigningKey,
    decode_exact,
};

use super::WalletAccount;
use crate::action::{
    ActionKindRequest, ActionRequest, SignerSetName, TransferLine, action_body, sign_action,
};
use crate::funded_account::funded_account_test::devnet_delays;
use crate::funded_account::{FundedDelays, funded_seed};
use crate::hex_bytes::{HexError, from_hex, to_hex};
use crate::seed_key::SeedKeyError;

const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;

#[test]
fn test_an_account_is_its_key_alone() {
    let key = || SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[7; 48]).unwrap();
    let account = WalletAccount::new(key());
    assert_eq!(account.address(), key().address());
    assert_eq!(account.signing_key().public_key(), key().public_key());
    // The key signs alone, at once, with no guardians.
    let definition = account.definition();
    assert_eq!(definition.threshold(), 1);
    assert_eq!(definition.delays(), ledger_core::AccountDelays::NONE);
    assert!(definition.watchtowers().is_empty());
    assert_eq!(definition.guardian(), None);
}

#[test]
fn test_a_funded_account_of_even_index_is_the_devnet_s_key_alone() {
    for scheme in SignatureScheme::ALL {
        let account = WalletAccount::funded(7, 4, &[scheme], devnet_delays(10));
        let key = SigningKey::from_seed(scheme, &funded_seed(7, 4, scheme)).unwrap();
        assert_eq!(account.address(), key.address());
        assert_eq!(
            account.definition(),
            &AccountDefinition::initial(key.address())
        );
        assert_eq!(account.guardian(), None);
    }
}

#[test]
fn test_a_funded_account_of_odd_index_has_account_0_as_guardian_and_waits() {
    let account_0 = WalletAccount::funded(7, 0, &[SLH_BLAKE2S], devnet_delays(10)).address();
    // Index 1 modulo 4 waits the shortest delay; index 3 modulo 4 ten block intervals, at
    // least the shortest delay. A node built when the delays were 2 seconds to 7 days gives
    // other ones.
    let older = FundedDelays {
        block_interval_secs: 10,
        min_transfer_delay_secs: 2,
        max_transfer_delay_secs: 604_800,
    };
    for (index, delays, delay_secs) in [
        (1, devnet_delays(60), 180),
        (3, devnet_delays(10), 180),
        (3, devnet_delays(60), 600),
        (1, older, 2),
        (3, older, 100),
    ] {
        let account = WalletAccount::funded(7, index, &[SLH_BLAKE2S], delays);
        let definition = account.definition();
        assert_eq!(account.guardian(), Some(account_0), "account {index}");
        assert_eq!(
            definition.delays(),
            AccountDelays::new(delay_secs, delay_secs, RecoveryDelay::Never).unwrap(),
            "account {index} under {delays:?}"
        );
    }
}

#[test]
fn test_signs_a_transfer_of_an_odd_account_with_account_0_as_its_guardian() {
    let request = ActionRequest {
        network: 7,
        nonce: 1,
        price: "2".to_owned(),
        priority: "1".to_owned(),
        signer_set: SignerSetName::Both,
        sender: None,
        metadata: None,
        action: ActionKindRequest::Transfers {
            transfers: vec![TransferLine {
                recipient: to_hex(&[5; 32]),
                amount: "1".to_owned(),
            }],
            allow_zero_amounts: false,
        },
    };
    let odd = WalletAccount::funded(7, 1, &[SLH_BLAKE2S], devnet_delays(10));
    let account_0 = WalletAccount::funded(7, 0, &[SLH_BLAKE2S], devnet_delays(10));
    assert_eq!(odd.guardian(), Some(account_0.address()));
    let body = action_body(odd.address(), &request).unwrap();
    assert_eq!(body.check(), Ok(()));
    let signed = sign_action(body, Some(odd.signing_key()), Some(account_0.signing_key())).unwrap();
    let transaction: Transaction = decode_exact(&from_hex(&signed.raw).unwrap()).unwrap();
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(odd.signing_key().public_key().key_hash()),
            custodian: Some(account_0.signing_key().public_key().key_hash()),
        })
    );
    assert_eq!(
        account_0.definition().key_hashes(),
        [account_0.signing_key().public_key().key_hash()]
    );
}

#[test]
fn test_gives_the_address_the_browser_build_gives_for_a_funded_account() {
    // Funded account 450 of network 1 under SLH-BLAKE2s-128s. The wallet's TypeScript test
    // pins the same address for the WebAssembly build.
    assert_eq!(
        to_hex(
            WalletAccount::funded(1, 450, &[SLH_BLAKE2S], devnet_delays(10))
                .address()
                .as_bytes()
        ),
        "0x9e9e145e840ca3d8bbade52673dad2a9d3c94d7fa82aa5f914acdc8fe35f29dc"
    );
}

#[test]
fn test_an_account_made_in_the_wallet_uses_its_key_hash() {
    let account = WalletAccount::from_seed_hex(SLH_BLAKE2S, &to_hex(&[9; 48])).unwrap();
    let key = SigningKey::from_seed(SLH_BLAKE2S, &[9; 48]).unwrap();
    assert_eq!(account.address(), key.address());
    // The wallet's TypeScript test pins the same seed and address for the WebAssembly build.
    assert_eq!(
        to_hex(account.address().as_bytes()),
        "0x507c0a92ac9351f68aaa481d154fd15e62c8a7df7e32ef066e66d850f2ed9eda"
    );
}

#[test]
fn test_refuses_a_seed_that_gives_no_key() {
    assert_eq!(
        WalletAccount::from_seed_hex(SLH_BLAKE2S, &to_hex(&[1; 47])).err(),
        Some(SeedKeyError::Length {
            scheme: "SLH-BLAKE2s-128s",
            expected: 48,
            found: 47
        })
    );
    assert_eq!(
        WalletAccount::from_seed_hex(SLH_BLAKE2S, "09").err(),
        Some(SeedKeyError::Hex(HexError::MissingPrefix))
    );
}
