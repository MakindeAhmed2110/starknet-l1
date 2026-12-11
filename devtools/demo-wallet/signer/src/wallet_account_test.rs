use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountDeclaration, AccountDefinition, AccountDelays, RecoveryDelay, Salt, SignatureScheme,
    SignerKeyHashes, SigningKey, decode_exact,
};

use super::{OWN_ACCOUNT_SALT, WalletAccount};
use crate::action::{
    ActionKindRequest, ActionRequest, SignerSetName, TransferLine, action_body, sign_action,
};
use crate::funded_account::funded_account_test::devnet_delays;
use crate::funded_account::{FundedDelays, funded_salt, funded_seed};
use crate::hex_bytes::{HexError, from_hex, to_hex};
use crate::seed_key::SeedKeyError;

const SLH_BLAKE2S: SignatureScheme = SignatureScheme::SlhBlake2s128s;

#[test]
fn test_an_account_is_its_key_alone_under_its_salt() {
    let key = || SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[7; 48]).unwrap();
    let account = WalletAccount::new(key(), Salt([4; 32]));
    let declaration = AccountDeclaration {
        definition: AccountDefinition::single_key(key().public_key().key_hash()),
        salt: Salt([4; 32]),
    };
    assert_eq!(account.declaration(), &declaration);
    assert_eq!(account.address(), declaration.address());
    assert_eq!(account.signing_key().public_key(), key().public_key());
    // The key signs alone, at once, with no guardians.
    let definition = &account.declaration().definition;
    assert_eq!(definition.threshold(), 1);
    assert_eq!(definition.delays(), ledger_core::AccountDelays::NONE);
    assert!(definition.watchtowers().is_empty());
    assert_eq!(definition.guardian(), None);
}

#[test]
fn test_a_funded_account_of_even_index_is_the_devnet_s_key_alone_under_its_salt() {
    for scheme in SignatureScheme::ALL {
        let account = WalletAccount::funded(7, 4, scheme, devnet_delays(10));
        let key = SigningKey::from_seed(scheme, &funded_seed(7, 4, scheme)).unwrap();
        assert_eq!(
            account.declaration(),
            &AccountDeclaration {
                definition: AccountDefinition::single_key(key.public_key().key_hash()),
                salt: funded_salt(7, 4),
            },
            "{}",
            scheme.name()
        );
        assert_eq!(account.guardian(), None);
    }
}

#[test]
fn test_a_funded_account_of_odd_index_has_account_0_as_guardian_and_waits() {
    let account_0 = WalletAccount::funded(7, 0, SLH_BLAKE2S, devnet_delays(10)).address();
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
        let account = WalletAccount::funded(7, index, SLH_BLAKE2S, delays);
        let definition = &account.declaration().definition;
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
        nonce: 0,
        price: "2".to_owned(),
        priority: "1".to_owned(),
        signer_set: SignerSetName::Both,
        sender: None,
        action: ActionKindRequest::Transfers {
            transfers: vec![TransferLine {
                recipient: to_hex(&[5; 32]),
                amount: "1".to_owned(),
            }],
            allow_zero_amounts: false,
        },
    };
    let odd = WalletAccount::funded(7, 1, SLH_BLAKE2S, devnet_delays(10));
    let account_0 = WalletAccount::funded(7, 0, SLH_BLAKE2S, devnet_delays(10));
    assert_eq!(odd.guardian(), Some(account_0.address()));
    let body = action_body(odd.declaration(), &request).unwrap();
    assert_eq!(body.check(), Ok(()));
    let signed = sign_action(body, Some(odd.signing_key()), Some(account_0.signing_key())).unwrap();
    let transaction: Transaction = decode_exact(&from_hex(&signed.raw).unwrap()).unwrap();
    // The node's check before it reads the state: the owner's key is one the declaration
    // lists, and the guardian's is the key the guardian's own config lists, which the state
    // holds.
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(odd.signing_key().public_key().key_hash()),
            custodian: Some(account_0.signing_key().public_key().key_hash()),
        })
    );
    assert_eq!(
        account_0.declaration().definition.key_hashes(),
        [account_0.signing_key().public_key().key_hash()]
    );
}

#[test]
fn test_gives_the_address_the_browser_build_gives_for_a_funded_account() {
    // Funded account 450 of network 1 under SLH-BLAKE2s-128s. The wallet's TypeScript test
    // pins the same address for the WebAssembly build.
    assert_eq!(
        to_hex(
            WalletAccount::funded(1, 450, SLH_BLAKE2S, devnet_delays(10))
                .address()
                .as_bytes()
        ),
        "0x9dedb80fbc738547153e7ed1fc45bc7c3d6f5745062371d578b9fc32c8ec73b6"
    );
}

#[test]
fn test_an_account_made_in_the_wallet_has_the_wallet_s_fixed_salt() {
    assert_eq!(OWN_ACCOUNT_SALT, Salt([0; 32]));
    let account = WalletAccount::from_seed_hex(SLH_BLAKE2S, &to_hex(&[9; 48])).unwrap();
    let key = SigningKey::from_seed(SLH_BLAKE2S, &[9; 48]).unwrap();
    assert_eq!(
        account.declaration(),
        &AccountDeclaration {
            definition: AccountDefinition::single_key(key.public_key().key_hash()),
            salt: Salt([0; 32]),
        }
    );
    // The wallet's TypeScript test pins the same seed and address for the WebAssembly build.
    assert_eq!(
        to_hex(account.address().as_bytes()),
        "0x48766a06226b09974ca1ac74c9625ec5c492c47d5d75bca05645c40d2ecd56f4"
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
