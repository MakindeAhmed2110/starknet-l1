//! The account and change proposal share one policy representation.

use ledger_core::{PolicyRef, PublicKey, Triplet, due};
use serde::Serialize;
use starknet_pq_p2p::node::ConfigAtTip;

use crate::hex_param::to_hex;

/// Configuration of an account at the requested tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfigResult {
    /// Policy applied at the tip.
    pub in_force: PolicyResult,
    /// Number of accepted changes that cancel older queued transfers, including pending changes.
    pub cancel_count: u64,
    /// Proposed replacement, if a change is pending.
    pub pending_change: Option<PendingChangeResult>,
}

impl From<&ConfigAtTip> for ConfigResult {
    fn from(config: &ConfigAtTip) -> Self {
        let active = config
            .active
            .as_ref()
            .map_or(PolicyRef::Initial, PolicyRef::Stored);
        Self {
            in_force: active.into(),
            cancel_count: config.cancel_count.0,
            pending_change: config.pending.as_ref().map(|(change, deadline)| {
                let index = change.triplet_index().get();
                let base = active.change_config_triplets()[usize::from(index)].delay();
                PendingChangeResult {
                    triplet_index: index,
                    proposed_config: PolicyRef::Stored(change.proposal()).into(),
                    requested_at: change.requested_at(),
                    own_due_time: due(change.requested_at(), base.seconds()),
                    expected_activation_at: *deadline,
                }
            }),
        }
    }
}

/// A proposed policy awaiting activation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingChangeResult {
    /// Zero-based change row in the active policy.
    pub triplet_index: u8,
    /// Complete replacement policy.
    pub proposed_config: PolicyResult,
    /// Inclusion time in Unix seconds.
    pub requested_at: u64,
    /// Base deadline in Unix seconds before watcher delays.
    pub own_due_time: u64,
    /// Expected activation in Unix seconds given the alerts at the tip.
    pub expected_activation_at: u64,
}

/// The initial or configured rules for this account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PolicyResult {
    /// Logical keys in canonical order. `null` means the initial signing key derives the address.
    pub keys: Option<Vec<LogicalKeyResult>>,
    /// Rules indexed by the signed transfer triplet index.
    pub transfer_triplets: Vec<TripletResult>,
    /// Rules indexed by the signed configuration change triplet index.
    pub change_config_triplets: Vec<TripletResult>,
    /// Hex address of the account that can co-sign, if any.
    pub guardian: Option<String>,
    /// Ordered hex addresses whose alerts can delay this account's actions.
    pub watchers: Vec<String>,
    /// Signatures required to act as a guardian. `null` disables that role.
    pub threshold_as_guardian: Option<u8>,
    /// Signatures required to publish alerts. `null` disables alerts.
    pub threshold_as_watcher: Option<u8>,
}

impl From<PolicyRef<'_>> for PolicyResult {
    fn from(policy: PolicyRef<'_>) -> Self {
        Self {
            keys: match policy {
                PolicyRef::Initial => None,
                PolicyRef::Stored(row) => Some(
                    row.keys()
                        .iter()
                        .map(|key| LogicalKeyResult {
                            slots: key.slots().map(KeyResult::from).collect(),
                        })
                        .collect(),
                ),
            },
            transfer_triplets: policy
                .transfer_triplets()
                .iter()
                .map(TripletResult::from)
                .collect(),
            change_config_triplets: policy
                .change_config_triplets()
                .iter()
                .map(TripletResult::from)
                .collect(),
            guardian: policy.guardian().map(|address| to_hex(address.as_bytes())),
            watchers: policy
                .watchers()
                .iter()
                .map(|address| to_hex(address.as_bytes()))
                .collect(),
            threshold_as_guardian: policy.threshold_as_guardian(),
            threshold_as_watcher: policy.threshold_as_watcher(),
        }
    }
}

/// One authorization rule and its base delay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TripletResult {
    /// Whether the guardian must also authorize this action.
    pub guardian_required: bool,
    /// Number of distinct owner keys required.
    pub owner_threshold: u8,
    /// Explicit one-byte wire tag from `ledger_core::Delay`. For example, 1 means ten minutes.
    pub delay: u8,
}

impl From<&Triplet> for TripletResult {
    fn from(row: &Triplet) -> Self {
        Self {
            guardian_required: row.guardian_required(),
            owner_threshold: row.owner_threshold(),
            delay: row.delay().tag(),
        }
    }
}

/// One key that counts once toward a threshold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogicalKeyResult {
    /// Scheme alternatives in the account's selection order.
    pub slots: Vec<KeyResult>,
}

/// A public key for one signature scheme.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeyResult {
    /// Signature scheme wire tag.
    pub scheme_type: u8,
    /// Hex-encoded public key without the scheme tag.
    pub public_key: String,
}

impl From<&PublicKey> for KeyResult {
    fn from(key: &PublicKey) -> Self {
        Self {
            scheme_type: key.scheme().tag(),
            public_key: to_hex(key.as_bytes()),
        }
    }
}

#[cfg(test)]
#[path = "config_result_test.rs"]
mod config_result_test;
