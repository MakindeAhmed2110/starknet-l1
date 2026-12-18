//! Wallet requests choose which local keys to use. The signed body selects a policy row.
//! Sign each participating role over the same network-bound hash.

use std::fmt;

use ledger_core::transaction::{
    MAX_RECIPIENTS, Transaction, TxBodyError, check_recipients, total_amount,
};
use ledger_core::{
    Action, Address, Amount, BalanceError, Delay, DelayedTransfer, Encode, GasEffect, GasPrice,
    Metadata, NetworkId, Nonce, PolicyRef, RoleLists, SigningError, SigningKey, TransactionVersion,
    Transfer, Transfers, TripletIndex, TxBody, TxHash, action_gas, action_least_gas,
    action_max_gas, balance_after, decode_exact, fee_in_block, max_fee, num_new_recipients,
    num_required_signatures,
};
use serde::{Deserialize, Serialize};

use crate::decimal_amount::{AmountError, parse_amount};
use crate::hex_bytes::{HexError, parse_address, parse_digest, to_hex};
use crate::policy_fields::{PolicyFieldError, policy_from_view};
use crate::transaction_view::PolicyView;

/// What the wallet asks an account to do: the network, the sender's nonce, the two prices per
/// unit of gas, who signs, the action, and the metadata if any. Amounts and prices are decimal
/// strings, addresses `0x` hex.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionRequest {
    /// The id of the network the transaction is for, as `spq_getNetwork` gives it. It is part
    /// of what is signed: a node of another network never includes the transaction.
    pub network: u64,
    /// The nonce the sender's account is at: the transaction uses it.
    pub nonce: u64,
    /// The most the transaction pays per unit of gas.
    pub price: String,
    /// The most of `price`, per unit of gas, that goes to the block's producer.
    pub priority: String,
    /// Who signs: the owner alone, the owner and the guardian, or the guardian alone.
    pub signing_mode: SigningMode,
    /// The account that sends and pays. Absent for the signing key's own account, which is
    /// the sender of every action but a recovery: the guardian signs that for the account it
    /// guards, so a recovery names its sender.
    #[serde(default)]
    pub sender: Option<String>,
    pub action: ActionKindRequest,
    /// The transaction's metadata, `0x` and 64 hex digits; absent for none.
    #[serde(default)]
    pub metadata: Option<String>,
}

