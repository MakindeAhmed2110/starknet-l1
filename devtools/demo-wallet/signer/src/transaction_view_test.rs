use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountAuthorization, Action, ActionBody, AlertLevel, BoundedVec, DefinitionChange, Encode,
    RecoveryDelay, Salt, SignatureScheme, SigningKey,
};

use super::{
    ChangeView, DeclarationView, DefinitionView, GuardianChange, RecoveryChange, SignerView,
    TransactionView, TransferView, view_transaction,
};
use crate::action::{
    ActionKindRequest, ActionRequest, SignerSetName, TransferLine, action_body, sign_action,
};
use crate::hex_bytes::{from_hex, to_hex};
use crate::wallet_account::WalletAccount;

const SCHEME: SignatureScheme = SignatureScheme::SlhDsaSha2_128s;

fn account() -> WalletAccount {
    let key = SigningKey::from_seed(SCHEME, &[3; 48]).expect("48 bytes is SLH-DSA's seed");
    WalletAccount::new(key)
}

fn request(nonce: u64) -> ActionRequest {
    ActionRequest {
        network: 45,
        nonce,
        price: "3".to_owned(),
        priority: "2".to_owned(),
        signer_set: SignerSetName::Owner,
        sender: None,
        action: ActionKindRequest::Transfers {
            transfers: vec![TransferLine {
                recipient: to_hex(&[5; 32]),
                amount: "1200000".to_owned(),
            }],
            allow_zero_amounts: false,
        },
    }
}

fn payment_body(nonce: u64) -> ActionBody {
    action_body(account().address(), &request(nonce)).unwrap()
}

/// A signed payment of [`account`] at `nonce`: its raw bytes and its hash.
fn signed_payment(nonce: u64) -> (Vec<u8>, String) {
    let signed = sign_action(payment_body(nonce), Some(account().signing_key()), None).unwrap();
    (from_hex(&signed.raw).unwrap(), signed.hash)
}

/// `body` signed by [`account`]'s key alone: its raw bytes and its hash.
fn signed_body(body: ActionBody) -> (Vec<u8>, String) {
    let owner = account()
        .signing_key()
        .authorize_tx(&body.action_hash())
        .unwrap();
    let hash = to_hex(body.action_hash().as_bytes());
    let raw = Transaction::Action {
        body: Box::new(body),
        authorization: AccountAuthorization::Owner(owner),
    }
    .encode();
    (raw, hash)
}

fn owner_view() -> SignerView {
    let public_key = account().signing_key().public_key().clone();
    SignerView {
        scheme: "SLH-DSA-SHA2-128s",
        public_key: to_hex(public_key.as_bytes()),
        key_hash: to_hex(public_key.key_hash().as_bytes()),
        signature_bytes: SCHEME.signature_bytes(),
    }
}

/// The view of a payment of [`account`] at nonce 7, which carries no declaration.
fn later_payment_view(raw: &[u8], hash: String) -> TransactionView {
    TransactionView {
        hash,
        version: 1,
        network: 45,
        sender: to_hex(account().address().as_bytes()),
        nonce: 7,
        price: "3".to_owned(),
        priority: "2".to_owned(),
        signer_set: "owner".to_owned(),
        action: "transfers",
        transfers: vec![TransferView {
            recipient: to_hex(&[5; 32]),
            amount: "1200000".to_owned(),
        }],
        change: None,
        alert_level: None,
        declaration: None,
        owner: Some(owner_view()),
        custody: None,
        signatures_verify: true,
        body_bytes: raw.len() - 1 - account_authorization_bytes(raw),
        transaction_bytes: raw.len(),
    }
}

/// The bytes of `raw`'s authorization: the byte of its signer set, and the owner's key and
/// signature.
fn account_authorization_bytes(raw: &[u8]) -> usize {
    let Transaction::Action { authorization, .. } = ledger_core::decode_exact(raw).unwrap();
    authorization.encode().len()
}

#[test]
fn test_shows_every_field_of_a_signed_payment() {
    let (raw, hash) = signed_payment(7);
    let view = view_transaction(&raw).unwrap();
    assert_eq!(view, later_payment_view(&raw, hash));
    assert_eq!(view.body_bytes, payment_body(7).encoded_len());
}

#[test]
fn test_shows_a_legacy_declaration() {
    let declaration = ledger_core::AccountDeclaration {
        definition: account().definition().clone(),
        salt: Salt([6; 32]),
    };
    let body = ActionBody {
        sender: declaration.address(),
        declaration: Some(declaration.clone()),
        ..payment_body(0)
    };
    let body_bytes = body.encoded_len();
    let (raw, hash) = signed_body(body);
    let account = account();
    let key_hash = account.signing_key().public_key().key_hash();
    let view = view_transaction(&raw).unwrap();
    assert_eq!(
        view,
        TransactionView {
            nonce: 0,
            sender: to_hex(declaration.address().as_bytes()),
            declaration: Some(DeclarationView {
                address: to_hex(declaration.address().as_bytes()),
                definition: DefinitionView {
                    key_hashes: vec![to_hex(key_hash.as_bytes())],
                    threshold: 1,
                    transfer_delay_seconds: 0,
                    owner_delay_seconds: account.definition().owner_delay_seconds(),
                    recovery_delay_seconds: match account.definition().recovery_delay() {
                        RecoveryDelay::Never => None,
                        RecoveryDelay::After(seconds) => Some(seconds),
                    },
                    watchtowers: vec![],
                    guardian: None,
                },
                salt: to_hex(&[6; 32]),
                declaration_bytes: declaration.encoded_len(),
            }),
            body_bytes,
            ..later_payment_view(&raw, hash)
        }
    );
}

