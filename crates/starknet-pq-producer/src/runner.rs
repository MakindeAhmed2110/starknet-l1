//! One block producer as a process: the service with its peers and the chain watch, with the
//! status that sums them up. The consensus rules and the `NodeConfig` (genesis included) are the
//! caller's. A producer mines nothing: its block candidates go to the miners that ask for them.

use core::fmt;
use std::collections::BTreeSet;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use starknet_pq_authorization_proof::ProofVerifier;
use starknet_pq_net::service::{NodeEvent, NodeHandle, ServiceConfig, ServiceStopped, start};
use starknet_pq_net::transport::NoSessionAuth;
use starknet_pq_net::unix_clock::now_secs;
use starknet_pq_p2p::config::NodeConfig;
use starknet_pq_p2p::hash::{Address, BlockHash};
use starknet_pq_p2p::node::Node;
use starknet_pq_p2p::producer::Template;
use starknet_pq_p2p::rules::ConsensusRules;
use starknet_pq_p2p::storage::{ChainHead, MemoryStorage, Storage};
use starknet_pq_p2p::units::Height;
use tokio::sync::Mutex;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::chain_watch::{ChainBlock, ChainWatch};

/// Where the producer listens and whom it dials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunConfig {
    pub listen: SocketAddr,
    /// Peers to dial; more arrive through them only if discovery is wired, which it is not.
    pub peers: Vec<SocketAddr>,
    /// Peers to dial by `host:port` name. A name is resolved again every few seconds, so a peer
    /// whose address changes (a restarted pod) is found again.
    pub peer_names: Vec<String>,
}

/// How often a peer's name is resolved again.
const RESOLVE_INTERVAL: Duration = Duration::from_secs(5);
/// A warning for a name that does not resolve is repeated every this many attempts.
const RESOLVE_WARN_EVERY: u32 = 12;

/// A launched producer and the tasks around it.
pub struct RunningProducer {
    pub handle: NodeHandle,
    reward_address: Option<Address>,
    chain_watch: Arc<Mutex<ChainWatch>>,
    tasks: Vec<JoinHandle<()>>,
}

impl RunningProducer {
    /// The producer's figures now.
    ///
    /// # Errors
    ///
    /// The service stopped.
    pub async fn status(&self) -> Result<Status, ServiceStopped> {
        let num_peers = self.handle.num_peers().await?;
        let pool_size = self.handle.pool_size().await?;
        let metrics = self.handle.metrics().await?;
        let proven_head = self.handle.proven_head().await?;
        let chain_watch = self.chain_watch.lock().await;
        let head = chain_watch.head();
        Ok(Status {
            height: chain_watch.height(),
            head: head.hash,
            num_peers,
            pool_size,
            own_in_chain: self
                .reward_address
                .map_or(0, |address| chain_watch.blocks_by(address)),
            num_reorgs: chain_watch.num_reorgs(),
            max_reorg_depth: chain_watch.max_reorg_depth(),
            blocks_with_txs: chain_watch.blocks_with_txs(),
            txs_pooled: metrics.txs_pooled,
            proven_height: proven_head.end_height,
        })
    }

    /// The main chain as the producer reported it; held while the guard lives, so keep it short.
    pub async fn chain_watch(&self) -> tokio::sync::MutexGuard<'_, ChainWatch> {
        self.chain_watch.lock().await
    }

    /// Stops the service and everything around it. When it returns, the storage is closed, so
    /// a producer can be launched on the same storage file right away.
    pub async fn shutdown(self) {
        let _ = self.handle.shutdown().await;
        let mut tasks = self.tasks.into_iter();
        // The first task is the service, which owns the node and its storage: they are dropped
        // when it ends, not when it is told to.
        if let Some(service_task) = tasks.next() {
            let _ = service_task.await;
        }
        for task in tasks {
            task.abort();
        }
    }
}

/// The figures of a running producer at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub height: Height,
    pub head: BlockHash,
    pub num_peers: usize,
    /// Transactions in the pool, waiting for a block.
    pub pool_size: usize,
    /// Own blocks on the main chain.
    pub own_in_chain: u64,
    pub num_reorgs: u64,
    pub max_reorg_depth: u64,
    pub blocks_with_txs: u64,
    /// Transactions that entered the pool.
    pub txs_pooled: u64,
    /// The height of the last block of the node's proven chain (design §8.4); genesis while
    /// it has none.
    pub proven_height: Height,
}