/// Local signing instructions. The body carries the triplet index.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SigningMode {
    Owner,
    Both,
    Guardian,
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
    /// Pay up to `MAX_RECIPIENTS` recipients in order.
    Transfers {
        triplet_index: u8,
        transfers: Vec<TransferLine>,
        /// Exercise the node's rejection of a zero amount with checks off.
        #[serde(default)]
        allow_zero_amounts: bool,
        /// Exercise the node's rejection of a self-payment with checks off.
        #[serde(default)]
        allow_self_transfer: bool,
    },
    /// The selected authorization row and full proposed policy.
    ChangePolicy {
        triplet_index: u8,
        proposed_policy: PolicyView,
    },
    /// A watcher sets or clears its own level.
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
    /// The metadata is not `0x` and 64 hex digits.
    Metadata(HexError),
    /// A new recipient to price for is not an address.
    NewRecipient(HexError),
    /// The context lists `num_new_recipients` new recipients, above the 16 a body can pay.
    TooManyNewRecipients { num_new_recipients: usize },
    /// The body's sender is not the signing key's own account, and the context does not give
    /// its policy: a recovery is priced by the policy of the account it recovers.
    NoSenderPolicy,
    /// The signed recipient list violates a body rule.
    Recipients(TxBodyError),
    /// The request has `num_transfers` transfers, above the 16 a body holds.
    TooManyTransfers { num_transfers: usize },
    /// Transfer `index` moves nothing (the Amount rule), and the request does not allow it.
    ZeroAmount { index: usize },
    /// An index above the protocol limit.
    InvalidTripletIndex,
    /// An invalid alert level.
    AlertLevel { level: u8 },
    /// A field of a policy or of a change is malformed.
    Policy(PolicyFieldError),
    /// The total of the amounts, the most the fee can be (the gas times the price), or the
    /// two together do not fit a `u128`.
    Overflow,
    /// The signing mode needs the owner's key, and none was given.
    NoOwnerKey,
    /// The signing mode needs the guardian's key, and none was given.
    NoGuardianKey,
    /// The supplied approval must sign exactly this body on this network, as guardian alone.
    InvalidApproval,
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
            Self::Metadata(error) => write!(formatter, "metadata: {error}"),
            Self::NewRecipient(error) => write!(formatter, "new recipient: {error}"),
            Self::TooManyNewRecipients { num_new_recipients } => write!(
                formatter,
                "{num_new_recipients} new recipients, above the {MAX_RECIPIENTS} a transaction pays"
            ),
            Self::NoSenderPolicy => write!(
                formatter,
                "the sender's policy is needed: the sender is not this key's account"
            ),
            Self::Recipients(error) => error.fmt(formatter),
            Self::TooManyTransfers { num_transfers } => write!(
                formatter,
                "{num_transfers} transfers, above the {MAX_RECIPIENTS} a transaction holds"
            ),
            Self::ZeroAmount { index } => write!(formatter, "transfer {index} moves nothing"),
            Self::InvalidTripletIndex => formatter.write_str("invalid triplet index"),
            Self::AlertLevel { level } => write!(formatter, "invalid alert level {level}"),
            Self::Policy(error) => write!(formatter, "{error}"),
            Self::Overflow => write!(formatter, "an amount or a fee does not fit 128 bits"),
            Self::NoOwnerKey => write!(formatter, "the signing mode needs the owner's key"),
            Self::InvalidApproval => {
                write!(formatter, "invalid guardian approval for this transaction")
            }
            Self::NoGuardianKey => write!(formatter, "the signing mode needs the guardian's key"),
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
/// signing account at `own_address`.
///
/// # Errors
///
/// An [`ActionError`] for the first field that gives no valid body.
pub fn tx_body(own_address: Address, request: &ActionRequest) -> Result<TxBody, ActionError> {
    let sender = match &request.sender {
        Some(text) => parse_address(text).map_err(ActionError::Sender)?,
        None if request.signing_mode == SigningMode::Guardian => {
            return Err(ActionError::RecoveryWithoutSender);
        }
        None => own_address,
    };
    let metadata = request
        .metadata
        .as_deref()
        .map(|text| parse_digest(text).map(|digest| Metadata(digest.0)))
        .transpose()
        .map_err(ActionError::Metadata)?;
    Ok(TxBody {
        version: TransactionVersion::V1,
        sender,
        nonce: Nonce(request.nonce),
        price: GasPrice(amount_field("price", &request.price)?),
        priority: GasPrice(amount_field("priority", &request.priority)?),
        action: action(sender, &request.action)?,
        metadata,
    })
}

fn action(sender: Address, request: &ActionKindRequest) -> Result<Action, ActionError> {
    let row = |index| TripletIndex::new(index).ok_or(ActionError::InvalidTripletIndex);
    Ok(match request {
        ActionKindRequest::Transfers {
            triplet_index,
            transfers,
            allow_zero_amounts,
            allow_self_transfer,
        } => {
            let index = row(*triplet_index)?;
            let payments = transfer_list(transfers, *allow_zero_amounts)?;
            match check_recipients(sender, &payments) {
                Ok(()) => {}
                Err(TxBodyError::SelfTransfer) if *allow_self_transfer => {}
                Err(error) => return Err(ActionError::Recipients(error)),
            }
            Action::Transfer {
                triplet_index: index,
                transfers: payments,
            }
        }
        ActionKindRequest::ChangePolicy {
            triplet_index,
            proposed_policy,
        } => Action::ChangePolicy {
            triplet_index: row(*triplet_index)?,
            proposed_policy: policy_from_view(proposed_policy).map_err(ActionError::Policy)?,
        },
        ActionKindRequest::Alert { level } => {
            let invalid = ActionError::AlertLevel { level: *level };
            let value = decode_exact::<Delay>(&[*level]).map_err(|_| invalid.clone())?;
            if !value.is_alert_level() {
                return Err(invalid);
            }
            Action::Alert { level: value }
        }
    })
}

