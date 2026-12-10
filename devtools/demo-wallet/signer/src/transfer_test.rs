use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountDeclaration, AccountDefinition, Action, ActionBody, ActionBodyError, Address,
    AlertLevel, Amount, Digest, KeyHash, NetworkId, Nonce, Salt, SignatureScheme, SignerKeyHashes,
    SignerSet, SigningKey, TransactionVersion, Transfer, Transfers, VerifyError, decode_exact,
};

use super::{
    TransferError, TransferLine, TransferRequest, preview_transfer, sign_transfer, transfer_body,
};
use crate::decimal_amount::AmountError;
use crate::hex_bytes::{HexError, from_hex, to_hex};
use crate::wallet_account::WalletAccount;

const NETWORK: u64 = 45;
/// A nonce past the account's first: a payment at it carries no declaration.
const LATER_NONCE: u64 = 7;

fn address(byte: u8) -> Address {
    Address(Digest([byte; 32]))
}

fn address_hex(byte: u8) -> String {
    to_hex(&[byte; 32])
}

/// A single-key declaration whose key nobody holds: enough to build and price a body.
fn declaration() -> AccountDeclaration {
    AccountDeclaration {
        definition: AccountDefinition::single_key(KeyHash(Digest([1; 32]))),
        salt: Salt([4; 32]),
    }
}

fn request(nonce: u64, transfers: &[(u8, &str)]) -> TransferRequest {
    TransferRequest {
        network: NETWORK,
        nonce,
        price: "2".to_owned(),
        priority: "1".to_owned(),
        transfers: transfers
            .iter()
            .map(|(recipient, amount)| TransferLine {
                recipient: address_hex(*recipient),
                amount: (*amount).to_owned(),
            })
            .collect(),
        allow_zero_amounts: false,
    }
}

fn body(nonce: u64, transfers: &[(u8, &str)]) -> ActionBody {
    transfer_body(&declaration(), &request(nonce, transfers)).unwrap()
}

fn slh_sha2_account() -> WalletAccount {
    let key = SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[7; 48])
        .expect("48 bytes is SLH-DSA's seed");
    WalletAccount::new(key, Salt([4; 32]))
}

fn transfers(lines: &[(u8, u128)]) -> Transfers {
    let lines = lines
        .iter()
        .map(|&(recipient, amount)| Transfer {
            recipient: address(recipient),
            amount: Amount(amount),
        })
        .collect();
    Transfers::new(lines).expect("at most 16 transfers")
}

#[test]
fn builds_the_action_the_request_names() {
    assert_eq!(
        body(LATER_NONCE, &[(2, "250000"), (3, "5")]),
        ActionBody {
            version: TransactionVersion::V1,
            network: NetworkId(NETWORK),
            sender: declaration().address(),
            nonce: Nonce(LATER_NONCE),
            price: Amount(2),
            priority: Amount(1),
            signer_set: SignerSet::Owner,
            declaration: None,
            action: Action::Transfers(transfers(&[(2, 250_000), (3, 5)])),
        }
    );
}

#[test]
fn carries_the_declaration_at_nonce_zero_and_at_no_other() {
    let first = body(0, &[(2, "1")]);
    assert_eq!(first.declaration, Some(declaration()));
    assert_eq!(first.sender, declaration().address());
    // The rules the node holds a body to on its own: the declaration exactly at nonce 0, and
    // the sender's own.
    assert_eq!(first.check(), Ok(()));
    for nonce in [1, LATER_NONCE, u64::MAX] {
        let later = body(nonce, &[(2, "1")]);
        assert_eq!(later.declaration, None, "nonce {nonce}");
        assert_eq!(later.check(), Ok(()), "nonce {nonce}");
    }
}

