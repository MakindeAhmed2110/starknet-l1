use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountDefinition, Action, ActionBody, ActionBodyError, Address, AlertLevel, Amount, Digest,
    GasPrice, KeyHash, Metadata, NetworkId, Nonce, SignatureScheme, SignerKeyHashes, SignerSet,
    SigningKey, TransactionVersion, Transfer, Transfers, decode_exact,
};

use super::{
    ActionError, ActionKindRequest, ActionRequest, PreviewContext, SignerSetName, TransferLine,
    action_body, preview_action, sign_action,
};
use crate::decimal_amount::AmountError;
use crate::hex_bytes::{HexError, from_hex, to_hex};
use crate::transaction_view::{ChangeView, definition_view};
use crate::wallet_account::WalletAccount;

const NETWORK: u64 = 45;
const LATER_NONCE: u64 = 7;

fn address(byte: u8) -> Address {
    Address(Digest([byte; 32]))
}

fn address_hex(byte: u8) -> String {
    to_hex(&[byte; 32])
}

fn sender() -> Address {
    address(1)
}

/// A payment the owner signs alone, from the signing key's own account.
fn request(nonce: u64, transfers: &[(u8, &str)]) -> ActionRequest {
    ActionRequest {
        network: NETWORK,
        nonce,
        price: "2".to_owned(),
        priority: "1".to_owned(),
        signer_set: SignerSetName::Owner,
        sender: None,
        metadata: None,
        action: ActionKindRequest::Transfers {
            transfers: transfers
                .iter()
                .map(|(recipient, amount)| TransferLine {
                    recipient: address_hex(*recipient),
                    amount: (*amount).to_owned(),
                })
                .collect(),
            allow_zero_amounts: false,
        },
    }
}

fn body(nonce: u64, transfers: &[(u8, &str)]) -> ActionBody {
    action_body(sender(), &request(nonce, transfers)).unwrap()
}

/// The sender uses its initial config and the recipients `new_recipients` have no record.
fn context(new_recipients: &[Address], base_price: u128, balance: u128) -> PreviewContext {
    PreviewContext {
        definition: None,
        guardian_definition: None,
        new_recipients: new_recipients
            .iter()
            .map(|recipient| to_hex(recipient.as_bytes()))
            .collect(),
        waits: Some(false),
        base_price: base_price.to_string(),
        balance: balance.to_string(),
    }
}

fn preview_transfer(
    own_address: Address,
    body: &ActionBody,
    new_recipients: &[Address],
    base_price: u128,
    balance: u128,
) -> Result<super::ActionPreview, ActionError> {
    preview_action(
        own_address,
        body,
        &context(new_recipients, base_price, balance),
    )
}

fn sign_transfer(
    signing_key: &SigningKey,
    body: ActionBody,
) -> Result<super::SignedAction, ActionError> {
    sign_action(body, Some(signing_key), None)
}

fn slh_sha2_account() -> WalletAccount {
    let key = SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[7; 48])
        .expect("48 bytes is SLH-DSA's seed");
    WalletAccount::new(key)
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
fn test_builds_the_action_the_request_names() {
    assert_eq!(
        body(LATER_NONCE, &[(2, "250000"), (3, "5")]),
        ActionBody {
            version: TransactionVersion::V1,
            network: NetworkId(NETWORK),
            sender: sender(),
            nonce: Nonce(LATER_NONCE),
            price: GasPrice(2),
            priority: GasPrice(1),
            signer_set: SignerSet::Owner,
            action: Action::Transfers(transfers(&[(2, 250_000), (3, 5)])),
            metadata: None,
        }
    );
}

#[test]
fn test_uses_the_same_sender_at_every_nonce() {
    let first = body(0, &[(2, "1")]);
    assert_eq!(first.sender, sender());
    assert_eq!(first.check(), Ok(()));
    for nonce in [1, LATER_NONCE, u64::MAX] {
        let later = body(nonce, &[(2, "1")]);
        assert_eq!(later.sender, sender());
        assert_eq!(later.check(), Ok(()), "nonce {nonce}");
    }
}

