//! An action in the account design's transaction format (`ledger_core::transaction_kinds`,
//! the API's `action`), built from the wallet's request: transfers, a definition change or an
//! alert, signed by the signer set the request names. Also its gas and fee as the node
//! computes them, and its signed canonical encoding, which is what `spq_submitTransaction`
//! takes.
//!
//! Who signs what (`docs/agents/WORKING_DESIGN.md`, item 30): on an account with no guardian
//! the owner signs everything; on one with a guardian a transfer is signed by both, a config
//! change by the owner, by both or, as a recovery, by the guardian alone, and an alert by the
//! owner. This module signs whatever set the request names, so the wallet can send one the
//! node refuses on purpose.
//!
//! The account's first action, at nonce 0, carries its declaration: the node writes the
//! definition to the state then, so that action is larger and costs more gas than later ones.
//! A recovery never carries one.

use std::fmt;

use ledger_core::transaction::MAX_RECIPIENTS;
use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountAuthorization, AccountDeclaration, Action, ActionBody, Address, AlertLevel, Amount,
    DelayedTransfer, Encode, GasEffect, MAX_ALERT_LEVEL, NetworkId, Nonce, SignerSet, SigningError,
    SigningKey, TransactionVersion, Transfer, Transfers, TxHash, action_gas, action_least_gas,
    action_max_cost, action_max_gas, fee_in_block, max_fee, num_new_recipients,
    num_required_signatures,
};
use serde::{Deserialize, Serialize};

use crate::decimal_amount::{AmountError, parse_amount};
use crate::definition_fields::{DefinitionFieldError, change_from_view, definition_from_view};
use crate::hex_bytes::{HexError, parse_address, to_hex};
use crate::transaction_view::{ChangeView, DefinitionView};

/// What the wallet asks an account to do: the network, the sender's nonce, the two prices per
/// unit of gas, who signs, and the action. Amounts and prices are decimal strings, addresses
/// `0x` hex.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionRequest {
    /// The id of the network the transaction is for, as `spq_getNetwork` gives it. It is part
    /// of what is signed: a node of another network never includes the transaction.
    pub network: u64,
    /// The nonce the sender's account is at: the transaction uses it. At 0 the transaction is
    /// the account's first and carries its declaration, unless the guardian signs it alone.
    pub nonce: u64,
    /// The most the transaction pays per unit of gas.
    pub price: String,
    /// The most of `price`, per unit of gas, that goes to the block's producer.
    pub priority: String,
    /// Who signs: the owner alone, the owner and the guardian, or the guardian alone.
    pub signer_set: SignerSetName,
    /// The account that sends and pays. Absent for the signing key's own account, which is
    /// the sender of every action but a recovery: the guardian signs that for the account it
    /// guards, so a recovery names its sender.
    #[serde(default)]
    pub sender: Option<String>,
    pub action: ActionKindRequest,
}

/// A signer set, as the node API names it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SignerSetName {
    Owner,
    Both,
    Guardian,
}

impl From<SignerSetName> for SignerSet {
    fn from(name: SignerSetName) -> Self {
        match name {
            SignerSetName::Owner => Self::Owner,
            SignerSetName::Both => Self::Both,
            SignerSetName::Guardian => Self::Guardian,
        }
    }
}

/// What an [`ActionRequest`] does, named by its `kind`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ActionKindRequest {
    /// Pays the recipients, in order: at least one and at most `MAX_RECIPIENTS`.
    Transfers {
        transfers: Vec<TransferLine>,
        /// Whether a transfer may move nothing. The node never includes such a transaction
        /// (the Amount rule); the wallet sends one only with its checks off, to see the node
        /// refuse it. Absent means false.
        #[serde(default)]
        allow_zero_amounts: bool,
    },
    /// Changes the fields of the sender's definition that `change` sets.
    ChangeDefinition { change: ChangeView },
    /// Sets the sender's alert level, 0 to 3: what a watchtower sends.
    Alert { level: u8 },
}

/// One recipient of an action of transfers and the amount it gets.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferLine {
    /// The recipient's address, `0x` and 64 hex digits.
    pub recipient: String,
    /// The amount, a decimal string: positive, or `0` when the action allows zero amounts
    /// (`allow_zero_amounts`).
    pub amount: String,
}

