//! A payment in the account design's transaction format (`ledger_core::transaction_kinds`,
//! the API's `account_design`): an action of transfers from a single-key account, built from
//! the wallet's request, with its gas and fee as the node computes them and its signed
//! canonical encoding, which is what `spq_submitTransaction` takes.
//!
//! The account's first payment, at nonce 0, carries its declaration: the node writes the
//! definition to the state then, so that payment is larger and costs more gas than later ones.

use std::fmt;

use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountAuthorization, AccountDeclaration, AccountDefinition, Action, ActionBody, Address,
    Amount, Encode, GasEffect, NetworkId, Nonce, SignerSet, SigningError, SigningKey,
    TransactionVersion, Transfer, Transfers, action_gas, action_least_gas, action_max_cost,
    action_max_gas, fee_in_block, max_fee, num_required_signatures,
};
use serde::{Deserialize, Serialize};

use crate::decimal_amount::{AmountError, parse_amount};
use crate::hex_bytes::{HexError, parse_address, to_hex};

/// What the wallet asks to send: the network, the sender's nonce, the two prices per unit of
/// gas, and the transfers, paid in order. Amounts and prices are decimal strings, recipients
/// `0x` hex.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferRequest {
    /// The id of the network the transaction is for, as `spq_getNetwork` gives it. It is part
    /// of what is signed: a node of another network never includes the transaction.
    pub network: u64,
    /// The nonce the sender's account is at: the transaction uses it. At 0 the transaction is
    /// the account's first and carries its declaration.
    pub nonce: u64,
    /// The most the transaction pays per unit of gas.
    pub price: String,
    /// The most of `price`, per unit of gas, that goes to the block's producer.
    pub priority: String,
    /// The recipients and their amounts, at least one and at most 16.
    pub transfers: Vec<TransferLine>,
    /// Whether a transfer may move nothing. The node never includes such a transaction (the
    /// Amount rule); the wallet sends one only with its checks off, to see the node refuse it.
    /// Absent means false.
    #[serde(default)]
    pub allow_zero_amounts: bool,
}

/// One recipient of a [`TransferRequest`] and the amount it gets.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferLine {
    /// The recipient's address, `0x` and 64 hex digits.
    pub recipient: String,
    /// The amount, a positive decimal string.
    pub amount: String,
}

/// Why a [`TransferRequest`] gives no transfer the node would take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// The field named `field` (`price`, `priority`, or `amount of transfer <index>`) is not
    /// an amount.
    Amount { field: String, error: AmountError },
    /// The recipient of transfer `index` is not an address.
    Recipient { index: usize, error: HexError },
    /// The request names no recipient.
    NoTransfers,
    /// The request has `num_transfers` transfers, above the 16 a body holds.
    TooManyTransfers { num_transfers: usize },
    /// Transfer `index` moves nothing (the Amount rule), and the request does not allow it.
    ZeroAmount { index: usize },
    /// The total of the amounts, the most the fee can be (the gas times the price), or the
    /// two together do not fit a `u128`.
    Overflow,
    /// The body to price is a definition change or an alert, not a payment.
    NotTransfers,
    /// The account has a guardian, which signs its transfers beside its owner; the wallet signs
    /// for the owner alone.
    NeedsGuardian,
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Amount { field, error } => write!(formatter, "{field}: {error}"),
            Self::Recipient { index, error } => {
                write!(formatter, "recipient of transfer {index}: {error}")
            }
            Self::NoTransfers => write!(formatter, "the transfer names no recipient"),
            Self::TooManyTransfers { num_transfers } => write!(
                formatter,
                "{num_transfers} transfers, above the 16 a transaction holds"
            ),
            Self::ZeroAmount { index } => write!(formatter, "transfer {index} moves nothing"),
            Self::Overflow => write!(formatter, "an amount or a fee does not fit 128 bits"),
            Self::NotTransfers => write!(formatter, "the action is not one of transfers"),
            Self::NeedsGuardian => write!(
                formatter,
                "the account's guardian signs its transfers too, and this wallet does not co-sign yet"
            ),
        }
    }
}

impl std::error::Error for TransferError {}