impl fmt::Display for Status {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let head = self.head.to_string();
        write!(
            formatter,
            "h={} head={} peers={} pool={} in-chain={} reorgs={} (max depth {}) \
             blocks-with-txs={} txs-pooled={} proven={}",
            self.height,
            &head[..12],
            self.num_peers,
            self.pool_size,
            self.own_in_chain,
            self.num_reorgs,
            self.max_reorg_depth,
            self.blocks_with_txs,
            self.txs_pooled,
            self.proven_height,
        )
    }
}

/// Why a producer could not be launched or stopped early.
#[derive(Debug)]
pub enum RunError {
    /// The listen socket could not be bound, a thread could not be started, or the status
    /// could not be written.
    Io(io::Error),
    /// The producer service stopped on its own.
    Stopped,
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Stopped => write!(formatter, "{ServiceStopped}"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<io::Error> for RunError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ServiceStopped> for RunError {
    fn from(ServiceStopped: ServiceStopped) -> Self {
        Self::Stopped
    }
}

/// [`launch_on_storage`] on a new [`MemoryStorage`] and without a proof verifier: a producer
/// that starts from genesis and keeps nothing when it stops.
///
/// # Errors
///
/// See [`launch_on_storage`].
pub async fn launch<R>(
    config: NodeConfig,
    rules: R,
    run: &RunConfig,
) -> Result<RunningProducer, RunError>
where
    R: ConsensusRules + Clone + Send + 'static,
{
    launch_on_storage(config, MemoryStorage::new(), rules, None, run).await
}

/// Starts the service on `run.listen` with a producer of `config` on `storage`, dials
/// `run.peers`, and starts the chain watch. A `storage` that already holds a chain is continued
/// from its head and state. The node has `proof_verifier` from the start; with `None` it
/// verifies no proofs and syncs by signatures (design §8.5).
///
/// # Errors
///
/// The listen socket could not be bound, or the service stopped before the peers were offered
/// to it.
pub async fn launch_on_storage<S, R>(
    config: NodeConfig,
    storage: S,
    rules: R,
    proof_verifier: Option<Box<dyn ProofVerifier + Send + Sync>>,
    run: &RunConfig,
) -> Result<RunningProducer, RunError>
where
    S: Storage + Send + 'static,
    R: ConsensusRules + Clone + Send + 'static,
{
    let reward_address = config.producer.map(|producer| producer.reward_address);
    let network = config.network;
    let mut node = Node::new(config, storage, rules, now_secs());
    // Before the service starts: a handshake handled without the verifier syncs by signatures.
    if let Some(verifier) = proof_verifier {
        node.set_proof_verifier(verifier);
    }
    // Read before the service starts: where the storage left the chain, nothing synced yet.
    // The watch starts on that chain, so the status is right before the first new block.
    let start_head = node.head();
    let stored_chain = (0..=start_head.height.0)
        .map(|height| {
            let chain = node.chain();
            let hash = chain
                .main_chain_at(Height(height))
                .expect("the main chain has a block at every height up to the head");
            let header = chain
                .get(hash)
                .expect("a main-chain block is stored")
                .header;
            ChainBlock {
                hash,
                reward_address: header.reward_address,
                gas_used: header.gas_used,
                timestamp: header.timestamp,
            }
        })
        .collect();
    let service_config = ServiceConfig::new(network, Some(run.listen));
    let (handle, service_task) = start(node, service_config, NoSessionAuth).await?;
    for peer in &run.peers {
        handle.add_static_peer(*peer).await?;
    }
    let chain_watch = Arc::new(Mutex::new(ChainWatch::from_main_chain(stored_chain)));
    let mut tasks = vec![
        service_task,
        spawn_event_log(handle.clone(), Arc::clone(&chain_watch), reward_address),
    ];
    if !run.peer_names.is_empty() {
        tasks.push(spawn_peer_resolver(handle.clone(), run));
    }
    let listen = handle
        .local_addr()
        .map_or_else(|| "none".to_string(), |addr| addr.to_string());
    match reward_address {
        Some(reward_address) => info!(
            target: "producer::runner",
            %listen,
            network = network.0,
            height = start_head.height.0,
            head = %short(start_head.hash),
            reward_address = %short_address(reward_address),
            "block producer started"
        ),
        None => info!(
            target: "producer::runner",
            %listen,
            network = network.0,
            height = start_head.height.0,
            head = %short(start_head.hash),
            "started without producing blocks"
        ),
    }
    Ok(RunningProducer {
        handle,
        reward_address,
        chain_watch,
        tasks,
    })
}

/// Keeps dialing fixed peers and the last successful addresses of each peer name.
fn spawn_peer_resolver(handle: NodeHandle, run: &RunConfig) -> JoinHandle<()> {
    let names = run.peer_names.clone();
    let fixed_peers = run.peers.clone();
    tokio::spawn(async move {
        let mut resolved = vec![BTreeSet::new(); names.len()];
        let mut failures = vec![0u32; names.len()];
        let mut ticker = tokio::time::interval(RESOLVE_INTERVAL);
        loop {
            ticker.tick().await;
            let mut answers = Vec::with_capacity(names.len());
            for (index, name) in names.iter().enumerate() {
                let now: BTreeSet<SocketAddr> = match tokio::net::lookup_host(name.as_str()).await {
                    Ok(addrs) => addrs.collect(),
                    Err(error) => {
                        failures[index] += 1;
                        if failures[index] == 1
                            || failures[index].is_multiple_of(RESOLVE_WARN_EVERY)
                        {
                            warn!(target: "producer::peers", %name, %error, attempts = failures[index], "peer name not resolved");
                        }
                        answers.push(None);
                        continue;
                    }
                };
                failures[index] = 0;
                for addr in now.difference(&resolved[index]) {
                    info!(target: "producer::peers", %name, %addr, "peer name resolved");
                }
                answers.push(Some(now));
            }
            let changes = refresh_peers(&fixed_peers, &mut resolved, answers);
            for addr in changes.removed {
                if handle.remove_static_peer(addr).await.is_err() {
                    return;
                }
            }
            for addr in changes.added {
                if handle.add_static_peer(addr).await.is_err() {
                    return;
                }
            }
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
struct PeerChanges {
    added: Vec<SocketAddr>,
    removed: Vec<SocketAddr>,
}

/// Retain the last successful addresses for names whose lookup failed.
fn refresh_peers(
    fixed_peers: &[SocketAddr],
    resolved: &mut [BTreeSet<SocketAddr>],
    answers: Vec<Option<BTreeSet<SocketAddr>>>,
) -> PeerChanges {
    let previous = peer_addresses(fixed_peers, resolved);
    for (addresses, answer) in resolved.iter_mut().zip(answers) {
        if let Some(peers) = answer {
            *addresses = peers;
        }
    }
    let current = peer_addresses(fixed_peers, resolved);
    PeerChanges {
        added: current.difference(&previous).copied().collect(),
        removed: previous.difference(&current).copied().collect(),
    }
}

fn peer_addresses(
    fixed_peers: &[SocketAddr],
    resolved: &[BTreeSet<SocketAddr>],
) -> BTreeSet<SocketAddr> {
    fixed_peers
        .iter()
        .chain(resolved.iter().flatten())
        .copied()
        .collect()
}

/// The first 12 hex digits of a hash or an address, as the status line shows a head.
fn short(hash: impl fmt::Display) -> String {
    let mut text = hash.to_string();
    text.truncate(12);
    text
}

/// An address with its two ends, since a devnet reward address differs only at its end.
fn short_address(address: Address) -> String {
    let text = address.to_string();
    format!("{}..{}", &text[..6], &text[text.len() - 6..])
}

/// Logs the producer's events and keeps the chain watch on its head.
///
/// One line per head the producer settles on: a burst of head changes (a sync, a reorg of
/// several blocks) is waited out and logged as one line that counts the blocks. The head the
/// producer started at is in the start line and not logged again: the watch is already on it.
fn spawn_event_log(
    handle: NodeHandle,
    chain_watch: Arc<Mutex<ChainWatch>>,
    reward_address: Option<Address>,
) -> JoinHandle<()> {
    let mut events = handle.subscribe();
    tokio::spawn(async move {
        // Whether the producer had a template to announce at the last template event.
        let mut producing = true;
        // An event taken out of the channel while skipping through a burst of head changes.
        let mut taken = None;
        loop {
            let event = match taken.take() {
                Some(event) => event,
                None => events.recv().await,
            };
            match event {
                Ok(NodeEvent::HeadChanged(mut head)) => {
                    let mut template = None;
                    loop {
                        match events.try_recv() {
                            Ok(NodeEvent::HeadChanged(newer)) => head = newer,
                            // Every head change comes with a template; only the last counts.
                            Ok(NodeEvent::Template(newer)) => template = Some(newer),
                            Ok(other) => {
                                taken = Some(Ok(other));
                                break;
                            }
                            Err(TryRecvError::Lagged(missed)) => {
                                taken = Some(Err(RecvError::Lagged(missed)));
                                break;
                            }
                            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                        }
                    }
                    log_head(&handle, &chain_watch, reward_address, head).await;
                    if let Some(template) = template {
                        log_template(template.as_ref(), &mut producing);
                    }
                }
                Ok(NodeEvent::Template(template)) => {
                    log_template(template.as_ref(), &mut producing);
                }
                Ok(NodeEvent::PeerConnected {
                    peer,
                    addr,
                    direction,
                }) => {
                    let peers = handle.num_peers().await.unwrap_or(0);
                    info!(target: "producer::peers", %peer, %addr, ?direction, peers, "peer connected");
                }
                Ok(NodeEvent::PeerDisconnected { peer, addr }) => {
                    let peers = handle.num_peers().await.unwrap_or(0);
                    info!(target: "producer::peers", %peer, %addr, peers, "peer disconnected");
                }
                Err(RecvError::Lagged(missed)) => {
                    warn!(target: "producer::chain", missed, "event log fell behind")
                }
                Err(RecvError::Closed) => break,
            }
        }
    })
}

/// Moves the chain watch to `head` and logs what the move did: whose block the head is and how
/// many transactions it has, and for a reorg how many blocks left the chain.
#[expect(
    clippy::await_holding_invalid_type,
    reason = "a head move reads headers between its steps, and two moves must not interleave"
)]
async fn log_head(
    handle: &NodeHandle,
    chain_watch: &Mutex<ChainWatch>,
    reward_address: Option<Address>,
    head: ChainHead,
) {
    let switch = chain_watch
        .lock()
        .await
        .head_changed(head, |block_hash| {
            let handle = handle.clone();
            async move { handle.header(block_hash).await.unwrap_or(None) }
        })
        .await;
    let switch = match switch {
        Ok(switch) => switch,
        Err(error) => {
            warn!(target: "producer::chain", %error, "head not followed");
            return;
        }
    };
    if switch.added == 0 && switch.dropped == 0 {
        return;
    }
    let txs = handle
        .num_block_txs(head.hash)
        .await
        .unwrap_or(None)
        .unwrap_or(0);
    let producer = match handle.header(head.hash).await.unwrap_or(None) {
        Some(stored) if Some(stored.header.reward_address) == reward_address => "own".to_string(),
        Some(stored) => short_address(stored.header.reward_address),
        None => "unknown".to_string(),
    };
    let (height, head, added) = (switch.height.0, short(head.hash), switch.added);
    if switch.dropped > 0 {
        info!(
            target: "producer::chain",
            height, %head, dropped = switch.dropped, added, txs, %producer, "reorg"
        );
    } else {
        info!(target: "producer::chain", height, %head, added, txs, %producer, "new head");
    }
}

/// Logs when block production stops for lack of a template (the producer is syncing) and when
/// it starts again, once each; `producing` is the state at the last call.
fn log_template(template: Option<&Template>, producing: &mut bool) {
    match template {
        None if *producing => {
            info!(target: "producer::chain", "block production paused: no template");
        }
        Some(template) if !*producing => {
            info!(target: "producer::chain", height = %template.height, "block production resumed");
        }
        Some(template) => debug!(
            target: "producer::chain",
            height = %template.height,
            txs = template.tx_list.len(),
            "new template"
        ),
        None => {}
    }
    *producing = template.is_some();
}

#[cfg(test)]
#[path = "runner_test.rs"]
mod runner_test;