#[test]
fn test_refuses_a_request_the_node_would_refuse() {
    let body_of = |transfers: &[(u8, &str)]| action_body(sender(), &request(1, transfers));
    assert_eq!(body_of(&[]), Err(ActionError::NoTransfers));
    assert_eq!(
        body_of(&[(2, "10"), (3, "0")]),
        Err(ActionError::ZeroAmount { index: 1 })
    );
    let seventeen: Vec<(u8, &str)> = (0..17).map(|index| (index, "1")).collect();
    assert_eq!(
        body_of(&seventeen),
        Err(ActionError::TooManyTransfers { num_transfers: 17 })
    );
    let sixteen: Vec<(u8, &str)> = (0..16).map(|index| (index, "1")).collect();
    assert_eq!(
        body_of(&sixteen).map(|body| body.encoded_len()),
        Ok(83 + 1 + 16 * 48 + 1)
    );
    let max = u128::MAX.to_string();
    assert_eq!(body_of(&[(2, &max), (3, "1")]), Err(ActionError::Overflow));
}

#[test]
fn test_names_the_field_that_is_malformed() {
    let mut bad_price = request(1, &[(2, "1")]);
    bad_price.price = "1.5".to_owned();
    assert_eq!(
        action_body(sender(), &bad_price),
        Err(ActionError::Amount {
            field: "price".to_owned(),
            error: AmountError::NotADigit { position: 1 }
        })
    );
    let mut bad_recipient = request(1, &[(2, "1")]);
    let ActionKindRequest::Transfers { transfers, .. } = &mut bad_recipient.action else {
        panic!("a payment's action is transfers");
    };
    transfers[0].recipient = "0x12".to_owned();
    assert_eq!(
        action_body(sender(), &bad_recipient),
        Err(ActionError::Recipient {
            index: 0,
            error: HexError::WrongLength {
                expected: 32,
                found: 1
            }
        })
    );
    assert_eq!(
        action_body(sender(), &request(1, &[(2, "-5")])),
        Err(ActionError::Amount {
            field: "amount of transfer 0".to_owned(),
            error: AmountError::NotADigit { position: 0 }
        })
    );
}

/// Metadata whose 32 bytes all differ, as the page writes it.
const METADATA_HEX: &str = "0x404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f";

#[test]
fn test_a_request_carries_the_metadata_it_names_and_none_otherwise() {
    // No metadata unless the request names some.
    let without = request(LATER_NONCE, &[(2, "250000")]);
    assert_eq!(action_body(sender(), &without).unwrap().metadata, None);
    // The 32 bytes the request names, in the order it writes them.
    let with = ActionRequest {
        metadata: Some(METADATA_HEX.to_owned()),
        ..without.clone()
    };
    let body = action_body(sender(), &with).unwrap();
    assert_eq!(
        body.metadata,
        Some(Metadata(core::array::from_fn(|index| {
            0x40 + u8::try_from(index).unwrap()
        })))
    );
    assert_eq!(
        body,
        ActionBody {
            metadata: body.metadata,
            ..action_body(sender(), &without).unwrap()
        }
    );
    // 64 zeros are metadata, not none.
    let zeros = ActionRequest {
        metadata: Some(format!("0x{}", "00".repeat(32))),
        ..without.clone()
    };
    assert_eq!(
        action_body(sender(), &zeros).unwrap().metadata,
        Some(Metadata([0; 32]))
    );
    // The page sends it as the field `metadata`, and may leave it out.
    let json = format!(
        r#"{{"network":45,"nonce":7,"price":"2","priority":"1","signerSet":"owner","action":{{"kind":"transfers","transfers":[{{"recipient":"{}","amount":"250000"}}]}},"metadata":"{METADATA_HEX}"}}"#,
        address_hex(2)
    );
    assert_eq!(serde_json::from_str::<ActionRequest>(&json).unwrap(), with);

    // It costs the gas of its 32 bytes, at 16 a byte, and nothing else.
    let preview = preview_transfer(sender(), &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.body_bytes, 165);
    assert_eq!(preview.gas, 50_000 + 165 * 16 + 500 + 500);
    assert_eq!(preview.gas, 53_640);
    assert_eq!(preview.least_gas, 53_640);
    assert_eq!(preview.max_gas, 53_640 + 20_000 + 20_000);
    assert_eq!(preview.total_amount, "250000");
    assert_eq!(preview.max_fee, "107280");

    // It is signed with the rest of the body, and the node reads it back.
    let account = slh_sha2_account();
    let body = action_body(account.address(), &with).unwrap();
    let signed = sign_transfer(account.signing_key(), body.clone()).unwrap();
    assert_eq!(signed.hash, to_hex(body.action_hash().as_bytes()));
    assert_eq!(signed.body_bytes, 165);
    let transaction = decoded(&signed.raw);
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.signing_key().public_key().key_hash()),
            custodian: None,
        })
    );
}