#[test]
fn refuses_a_request_the_node_would_refuse() {
    let body_of = |transfers: &[(u8, &str)]| transfer_body(&declaration(), &request(1, transfers));
    assert_eq!(body_of(&[]), Err(TransferError::NoTransfers));
    assert_eq!(
        body_of(&[(2, "10"), (3, "0")]),
        Err(TransferError::ZeroAmount { index: 1 })
    );
    let seventeen: Vec<(u8, &str)> = (0..17).map(|index| (index, "1")).collect();
    assert_eq!(
        body_of(&seventeen),
        Err(TransferError::TooManyTransfers { num_transfers: 17 })
    );
    let sixteen: Vec<(u8, &str)> = (0..16).map(|index| (index, "1")).collect();
    assert_eq!(
        body_of(&sixteen).map(|body| body.encoded_len()),
        Ok(84 + 4 + 16 * 48)
    );
    let max = u128::MAX.to_string();
    assert_eq!(
        body_of(&[(2, &max), (3, "1")]),
        Err(TransferError::Overflow)
    );
}

#[test]
fn names_the_field_that_is_malformed() {
    let mut bad_price = request(1, &[(2, "1")]);
    bad_price.price = "1.5".to_owned();
    assert_eq!(
        transfer_body(&declaration(), &bad_price),
        Err(TransferError::Amount {
            field: "price".to_owned(),
            error: AmountError::NotADigit { position: 1 }
        })
    );
    let mut bad_recipient = request(1, &[(2, "1")]);
    bad_recipient.transfers[0].recipient = "0x12".to_owned();
    assert_eq!(
        transfer_body(&declaration(), &bad_recipient),
        Err(TransferError::Recipient {
            index: 0,
            error: HexError::WrongLength {
                expected: 32,
                found: 1
            }
        })
    );
    assert_eq!(
        transfer_body(&declaration(), &request(1, &[(2, "-5")])),
        Err(TransferError::Amount {
            field: "amount of transfer 0".to_owned(),
            error: AmountError::NotADigit { position: 0 }
        })
    );
}