/// The body of the payment `request` asks for from the account `declaration` declares: an
/// action of transfers at the request's nonce, of version 1, signed by the owner alone, that
/// carries `declaration` exactly at nonce 0.
///
/// # Errors
///
/// [`TransferError::NeedsGuardian`] for an account with a guardian; else a [`TransferError`]
/// for the first field that gives no valid body.
pub fn transfer_body(
    declaration: &AccountDeclaration,
    request: &TransferRequest,
) -> Result<ActionBody, TransferError> {
    if declaration.definition.guardian().is_some() {
        return Err(TransferError::NeedsGuardian);
    }
    let price = amount_field("price", &request.price)?;
    let priority = amount_field("priority", &request.priority)?;
    if request.transfers.is_empty() {
        return Err(TransferError::NoTransfers);
    }
    let mut transfers = Vec::with_capacity(request.transfers.len());
    let mut total_amount = 0u128;
    for (index, line) in request.transfers.iter().enumerate() {
        let recipient = parse_address(&line.recipient)
            .map_err(|error| TransferError::Recipient { index, error })?;
        let amount = amount_field(&format!("amount of transfer {index}"), &line.amount)?;
        if amount == 0 && !request.allow_zero_amounts {
            return Err(TransferError::ZeroAmount { index });
        }
        total_amount = total_amount
            .checked_add(amount)
            .ok_or(TransferError::Overflow)?;
        transfers.push(Transfer {
            recipient,
            amount: Amount(amount),
        });
    }
    let num_transfers = transfers.len();
    let transfers =
        Transfers::new(transfers).map_err(|_| TransferError::TooManyTransfers { num_transfers })?;
    Ok(ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(request.network),
        sender: declaration.address(),
        nonce: Nonce(request.nonce),
        price: Amount(price),
        priority: Amount(priority),
        signer_set: SignerSet::Owner,
        declaration: (request.nonce == 0).then(|| declaration.clone()),
        action: Action::Transfers(transfers),
    })
}

fn amount_field(field: &str, text: &str) -> Result<u128, TransferError> {
    parse_amount(text).map_err(|error| TransferError::Amount {
        field: field.to_owned(),
        error,
    })
}

/// What a payment costs and leaves, as the node computes it. Amounts are decimal strings.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferPreview {
    /// Bytes of the encoded body.
    pub body_bytes: usize,
    /// The part of `gas` that declaring the account costs, for the account's first payment:
    /// the declaration's bytes in the body and writing the definition to the state. `None`
    /// for a later payment, which carries no declaration.
    pub declaration_gas: Option<u64>,
    /// The gas the node charges where the recipients named as new have no record and every
    /// other one has ([`action_gas`]).
    pub gas: u64,
    /// The least gas any state charges ([`action_least_gas`]): every recipient has a record.
    pub least_gas: u64,
    /// `ledger_core`'s bound on the gas in any state, at the number of signatures the account's
    /// definition asks for ([`action_max_gas`]): every distinct recipient is a new record, and
    /// the transfer waits, paying the row of the queue of delayed transfers. A wallet account,
    /// with no delay and no watchtowers, never waits, so it is charged at most this less that
    /// row.
    pub max_gas: u64,
    /// The sum of the amounts.
    pub total_amount: String,
    /// The most the transaction can pay at `gas`, gas times price: what the pool checks the
    /// balance for, beside the amounts.
    pub max_fee: String,
    /// The fee in a block at the given base price; `None` when the price is below it, since
    /// such a block cannot include the transaction.
    pub fee_at_base_price: Option<String>,
    /// The part of that fee that is burned: gas times the base price.
    pub burned_at_base_price: Option<String>,
    /// The part of that fee that goes to the block's producer.
    pub tip_at_base_price: Option<String>,
    /// The balance left after the amounts and the most the fee can be; `None` when the balance
    /// does not cover them, and the pool refuses the transaction.
    pub balance_after: Option<String>,
}