#[test]
fn test_refuses_metadata_that_is_not_32_bytes_of_hex() {
    let with = |metadata: &str| {
        action_body(
            sender(),
            &ActionRequest {
                metadata: Some(metadata.to_owned()),
                ..request(LATER_NONCE, &[(2, "250000")])
            },
        )
    };
    assert_eq!(with(METADATA_HEX).map(|body| body.encoded_len()), Ok(165));
    // 31 bytes and 33: the largest below and the first above.
    assert_eq!(
        with(&METADATA_HEX[..64]),
        Err(ActionError::Metadata(HexError::WrongLength {
            expected: 32,
            found: 31
        }))
    );
    assert_eq!(
        with(&format!("{METADATA_HEX}60")),
        Err(ActionError::Metadata(HexError::TooLong { max_bytes: 32 }))
    );
    // No bytes at all are not "no metadata": a request with none leaves the field out.
    assert_eq!(
        with("0x"),
        Err(ActionError::Metadata(HexError::WrongLength {
            expected: 32,
            found: 0
        }))
    );
    assert_eq!(
        with(&METADATA_HEX[2..]),
        Err(ActionError::Metadata(HexError::MissingPrefix))
    );
    assert_eq!(
        with(&METADATA_HEX.replace("4f", "4g")),
        Err(ActionError::Metadata(HexError::NotHex { position: 31 }))
    );
    assert_eq!(
        ActionError::Metadata(HexError::MissingPrefix).to_string(),
        "metadata: the hex does not start with 0x"
    );
}

