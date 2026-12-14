//! An account's config as `spq_getAccount` shows it: the row the state holds for an account
//! that set a definition, and the config in force at the tip
//! (`docs/agents/ACCOUNT_TX_DESIGN.md`, 3.2 and 3.6).

use ledger_core::{AccountDefinition, DefinitionChange, RecoveryDelay, SignerSet};
use serde::Serialize;
use starknet_pq_p2p::hash::Address;
use starknet_pq_p2p::node::ConfigAtTip;

use crate::hex_param::to_hex;

/// An account's config row at the tip, with the config in force at the tip's timestamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfigResult {
    /// The tip's timestamp, in seconds since the Unix epoch: the time `in_force`,
    /// `pending_change` and `transfers_blocked` are at, which is the time the node judges a
    /// submitted transaction at.
    pub timestamp: u64,
    /// The stored config: the account's config as its last folded change left it. A pending
    /// change that is due is in force without being stored.
    pub stored: DefinitionResult,
    /// The config in force at `timestamp`: the stored config, with the pending change applied
    /// when that change is due.
    pub in_force: DefinitionResult,
    /// How many times the account's delayed transfers were canceled: each config change
    /// cancels them.
    pub cancel_count: u64,
    /// The config change the account requested last, due or not; `null` when it has none.
    /// Its next change request folds it into the stored config if it is due, and replaces it
    /// if not.
    pub pending_change: Option<PendingChangeResult>,
    /// Whether the account's transfers are refused at `timestamp`: they are while its pending
    /// change is not due.
    pub transfers_blocked: bool,
}

impl From<&ConfigAtTip> for ConfigResult {
    fn from(config: &ConfigAtTip) -> Self {
        let not_due = config.in_force.pending_change.is_some();
        let pending_change = config.row.pending_change().map(|slot| {
            let timing = config
                .pending_change_timing
                .expect("a row with a pending change has its timing");
            PendingChangeResult {
                change: DefinitionChangeResult::from(&slot.change),
                signer_set: slot.signer_set.into(),
                requested_at: slot.requested_at,
                own_due_time: timing.own_due_time,
                held_until: timing.alert_hold_end,
                due: !not_due,
            }
        });
        Self {
            timestamp: config.timestamp,
            stored: config.row.stored_definition_for_display().into(),
            in_force: (&config.in_force.definition).into(),
            cancel_count: config.in_force.cancel_count,
            pending_change,
            transfers_blocked: not_due,
        }
    }
}

/// An account definition: the fields of the requirements' field table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DefinitionResult {
    /// The hashes of the keys that sign for the owner, in increasing order.
    pub key_hashes: Vec<String>,
    /// How many of them sign for the owner.
    pub threshold: u8,
    /// How long a transfer waits, and a config change signed by both, in seconds.
    pub transfer_delay_seconds: u64,
    /// How long a config change signed by the owner alone waits, in seconds.
    pub owner_delay_seconds: u64,
    /// How long a config change signed by the guardian alone waits, in seconds; `null` when
    /// the guardian alone changes nothing.
    pub recovery_delay_seconds: Option<u64>,
    /// The watchtowers whose alerts lengthen the account's waits, in increasing order.
    pub watchtowers: Vec<String>,
    /// The guardian's account; `null` for an account without one.
    pub guardian: Option<String>,
}

impl From<&AccountDefinition> for DefinitionResult {
    fn from(definition: &AccountDefinition) -> Self {
        Self {
            key_hashes: definition
                .key_hashes()
                .iter()
                .map(|key_hash| to_hex(key_hash.as_bytes()))
                .collect(),
            threshold: definition.threshold(),
            transfer_delay_seconds: definition.transfer_delay_seconds(),
            owner_delay_seconds: definition.owner_delay_seconds(),
            recovery_delay_seconds: recovery_delay_seconds(definition.recovery_delay()),
            watchtowers: addresses(definition.watchtowers()),
            guardian: definition.guardian().map(|guardian| address(&guardian)),
        }
    }
}

/// The fields a config change sets, each as [`DefinitionResult`] names it. A field the change
/// leaves as it is is absent; `recovery_delay_seconds` or `guardian` present as `null` sets
/// the recovery delay to never or removes the guardian.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DefinitionChangeResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_hashes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_delay_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_delay_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_delay_seconds: Option<Option<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watchtowers: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guardian: Option<Option<String>>,
}

impl From<&DefinitionChange> for DefinitionChangeResult {
    fn from(change: &DefinitionChange) -> Self {
        Self {
            key_hashes: change.key_hashes.as_ref().map(|key_hashes| {
                key_hashes
                    .as_slice()
                    .iter()
                    .map(|key_hash| to_hex(key_hash.as_bytes()))
                    .collect()
            }),
            threshold: change.threshold,
            transfer_delay_seconds: change.transfer_delay_seconds,
            owner_delay_seconds: change.owner_delay_seconds,
            recovery_delay_seconds: change.recovery_delay.map(recovery_delay_seconds),
            watchtowers: change
                .watchtowers
                .as_ref()
                .map(|watchtowers| addresses(watchtowers.as_slice())),
            guardian: change
                .guardian
                .map(|guardian| guardian.as_ref().map(address)),
        }
    }
}

/// The config change an account requested last, seen from the tip's timestamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingChangeResult {
    pub change: DefinitionChangeResult,
    /// Who signed it.
    pub signer_set: SignerSetName,
    /// The timestamp of the block that requested it, in seconds since the Unix epoch.
    pub requested_at: u64,
    /// Its own due time: the first block timestamp at which it is due unless an alert holds
    /// it, from its signer set's delay in the stored config.
    pub own_due_time: u64,
    /// While alerts hold it, the first block timestamp at which none of them is active: an
    /// alert of a watchtower the stored config names, raised before `own_due_time` and active
    /// at the tip's timestamp, holds it. `null` when none holds it. It is not due before the
    /// later of this and `own_due_time`, unless an alert raised later holds it longer.
    pub held_until: Option<u64>,
    /// Whether it is due at the tip's timestamp, and so in force: it has reached
    /// `own_due_time`, and no alert holds it.
    pub due: bool,
}

/// Who signed a config change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignerSetName {
    /// The owner's keys alone.
    Owner,
    /// The owner's keys and the guardian's.
    Both,
    /// The guardian's keys alone.
    Guardian,
}

impl From<SignerSet> for SignerSetName {
    fn from(signer_set: SignerSet) -> Self {
        match signer_set {
            SignerSet::Owner => Self::Owner,
            SignerSet::Both => Self::Both,
            SignerSet::Guardian => Self::Guardian,
        }
    }
}

const fn recovery_delay_seconds(recovery_delay: RecoveryDelay) -> Option<u64> {
    match recovery_delay {
        RecoveryDelay::Never => None,
        RecoveryDelay::After(seconds) => Some(seconds),
    }
}

fn address(address: &Address) -> String {
    to_hex(address.as_bytes())
}

fn addresses(addresses: &[Address]) -> Vec<String> {
    addresses.iter().map(address).collect()
}

#[cfg(test)]
#[path = "config_result_test.rs"]
mod config_result_test;
