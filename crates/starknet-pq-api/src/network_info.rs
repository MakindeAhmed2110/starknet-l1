//! What `spq_getNetwork` answers: facts about the network and the build that do not change
//! while the process runs, which the process supplies when it starts the API.

use ledger_core::{DelayParams, GasAmount, NetworkId};
use serde::Serialize;

use starknet_pq_p2p::hash::BlockHash;

use crate::decimal_u64::DecimalU64;
use crate::hex_param::serialize_block_hash;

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
    #[serde(serialize_with = "serialize_block_hash")]
    pub genesis_hash: BlockHash,
    /// Enabled signature scheme IDs in strictly increasing wire order, at least one.
    pub schemes: Vec<u8>,
    /// The transaction versions accepted by `spq_submitTransaction`, in strictly increasing order.
    pub tx_versions: &'static [u8],
    /// The interval the network holds between blocks, in seconds.
    pub block_interval_secs: DecimalU64,
    /// How far ahead of a node's clock a block's timestamp may be, in seconds.
    pub max_future_timestamp_secs: DecimalU64,
    /// The accounts a devnet's genesis funds, of all its schemes together, whose keys anyone
    /// can derive; `None` (JSON `null`) on a network that is not a devnet. The schemes take
    /// them in turn: with `k` schemes, index `i` of the scheme at position `j` of `schemes` is
    /// funded when `i * k + j < funded_accounts`. With one scheme, the indices below
    /// `funded_accounts`.
    pub funded_accounts: Option<DecimalU64>,
    /// The commit the node was built from; `None` (JSON `null`) when the build recorded none.
    pub node_commit: Option<&'static str>,
    /// The parameters the rules of delays, alerts and config changes read.
    pub delay_params: DelayParamsInfo,
}

/// The parameters of a network's rules of delays, alerts and config changes
/// (`ledger_core::DelayParams`), as `spq_getNetwork` gives them: what a wallet needs to build a
/// config and an alert the network takes. Times are in seconds; amounts are decimal strings of
/// base units.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayParamsInfo {
    pub max_config_change_tip: String,
    /// The most an alert names as its priority fee per unit of gas, in base units. Inclusive.
    pub max_alert_tip: String,
    /// The most a block's release phase examines, in the weight of the delayed transfers it
    /// reads.
    pub block_release_gas_limit: GasAmount,
}

impl DelayParamsInfo {
    /// `params` as `spq_getNetwork` gives them.
    pub fn new(params: &DelayParams) -> Self {
        let tip_caps = params.tip_caps();
        Self {
            max_config_change_tip: tip_caps.max_config_change_tip.to_string(),
            max_alert_tip: tip_caps.max_alert_tip.to_string(),
            block_release_gas_limit: params.block_release_gas_limit(),
        }
    }
}

#[cfg(test)]
#[path = "network_info_test.rs"]
mod network_info_test;