/// Why an [`ActionRequest`] gives no action, or an action cannot be priced or signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionError {
    /// The field named `field` (`price`, `priority`, `balance`, `base price` or `amount of
    /// transfer <index>`) is not an amount.
    Amount { field: String, error: AmountError },
    /// The sender is not an address.
    Sender(HexError),
    /// A recovery, which the guardian signs for the account it guards, names no sender.
    RecoveryWithoutSender,
    /// The recipient of transfer `index` is not an address.
    Recipient { index: usize, error: HexError },
    /// A new recipient to price for is not an address.
    NewRecipient(HexError),
    /// The context lists `num_new_recipients` new recipients, above the 16 a body can pay.
    TooManyNewRecipients { num_new_recipients: usize },
    /// The body's sender is not the signing key's own account, and the context does not give
    /// its definition: a recovery is priced by the definition of the account it recovers.
    NoSenderDefinition,
    /// The request names no recipient.
    NoTransfers,
    /// The request has `num_transfers` transfers, above the 16 a body holds.
    TooManyTransfers { num_transfers: usize },
    /// Transfer `index` moves nothing (the Amount rule), and the request does not allow it.
    ZeroAmount { index: usize },
    /// An alert level above 3.
    AlertLevel { level: u8 },
    /// A field of a definition or of a change is malformed.
    Definition(DefinitionFieldError),
    /// The change does not apply to the account's config in force: what it gives is not a
    /// config.
    ChangeInvalid(DefinitionFieldError),
    /// The total of the amounts, the most the fee can be (the gas times the price), or the
    /// two together do not fit a `u128`.
    Overflow,
    /// The signer set needs the owner's key, and none was given.
    NoOwnerKey,
    /// The signer set needs the guardian's key, and none was given.
    NoGuardianKey,
    /// The signer set counts the guardian's signature, and the guardian's definition, which
    /// says how many it takes, was not given.
    NoGuardianDefinition,
    /// The key could not sign.
    Signing,
}

impl fmt::Display for ActionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Amount { field, error } => write!(formatter, "{field}: {error}"),
            Self::Sender(error) => write!(formatter, "sender: {error}"),
            Self::RecoveryWithoutSender => write!(
                formatter,
                "a recovery names the account it recovers as its sender"
            ),
            Self::Recipient { index, error } => {
                write!(formatter, "recipient of transfer {index}: {error}")
            }
            Self::NewRecipient(error) => write!(formatter, "new recipient: {error}"),
            Self::TooManyNewRecipients { num_new_recipients } => write!(
                formatter,
                "{num_new_recipients} new recipients, above the {MAX_RECIPIENTS} a transaction pays"
            ),
            Self::NoSenderDefinition => write!(
                formatter,
                "the sender's definition is needed: the sender is not this key's account"
            ),
            Self::NoTransfers => write!(formatter, "the transfer names no recipient"),
            Self::TooManyTransfers { num_transfers } => write!(
                formatter,
                "{num_transfers} transfers, above the {MAX_RECIPIENTS} a transaction holds"
            ),
            Self::ZeroAmount { index } => write!(formatter, "transfer {index} moves nothing"),
            Self::AlertLevel { level } => {
                write!(
                    formatter,
                    "alert level {level}, above the highest, {MAX_ALERT_LEVEL}"
                )
            }
            Self::Definition(error) => write!(formatter, "{error}"),
            Self::ChangeInvalid(error) => {
                write!(formatter, "the change gives no config: {error}")
            }
            Self::Overflow => write!(formatter, "an amount or a fee does not fit 128 bits"),
            Self::NoOwnerKey => write!(formatter, "the signer set needs the owner's key"),
            Self::NoGuardianKey => write!(formatter, "the signer set needs the guardian's key"),
            Self::NoGuardianDefinition => write!(
                formatter,
                "the guardian's definition is needed to count its signatures"
            ),
            Self::Signing => write!(formatter, "the key could not sign"),
        }
    }
}

impl std::error::Error for ActionError {}

impl From<SigningError> for ActionError {
    fn from(_: SigningError) -> Self {
        Self::Signing
    }
}

