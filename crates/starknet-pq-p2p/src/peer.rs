//! What the node remembers about each connected peer, and the transaction requests in flight
//! (design §5.2: `in_flight`, `known_inventory`; §3.5: per-peer sync state).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;

use crate::hash::{BlockHash, Digest};
use crate::recent::RecentSet;
use crate::storage::StoredHeader;
use crate::tx_list_entry::TxListEntry;
use crate::units::{PeerId, ProtocolVersion};
use starknet_pq_pow::aux_pow::AuxPow;
use starknet_pq_pow::work::Work;

/// Who opened the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Inbound,
    Outbound,
}

/// How many peers a node is connected to, by who opened the connection. A peer is counted
/// from the moment its connection is up, before its handshake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerCounts {
    pub num_inbound: usize,
    pub num_outbound: usize,
}

/// A connected peer.
#[derive(Debug)]
pub struct Peer {
    pub ip: IpAddr,
    pub direction: Direction,
    /// Whether the peer wants transaction announcements (a pool peer). Set by its `Handshake`;
    /// `None` until then.
    pub relay_txs: Option<bool>,
    /// The protocol version agreed with the peer.
    pub version: Option<ProtocolVersion>,
    pub claimed_head: Option<BlockHash>,
    /// The total work the peer claimed in its `Handshake`.
    pub claimed_work: Work,
    /// Transaction and block hashes the peer has, or was sent.
    pub known_inventory: RecentSet<Digest>,
    /// A `GetHeaders` awaits its reply.
    pub headers_in_flight: bool,
    /// Seconds since the Unix epoch by which the `GetHeaders` in flight must be answered.
    /// Read only while `headers_in_flight`.
    pub headers_deadline: u64,
    /// The next headers page waits for pending blocks from this peer to drain (design §3.8).
    pub headers_paused: bool,
    /// The last `Headers` reply was shorter than the maximum: its head is known.
    pub headers_synced: bool,
    /// The most work any header received from this peer represents.
    pub best_header_work: Work,
    /// The last header received from this peer, with its height and work: where a header
    /// sync resumes, and the parent the next page must link to.
    pub last_header: Option<StoredHeader>,
    /// Headers from this peer's header sync, checked for links and proof of work (design §3.5
    /// step 1), whose transaction lists are still to be requested, in chain order (step 4).
    pub header_queue: VecDeque<StoredHeader>,
    /// Headers whose transaction lists were requested with `GetBlockTxHashes`, in chain order.
    pub tx_hashes_in_flight: VecDeque<StoredHeader>,
    /// The AuxPoWs of the headers in `header_queue` and `tx_hashes_in_flight`, by block hash: a
    /// queued header becomes a block with the AuxPoW it came with.
    pub queued_aux_pows: HashMap<BlockHash, AuxPow>,
    /// Seconds since the Unix epoch by which the `GetBlockTxHashes` in flight must be answered.
    /// Read only while `tx_hashes_in_flight` is not empty.
    pub tx_hashes_deadline: u64,
    /// Pending blocks from this peer's sync whose transactions are still to be requested, in
    /// chain order.
    pub sync_queue: VecDeque<BlockHash>,
    /// Blocks from `sync_queue` whose transactions were requested.
    pub sync_in_flight: BTreeSet<BlockHash>,
    /// The `GetHeaders` in flight was asked before the peer's sync ended (design §3.5 step
    /// 4): a reply that continues from the old position and does not link is dropped, with no
    /// fault of the peer's.
    pub excuse_unlinked_headers: bool,
    /// The peer announced a block that hangs from headers the node does not hold while the
    /// node synced an interval (design §8.5): it is synced from once that sync ends, whatever
    /// work its `Handshake` claimed, until a sync by signatures with it starts. An interval it
    /// is asked for does not clear it, since it may decline.
    pub announced_during_interval: bool,
}