fn transfer_list(
    lines: &[TransferLine],
    allow_zero_amounts: bool,
) -> Result<Transfers, ActionError> {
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
    /// The sender's policy in force (`spq_getAccount`'s `policy_state.in_force`). Absent, the
    /// signing account defaults to its initial single-key policy.
    #[serde(default)]
    pub policy: Option<PolicyView>,
    /// The recipients with no account record yet; every other one has a record.
    #[serde(default)]
    pub new_recipients: Vec<String>,
    /// Whether the transfers wait, and pay for their row of the queue: the account's transfer
    /// delay, or an active alert of one of its watchtowers, is above zero. Absent: whether the
    /// sender's policy has a transfer delay, which leaves out the alerts, which only the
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
    /// The gas the node charges in the state the context describes ([`action_gas`]).
    pub gas: u64,
    /// The least gas any state charges ([`action_least_gas`]).
    pub least_gas: u64,
    /// `ledger_core`'s bound on the gas in any state, at the number of signatures the signer
    /// set counts ([`action_max_gas`]).
    pub max_gas: u64,
    /// The sum of the amounts; "0" for an action that is not one of transfers.
    pub total_amount: String,
    /// Admission checks gas times price, plus any amount paid immediately.
    pub max_fee: String,
    /// The fee in a block at the given base price; `None` when the price is below it, since
    /// such a block cannot include the transaction.
    pub fee_at_base_price: Option<String>,
    /// The part of that fee that is burned: gas times the base price.
    pub burned_at_base_price: Option<String>,
    /// The part of that fee that goes to the block's producer.
    pub tip_at_base_price: Option<String>,
    /// Balance after the maximum fee and immediate payments. Delayed amounts
    /// stay available until release. None means admission would fail on balance.
    pub balance_after: Option<String>,
}

/// The cost of sending `body` in the state `context` describes, where the sender's
/// policy defaults to the initial policy only for the signing account.
///
/// # Errors
///
/// [`ActionError::Policy`] for a malformed policy in the context,
/// [`ActionError::NoSenderPolicy`] for a sender other than `own_address`
/// and a context without its policy, [`ActionError::TooManyNewRecipients`] for more new
/// recipients than a body holds transfers,
/// [`ActionError::Amount`] or [`ActionError::NewRecipient`] for a malformed field
/// of the context, and [`ActionError::Overflow`] when the most the fee can be, or its sum
/// with the amounts, does not fit a `u128`.
pub fn preview_action(
    own_address: Address,
    body: &TxBody,
    signing_mode: SigningMode,
    context: &PreviewContext,
) -> Result<ActionPreview, ActionError> {
    let policy = context
        .policy
        .as_ref()
        .map(policy_from_view)
        .transpose()
        .map_err(ActionError::Policy)?;
    if body.sender != own_address && policy.is_none() {
        return Err(ActionError::NoSenderPolicy);
    }
    let active = policy
        .as_ref()
        .map_or(PolicyRef::Initial, PolicyRef::Stored);
    // The demo signs with one key per participating role. Price exactly those signatures.
    let signatures = RoleLists::from_single_signers(
        (signing_mode != SigningMode::Guardian).then_some(()),
        (signing_mode != SigningMode::Owner).then_some(()),
    );
    let num_signatures = num_required_signatures(&signatures);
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
    let waits = match &body.action {
        Action::Transfer {
            triplet_index: index,
            ..
        } => context.waits.unwrap_or_else(|| {
            active
                .transfer_triplets()
                .get(usize::from(index.get()))
                .is_some_and(|row| row.delay() != Delay::Zero)
        }),
        _ => false,
    };
    let effect = match &body.action {
        Action::Transfer { transfers, .. } if waits => {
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
        Action::Transfer { transfers, .. } => GasEffect::pays(transfers, record_exists),
        Action::ChangePolicy {
            proposed_policy: policy,
            ..
        } => GasEffect::writes(policy),
        Action::Alert { .. } => GasEffect::NOTHING,
    };
    let gas = action_gas(body, num_signatures, effect);
    let base_price = GasPrice(amount_field("base price", &context.base_price)?);
    let balance = amount_field("balance", &context.balance)?;
    let most_fee = max_fee(gas, body.price).ok_or(ActionError::Overflow)?;
    let amount = match &body.action {
        Action::Transfer { transfers, .. } => {
            total_amount(transfers.as_slice()).ok_or(ActionError::Overflow)?
        }
        _ => Amount(0),
    };
    let due_now = if waits { Amount(0) } else { amount };
    let remaining = match balance_after(Amount(balance), due_now, most_fee) {
        Ok(left) => Some(left.to_string()),
        Err(BalanceError::NotCovered) => None,
        Err(BalanceError::Overflow) => return Err(ActionError::Overflow),
    };
    let fee_at_base = fee_in_block(gas, body.price, body.priority, base_price);
    // A fee in the block is `gas` times the base price and the priority fee per gas, so the
    // burned part fits whenever the fee does, and the tip is what is left of it.
    let burned = fee_at_base.map(|_| {
        gas.checked_mul(base_price)
            .expect("gas times the base price is at most the fee in the block, which fits")
    });
    let tip = fee_at_base.zip(burned).map(|(fee, burned)| {
        fee.checked_sub(burned)
            .expect("the fee in the block is at least gas times the base price")
    });
    Ok(ActionPreview {
        waits,
        body_bytes: body.encoded_len(),
        gas: gas.0,
        least_gas: action_least_gas(body).0,
        max_gas: action_max_gas(body, num_signatures).0,
        total_amount: amount.to_string(),
        max_fee: most_fee.to_string(),
        fee_at_base_price: fee_at_base.map(|fee| fee.to_string()),
        burned_at_base_price: burned.map(|burned| burned.to_string()),
        tip_at_base_price: tip.map(|tip| tip.to_string()),
        // A balance that does not cover the action is an answer, shown as no balance after it.
        balance_after: remaining,
    })
}

/// A signed transaction, ready for `spq_submitTransaction`.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SignedAction {
    /// The transaction's hash, `0x` hex: the hash of the network's ID and its body, under the transaction hash's tag.
    pub hash: String,
    /// The transaction's canonical encoding, `0x` hex: the body, then the authorization.
    pub raw: String,
    /// Bytes of the encoded body.
    pub body_bytes: usize,
    /// Bytes of the whole encoded transaction.
    pub transaction_bytes: usize,
}

