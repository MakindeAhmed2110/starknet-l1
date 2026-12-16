//! `getnetworkinfo` on the mining port: what build the node is and how many peers it is
//! connected to, in the fields of Bitcoin Core's `getnetworkinfo` that this node can state.
//! Pool software asks it before it takes work from a node, and refuses one with no
//! connections.
//!
//! The answer has `version`, `subversion`, `protocolversion`, `connections`,
//! `connections_in` and `connections_out`, and none of the other fields of Bitcoin Core's
//! answer. This node has no value for `localservices`, `localservicesnames`, `timeoffset`,
//! `networkactive`, `networks`, `relayfee`, `incrementalfee`, `localaddresses` and
//! `warnings`. `localrelay` is not published: the node's own flag says whether it keeps a
//! transaction pool and wants announcements, which is not shown to be what Bitcoin Core's
//! field says.

use core::fmt;

use serde_json::{Value, json};
use starknet_pq_p2p::peer::PeerCounts;
use starknet_pq_p2p::units::ProtocolVersion;

use crate::mining_call::CallError;

/// The call has parameters, and `getnetworkinfo` takes none (Bitcoin Core's
/// `RPC_MISC_ERROR`, which it answers with the method's usage).
const WRONG_PARAMS: i32 = -1;

/// The usage line of `getnetworkinfo`.
pub const GET_NETWORK_INFO_USAGE: &str = "getnetworkinfo";

/// The largest minor or patch number of a build's version: Bitcoin Core's `version` gives
/// each two decimal digits.
pub const MAX_VERSION_PART: u32 = 99;

/// The build of a node, as `getnetworkinfo` states it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeBuild {
    client_version: u32,
    subversion: String,
    protocol_version: ProtocolVersion,
}

impl NodeBuild {
    /// The build named `name` at the version `major.minor.patch`, whose node speaks
    /// `protocol_version` of the peer protocol. Its `version` is
    /// `10000 * major + 100 * minor + patch`, as Bitcoin Core numbers a build, and its
    /// `subversion` `/name:major.minor.patch/`, the form of Bitcoin's user agent (BIP 14).
    ///
    /// # Errors
    ///
    /// [`NodeBuildError::VersionOutOfRange`] for a `minor` or `patch` above
    /// [`MAX_VERSION_PART`], and for a version whose one number,
    /// `10000 * major + 100 * minor + patch`, does not fit 32 bits.
    pub fn new(
        name: &str,
        major: u32,
        minor: u32,
        patch: u32,
        protocol_version: ProtocolVersion,
    ) -> Result<Self, NodeBuildError> {
        let out_of_range = NodeBuildError::VersionOutOfRange {
            major,
            minor,
            patch,
        };
        if minor > MAX_VERSION_PART || patch > MAX_VERSION_PART {
            return Err(out_of_range);
        }
        let client_version = major
            .checked_mul(10_000)
            .and_then(|number| number.checked_add(100 * minor + patch))
            .ok_or(out_of_range)?;
        Ok(Self {
            client_version,
            subversion: format!("/{name}:{major}.{minor}.{patch}/"),
            protocol_version,
        })
    }
}

/// Why a version is no [`NodeBuild`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeBuildError {
    /// The minor or the patch number is above [`MAX_VERSION_PART`], or the major number is
    /// too large for the one number the answer gives the version as.
    VersionOutOfRange { major: u32, minor: u32, patch: u32 },
}

impl fmt::Display for NodeBuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::VersionOutOfRange {
                major,
                minor,
                patch,
            } => write!(
                formatter,
                "the version {major}.{minor}.{patch} is not written as one number: a minor or \
                 patch number is above {MAX_VERSION_PART}, or the major number is too large"
            ),
        }
    }
}

impl std::error::Error for NodeBuildError {}

/// The answer to `getnetworkinfo` with `params` by a node of `build` that has `peer_counts`
/// connections to peers, whether or not their handshake is done, as Bitcoin Core counts its
/// own: `connections_in` those the peers opened, `connections_out` those the node opened,
/// and `connections` the two together.
///
/// # Errors
///
/// -1 with the method's usage for a call with a parameter.
pub fn network_info(
    build: &NodeBuild,
    peer_counts: PeerCounts,
    params: &[Value],
) -> Result<Value, CallError> {
    if !params.is_empty() {
        return Err(CallError::new(WRONG_PARAMS, GET_NETWORK_INFO_USAGE));
    }
    let num_connections = peer_counts
        .num_inbound
        .checked_add(peer_counts.num_outbound)
        .expect("the peers of both directions are held in one map");
    Ok(json!({
        "version": build.client_version,
        "subversion": build.subversion,
        "protocolversion": build.protocol_version.0,
        "connections": num_connections,
        "connections_in": peer_counts.num_inbound,
        "connections_out": peer_counts.num_outbound,
    }))
}

#[cfg(test)]
#[path = "node_build_test.rs"]
mod node_build_test;