/// The body of the action `request` asks for. The sender is the request's, or else the
/// account `own_declaration` declares, whose declaration the body carries exactly at nonce 0
/// unless the guardian signs alone.
///
/// # Errors
///
/// An [`ActionError`] for the first field that gives no valid body.
pub fn action_body(
    own_declaration: &AccountDeclaration,
    request: &ActionRequest,
) -> Result<ActionBody, ActionError> {
    let signer_set = SignerSet::from(request.signer_set);
    let sender = match &request.sender {
        Some(text) => parse_address(text).map_err(ActionError::Sender)?,
        None if signer_set == SignerSet::Guardian => {
            return Err(ActionError::RecoveryWithoutSender);
        }
        None => own_declaration.address(),
    };
    let declares = request.nonce == 0
        && signer_set != SignerSet::Guardian
        && sender == own_declaration.address();
    Ok(ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(request.network),
        sender,
        nonce: Nonce(request.nonce),
        price: Amount(amount_field("price", &request.price)?),
        priority: Amount(amount_field("priority", &request.priority)?),
        signer_set,
        declaration: declares.then(|| own_declaration.clone()),
        action: action(&request.action)?,
    })
}

fn action(request: &ActionKindRequest) -> Result<Action, ActionError> {
    Ok(match request {
        ActionKindRequest::Transfers {
            transfers,
            allow_zero_amounts,
        } => Action::Transfers(transfer_list(transfers, *allow_zero_amounts)?),
        ActionKindRequest::ChangeDefinition { change } => {
            Action::ChangeDefinition(change_from_view(change).map_err(ActionError::Definition)?)
        }
        ActionKindRequest::Alert { level } => Action::Alert(
            AlertLevel::from_number(*level).ok_or(ActionError::AlertLevel { level: *level })?,
        ),
    })
}

fn transfer_list(
    lines: &[TransferLine],
    allow_zero_amounts: bool,
) -> Result<Transfers, ActionError> {
    if lines.is_empty() {
        return Err(ActionError::NoTransfers);
    }
    // The cap before any line is parsed, so a long list from the page costs no parsing.
    if lines.len() > MAX_RECIPIENTS {
        return Err(ActionError::TooManyTransfers {
            num_transfers: lines.len(),
        });
    }
    let mut transfers = Vec::with_capacity(lines.len());
    let mut total_amount = 0u128;
    for (index, line) in lines.iter().enumerate() {
        let recipient = parse_address(&line.recipient)
            .map_err(|error| ActionError::Recipient { index, error })?;
        let amount = amount_field(&format!("amount of transfer {index}"), &line.amount)?;
        if amount == 0 && !allow_zero_amounts {
            return Err(ActionError::ZeroAmount { index });
        }
        total_amount = total_amount
            .checked_add(amount)
            .ok_or(ActionError::Overflow)?;
        transfers.push(Transfer {
            recipient,
            amount: Amount(amount),
        });
    }
    Ok(Transfers::new(transfers).expect("at most MAX_RECIPIENTS transfers, checked above"))
}

fn amount_field(field: &str, text: &str) -> Result<u128, ActionError> {
    parse_amount(text).map_err(|error| ActionError::Amount {
        field: field.to_owned(),
        error,
    })
}

/// What the node's state says about an action's cost, as the page reads it from the node API:
/// what an action's gas depends on beyond its body.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewContext {
    /// The sender's config in force (`spq_getAccount`'s `config.in_force`). Absent, the
    /// sender's definition is taken to be its declaration's, as it is until a config change:
    /// for the signing key's own account only, and a page that shows an account that may have
    /// changed its config passes the one in force, since a stale definition gives another
    /// signature count, write and wait, and so another gas.
    #[serde(default)]
    pub definition: Option<DefinitionView>,
    /// The guardian's own config in force, which says how many signatures it gives; needed
    /// when the guardian signs.
    #[serde(default)]
    pub guardian_definition: Option<DefinitionView>,
    /// The recipients with no account record yet; every other one has a record.
    #[serde(default)]
    pub new_recipients: Vec<String>,
    /// Whether the transfers wait, and pay for their row of the queue: the account's transfer
    /// delay, or an active alert of one of its watchtowers, is above zero. Absent: whether the
    /// sender's definition has a transfer delay, which leaves out the alerts, which only the
    /// page reads.
    #[serde(default)]
    pub waits: Option<bool>,
    /// The base price of the next block, a decimal string.
    pub base_price: String,
    /// The sender's balance, a decimal string.
    pub balance: String,
}