#[test]
fn test_reads_the_request_the_page_sends_and_no_other_field() {
    let json = format!(
        r#"{{"network":45,"nonce":7,"price":"2","priority":"1","signerSet":"owner","action":{{"kind":"transfers","transfers":[{{"recipient":"{}","amount":"250000"}}]}}}}"#,
        address_hex(2)
    );
    assert_eq!(
        serde_json::from_str::<ActionRequest>(&json).unwrap(),
        request(LATER_NONCE, &[(2, "250000")])
    );
    // A request without the network names no transaction: the network is part of what is signed.
    let without_network = json.replace(r#""network":45,"#, "");
    assert!(
        serde_json::from_str::<ActionRequest>(&without_network)
            .unwrap_err()
            .to_string()
            .contains("missing field `network`")
    );
    let with_extra = json.replace(r#""nonce":7"#, r#""nonce":7,"from":"0x00""#);
    assert!(
        serde_json::from_str::<ActionRequest>(&with_extra)
            .unwrap_err()
            .to_string()
            .contains("unknown field `from`")
    );
    let unknown_kind = json.replace(r#""kind":"transfers""#, r#""kind":"swap""#);
    assert!(
        serde_json::from_str::<ActionRequest>(&unknown_kind)
            .unwrap_err()
            .to_string()
            .contains("unknown variant `swap`")
    );
    let unknown_set = json.replace(r#""signerSet":"owner""#, r#""signerSet":"custodian""#);
    assert!(
        serde_json::from_str::<ActionRequest>(&unknown_set)
            .unwrap_err()
            .to_string()
            .contains("unknown variant `custodian`")
    );
}

#[test]
fn test_prices_a_later_payment_as_the_node_does() {
    // The body has 83 fixed bytes, a one-byte count, 48 bytes per transfer and a byte for
    // absent metadata. Gas includes one signature
    // (50,000), 16 per body byte, the sender's balance change and one per transfer (500 each),
    // and 20,000 per record the payment creates. `ledger_core`'s bound on the most it can cost,
    // over every state at this definition's one signature, counts a new record for every
    // recipient and the 20,000 of a row in the queue of delayed transfers, though this account,
    // with no delay and no watchtowers, never waits.

    let body = body(LATER_NONCE, &[(2, "250000")]);
    let preview = preview_transfer(sender(), &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.body_bytes, 133);
    assert_eq!(preview.gas, 50_000 + 133 * 16 + 500 + 500);
    assert_eq!(preview.gas, 53_128);
    assert_eq!(preview.least_gas, 53_128);
    assert_eq!(preview.max_gas, 53_128 + 20_000 + 20_000);
    assert_eq!(preview.total_amount, "250000");
    assert_eq!(preview.max_fee, "106256");
    assert_eq!(preview.fee_at_base_price.as_deref(), Some("106256"));
    assert_eq!(preview.burned_at_base_price.as_deref(), Some("53128"));
    assert_eq!(preview.tip_at_base_price.as_deref(), Some("53128"));
    assert_eq!(preview.balance_after.as_deref(), Some("643744"));

    let creating = preview_transfer(sender(), &body, &[address(2)], 1, 1_000_000).unwrap();
    assert_eq!(creating.gas, 73_128);
    assert_eq!(creating.least_gas, 53_128);
    assert_eq!(creating.max_gas, 93_128);
    assert_eq!(creating.max_fee, "146256");
}

#[test]
fn test_prices_the_first_payment_at_the_regular_rate() {
    let body = body(0, &[(2, "250000")]);
    let preview = preview_transfer(sender(), &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.body_bytes, 133);
    assert_eq!(preview.gas, 53_128);
    assert_eq!(preview.least_gas, 53_128);
    assert_eq!(preview.max_gas, 53_128 + 20_000 + 20_000);
    assert_eq!(preview.max_fee, "106256");
    assert_eq!(preview.balance_after.as_deref(), Some("643744"));
}

#[test]
fn test_charges_a_new_record_once_per_distinct_recipient_the_payment_names() {
    // Three transfers, the first recipient paid twice: 96 more body bytes and two more balance
    // changes than one transfer.
    let body = body(LATER_NONCE, &[(2, "1000"), (3, "20"), (2, "3")]);
    let three_transfers = 53_128 + 96 * 16 + 2 * 500;
    let gas = |new_recipients: &[Address]| {
        preview_transfer(sender(), &body, new_recipients, 1, 1_000_000)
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
    let preview = preview_transfer(sender(), &body, &[], 1, 1_000_000).unwrap();
    assert_eq!(preview.total_amount, "1023");
    // Two new records, and the row of a transfer that waits, which `ledger_core`'s bound counts
    // whatever the account's delays.
    assert_eq!(preview.max_gas, three_transfers + 40_000 + 20_000);
}

#[test]
fn test_says_when_the_price_is_below_the_base_price_or_the_balance_is_short() {
    let body = body(LATER_NONCE, &[(2, "250000")]);
    let above_price = preview_transfer(sender(), &body, &[], 3, 1_000_000).unwrap();
    assert_eq!(above_price.fee_at_base_price, None);
    assert_eq!(above_price.burned_at_base_price, None);
    assert_eq!(above_price.tip_at_base_price, None);
    // 250,000 plus the most the fee can be, 106,256, is 356,256.
    let short = preview_transfer(sender(), &body, &[], 1, 356_255).unwrap();
    assert_eq!(short.balance_after, None);
    let exact = preview_transfer(sender(), &body, &[], 1, 356_256).unwrap();
    assert_eq!(exact.balance_after.as_deref(), Some("0"));
}

#[test]
fn test_refuses_a_payment_whose_amount_and_fee_do_not_fit_a_u128() {
    // The amount fits, and so does the most the fee can be, 106,256; their sum does not.
    let amount = (u128::MAX - 100_000).to_string();
    let body = body(LATER_NONCE, &[(2, &amount)]);
    assert_eq!(
        preview_transfer(sender(), &body, &[], 1, u128::MAX),
        Err(ActionError::Overflow)
    );
}

fn decoded(raw_hex: &str) -> Transaction {
    decode_exact(&from_hex(raw_hex).unwrap()).unwrap()
}

#[test]
fn test_signs_a_first_payment_the_node_decodes_and_verifies() {
    let account = slh_sha2_account();
    let body = action_body(account.address(), &request(0, &[(2, "250000")])).unwrap();
    let signed = sign_transfer(account.signing_key(), body.clone()).unwrap();
    assert_eq!(signed.hash, to_hex(body.action_hash().as_bytes()));
    let raw = from_hex(&signed.raw).unwrap();
    assert_eq!(raw.len(), signed.transaction_bytes);
    assert_eq!(signed.body_bytes, 133);
    // The body, which starts with its version, the byte of the owner's signer set and the
    // owner's authorization (the scheme's tag, the key and the signature).
    assert_eq!(raw[0], 1);
    let scheme = SignatureScheme::SlhDsaSha2_128s;
    assert_eq!(
        signed.transaction_bytes,
        133 + 1 + 1 + scheme.public_key_bytes() + scheme.signature_bytes()
    );
    let transaction = decoded(&signed.raw);
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(transaction.sender(), account.address());
    assert_eq!(transaction.action_body().network, NetworkId(NETWORK));
    assert_eq!(transaction.num_signatures(), 1);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.signing_key().public_key().key_hash()),
            custodian: None,
        })
    );
    assert_eq!(
        account.definition().key_hashes(),
        [account.signing_key().public_key().key_hash()]
    );
}

#[test]
fn test_signs_a_later_payment_with_the_key_the_account_s_definition_lists() {
    let account = slh_sha2_account();
    let body = action_body(account.address(), &request(LATER_NONCE, &[(2, "250000")])).unwrap();
    let signed = sign_transfer(account.signing_key(), body.clone()).unwrap();
    assert_eq!(signed.body_bytes, 133);
    let transaction = decoded(&signed.raw);
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.definition().key_hashes()[0]),
            custodian: None,
        })
    );
}