/// Sign with the selected local keys over the network-bound transaction hash.
///
/// # Errors
///
/// The requested key is missing or signing failed.
pub fn sign_action(
    body: TxBody,
    network: NetworkId,
    signing_mode: SigningMode,
    owner_key: Option<&SigningKey>,
    guardian_key: Option<&SigningKey>,
) -> Result<SignedAction, ActionError> {
    let tx_hash = body.tx_hash(network);
    let sender = match signing_mode {
        SigningMode::Guardian => None,
        _ => Some(
            owner_key
                .ok_or(ActionError::NoOwnerKey)?
                .authorize_tx(&tx_hash)?,
        ),
    };
    let guardian = match signing_mode {
        SigningMode::Owner => None,
        _ => Some(
            guardian_key
                .ok_or(ActionError::NoGuardianKey)?
                .authorize_tx(&tx_hash)?,
        ),
    };
    Ok(encode_action(
        Transaction {
            body,
            authorization: RoleLists::from_single_signers(sender, guardian),
        },
        network,
    ))
}

/// Encode the body without either signature for the guardian to review.
pub(crate) fn unsigned_action(body: TxBody, network: NetworkId) -> SignedAction {
    encode_action(
        Transaction {
            body,
            authorization: RoleLists::from_single_signers(None, None),
        },
        network,
    )
}

/// Check the returned signature before using the owner's key. The wallet separately checks
/// that the guardian's current policy authorizes this public key.
pub(crate) fn sign_approved(
    body: TxBody,
    network: NetworkId,
    mode: SigningMode,
    owner: &SigningKey,
    approval: &[u8],
) -> Result<SignedAction, ActionError> {
    let transaction: Transaction =
        decode_exact(approval).map_err(|_| ActionError::InvalidApproval)?;
    let [guardian] = transaction.authorization.guardian() else {
        return Err(ActionError::InvalidApproval);
    };
    let hash = body.tx_hash(network);
    if transaction.body != body
        || !transaction.authorization.sender().is_empty()
        || !guardian.is_valid_signature(&hash)
    {
        return Err(ActionError::InvalidApproval);
    }
    let sender = match mode {
        SigningMode::Both => Some(owner.authorize_tx(&hash)?),
        SigningMode::Guardian => None,
        SigningMode::Owner => return Err(ActionError::InvalidApproval),
    };
    Ok(encode_action(
        Transaction {
            body,
            authorization: RoleLists::from_single_signers(sender, Some(guardian.clone())),
        },
        network,
    ))
}

fn encode_action(transaction: Transaction, network: NetworkId) -> SignedAction {
    let raw = transaction.encode();
    SignedAction {
        hash: to_hex(transaction.body.tx_hash(network).as_bytes()),
        raw: to_hex(&raw),
        body_bytes: transaction.body.encoded_len(),
        transaction_bytes: raw.len(),
    }
}

#[cfg(test)]
#[path = "action_test.rs"]
mod action_test;
