//! The API's errors. A transaction the node refuses is an error with a code of its own, so a
//! wallet acts on the code and never on the words.

use jsonrpsee::types::ErrorObjectOwned;
use jsonrpsee::types::error::INTERNAL_ERROR_CODE;
use ledger_core::{AlertLevel, Amount, SignerSet};
use serde_json::{Value, json};
use starknet_pq_p2p::hash::{Address, TxHash};

use crate::config_result::SignerSetName;
use crate::hex_param::to_hex;
use crate::method_results::TipRef;

/// Why a call failed, beyond JSON-RPC's own errors (a request that does not parse, an unknown
/// method, parameters of the wrong shape).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// The submitted bytes do not decode as a transaction, or not canonically.
    MalformedTransaction { reason: String },
    /// The authorization does not verify under the sender's definition.
    InvalidSignature,
    /// No block can ever include the transaction.
    NeverIncludable,
    /// The transaction's nonce is below the account's, which is `expected_nonce`.
    NonceExpired { expected_nonce: u64 },
    /// The transaction's nonce is above the account's, which is `expected_nonce`: an account
    /// has one live transaction, the one with its next nonce.
    NonceAhead { expected_nonce: u64 },
    /// The transaction's gas at the tip is above the most one transaction may use.
    GasAboveMax,
    /// The sender's balance does not cover the most the transaction can cost.
    BalanceNotCovered,
    /// The pool is full and the transaction pays no more than its lowest-paying one.
    PoolFull,
    /// The account has `pool_tx` in the pool, and this transaction does not raise both price
    /// and priority by the replacement margin. `pool_tx` is read in the turn that refused the
    /// transaction, where the pool holds it.
    MarginNotMet { pool_tx: Option<TxHash> },
    /// The node has no room to keep a transaction that is not the pool's.
    WaitingFull,
    /// The transaction breaks a rule of execution at the tip that has no code of its own, such
    /// as a signer that is not a key of the account. `rule` names it, for a person to read:
    /// its text is not part of the API. A rule that reads the state may pass on a later one;
    /// one that reads only the transaction and the network's parameters never does, so a
    /// client does not retry on this code alone.
    RuleNotMet { rule: String },
    /// A transfer that waits, or a config change, in a block so late that a time it needs
    /// does not fit a `u64`.
    RequestTooLate,
    /// A transfer of an account whose pending config change is not due: `spq_getAccount`
    /// says when it is.
    TransferBlocked,
    /// A config change signed by a weaker signer set than the account's pending change, which
    /// is not due and was signed by `pending_signer_set`.
    ChangeWeakerThanPending { pending_signer_set: SignerSet },
    /// A config change signed by the signer set of the account's pending change, which is not
    /// due, before `spacing_end`: the first block timestamp, in seconds since the Unix epoch,
    /// at which it may replace that one.
    ChangeInsideSpacing { spacing_end: u64 },
    /// The body's `signer_set` is not one its action may have on the sender's account.
    SignerSetNotAllowed { signer_set: SignerSet },
    /// A config change or an alert whose `priority`, the most it gives the producer per unit
    /// of gas, in base units, is above `cap`, the network's cap for its kind, in the same unit.
    PriorityAboveCap { priority: Amount, cap: Amount },
    /// A config names `watchtower`, or an alert was sent by it, and it is not on the network's
    /// whitelist.
    WatchtowerNotOnWhitelist { watchtower: Address },
    /// A config names its own account as its guardian or among its watchtowers.
    ConfigNamesItself,
    /// An alert to `level`, which names no step of the network's table.
    AlertLevelNamesNoStep { level: AlertLevel },
    /// An alert whose step is not above the step of the sender's active alert, at
    /// `active_level`.
    AlertNotAboveActive { active_level: AlertLevel },
    /// An alert whose expiry does not fit a `u64`.
    AlertExpiryOverflow,
    /// A recovery, a config change the guardian signs alone, on an account whose recovery
    /// delay is "never".
    RecoveryOff,
    /// A read pinned with `at`, and the tip is another block.
    TipMoved { tip: TipRef },
    /// The node's service stopped.
    NodeStopped,
    /// The node's state breaks one of its own rules, such as an account's config row that
    /// gives no config in force. `reason` says which, for a person to read.
    BrokenState { reason: String },
}

impl ApiError {
    /// The JSON-RPC error code.
    pub const fn code(&self) -> i32 {
        match self {
            Self::MalformedTransaction { .. } => 1,
            Self::InvalidSignature => 2,
            Self::NeverIncludable => 3,
            Self::NonceExpired { .. } => 4,
            Self::NonceAhead { .. } => 5,
            Self::GasAboveMax => 6,
            Self::BalanceNotCovered => 7,
            Self::PoolFull => 8,
            Self::MarginNotMet { .. } => 9,
            Self::WaitingFull => 10,
            Self::RuleNotMet { .. } => 11,
            // 12 was a refusal that no longer exists. 20 and 21 are not refusals; 30 and on are
            // the refusals of the account design.
            Self::RequestTooLate => 30,
            Self::TransferBlocked => 31,
            Self::ChangeWeakerThanPending { .. } => 32,
            Self::ChangeInsideSpacing { .. } => 33,
            Self::SignerSetNotAllowed { .. } => 34,
            Self::PriorityAboveCap { .. } => 35,
            Self::WatchtowerNotOnWhitelist { .. } => 36,
            Self::ConfigNamesItself => 37,
            Self::AlertLevelNamesNoStep { .. } => 38,
            Self::AlertNotAboveActive { .. } => 39,
            Self::AlertExpiryOverflow => 40,
            Self::RecoveryOff => 41,
            Self::TipMoved { .. } => 20,
            Self::BrokenState { .. } => 21,
            Self::NodeStopped => INTERNAL_ERROR_CODE,
        }
    }

