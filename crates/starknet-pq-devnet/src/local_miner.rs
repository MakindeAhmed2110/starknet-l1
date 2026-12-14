//! A miner on a launched process's own mining calls, in that process: the calls are served on a
//! loopback port the operating system picks, without authentication, and a miner that is no
//! node is given that port. It is what a flow or a demo that needs blocks starts beside a
//! producer; a network of processes runs `spq-devnet miner` against a port with credentials.

use core::fmt;
use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::sync::Arc;
use std::time::Duration;

use starknet_pq_api::aux_calls::TargetName;
use starknet_pq_api::mining_credential::MiningAuth;
use starknet_pq_api::mining_server::MiningServer;
use starknet_pq_miner::aux_rpc_endpoint::{AuxRpcEndpoint, EndpointError};
use starknet_pq_p2p::hash::Address;
use tokio::net::TcpListener;

use crate::devnet_producer::DevnetProducer;
use crate::rpc_miner::{RpcMiner, RpcMinerError, RpcMinerStatus};
use crate::rpc_miner_config::{RpcMinerConfig, RpcMinerCredential};

/// Why a [`LocalMiner`] did not start.
#[derive(Debug)]
pub enum LocalMinerError {
    /// The loopback port could not be bound or served.
    Io(io::Error),
    /// The port's address made no URL the miner takes, which no bound loopback address does.
    Endpoint(EndpointError),
    /// The miner did not start.
    Miner(RpcMinerError),
}

impl fmt::Display for LocalMinerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "the mining calls could not be served: {error}"),
            Self::Endpoint(error) => write!(formatter, "the mining calls' address: {error}"),
            Self::Miner(error) => write!(formatter, "the miner did not start: {error}"),
        }
    }
}

impl std::error::Error for LocalMinerError {}

/// A process's mining calls on a loopback port and the miner that mines there. Dropping it
/// stops both; [`Self::shutdown`] also waits for the port to close.
pub struct LocalMiner {
    // Before the server: the miner stops calling a port that still answers.
    miner: RpcMiner,
    mining_server: MiningServer,
}

impl LocalMiner {
    /// Serves the mining calls of `process` on a loopback port to every caller, and starts a
    /// miner on one hashing thread there whose blocks pay `reward_address`. A process that
    /// produces no blocks hands out no work, and the miner then makes none. Must be called on
    /// a tokio runtime.
    ///
    /// # Errors
    ///
    /// See [`LocalMinerError`]. Nothing is left running.
    pub async fn launch(
        process: &DevnetProducer,
        reward_address: Address,
    ) -> Result<Self, LocalMinerError> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(LocalMinerError::Io)?;
        let mining_server = process
            // The process's own miner is this port's one caller: its counts are not exposed.
            .serve_mining(
                listener,
                MiningAuth::Off,
                TargetName::default(),
                Arc::default(),
            )
            .map_err(LocalMinerError::Io)?;
        let url = format!("http://{}/", mining_server.local_addr());
        let endpoint = match AuxRpcEndpoint::from_url(&url) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                mining_server.stop().await;
                return Err(LocalMinerError::Endpoint(error));
            }
        };
        let miner = RpcMiner::launch(RpcMinerConfig {
            endpoint,
            credential: RpcMinerCredential::None,
            reward_address,
            num_threads: Some(NonZeroU16::MIN),
            metrics_listen: None,
            // Of the miner's own process, which this is not: nothing here reads them.
            status_interval: Duration::from_secs(1),
            run_for: None,
            verbose: false,
        });
        match miner {
            Ok(miner) => Ok(Self {
                miner,
                mining_server,
            }),
            Err(error) => {
                mining_server.stop().await;
                Err(LocalMinerError::Miner(error))
            }
        }
    }

    /// Where the mining calls are served.
    pub fn mining_addr(&self) -> SocketAddr {
        self.mining_server.local_addr()
    }

    /// The miner's figures at this moment.
    pub fn status(&self) -> RpcMinerStatus {
        self.miner.status()
    }

    /// Stops the miner, then the port, and waits for the port to close.
    pub async fn shutdown(self) {
        drop(self.miner);
        self.mining_server.stop().await;
    }
}

#[cfg(test)]
#[path = "local_miner_test.rs"]
mod local_miner_test;