/// What an action costs and leaves, as the node computes it. Amounts are decimal strings.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActionPreview {
    /// Whether it was priced as transfers that wait for their release: `context.waits`, or the
    /// sender's transfer delay. Always `false` for a change or an alert.
    pub waits: bool,
    /// Bytes of the encoded body.
    pub body_bytes: usize,
    /// The part of `gas` that declaring the account costs, for the account's first action:
    /// the declaration's bytes in the body and writing the definition to the state. `None`
    /// when the body carries no declaration: a later action, or a recovery, which the guardian
    /// signs alone at any nonce.
    pub declaration_gas: Option<u64>,
    /// The gas the node charges in the state the context describes ([`action_gas`]).
    pub gas: u64,
    /// The least gas any state charges ([`action_least_gas`]).
    pub least_gas: u64,
    /// `ledger_core`'s bound on the gas in any state, at the number of signatures the signer
    /// set counts ([`action_max_gas`]).
    pub max_gas: u64,
    /// The sum of the amounts; "0" for an action that is not one of transfers.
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
    /// does not cover them, and the pool refuses the transaction. Transfers that wait take
    /// the fee now and the amounts at their release, and the balance must cover both now.
    pub balance_after: Option<String>,
}

/// The cost of sending `body` in the state `context` describes, where the sender's
/// definition is `context.definition`, or, for the account `own_declaration` declares, that
/// declaration's: its definition until it changes its config (see
/// [`PreviewContext::definition`]).
///
/// # Errors
///
/// [`ActionError::Definition`] for a malformed definition in the context,
/// [`ActionError::NoSenderDefinition`] for a sender other than `own_declaration`'s account
/// and a context without its definition, [`ActionError::TooManyNewRecipients`] for more new
/// recipients than a body holds transfers,
/// [`ActionError::NoGuardianDefinition`] for a body the guardian signs and a context without
/// its definition, [`ActionError::ChangeInvalid`] for a change that does not apply to the
/// definition, [`ActionError::Amount`] or [`ActionError::NewRecipient`] for a malformed field
/// of the context, and [`ActionError::Overflow`] when the most the fee can be, or its sum
/// with the amounts, does not fit a `u128`.
pub fn preview_action(
    own_declaration: &AccountDeclaration,
    body: &ActionBody,
    context: &PreviewContext,
) -> Result<ActionPreview, ActionError> {
    let definition = match &context.definition {
        Some(view) => definition_from_view(view).map_err(ActionError::Definition)?,
        None if body.sender == own_declaration.address() => own_declaration.definition.clone(),
        None => return Err(ActionError::NoSenderDefinition),
    };
    let guardian_definition = match body.signer_set {
        SignerSet::Owner => None,
        SignerSet::Both | SignerSet::Guardian => Some(
            definition_from_view(
                context
                    .guardian_definition
                    .as_ref()
                    .ok_or(ActionError::NoGuardianDefinition)?,
            )
            .map_err(ActionError::Definition)?,
        ),
    };
    // The guardian alone signs a recovery, and the account's threshold counts for no key.
    let owner_definition = (body.signer_set != SignerSet::Guardian).then_some(&definition);
    let num_signatures = num_required_signatures(owner_definition, guardian_definition.as_ref());
    // Capped before parsing: the list comes from the page.
    let num_listed = context.new_recipients.len();
    if num_listed > MAX_RECIPIENTS {
        return Err(ActionError::TooManyNewRecipients {
            num_new_recipients: num_listed,
        });
    }
    let new_recipients = context
        .new_recipients
        .iter()
        .map(|text| parse_address(text).map_err(ActionError::NewRecipient))
        .collect::<Result<Vec<_>, _>>()?;
    let record_exists = |recipient: &Address| !new_recipients.contains(recipient);
    let waits = matches!(body.action, Action::Transfers(_))
        && context
            .waits
            .unwrap_or(definition.transfer_delay_seconds() > 0);
    let effect = match &body.action {
        Action::Transfers(transfers) if waits => {
            let num_records_paid_for = num_new_recipients(transfers.as_slice(), record_exists);
            let delayed_transfer = DelayedTransfer::new(
                TxHash::default(),
                body.sender,
                0,
                0,
                u8::try_from(num_records_paid_for)
                    .expect("at most MAX_RECIPIENTS, which fits a u8"),
                transfers.clone(),
            )
            .expect("the new recipients of a list of transfers are no more than its transfers");
            GasEffect::delays(&delayed_transfer)
        }
        Action::Transfers(transfers) => GasEffect::pays(transfers, record_exists),
        Action::ChangeDefinition(change) => {
            GasEffect::writes(&definition.with_change(change).map_err(|error| {
                ActionError::ChangeInvalid(DefinitionFieldError::Definition(error))
            })?)
        }
        Action::Alert(_) => GasEffect::NOTHING,
    };
    let gas = action_gas(body, num_signatures, effect);
    let base_price = amount_field("base price", &context.base_price)?;
    let balance = amount_field("balance", &context.balance)?;
    let most_fee = max_fee(gas, body.price).ok_or(ActionError::Overflow)?;
    // The amounts and the most the fee can be: what the pool holds the balance to.
    let max_cost = action_max_cost(body, gas).ok_or(ActionError::Overflow)?;
    let total_amount = max_cost
        .checked_sub(*most_fee)
        .expect("the most an action costs is its amounts plus the most its fee can be");
    let fee_at_base = fee_in_block(gas, body.price, body.priority, base_price);
    // A fee in the block is `gas` times the base price and the priority fee per gas, so the
    // burned part fits whenever the fee does, and the tip is what is left of it.
    let burned = fee_at_base.map(|_| {
        u128::from(gas)
            .checked_mul(base_price)
            .expect("gas times the base price is at most the fee in the block, which fits")
    });
    let tip = fee_at_base.zip(burned).map(|(fee, burned)| {
        fee.checked_sub(burned)
            .expect("the fee in the block is at least gas times the base price")
    });
    // What the same action costs without the declaration, as it does at any later nonce.
    let declaration_gas = body.declaration.is_some().then(|| {
        let undeclared = ActionBody {
            declaration: None,
            ..body.clone()
        };
        gas.checked_sub(action_gas(&undeclared, num_signatures, effect))
            .expect("a declaration adds gas for its bytes and its definition, and takes none away")
    });
    Ok(ActionPreview {
        waits,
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
        // A balance that does not cover the action is an answer, shown as no balance after it.
        balance_after: balance.checked_sub(*max_cost).map(|left| left.to_string()),
    })
}

