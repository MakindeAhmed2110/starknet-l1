//! The account and change proposal share one policy representation.

use ledger_core::{Address, PolicyRef, PublicKey, Triplet, due};
use serde::Serialize;
use starknet_pq_p2p::node::PolicyStateAtHead;

use crate::decimal_u64::DecimalU64;
use crate::hex_param::to_hex;

/// Policy state of an account at the requested head.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PolicyStateResult {
    /// Policy applied at the head.
    pub in_force: PolicyResult,
    /// Proposed replacement, if a change is pending.
    pub pending_change: Option<PendingChangeResult>,
}

impl From<&PolicyStateAtHead> for PolicyStateResult {
    fn from(policy_state: &PolicyStateAtHead) -> Self {
        let active = policy_state
            .active
            .as_ref()
            .map_or(PolicyRef::Initial, PolicyRef::Stored);
        Self {
            in_force: active.into(),
            pending_change: policy_state.pending.as_ref().map(|(change, deadline)| {
                let index = change.triplet_index().get();
                let base = active.change_policy_triplets()[usize::from(index)].delay();
                PendingChangeResult {
                    triplet_index: index,
                    proposed_policy: PolicyRef::Stored(change.proposal()).into(),
                    requested_at: DecimalU64(change.requested_at()),
                    own_due_at: DecimalU64(due(change.requested_at(), base.seconds())),
                    expected_activation_at: DecimalU64(*deadline),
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
    pub proposed_policy: PolicyResult,
    /// Inclusion time in Unix seconds.
    pub requested_at: DecimalU64,
    /// Base deadline in Unix seconds before watcher delays.
    pub own_due_at: DecimalU64,
    /// Expected activation in Unix seconds given the alerts at the head.
    pub expected_activation_at: DecimalU64,
}

/// The initial or changed policy for this account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PolicyResult {
    /// Logical keys in canonical order. `null` means the initial signing key derives the address.
    pub keys: Option<Vec<LogicalKeyResult>>,
    /// Rules indexed by the signed transfer triplet index.
    pub transfer_triplets: Vec<TripletResult>,
    /// Rules indexed by the signed policy change triplet index.
    pub change_policy_triplets: Vec<TripletResult>,
    /// Address of the account that can co-sign, if any.
    pub guardian: Option<Address>,
    /// Ordered addresses whose alerts can delay this account's actions.
    pub watchers: Vec<Address>,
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
            change_policy_triplets: policy
                .change_policy_triplets()
                .iter()
                .map(TripletResult::from)
                .collect(),
            guardian: policy.guardian(),
            watchers: policy.watchers().to_vec(),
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
#[path = "policy_state_result_test.rs"]
mod policy_state_result_test;
