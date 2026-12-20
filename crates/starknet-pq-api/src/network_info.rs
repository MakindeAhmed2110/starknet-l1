//! What `spq_getNetwork` answers: facts about the network and the build that do not change
//! while the process runs, which the process supplies when it starts the API.

use serde::Serialize;
use starknet_pq_ledger_core::{DelayParams, GasAmount, GasPrice, NetworkId, SignatureScheme};

use starknet_pq_p2p::hash::BlockHash;

use crate::decimal_u64::DecimalU64;

/// The API's version: its first number changes with the path (`/v0`), the others with what
/// the methods take and return, from the first release on. Until that release the API may
/// change and the version stays 0.1.0.
pub const API_VERSION: &str = "0.1.0";

/// The answer of `spq_getNetwork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NetworkInfo {
    /// [`API_VERSION`].
    pub api_version: &'static str,
    pub network_id: NetworkId,
    /// The hash of the genesis block: with `network_id`, what tells one devnet from another.
    pub genesis_hash: BlockHash,
    /// Enabled signature schemes in strictly increasing wire order, at least one.
    pub schemes: Vec<SignatureScheme>,
    /// The transaction versions accepted by `spq_submitTransaction`, in strictly increasing order.
    pub tx_versions: &'static [u8],
    /// Target interval between blocks in seconds.
    pub block_interval_seconds: DecimalU64,
    /// How far ahead of a node's clock a block's timestamp may be, in seconds.
    pub max_future_timestamp_seconds: DecimalU64,
    /// The accounts a devnet's genesis funds, of all its schemes together, whose keys anyone
    /// can derive; `None` (JSON `null`) on a network that is not a devnet. The schemes take
    /// them in turn: with `k` schemes, index `i` of the scheme at position `j` of `schemes` is
    /// funded when `i * k + j < funded_accounts`. With one scheme, the indices below
    /// `funded_accounts`.
    pub funded_accounts: Option<DecimalU64>,
    /// The commit the node was built from; `None` (JSON `null`) when the build recorded none.
    pub node_commit: Option<&'static str>,
    /// Fee and release limits for account actions.
    pub delay_params: DelayParamsInfo,
}

/// The network's priority fee caps and per-block release gas budget.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayParamsInfo {
    /// Maximum priority fee per unit of gas for a policy change.
    pub max_policy_change_tip: GasPrice,
    /// Maximum priority fee per unit of gas for an alert.
    pub max_alert_tip: GasPrice,
    /// Gas budget for processing delayed transfers in one block.
    pub block_release_gas_limit: GasAmount,
}

impl DelayParamsInfo {
    /// `params` as `spq_getNetwork` gives them.
    pub fn new(params: &DelayParams) -> Self {
        let tip_caps = params.tip_caps();
        Self {
            max_policy_change_tip: tip_caps.max_policy_change_tip,
            max_alert_tip: tip_caps.max_alert_tip,
            block_release_gas_limit: params.block_release_gas_limit(),
        }
    }
}

#[cfg(test)]
#[path = "network_info_test.rs"]
mod network_info_test;