#[test]
fn test_signs_under_the_devnet_scheme() {
    let scheme = SignatureScheme::SlhBlake2s128s;
    let key = SigningKey::from_seed(scheme, &[9; 48]).expect("48 bytes is SLH-BLAKE2s-128s's seed");
    let account = WalletAccount::new(key);
    let body = action_body(account.address(), &request(0, &[(2, "1")])).unwrap();
    let signed = sign_transfer(account.signing_key(), body).unwrap();
    let transaction = decoded(&signed.raw);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(account.definition().key_hashes()[0]),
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
fn test_signature_verification_returns_the_key_for_execution_to_check() {
    let account = slh_sha2_account();
    let other_key = SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[8; 48])
        .expect("48 bytes is SLH-DSA's seed");
    let later = action_body(account.address(), &request(LATER_NONCE, &[(2, "1")])).unwrap();
    let transaction = decoded(&sign_transfer(&other_key, later).unwrap().raw);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(other_key.public_key().key_hash()),
            custodian: None,
        })
    );
    assert_eq!(
        account.definition().key_hashes(),
        [account.signing_key().public_key().key_hash()]
    );
}

#[test]
fn test_builds_a_zero_amount_only_when_the_request_allows_it() {
    let mut zero = request(LATER_NONCE, &[(2, "10"), (3, "0")]);
    assert_eq!(
        action_body(sender(), &zero),
        Err(ActionError::ZeroAmount { index: 1 })
    );
    let ActionKindRequest::Transfers {
        allow_zero_amounts, ..
    } = &mut zero.action
    else {
        panic!("a payment's action is transfers");
    };
    *allow_zero_amounts = true;
    let body = action_body(sender(), &zero).unwrap();
    let Action::Transfers(transfers) = &body.action else {
        panic!("a payment's action is transfers");
    };
    assert_eq!(transfers.as_slice()[1].amount, Amount(0));
    // The node's Amount rule: such a body is never includable.
    assert_eq!(body.check(), Err(ActionBodyError::NonPositiveAmount));
}