/// A signed action, ready for `spq_submitTransaction`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignedAction {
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

/// `body` signed by the keys its signer set names: `owner_key` for the owner's signature and
/// `guardian_key` for the guardian's. A key the set does not name is not used. For the node to
/// take it, each key must be one the definition it signs for lists; this does not check that.
///
/// # Errors
///
/// [`ActionError::NoOwnerKey`] or [`ActionError::NoGuardianKey`] for a key the set needs and
/// the caller did not give, and [`ActionError::Signing`] for a key that could not sign.
pub fn sign_action(
    body: ActionBody,
    owner_key: Option<&SigningKey>,
    guardian_key: Option<&SigningKey>,
) -> Result<SignedAction, ActionError> {
    let tx_hash = body.action_hash();
    let owner = || owner_key.ok_or(ActionError::NoOwnerKey);
    let guardian = || guardian_key.ok_or(ActionError::NoGuardianKey);
    let authorization = match body.signer_set {
        SignerSet::Owner => AccountAuthorization::Owner(owner()?.authorize_tx(&tx_hash)?),
        SignerSet::Both => AccountAuthorization::Both {
            owner: owner()?.authorize_tx(&tx_hash)?,
            custodian: guardian()?.authorize_tx(&tx_hash)?,
        },
        SignerSet::Guardian => AccountAuthorization::Guardian(guardian()?.authorize_tx(&tx_hash)?),
    };
    let body_bytes = body.encoded_len();
    let transaction = Transaction::Action {
        body: Box::new(body),
        authorization,
    };
    let raw = transaction.encode();
    Ok(SignedAction {
        hash: to_hex(tx_hash.as_bytes()),
        raw: to_hex(&raw),
        body_bytes,
        transaction_bytes: raw.len(),
    })
}

#[cfg(test)]
#[path = "action_test.rs"]
mod action_test;