#[test]
fn reads_the_request_the_page_sends_and_no_other_field() {
    let json = format!(
        r#"{{"network":45,"nonce":7,"price":"2","priority":"1","transfers":[{{"recipient":"{}","amount":"250000"}}]}}"#,
        address_hex(2)
    );
    assert_eq!(
        serde_json::from_str::<TransferRequest>(&json).unwrap(),
        request(LATER_NONCE, &[(2, "250000")])
    );
    // A request without the network names no transaction: the network is part of what is signed.
    let without_network = json.replace(r#""network":45,"#, "");
    assert!(
        serde_json::from_str::<TransferRequest>(&without_network)
            .unwrap_err()
            .to_string()
            .contains("missing field `network`")
    );
    let with_sender = json.replace(r#""nonce":7"#, r#""nonce":7,"sender":"0x00""#);
    assert!(
        serde_json::from_str::<TransferRequest>(&with_sender)
            .unwrap_err()
            .to_string()
            .contains("unknown field `sender`")
    );
}

#[test]
fn prices_a_later_payment_as_the_node_does() {
    // A body without a declaration is 84 bytes and 4 + 48 per transfer. Gas: one signature
    // (50,000), 16 per body byte, the sender's balance change and one per transfer (500 each),
    // and 20,000 per record the payment creates. `ledger_core`'s bound on the most it can cost,
    // over every state at this definition's one signature, counts a new record for every
    // recipient and the 20,000 of a row in the queue of delayed transfers, though this account,
    // with no delay and no watchtowers, never waits.
    let definition = declaration().definition;
    let body = body(LATER_NONCE, &[(2, "250000")]);
    let preview = preview_transfer(&definition, &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.body_bytes, 136);
    assert_eq!(preview.declaration_gas, None);
    assert_eq!(preview.gas, 50_000 + 136 * 16 + 500 + 500);
    assert_eq!(preview.gas, 53_176);
    assert_eq!(preview.least_gas, 53_176);
    assert_eq!(preview.max_gas, 53_176 + 20_000 + 20_000);
    assert_eq!(preview.total_amount, "250000");
    assert_eq!(preview.max_fee, "106352");
    assert_eq!(preview.fee_at_base_price.as_deref(), Some("106352"));
    assert_eq!(preview.burned_at_base_price.as_deref(), Some("53176"));
    assert_eq!(preview.tip_at_base_price.as_deref(), Some("53176"));
    assert_eq!(preview.balance_after.as_deref(), Some("643648"));

    let creating = preview_transfer(&definition, &body, &[address(2)], 1, 1_000_000).unwrap();
    assert_eq!(creating.gas, 73_176);
    assert_eq!(creating.least_gas, 53_176);
    assert_eq!(creating.max_gas, 93_176);
    assert_eq!(creating.max_fee, "146352");
}

#[test]
fn prices_an_account_s_first_payment_with_its_declaration() {
    // The declaration of a single-key account is 91 bytes, a definition of 59 and the salt:
    // the body is that much longer, and writing the definition costs 64 per byte of it.
    let definition = declaration().definition;
    let body = body(0, &[(2, "250000")]);
    let preview = preview_transfer(&definition, &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.body_bytes, 136 + 91);
    assert_eq!(preview.declaration_gas, Some(91 * 16 + 59 * 64));
    assert_eq!(preview.declaration_gas, Some(5_232));
    assert_eq!(preview.gas, 53_176 + 5_232);
    assert_eq!(preview.gas, 58_408);
    assert_eq!(preview.least_gas, 58_408);
    assert_eq!(preview.max_gas, 58_408 + 20_000 + 20_000);
    assert_eq!(preview.max_fee, "116816");
    assert_eq!(preview.balance_after.as_deref(), Some("633184"));
}

#[test]
fn charges_a_new_record_once_per_distinct_recipient_the_payment_names() {
    let definition = declaration().definition;
    // Three transfers, the first recipient paid twice: 96 more body bytes and two more balance
    // changes than one transfer.
    let body = body(LATER_NONCE, &[(2, "1000"), (3, "20"), (2, "3")]);
    let three_transfers = 53_176 + 96 * 16 + 2 * 500;
    let gas = |new_recipients: &[Address]| {
        preview_transfer(&definition, &body, new_recipients, 1, 1_000_000)
            .unwrap()
            .gas
    };
    assert_eq!(gas(&[]), three_transfers);
    assert_eq!(gas(&[address(2)]), three_transfers + 20_000);
    assert_eq!(gas(&[address(3)]), three_transfers + 20_000);
    assert_eq!(gas(&[address(2), address(3)]), three_transfers + 40_000);
    // A new address the payment does not name, and one listed twice, change nothing.
    assert_eq!(gas(&[address(9)]), three_transfers);
    assert_eq!(gas(&[address(2), address(2)]), three_transfers + 20_000);
    let preview = preview_transfer(&definition, &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.total_amount, "1023");
    // Two new records, and the row of a transfer that waits, which `ledger_core`'s bound counts
    // whatever the account's delays.
    assert_eq!(preview.max_gas, three_transfers + 40_000 + 20_000);
}

#[test]
fn says_when_the_price_is_below_the_base_price_or_the_balance_is_short() {
    let definition = declaration().definition;
    let body = body(LATER_NONCE, &[(2, "250000")]);
    let above_price = preview_transfer(&definition, &body, &[], 3, 1_000_000).unwrap();
    assert_eq!(above_price.fee_at_base_price, None);
    assert_eq!(above_price.burned_at_base_price, None);
    assert_eq!(above_price.tip_at_base_price, None);
    // 250,000 plus the most the fee can be, 106,352, is 356,352.
    let short = preview_transfer(&definition, &body, &[], 1, 356_351).unwrap();
    assert_eq!(short.balance_after, None);
    let exact = preview_transfer(&definition, &body, &[], 1, 356_352).unwrap();
    assert_eq!(exact.balance_after.as_deref(), Some("0"));
}

#[test]
fn refuses_a_payment_whose_amount_and_fee_do_not_fit_a_u128() {
    // The amount fits, and so does the most the fee can be, 106,352; their sum does not.
    let amount = (u128::MAX - 100_000).to_string();
    let body = body(LATER_NONCE, &[(2, &amount)]);
    assert_eq!(
        preview_transfer(&declaration().definition, &body, &[], 1, u128::MAX),
        Err(TransferError::Overflow)
    );
}

#[test]
fn prices_no_action_but_a_payment() {
    let alert = ActionBody {
        action: Action::Alert(AlertLevel::Low),
        ..body(LATER_NONCE, &[(2, "1")])
    };
    assert_eq!(
        preview_transfer(&declaration().definition, &alert, &[], 1, 1_000_000),
        Err(TransferError::NotTransfers)
    );
}

fn decoded(raw_hex: &str) -> Transaction {
    decode_exact(&from_hex(raw_hex).unwrap()).unwrap()
}

#[test]
fn signs_a_first_payment_the_node_decodes_and_verifies() {
    let account = slh_sha2_account();
    let body = transfer_body(account.declaration(), &request(0, &[(2, "250000")])).unwrap();
    let signed = sign_transfer(account.signing_key(), body.clone()).unwrap();
    assert_eq!(signed.hash, to_hex(body.action_hash().as_bytes()));
    let raw = from_hex(&signed.raw).unwrap();
    assert_eq!(raw.len(), signed.transaction_bytes);
    assert_eq!(signed.body_bytes, 227);
    // The kind byte of an action, the body, the byte of the owner's signer set and the owner's
    // authorization (the scheme's tag, the key and the signature).
    assert_eq!(raw[0], 0);
    let scheme = SignatureScheme::SlhDsaSha2_128s;
    assert_eq!(
        signed.transaction_bytes,
        1 + 227 + 1 + 1 + scheme.public_key_bytes() + scheme.signature_bytes()
    );
    let transaction = decoded(&signed.raw);
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(transaction.sender(), account.address());
    assert_eq!(transaction.action_body().network, NetworkId(NETWORK));
    assert_eq!(transaction.num_signatures(), 1);
    // What the node checks before it reads any state: the key that signed is the one the
    // declared definition lists.
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.signing_key().public_key().key_hash()),
            custodian: None,
        })
    );
    assert_eq!(
        account.declaration().definition.key_hashes(),
        [account.signing_key().public_key().key_hash()]
    );
}