/// The cost of sending `body`, a payment of an account whose definition is `definition`, from
/// a balance of `balance`, in a block at `base_price`, where the recipients in
/// `new_recipients` have no account record yet and every other one has. An address in
/// `new_recipients` that the body does not pay changes nothing.
///
/// It prices a payment that pays in its block, which is what the pool takes: `definition` is
/// one the wallet makes, with no delay and no watchtowers, so its transfers never wait.
///
/// # Errors
///
/// [`TransferError::Overflow`] when the most the fee can be, or its sum with the amounts,
/// does not fit a `u128`; [`TransferError::NotTransfers`] for a body that is not a payment.
pub fn preview_transfer(
    definition: &AccountDefinition,
    body: &ActionBody,
    new_recipients: &[Address],
    base_price: u128,
    balance: u128,
) -> Result<TransferPreview, TransferError> {
    let Action::Transfers(transfers) = &body.action else {
        return Err(TransferError::NotTransfers);
    };
    let num_signatures = num_required_signatures(definition, None);
    let effect = GasEffect::pays(transfers, |recipient| !new_recipients.contains(recipient));
    let gas = action_gas(body, num_signatures, effect);
    let most_fee = max_fee(gas, body.price).ok_or(TransferError::Overflow)?;
    // The amounts and the most the fee can be: what the pool holds the balance to.
    let max_cost = action_max_cost(body, gas).ok_or(TransferError::Overflow)?;
    let total_amount = max_cost
        .checked_sub(*most_fee)
        .expect("the most a payment costs is its amounts plus the most its fee can be");
    let fee_at_base = fee_in_block(gas, body.price, body.priority, base_price);
    let burned = fee_at_base.and_then(|_| u128::from(gas).checked_mul(base_price));
    let tip = match (fee_at_base, burned) {
        (Some(fee), Some(burned)) => fee.checked_sub(burned),
        _ => None,
    };
    // What the same payment costs without the declaration, as it does at any later nonce.
    let declaration_gas = body.declaration.is_some().then(|| {
        let undeclared = ActionBody {
            declaration: None,
            ..body.clone()
        };
        gas.checked_sub(action_gas(&undeclared, num_signatures, effect))
            .expect("a declaration adds gas for its bytes and its definition, and takes none away")
    });
    Ok(TransferPreview {
        body_bytes: body.encoded_len(),
        declaration_gas,
        gas,
        least_gas: action_least_gas(body),
        max_gas: action_max_gas(body, num_signatures),
        total_amount: total_amount.to_string(),
        max_fee: most_fee.to_string(),
        fee_at_base_price: fee_at_base.map(|fee| fee.to_string()),
        burned_at_base_price: burned.map(|burned| burned.to_string()),
        tip_at_base_price: tip.map(|tip| tip.to_string()),
        // A balance that does not cover the payment is an answer, shown as no balance after it.
        balance_after: balance.checked_sub(*max_cost).map(|left| left.to_string()),
    })
}

/// A signed payment, ready for `spq_submitTransaction`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignedTransfer {
    /// The transaction's hash, `0x` hex: the hash of its body under the action's tag.
    pub hash: String,
    /// The transaction's canonical encoding, `0x` hex: the kind byte, the body, then the
    /// authorization.
    pub raw: String,
    /// Bytes of the encoded body.
    pub body_bytes: usize,
    /// Bytes of the whole encoded transaction.
    pub transaction_bytes: usize,
}

/// `body` signed with `signing_key` alone, as an action with no custody authorization. For
/// the node to take it, `signing_key` must be a key of `body.sender`'s definition. It does not
/// check that: it signs any body.
///
/// # Errors
///
/// What [`SigningKey::authorize_tx`] returns.
pub fn sign_transfer(
    signing_key: &SigningKey,
    body: ActionBody,
) -> Result<SignedTransfer, SigningError> {
    let tx_hash = body.action_hash();
    let owner = signing_key.authorize_tx(&tx_hash)?;
    let body_bytes = body.encoded_len();
    let transaction = Transaction::Action {
        body: Box::new(body),
        authorization: AccountAuthorization {
            owner,
            custody: None,
        },
    };
    let raw = transaction.encode();
    Ok(SignedTransfer {
        hash: to_hex(tx_hash.as_bytes()),
        raw: to_hex(&raw),
        body_bytes,
        transaction_bytes: raw.len(),
    })
}

#[cfg(test)]
#[path = "transfer_test.rs"]
mod transfer_test;
