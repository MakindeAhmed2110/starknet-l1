//! What `spq_getNetwork` answers: facts about the network and the build that do not change
//! while the process runs, which the process supplies when it starts the API.

use ledger_core::DelayParams;
use serde::Serialize;

use starknet_pq_p2p::hash::BlockHash;

use crate::hex_param::{serialize_block_hash, to_hex};

/// The API's version: its first number changes with the path (`/v0`), the others with what
/// the methods take and return, from the first release on. Until that release the API may
/// change and the version stays 0.1.0.
pub const API_VERSION: &str = "0.1.0";

/// The transaction format a node accepts in `spq_submitTransaction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TxFormat {
    /// `ledger_core::transaction_kinds::Transaction`: an action's body, which names its
    /// version, network and signer set and ends with its optional metadata, with the
    /// authorization of that signer set.
    ActionV1,
}

/// The answer of `spq_getNetwork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NetworkInfo {
    /// [`API_VERSION`].
    pub api_version: &'static str,
    pub network_id: u64,
    /// The hash of the genesis block: with `network_id`, what tells one devnet from another.
    #[serde(serialize_with = "serialize_block_hash")]
    pub genesis_hash: BlockHash,
    /// The names of the signature schemes the network accepts, in tag order, at least one.
    pub schemes: Vec<&'static str>,
    /// The first of `schemes`, for a client that reads one scheme. On a network of several
    /// schemes such a client sees only the accounts of this one.
    pub scheme: &'static str,
    pub tx_format: TxFormat,
    /// The interval the network holds between blocks, in seconds.
    pub block_interval_secs: u64,
    /// How far ahead of a node's clock a block's timestamp may be, in seconds.
    pub max_future_timestamp_secs: u64,
    /// The accounts a devnet's genesis funds, of all its schemes together, whose keys anyone
    /// can derive; `None` (JSON `null`) on a network that is not a devnet. The schemes take
    /// them in turn: with `k` schemes, index `i` of the scheme at position `j` of `schemes` is
    /// funded when `i * k + j < funded_accounts`. With one scheme, the indices below
    /// `funded_accounts`.
    pub funded_accounts: Option<u64>,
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
    /// The shortest transfer delay an account with a guardian may set; one without a guardian
    /// may set any, none included.
    pub min_transfer_delay_seconds: u64,
    /// The longest transfer delay any account may set.
    pub max_transfer_delay_seconds: u64,
    /// The longest owner delay any account may set.
    pub max_owner_delay_seconds: u64,
    /// The longest recovery delay any account may set, besides "never".
    pub max_recovery_delay_seconds: u64,
    /// The grid a due time is rounded up to: a request's time plus a delay above zero, rounded
    /// up to a multiple of this. With no delay the due time is the request's own time, not
    /// rounded.
    pub time_grid_seconds: u64,
    /// How long each alert level delays a follower's transfers, level 1 first: an alert names
    /// one of these levels, 1 to the list's length.
    pub alert_delays_seconds: Vec<u64>,
    /// The accounts whose alerts the network takes, and the only ones a config may name as
    /// watchtowers, in increasing order, `0x` hex.
    pub watchtowers: Vec<String>,
    /// The most a config change names as its priority fee per unit of gas, in base units.
    /// Inclusive.
    pub max_config_change_tip: String,
    /// The most an alert names as its priority fee per unit of gas, in base units. Inclusive.
    pub max_alert_tip: String,
    /// The most a block's release phase examines, in the weight of the delayed transfers it
    /// reads.
    pub block_release_gas_limit: u64,
}

impl DelayParamsInfo {
    /// `params` as `spq_getNetwork` gives them.
    pub fn new(params: &DelayParams) -> Self {
        let bounds = params.delay_bounds();
        let tip_caps = params.tip_caps();
        Self {
            min_transfer_delay_seconds: bounds.min_transfer_delay_seconds(),
            max_transfer_delay_seconds: bounds.max_transfer_delay_seconds(),
            max_owner_delay_seconds: bounds.max_owner_delay_seconds(),
            max_recovery_delay_seconds: bounds.max_recovery_delay_seconds(),
            time_grid_seconds: bounds.time_grid().seconds(),
            alert_delays_seconds: params.alert_delays().steps().to_vec(),
            watchtowers: params
                .watchtower_whitelist()
                .addresses()
                .iter()
                .map(|address| to_hex(address.as_bytes()))
                .collect(),
            max_config_change_tip: tip_caps.max_config_change_tip.to_string(),
            max_alert_tip: tip_caps.max_alert_tip.to_string(),
            block_release_gas_limit: params.block_release_gas_limit(),
        }
    }
}

#[cfg(test)]
#[path = "network_info_test.rs"]
mod network_info_test;