impl Peer {
    pub fn new(ip: IpAddr, direction: Direction, inventory_capacity: usize) -> Self {
        Self {
            ip,
            direction,
            relay_txs: None,
            version: None,
            claimed_head: None,
            claimed_work: Work::ZERO,
            known_inventory: RecentSet::new(inventory_capacity),
            headers_in_flight: false,
            headers_deadline: 0,
            headers_paused: false,
            headers_synced: false,
            best_header_work: Work::ZERO,
            last_header: None,
            header_queue: VecDeque::new(),
            tx_hashes_in_flight: VecDeque::new(),
            queued_aux_pows: HashMap::new(),
            tx_hashes_deadline: 0,
            sync_queue: VecDeque::new(),
            sync_in_flight: BTreeSet::new(),
            excuse_unlinked_headers: false,
            announced_during_interval: false,
        }
    }

    /// Whether the peer's `Handshake` was received.
    pub const fn is_handshaken(&self) -> bool {
        self.relay_txs.is_some()
    }

    /// Whether the peer keeps a transaction pool: it gets transaction announcements, and blocks
    /// right after the cheap header checks (design §2.0).
    pub fn is_pool_peer(&self) -> bool {
        self.relay_txs == Some(true)
    }

    /// Whether the peer owes a `Headers` or a `BlockTxHashes` reply whose deadline is `now` or
    /// earlier. A node waits for these replies before it produces blocks again, so a peer must not be
    /// able to withhold one forever.
    pub fn is_sync_reply_overdue(&self, now: u64) -> bool {
        (self.headers_in_flight && self.headers_deadline <= now)
            || (!self.tx_hashes_in_flight.is_empty() && self.tx_hashes_deadline <= now)
    }

    /// Whether a header sync or a block-by-block download from this peer is under way.
    pub fn is_syncing(&self) -> bool {
        self.headers_in_flight
            || self.headers_paused
            || !self.header_queue.is_empty()
            || !self.tx_hashes_in_flight.is_empty()
            || !self.sync_queue.is_empty()
            || !self.sync_in_flight.is_empty()
    }

    /// Drop this peer's queued headers and the transaction requests tied to them.
    pub(crate) fn abandon_header_queue(&mut self) {
        self.header_queue.clear();
        self.tx_hashes_in_flight.clear();
        self.queued_aux_pows.clear();
        self.headers_paused = false;
        self.last_header = None;
    }
}

/// A transaction requested from a peer, with the other announcers to fall back on (design
/// §5.3 E10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InFlightRequest {
    pub asked: PeerId,
    pub fallbacks: VecDeque<PeerId>,
    /// Seconds since the Unix epoch after which the request is considered lost.
    pub deadline: u64,
    /// The copy asked of `asked`: the one signed by this entry's keys, asked with
    /// `GetListedTxs`, or `None` for any copy, asked with `GetTxs` (design §4.5 step 5).
    pub entry: Option<TxListEntry>,
    /// A stored block whose listed copy a local reader needs while it is canonical.
    pub recovery_block: Option<BlockHash>,
    /// The entries `asked` answered without a copy, so that it is not asked for them again.
    /// Emptied when the request moves to a fallback.
    pub declined: Vec<TxListEntry>,
}

impl InFlightRequest {
    pub fn new(asked: PeerId, deadline: u64, entry: Option<TxListEntry>) -> Self {
        Self {
            asked,
            fallbacks: VecDeque::new(),
            deadline,
            entry,
            recovery_block: None,
            declined: Vec::new(),
        }
    }

    /// Adds a fallback source, unless it is the asked peer or already listed.
    pub fn add_fallback(&mut self, peer: PeerId) {
        if peer != self.asked && !self.fallbacks.contains(&peer) {
            self.fallbacks.push_back(peer);
        }
    }

    /// Drops a peer from the fallbacks, e.g. because it disconnected.
    pub fn forget(&mut self, peer: PeerId) {
        self.fallbacks.retain(|fallback| *fallback != peer);
    }
}

#[cfg(test)]
#[path = "peer_test.rs"]
mod peer_test;