    /// The error's name, which is its JSON-RPC message.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::MalformedTransaction { .. } => "MALFORMED_TRANSACTION",
            Self::InvalidSignature => "INVALID_SIGNATURE",
            Self::NeverIncludable => "NEVER_INCLUDABLE",
            Self::NonceExpired { .. } => "NONCE_EXPIRED",
            Self::NonceAhead { .. } => "NONCE_AHEAD",
            Self::GasAboveMax => "GAS_ABOVE_MAX",
            Self::BalanceNotCovered => "BALANCE_NOT_COVERED",
            Self::PoolFull => "POOL_FULL",
            Self::MarginNotMet { .. } => "MARGIN_NOT_MET",
            Self::WaitingFull => "WAITING_FULL",
            Self::RuleNotMet { .. } => "RULE_NOT_MET",
            Self::RequestTooLate => "REQUEST_TOO_LATE",
            Self::TransferBlocked => "TRANSFER_BLOCKED",
            Self::ChangeWeakerThanPending { .. } => "CHANGE_WEAKER_THAN_PENDING",
            Self::ChangeInsideSpacing { .. } => "CHANGE_INSIDE_SPACING",
            Self::SignerSetNotAllowed { .. } => "SIGNER_SET_NOT_ALLOWED",
            Self::PriorityAboveCap { .. } => "PRIORITY_ABOVE_CAP",
            Self::WatchtowerNotOnWhitelist { .. } => "WATCHTOWER_NOT_ON_WHITELIST",
            Self::ConfigNamesItself => "CONFIG_NAMES_ITSELF",
            Self::AlertLevelNamesNoStep { .. } => "ALERT_LEVEL_NAMES_NO_STEP",
            Self::AlertNotAboveActive { .. } => "ALERT_NOT_ABOVE_ACTIVE",
            Self::AlertExpiryOverflow => "ALERT_EXPIRY_OVERFLOW",
            Self::RecoveryOff => "RECOVERY_OFF",
            Self::TipMoved { .. } => "TIP_MOVED",
            Self::NodeStopped => "NODE_STOPPED",
            Self::BrokenState { .. } => "BROKEN_STATE",
        }
    }

    /// The error's `data`: the fields a client acts on, or `None` for an error without any.
    pub fn data(&self) -> Option<Value> {
        match self {
            Self::MalformedTransaction { reason } | Self::BrokenState { reason } => {
                Some(json!({ "reason": reason }))
            }
            Self::NonceExpired { expected_nonce } | Self::NonceAhead { expected_nonce } => {
                Some(json!({ "expected_nonce": expected_nonce }))
            }
            Self::MarginNotMet { pool_tx } => Some(json!({
                "pool_tx": pool_tx.map(|tx_id| to_hex(tx_id.as_bytes())),
            })),
            Self::RuleNotMet { rule } => Some(json!({ "rule": rule })),
            Self::ChangeWeakerThanPending { pending_signer_set } => Some(json!({
                "pending_signer_set": SignerSetName::from(*pending_signer_set),
            })),
            Self::ChangeInsideSpacing { spacing_end } => {
                Some(json!({ "spacing_end": spacing_end }))
            }
            Self::SignerSetNotAllowed { signer_set } => Some(json!({
                "signer_set": SignerSetName::from(*signer_set),
            })),
            Self::PriorityAboveCap { priority, cap } => Some(json!({
                "priority": priority.to_string(),
                "cap": cap.to_string(),
            })),
            Self::WatchtowerNotOnWhitelist { watchtower } => Some(json!({
                "watchtower": to_hex(watchtower.as_bytes()),
            })),
            Self::AlertLevelNamesNoStep { level } => Some(json!({ "level": level.number() })),
            Self::AlertNotAboveActive { active_level } => {
                Some(json!({ "active_level": active_level.number() }))
            }
            Self::TipMoved { tip } => Some(json!({ "tip": tip })),
            Self::InvalidSignature
            | Self::RequestTooLate
            | Self::TransferBlocked
            | Self::ConfigNamesItself
            | Self::AlertExpiryOverflow
            | Self::RecoveryOff
            | Self::NeverIncludable
            | Self::GasAboveMax
            | Self::BalanceNotCovered
            | Self::PoolFull
            | Self::WaitingFull
            | Self::NodeStopped => None,
        }
    }
}

impl From<ApiError> for ErrorObjectOwned {
    fn from(error: ApiError) -> Self {
        Self::owned(error.code(), error.name(), error.data())
    }
}

#[cfg(test)]
#[path = "api_error_test.rs"]
mod api_error_test;