#[test]
fn signs_a_later_payment_with_the_key_the_account_s_definition_lists() {
    let account = slh_sha2_account();
    let body = transfer_body(
        account.declaration(),
        &request(LATER_NONCE, &[(2, "250000")]),
    )
    .unwrap();
    let signed = sign_transfer(account.signing_key(), body.clone()).unwrap();
    assert_eq!(signed.body_bytes, 136);
    let transaction = decoded(&signed.raw);
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.declaration().definition.key_hashes()[0]),
            custodian: None,
        })
    );
}

#[test]
fn signs_under_the_devnet_scheme() {
    let scheme = SignatureScheme::SlhBlake2s128s;
    let key = SigningKey::from_seed(scheme, &[9; 48]).expect("48 bytes is SLH-BLAKE2s-128s's seed");
    let account = WalletAccount::new(key, Salt([0; 32]));
    let body = transfer_body(account.declaration(), &request(0, &[(2, "1")])).unwrap();
    let signed = sign_transfer(account.signing_key(), body).unwrap();
    let transaction = decoded(&signed.raw);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.declaration().definition.key_hashes()[0]),
            custodian: None,
        })
    );
    let signature = transaction
        .sole_signature()
        .expect("signed by the owner alone");
    assert_eq!(signature.scheme(), scheme);
    assert_eq!(
        signature.signature().as_bytes().len(),
        scheme.signature_bytes()
    );
}