#[test]
fn test_reads_allow_zero_amounts_from_json_and_takes_its_absence_as_false() {
    let base = r#"{"network":1,"nonce":1,"price":"2","priority":"1","signerSet":"owner","action":{"kind":"transfers","transfers":[{"recipient":"0x0101010101010101010101010101010101010101010101010101010101010101","amount":"0"}]"#;
    let allows = |json: &str| match serde_json::from_str::<ActionRequest>(json)
        .map(|request| request.action)
    {
        Ok(ActionKindRequest::Transfers {
            allow_zero_amounts, ..
        }) => Ok(allow_zero_amounts),
        Ok(other) => panic!("not transfers: {other:?}"),
        Err(error) => Err(error.to_string()),
    };
    assert_eq!(allows(&format!("{base}}}}}")), Ok(false));
    assert_eq!(
        allows(&format!(r#"{base},"allowZeroAmounts":true}}}}"#)),
        Ok(true)
    );
    assert!(allows(&format!(r#"{base},"allowZero":true}}}}"#)).is_err());
}

/// What the wallet's faults rely on (`lib/faults.ts`): an action the owner signs alone has an
/// authorization that starts with the owner's signer set byte and ends with the owner's
/// signature, the last bytes of the encoding. Flipping the last bit leaves a transaction that
/// decodes and does not verify; flipping the signer set byte, or a byte fewer or more, does not
/// decode.
#[test]
fn test_the_owner_s_signature_ends_the_encoding() {
    let account = slh_sha2_account();
    let body = action_body(account.address(), &request(LATER_NONCE, &[(2, "1")])).unwrap();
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

fn later_request(signer_set: SignerSetName, action: ActionKindRequest) -> ActionRequest {
    ActionRequest {
        signer_set,
        action,
        ..request(LATER_NONCE, &[(2, "1")])
    }
}

fn payment(recipient: u8, amount: &str) -> ActionKindRequest {
    ActionKindRequest::Transfers {
        transfers: vec![TransferLine {
            recipient: address_hex(recipient),
            amount: amount.to_owned(),
        }],
        allow_zero_amounts: false,
    }
}

/// The context of [`context`] where the sender's definition is `definition` and the guardian's
/// is `guardian`.
fn context_with(
    definition: Option<&AccountDefinition>,
    guardian: Option<&AccountDefinition>,
) -> PreviewContext {
    PreviewContext {
        definition: definition.map(definition_view),
        guardian_definition: guardian.map(definition_view),
        ..context(&[], 1, 1_000_000)
    }
}

#[test]
fn test_counts_the_guardian_s_signature_beside_the_owner_s() {
    let guardian = AccountDefinition::single_key(KeyHash(Digest([8; 32])));
    let owner_alone = body(LATER_NONCE, &[(2, "1")]);
    let both = action_body(
        sender(),
        &later_request(SignerSetName::Both, payment(2, "1")),
    )
    .unwrap();
    assert_eq!(both.signer_set, SignerSet::Both);
    let gas_of = |body: &ActionBody| {
        preview_action(sender(), body, &context_with(None, Some(&guardian)))
            .map(|preview| preview.gas)
    };
    // One more signature, 50,000 gas; the body is the same size, its signer set a byte.
    assert_eq!(gas_of(&both), Ok(gas_of(&owner_alone).unwrap() + 50_000));
    assert_eq!(gas_of(&both), Ok(103_128));
    assert_eq!(
        preview_action(sender(), &both, &context_with(None, None)),
        Err(ActionError::NoGuardianDefinition)
    );
}

#[test]
fn test_signs_both_only_with_both_keys() {
    let owner = slh_sha2_account();
    let guardian_key = SigningKey::from_seed(SignatureScheme::SlhDsaSha2_128s, &[8; 48])
        .expect("48 bytes is SLH-DSA's seed");
    let body = action_body(
        owner.address(),
        &later_request(SignerSetName::Both, payment(2, "1")),
    )
    .unwrap();
    assert_eq!(
        sign_action(body.clone(), Some(owner.signing_key()), None),
        Err(ActionError::NoGuardianKey)
    );
    assert_eq!(
        sign_action(body.clone(), None, Some(&guardian_key)),
        Err(ActionError::NoOwnerKey)
    );
    let signed = sign_action(body, Some(owner.signing_key()), Some(&guardian_key)).unwrap();
    assert_eq!(
        decoded(&signed.raw).verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(owner.signing_key().public_key().key_hash()),
            custodian: Some(guardian_key.public_key().key_hash()),
        })
    );
}

#[test]
fn test_a_recovery_is_the_guardian_s_alone_for_the_account_it_names() {
    let guardian = slh_sha2_account();
    let guarded = address(0x33);
    let new_key = ChangeView {
        key_hashes: Some(vec![address_hex(0x44)]),
        ..serde_json::from_str("{}").unwrap()
    };
    let recovery = |sender: Option<String>, nonce: u64| ActionRequest {
        sender,
        nonce,
        ..later_request(
            SignerSetName::Guardian,
            ActionKindRequest::ChangeDefinition {
                change: new_key.clone(),
            },
        )
    };
    assert_eq!(
        action_body(guardian.address(), &recovery(None, LATER_NONCE)),
        Err(ActionError::RecoveryWithoutSender)
    );
    let at_zero = action_body(
        guardian.address(),
        &recovery(Some(to_hex(guarded.as_bytes())), 0),
    )
    .unwrap();
    assert_eq!(at_zero.sender, guarded);
    let body = action_body(
        guardian.address(),
        &recovery(Some(to_hex(guarded.as_bytes())), LATER_NONCE),
    )
    .unwrap();
    assert_eq!(body.check(), Ok(()));
    assert_eq!(
        sign_action(body.clone(), Some(guardian.signing_key()), None),
        Err(ActionError::NoGuardianKey)
    );
    // Priced by the guarded account's definition, which only the context gives: the
    // guardian's own config is another account's.
    let guardian_view = definition_view(guardian.definition());
    let mut recovery_context = context(&[], 1, 1_000_000);
    recovery_context.guardian_definition = Some(guardian_view.clone());
    assert_eq!(
        preview_action(guardian.address(), &body, &recovery_context),
        Err(ActionError::NoSenderDefinition)
    );
    recovery_context.definition = Some(guardian_view);
    preview_action(guardian.address(), &body, &recovery_context).unwrap();
    let signed = sign_action(body, None, Some(guardian.signing_key())).unwrap();
    assert_eq!(
        decoded(&signed.raw).verify_signatures(),
        Ok(SignerKeyHashes {
            owner: None,
            custodian: Some(guardian.signing_key().public_key().key_hash()),
        })
    );
}

#[test]
fn test_refuses_more_new_recipients_than_a_body_pays_for_before_parsing_them() {
    let body = body(LATER_NONCE, &[(2, "1")]);
    let mut sixteen = context(&[], 1, 1_000_000);
    sixteen.new_recipients = (0..16).map(|index| address_hex(index + 1)).collect();
    // Of the sixteen, only the transfer's recipient, address 2, counts.
    assert_eq!(
        preview_action(sender(), &body, &sixteen),
        preview_action(sender(), &body, &context(&[address(2)], 1, 1_000_000))
    );
    // The seventeenth is not even an address: the length is refused first.
    let mut seventeen = sixteen.clone();
    seventeen.new_recipients.push("not hex".to_owned());
    assert_eq!(
        preview_action(sender(), &body, &seventeen),
        Err(ActionError::TooManyNewRecipients {
            num_new_recipients: 17
        })
    );
}

#[test]
fn test_prices_a_change_by_the_definition_it_leaves() {
    // The account's config in force names a guardian; the change sets a transfer delay. The
    // gas writes the whole definition the change leaves, as the node does.
    let in_force = AccountDefinition::new(
        vec![KeyHash(Digest([1; 32]))],
        1,
        ledger_core::AccountDelays::new(0, 0, ledger_core::RecoveryDelay::Never).unwrap(),
        Vec::new(),
        Some(address(9)),
    )
    .unwrap();
    let change = ChangeView {
        transfer_delay_seconds: Some(180),
        owner_delay_seconds: Some(180),
        ..serde_json::from_str("{}").unwrap()
    };
    let body = action_body(
        sender(),
        &later_request(
            SignerSetName::Owner,
            ActionKindRequest::ChangeDefinition { change },
        ),
    )
    .unwrap();
    let changed = in_force.with_change(match &body.action {
        Action::ChangeDefinition(change) => change,
        _ => panic!("a change"),
    });
    let changed = changed.unwrap();
    assert_eq!(changed.transfer_delay_seconds(), 180);
    let preview = preview_action(sender(), &body, &context_with(Some(&in_force), None)).unwrap();
    // One signature, 16 per body byte, the sender's balance change, and 64 per byte of the
    // definition written.
    assert_eq!(
        preview.gas,
        50_000
            + 16 * u64::try_from(preview.body_bytes).unwrap()
            + 500
            + 64 * u64::try_from(changed.encoded_len()).unwrap()
    );
    assert_eq!(preview.total_amount, "0");
    // A threshold above the one key gives no config.
    let no_config = action_body(
        sender(),
        &later_request(
            SignerSetName::Owner,
            ActionKindRequest::ChangeDefinition {
                change: ChangeView {
                    threshold: Some(2),
                    ..serde_json::from_str("{}").unwrap()
                },
            },
        ),
    )
    .unwrap();
    assert!(matches!(
        preview_action(sender(), &no_config, &context_with(Some(&in_force), None)),
        Err(ActionError::ChangeInvalid(_))
    ));
}

#[test]
fn test_an_alert_names_a_level_and_costs_what_every_action_costs() {
    let alert = |level| {
        action_body(
            sender(),
            &later_request(SignerSetName::Owner, ActionKindRequest::Alert { level }),
        )
    };
    assert_eq!(
        alert(2).map(|body| body.action),
        Ok(Action::Alert(AlertLevel::Medium))
    );
    assert_eq!(alert(4), Err(ActionError::AlertLevel { level: 4 }));
    let body = alert(1).unwrap();
    let preview = preview_action(sender(), &body, &context(&[], 1, 10)).unwrap();
    assert_eq!(preview.gas, preview.least_gas);
    assert_eq!(preview.gas, preview.max_gas);
    assert_eq!(
        preview.gas,
        50_000 + 16 * u64::try_from(preview.body_bytes).unwrap() + 500
    );
    assert_eq!(preview.total_amount, "0");
}

#[test]
fn test_a_transfer_that_waits_pays_for_its_row_of_the_queue() {
    let body = body(LATER_NONCE, &[(2, "1000"), (3, "20"), (2, "3")]);
    let waiting = |new_recipients: &[Address]| PreviewContext {
        waits: Some(true),
        ..context(new_recipients, 1, 1_000_000)
    };
    let preview = |context| preview_action(sender(), &body, &context).unwrap();
    // `ledger_core`'s bound is the dearest effect: transfers that wait and pay for a record
    // for every distinct recipient. Waiting with both recipients new is exactly that.
    let both_new = preview(waiting(&[address(2), address(3)]));
    assert_eq!(both_new.gas, both_new.max_gas);
    // Each recipient that has a record saves the record the row pays for.
    assert_eq!(preview(waiting(&[address(2)])).gas, both_new.gas - 20_000);
    assert_eq!(preview(waiting(&[])).gas, both_new.gas - 40_000);
    // A transfer that waits costs more than one that pays in its block.
    assert!(preview(waiting(&[])).gas > preview(context(&[], 1, 1_000_000)).gas);
    // The balance must cover the amounts now, though they leave it at the release.
    assert_eq!(both_new.total_amount, "1023");
    assert_eq!(
        both_new.balance_after,
        Some((1_000_000 - 1023 - 2 * u128::from(both_new.gas)).to_string())
    );
}

#[test]
fn test_a_transfer_waits_by_the_sender_s_transfer_delay_unless_the_page_says() {
    let body = body(LATER_NONCE, &[(2, "1000")]);
    let preview = |context| preview_action(sender(), &body, &context).unwrap().gas;
    let mut delayed = definition_view(&AccountDefinition::initial(sender()));
    delayed.transfer_delay_seconds = 180;
    delayed.owner_delay_seconds = 180;
    let unsaid = |definition| PreviewContext {
        definition,
        waits: None,
        ..context(&[], 1, 1_000_000)
    };
    let said = |waits| PreviewContext {
        waits: Some(waits),
        ..context(&[], 1, 1_000_000)
    };
    // The initial config has no transfer delay, and one in force of 180 seconds makes it wait.
    assert_eq!(preview(unsaid(None)), preview(said(false)));
    assert_eq!(preview(unsaid(Some(delayed))), preview(said(true)));
    // The page's word wins: an alert of a watchtower makes it wait at no delay.
    assert_eq!(
        preview(PreviewContext {
            waits: Some(true),
            ..unsaid(None)
        }),
        preview(said(true))
    );
}