#[test]
fn test_names_an_alert_and_its_level() {
    let (raw, hash) = signed_body(ActionBody {
        action: Action::Alert(AlertLevel::High),
        ..payment_body(7)
    });
    assert_eq!(
        view_transaction(&raw).unwrap(),
        TransactionView {
            action: "alert",
            transfers: vec![],
            alert_level: Some(3),
            body_bytes: raw.len() - 1 - account_authorization_bytes(&raw),
            ..later_payment_view(&raw, hash)
        }
    );
}

#[test]
fn test_shows_the_fields_a_definition_change_sets_and_only_those() {
    let watchtower = ledger_core::Address(ledger_core::Digest([9; 32]));
    let change = DefinitionChange {
        transfer_delay_seconds: Some(120),
        recovery_delay: Some(RecoveryDelay::Never),
        watchtowers: Some(BoundedVec::new(vec![watchtower]).unwrap()),
        guardian: Some(None),
        ..DefinitionChange::default()
    };
    let (raw, hash) = signed_body(ActionBody {
        action: Action::ChangeDefinition(change),
        ..payment_body(7)
    });
    assert_eq!(
        view_transaction(&raw).unwrap(),
        TransactionView {
            action: "change_definition",
            transfers: vec![],
            change: Some(ChangeView {
                key_hashes: None,
                threshold: None,
                transfer_delay_seconds: Some(120),
                owner_delay_seconds: None,
                recovery_delay: Some(RecoveryChange::Never),
                watchtowers: Some(vec![to_hex(&[9; 32])]),
                guardian: Some(GuardianChange::Clear),
            }),
            body_bytes: raw.len() - 1 - account_authorization_bytes(&raw),
            ..later_payment_view(&raw, hash)
        }
    );
}

#[test]
fn test_says_a_tampered_signature_does_not_verify() {
    let (mut raw, hash) = signed_payment(7);
    // The last byte ends the owner's signature.
    let last_of_signature = raw.len() - 1;
    raw[last_of_signature] ^= 0x01;
    assert_eq!(
        view_transaction(&raw).unwrap(),
        TransactionView {
            signatures_verify: false,
            ..later_payment_view(&raw, hash)
        }
    );
}

#[test]
fn test_signature_verification_leaves_undeclared_key_membership_to_state() {
    let other_key = SigningKey::from_seed(SCHEME, &[4; 48]).expect("48 bytes is SLH-DSA's seed");
    let signed = sign_action(payment_body(0), Some(&other_key), None).unwrap();
    let view = view_transaction(&from_hex(&signed.raw).unwrap()).unwrap();
    assert!(view.signatures_verify);
    assert_ne!(view.sender, to_hex(other_key.address().as_bytes()));
    assert_eq!(
        view.owner
            .expect("a payment is signed by its owner")
            .public_key,
        to_hex(other_key.public_key().as_bytes())
    );
}

#[test]
fn test_refuses_bytes_that_are_not_one_transaction() {
    let (raw, _) = signed_payment(7);
    assert!(view_transaction(&raw[..raw.len() - 1]).is_err());
    let mut longer = raw.clone();
    longer.push(0);
    assert!(view_transaction(&longer).is_err());
    assert!(view_transaction(&[]).is_err());
    // A kind byte the format does not have.
    let mut unknown_kind = raw;
    unknown_kind[0] = 3;
    assert!(view_transaction(&unknown_kind).is_err());
}

/// A change's guardian and recovery delay keep "left as it is" apart from "cleared" and
/// "never" in JSON, where `null` would make them one.
#[test]
fn test_tells_a_cleared_guardian_and_a_recovery_of_never_from_an_unchanged_field() {
    let unchanged = ChangeView {
        key_hashes: None,
        threshold: None,
        transfer_delay_seconds: None,
        owner_delay_seconds: None,
        recovery_delay: None,
        watchtowers: None,
        guardian: None,
    };
    let json = |change: &ChangeView| serde_json::to_value(change).unwrap();
    assert_eq!(json(&unchanged)["guardian"], serde_json::Value::Null);
    assert_eq!(json(&unchanged)["recoveryDelay"], serde_json::Value::Null);
    let cleared = ChangeView {
        recovery_delay: Some(RecoveryChange::Never),
        guardian: Some(GuardianChange::Clear),
        ..unchanged.clone()
    };
    assert_eq!(json(&cleared)["guardian"], "clear");
    assert_eq!(json(&cleared)["recoveryDelay"], "never");
    let set = ChangeView {
        recovery_delay: Some(RecoveryChange::After(600)),
        guardian: Some(GuardianChange::Set(to_hex(&[7; 32]))),
        ..unchanged
    };
    assert_eq!(
        json(&set)["guardian"],
        serde_json::json!({ "set": to_hex(&[7; 32]) })
    );
    assert_eq!(
        json(&set)["recoveryDelay"],
        serde_json::json!({ "after": 600 })
    );
}