#[test]
fn a_payment_signed_by_a_key_the_account_does_not_list_does_not_verify() {
    let account = slh_sha2_account();
    let other_key = SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[8; 48])
        .expect("48 bytes is SLH-DSA's seed");
    let not_a_key = Err(VerifyError::NotAnAccountKey {
        key_address: other_key.public_key().address(),
    });
    // A first payment names its keys in its declaration, so the transaction alone shows it.
    let first = transfer_body(account.declaration(), &request(0, &[(2, "1")])).unwrap();
    let transaction = decoded(&sign_transfer(&other_key, first).unwrap().raw);
    assert_eq!(transaction.verify_signatures().map(|_| ()), not_a_key);
    // A later one does not: the signature is good under its own key, which the definition
    // the state holds for the sender does not list.
    let later = transfer_body(account.declaration(), &request(LATER_NONCE, &[(2, "1")])).unwrap();
    let transaction = decoded(&sign_transfer(&other_key, later).unwrap().raw);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(other_key.public_key().key_hash()),
            custodian: None,
        })
    );
    assert_eq!(
        account.declaration().definition.key_hashes(),
        [account.signing_key().public_key().key_hash()]
    );
}

#[test]
fn builds_a_zero_amount_only_when_the_request_allows_it() {
    let mut zero = request(LATER_NONCE, &[(2, "10"), (3, "0")]);
    assert_eq!(
        transfer_body(&declaration(), &zero),
        Err(TransferError::ZeroAmount { index: 1 })
    );
    zero.allow_zero_amounts = true;
    let body = transfer_body(&declaration(), &zero).unwrap();
    let Action::Transfers(transfers) = &body.action else {
        panic!("a payment's action is transfers");
    };
    assert_eq!(transfers.as_slice()[1].amount, Amount(0));
    // The node's Amount rule: such a body is never includable.
    assert_eq!(body.check(), Err(ActionBodyError::NonPositiveAmount));
}

#[test]
fn reads_allow_zero_amounts_from_json_and_takes_its_absence_as_false() {
    let base = r#"{"network":1,"nonce":1,"price":"2","priority":"1","transfers":[{"recipient":"0x0101010101010101010101010101010101010101010101010101010101010101","amount":"0"}]"#;
    let absent: TransferRequest = serde_json::from_str(&format!("{base}}}")).unwrap();
    assert!(!absent.allow_zero_amounts);
    let allowed: TransferRequest =
        serde_json::from_str(&format!(r#"{base},"allowZeroAmounts":true}}"#)).unwrap();
    assert!(allowed.allow_zero_amounts);
    assert!(
        serde_json::from_str::<TransferRequest>(&format!(r#"{base},"allowZero":true}}"#)).is_err()
    );
}

/// What the wallet's faults rely on (`lib/faults.ts`): an action the owner signs alone has an
/// authorization that starts with the owner's signer set byte and ends with the owner's
/// signature, the last bytes of the encoding. Flipping the last bit leaves a transaction that
/// decodes and does not verify; flipping the signer set byte, or a byte fewer or more, does not
/// decode.
#[test]
fn the_owner_s_signature_ends_the_encoding() {
    let account = slh_sha2_account();
    let body = transfer_body(account.declaration(), &request(LATER_NONCE, &[(2, "1")])).unwrap();
    let raw = from_hex(&sign_transfer(account.signing_key(), body).unwrap().raw).unwrap();
    let Transaction::Action { authorization, .. } = decode_exact(&raw).unwrap();
    let signer_set_at = raw.len() - authorization.encoded_len();
    assert_eq!(raw[signer_set_at], 0, "the byte of the owner's signer set");

    let mut flipped = raw.clone();
    *flipped.last_mut().unwrap() ^= 1;
    let transaction: Transaction = decode_exact(&flipped).unwrap();
    assert!(transaction.verify_signatures().is_err());

    let mut signer_set_flipped = raw.clone();
    signer_set_flipped[signer_set_at] ^= 1;
    assert!(decode_exact::<Transaction>(&signer_set_flipped).is_err());
    assert!(decode_exact::<Transaction>(&raw[..raw.len() - 1]).is_err());
    let mut longer = raw;
    longer.push(0);
    assert!(decode_exact::<Transaction>(&longer).is_err());
}
