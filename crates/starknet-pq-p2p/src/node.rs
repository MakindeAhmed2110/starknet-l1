//! The node: what it does with each message (design §2, §4), the storage events (§5.3), header
//! sync (§3) and block production (§6), as a state machine without I/O.
//!
//! The transport feeds [`Node`] events and carries out the [`Action`]s it emits. Time is passed
//! in as seconds since the Unix epoch, so the machine is deterministic and testable.
//!
//! This file holds the node's types, its entry points and its peers. The rest of `impl Node` is
//! split by what it handles: `tx_relay` and `tx_admission` for transactions, `block_relay`,
//! `fork_choice` and `header_sync` for blocks, `production` for templates and candidates, and
//! `fast_sync` and `interval_sync` for proven ranges.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;

use ledger_core::{ConfigInForce, ConfigRowError, MAX_BLOCK_TIMESTAMP, PendingChangeTiming};

use crate::authorization_record::RecordSigners;
use crate::block::BlockHeader;
use crate::candidate_book::CandidateBook;
use crate::chain::ChainIndex;
use crate::config::NodeConfig;
use crate::executor::Executor;
use crate::hash::{Address, AuthorizationDigest, BlockHash, Digest, TxHash};
use crate::message::{
    Channel, Handshake, MAX_TX_IDS_PER_ANNOUNCE, MAX_TX_IDS_PER_REQUEST, Message,
};
use crate::peer::{Direction, InFlightRequest, Peer, PeerCounts};
use crate::pending::{BlockOrigin, PendingBlocks};
use crate::pool::TxPool;
use crate::producer::{BuiltBlock, SharedTemplate, Template};
use crate::proof_check::ProofCheckId;
use crate::recent::RecentSet;
use crate::rules::ConsensusRules;
use crate::storage::{
    AccountConfig, AccountRecord, AlertLevel, BlockStatus, ChainTip, StateRow, Storage,
    StoredHeader, WriteOp,
};
use crate::transaction::{
    Action as TxAction, ActionBody, Amount, Nonce, Transaction, have_positive_amounts,
};
use crate::transfer_status::{
    self, DelayedStatus, DelayedStatusError, TransferEffect, TransferStatusEntry,
};
use crate::tx_execution::TxFailure;
use crate::tx_placement::TxPlacement;
use crate::units::{Height, NetworkId, PeerId, ProtocolVersion};
use crate::waiting::Waiting;
use starknet_pq_authorization_proof::ProofVerifier;
use starknet_pq_authorization_proof::{ProofBytes, ProofOutput};
use starknet_pq_pow::aux_pow::AuxPowError;
use starknet_pq_pow::submitted_aux_pow::SubmittedAuxPowError;
use starknet_pq_pow::work::Work;

mod block_relay;
mod fork_choice;
mod header_sync;
mod production;
mod tx_admission;
mod tx_relay;

#[path = "fast_sync.rs"]
pub(crate) mod fast_sync;
#[path = "interval_sync.rs"]
mod interval_sync;

pub use interval_sync::MAX_INTERVAL_BLOCKS;
use interval_sync::{IntervalAttempts, IntervalSync};

pub use fast_sync::{
    ExtendProvenChainError, PROOF_REQUEST_TIMEOUT_SECS, PROVEN_RANGES_ASK_INTERVAL_SECS, ProvenTip,
};
use fast_sync::{Extension, ListingOrigin, ProvenRangesRequest};

/// Heights below `tip - FIRST_SEEN_RETENTION` leave `first_seen_at_height` (design §5.2:
/// "heights near the tip").
const FIRST_SEEN_RETENTION: u64 = 64;

/// An account's config as the node shows it at its tip ([`Node::account_config`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigAtTip {
    /// The account's config row: the stored config, the cancel count, and the change in its
    /// slot, due or not.
    pub row: AccountConfig,
    /// The tip's timestamp, in seconds since the Unix epoch: the time `in_force` is at.
    pub timestamp: u64,
    /// The config in force at `timestamp`. Its pending change is the row's when that change is
    /// not due then, and such a change blocks the account's transfers.
    pub in_force: ConfigInForce,
    /// When the row's pending change is due, seen from `timestamp`; `None` for an empty slot.
    pub pending_change_timing: Option<PendingChangeTiming>,
}

impl ConfigAtTip {
    /// A read of an address with no stored row. This creates no state.
    pub fn initial(address: Address, timestamp: u64) -> Self {
        let in_force = ConfigInForce::initial(address);
        Self {
            row: AccountConfig::new(in_force.definition.clone()),
            timestamp,
            in_force,
            pending_change_timing: None,
        }
    }
}

/// Why the node closed a connection (design §4.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisconnectReason {
    WrongNetwork {
        theirs: NetworkId,
    },
    NoCommonVersion {
        theirs: ProtocolVersion,
    },
    MessageBeforeHandshake,
    DuplicateHandshake,
    /// The peer's IP is banned.
    Banned,
    /// A header failing its target.
    InvalidProofOfWork,
    /// A header carrying a target other than the one the difficulty rule prescribes.
    WrongTarget,
    /// A header carrying a base price other than the one computed from its parent.
    WrongBasePrice,
    /// A header whose timestamp is not after its parent's.
    TimestampNotAfterParent,
    /// A header whose timestamp is above `MAX_BLOCK_TIMESTAMP`.
    TimestampPastBound,
    /// The announced transaction list does not match the header's commitment.
    CommitmentMismatch,
    /// A transaction ID twice in a block's list.
    DuplicateTxId,
    /// More transactions than `max_txs_per_block`.
    TooManyTxs {
        count: usize,
    },
    /// A transaction no block can ever include (design §4.4 step 2): a signature scheme the
    /// network does not accept, a new definition, or an amount that is not positive.
    NeverIncludableTx,
    /// No locator entry on our chain, genesis included: another network (design §3.3).
    UnknownLocator,
    /// No `Headers` or `BlockTxIds` reply within `request_timeout_secs` of the request
    /// (design §3.7).
    SyncRequestTimedOut,
    /// A `ProvenRanges` reply the node asked for that does not hold: its ranges, records or
    /// proof are not those of the node's own blocks (design §8.5 step 6).
    InvalidProvenRanges(ExtendProvenChainError),
    /// A `Headers` reply whose first header has an unknown parent or whose headers do not
    /// chain (design §3.5 step 1).
    HeadersNotLinked,
    /// The peer's header chain ended with less work than its `Handshake` claimed (design
    /// §3.8, testnet candidate).
    WorkClaimUnmet {
        claimed: Work,
        best: Work,
    },
}

/// What the transport must do (design §2: what a node sends; §4.8: penalties; §6.5: block production).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Send {
        peer: PeerId,
        message: Message,
    },
    /// Close the connection; the node forgot the peer already.
    Disconnect {
        peer: PeerId,
        reason: DisconnectReason,
    },
    /// Close the connection and refuse `ip` until `until` (seconds since the Unix epoch).
    Ban {
        peer: PeerId,
        ip: IpAddr,
        until: u64,
    },
    /// The producer's template changed. `None` when block production stops.
    Template(Option<Template>),
    TipChanged(ChainTip),
    /// Call [`Node::delayed_tx_requests_due`] with `batch` once `delay_millis` have passed.
    /// The node's clock counts whole seconds, so the transport keeps this time.
    DelayTxRequests {
        batch: u64,
        delay_millis: u64,
    },
    /// Find out whether `proof` verifies with the public output `output`, under the node's
    /// verifier ([`Node::proof_verifier`]), and tell the node ([`Node::proof_verified`]).
    /// Verifying is the one step of taking a listing that reads nothing of the node, and the
    /// slowest, so the node does not do it while it handles an event (design §8.5).
    VerifyProof {
        check: ProofCheckId,
        proof: ProofBytes,
        output: ProofOutput,
    },
}

/// Counters the design asks for or that tests read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeMetrics {
    /// Signatures checked, whether or not they verified: the work of verifying.
    pub signatures_verified: u64,
    /// Offered transactions whose authorization was judged invalid, whether a peer sent them
    /// or the node's own user submitted them.
    pub invalid_signatures: u64,
    /// Blocks that failed stateless validation.
    pub invalid_blocks: u64,
    /// Blocks that failed state validation, descendants not counted.
    pub state_invalid_blocks: u64,
    pub txs_pooled: u64,
    pub txs_waiting: u64,
    pub txs_refused: u64,
    /// Pool transactions dropped because they failed in a block the node worked out for a
    /// template (`ACCOUNT_TX_DESIGN.md`, 4.5). One that only did not fit the block's gas is
    /// not counted: it stays in the pool.
    pub txs_dropped_in_template: u64,
    /// Tip changes that disconnected at least one block.
    pub reorgs: u64,
    /// Blocks that passed state validation and joined the current chain, a block again each
    /// time it joins.
    pub blocks_connected: u64,
    /// Blocks reverted off the current chain.
    pub blocks_disconnected: u64,
    /// Transactions of the blocks counted in `blocks_connected`.
    pub txs_connected: u64,
    /// Transactions of the blocks counted in `blocks_disconnected`.
    pub txs_disconnected: u64,
    /// Bytes of the transactions held for pending blocks alone, as encoded: a level, not a
    /// count.
    pub held_bytes: u64,
    /// Times fork choice looked at every stored block. It does so only in the first fork
    /// choice after a start: once to begin with, and once more for each block that fails state
    /// validation in it.
    pub stored_block_scans: u64,
    /// Delayed transfers released by the blocks counted in `blocks_connected`.
    pub releases_released: u64,
    /// Delayed transfers those blocks moved to a later release time.
    pub releases_rescheduled: u64,
    /// Delayed transfers those blocks dropped because a config change of the sender canceled
    /// them.
    pub releases_dropped_canceled: u64,
    /// Delayed transfers those blocks dropped because the sender's balance did not cover the
    /// amounts.
    pub releases_dropped_insufficient_funds: u64,
    /// Intervals synced from proofs and written (design §8.5). Each sync of an interval the
    /// node starts is counted once, in this or one of the three counters below.
    pub intervals_committed: u64,
    /// Interval syncs that ended without the interval and by no fault of their peer: it
    /// listed nothing, not in time, or an interval the node does not take (design §8.5,
    /// "Another peer before signatures").
    pub intervals_declined: u64,
    /// Interval syncs that ended with a fault of their peer: one that is still connected is
    /// disconnected (design §8.5).
    pub intervals_faulted: u64,
    /// Interval syncs dropped because their peer left before the interval was fetched.
    pub intervals_abandoned: u64,
}

/// Why a transaction is in neither the pool nor the waiting cache (design §4.4 steps 4 and
/// 5). Never a violation: the peer may be on another tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The nonce is below the account's: used on this chain.
    Expired,
    /// The nonce is above the account's. An account has a single live transaction, the one
    /// with its next nonce; its wallet sends the following one after that one is included.
    NonceAhead,
    BalanceNotCovered,
    /// The pool is full and the transaction would not pay more than its lowest-paying one.
    PoolFull,
    /// The pool holds a transaction of this sender, and this one does not replace it: it is
    /// signed by a weaker signer set, or by the same one without both `price` and `priority`
    /// higher by the replacement margin.
    MarginNotMet,
    /// A verified transaction that is not the pool's had no room left in `waiting`.
    WaitingFull,
    /// Another rule of execution fails it on the tip's state, at the tip's timestamp: the
    /// rule is the failure's. A rule that reads the state may pass on a later one. One that
    /// reads only the body and the network's delay parameters (a priority above the tip cap,
    /// an alert level with no step, a watchtower off the whitelist) never passes.
    RuleNotMet(TxFailure),
}

/// Where a verified transaction ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Valid on the tip's state: a candidate for the next block.
    Pool,
    /// Not in the pool, but may be valid in another block or on another branch.
    Waiting,
    Refused(Refusal),
}

/// Whether a placement refused for a rule counts in `metrics.txs_refused`
/// ([`Node::offer_held_copy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleRefusal {
    /// Counted: the copy placed is the one that arrived.
    Counted,
    /// Not counted: the copy is one the node held, and gives way to another copy.
    GivesWay,
}

/// What became of a transaction handed to the node locally ([`Node::submit_transaction`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    Placed(Placement),
    /// Already in a block of the current chain.
    AlreadyIncluded,
    /// The authorization is not valid under the sender's definition: the key is not the
    /// account's, or the signature does not verify.
    InvalidSignature,
    /// No block can ever include it (design §4.4 step 2).
    NeverIncludable,
}

/// Why a transaction offered to the node went no further than the checks before placement
/// (design §4.4 steps 2 to 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotAdmitted {
    /// No block can ever include it (step 2).
    NeverIncludable,
    /// It fails a check on the tip's state or misses the replacement margin (step 4).
    Refused(Refusal),
    /// Its authorization is not valid (step 5).
    InvalidSignature,
}

/// Why a candidate's block whose AuxPoW passed its check was not stored as the tip
/// (`Node::store_own_block`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotStored {
    /// A transaction of the candidate is no longer held anywhere.
    TransactionGone,
    /// The block did not join the chain: its state validation failed.
    NotConnected,
}

/// Why a proof of work submitted for a candidate of a reward address made no block
/// ([`Node::aux_proof_submitted`], design §6.8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuxProofRefusal {
    /// The node is syncing: it takes no proof until it produces again.
    Syncing,
    /// The hash is of no candidate this producer holds on the current tip: it never made
    /// one, forgot it at the cap, or dropped it when the tip changed.
    UnknownCandidate,
    /// The bytes are not one proof in the serialization pool software sends.
    Undecodable(SubmittedAuxPowError),
    /// The proof fails the AuxPoW check of design §6.1 for the candidate, or its transaction is
    /// no coinbase an AuxPoW holds ([`AuxPowError::NotACoinbase`]).
    ProofFails(AuxPowError),
    /// The proof passes, and a transaction of the candidate is no longer held anywhere: it
    /// left the pool, by replacement or age, after the candidate was made. The block cannot
    /// be stored.
    TransactionGone,
    /// The proof passes, and the block did not join the chain: its state validation failed,
    /// which a template built from the pool rules out.
    NotConnected,
}

/// The block candidate of a reward address ([`Node::candidate_for`]): what the caller mines,
/// and what it is told about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressCandidate {
    /// The hash of `header`: what a proof of work for the candidate commits to.
    pub block_hash: BlockHash,
    /// The candidate's header: its parent is the tip, its reward address the caller's.
    pub header: BlockHeader,
    /// The height of the candidate's block.
    pub height: Height,
    /// What the block credits the reward address when it is applied (design §6.4): the block
    /// reward and the priority fees of its transactions.
    pub credit: u128,
    /// The hash of the oldest candidate remembered, which this call made the node forget: the
    /// cap on remembered candidates was reached, which no honest use does, so the caller logs
    /// a warning. `None` if nothing was forgotten.
    pub forgotten: Option<BlockHash>,
}

/// Why a reward address gets no candidate ([`Node::candidate_for`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateRefusal {
    /// The node has no block to offer: it is not a producer, is syncing, or block production
    /// is stopped, as while a block on the tip would be stamped further ahead of the clock
    /// than nodes accept.
    NoTemplate,
    /// The block reward and the priority fees of the template's transactions pass
    /// `u128::MAX` together: applying a block of the template would fail (design §4.2).
    IncomeOverflows,
}

/// Why a header does not pass the checks that need its parent ([`Node::check_header`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderRefusal {
    /// A protocol violation: the reason to disconnect the peer that sent the header.
    Violation(DisconnectReason),
    /// The difficulty rule reads an ancestor of the header that this node holds neither stored
    /// nor pending, so the target the header must carry is unknown. Not a fault of the peer's:
    /// the node forgot the ancestor.
    UnknownAncestor,
}

/// The outcome of handling a block (an announcement or a synced header with its
/// transaction list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockOutcome {
    /// Already stored, pending or known invalid.
    Known,
    /// The parent, or an ancestor the difficulty rule reads, is neither stored nor pending.
    UnknownParent,
    /// Failed a check; the peer was disconnected if the check was a protocol violation.
    Rejected,
    /// Stamped too far ahead of the local clock. Not a fault of the block or of the peer: the
    /// block is dropped unmarked, and is accepted when it comes again after its time.
    TooNew,
    /// A synced block that the peer's pending cap has no room for.
    PendingCapReached,
    /// Pending or stored.
    Accepted,
}

/// A block fails one of the stateless rules that read its transactions (design §4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockRuleFailure {
    GasAboveLimit,
    PriceBelowBase,
    NonPositiveAmount,
    MissingTx,
}

/// How far an announced block was relayed (design §2.5 steps 6–7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Relay {
    /// Forwarded to pool peers on arrival: non-pool peers get it once it joins the chain.
    ForwardedToPoolPeers,
    /// Not forwarded on arrival: every peer gets it once it joins the chain.
    NotForwarded,
}

/// Where a transaction offered to the pool comes from.
#[derive(Clone, Copy, Debug)]
struct Offer {
    /// The peer it came from, which is not announced to.
    from: Option<PeerId>,
    /// Whether peers are told if it enters the pool. Not for a transaction that a reorg
    /// returns from a reverted block (propagation is one-shot) or one that was in the pool
    /// already. A transaction held with a reverted block that a peer announces is told like
    /// a new one (design §5.3 E10).
    announce: bool,
    /// Its `first_seen` if it enters the pool, and its `received` if it waits.
    seen: u64,
}

#[derive(Debug)]
struct ProducerState {
    template: Option<Template>,
    /// What the candidates of the last template emitted share, kept while block production is
    /// stopped too.
    last_shared: Option<Arc<SharedTemplate>>,
    /// The last block worked out for a template, kept across a stop of block production: the
    /// same tip, the same selection and a timestamp in the same cell of the time grid need
    /// the same block, and it is not executed again (`ACCOUNT_TX_DESIGN.md`, 4.5). None of
    /// the state is kept.
    built_block: Option<BuiltBlock>,
    /// When the last template was emitted.
    last_rebuild: u64,
    /// The pool changed; rebuild at the next allowed time.
    dirty: bool,
    /// The candidates made for reward addresses on the current tip ([`Node::candidate_for`]),
    /// each a header of a shared template this producer emitted on it.
    candidates: CandidateBook,
    /// Transactions that a later template dropped from the pool, as failing there, while a
    /// candidate of `candidates` lists them: that candidate is still a valid block, stamped
    /// before what made them fail, and a proof of work for it needs their bodies. Only those
    /// some candidate of `candidates` lists are kept, so the book's cap
    /// ([`crate::candidate_book::CandidateCap`]) bounds them: at most the transactions of as
    /// many blocks as the book holds candidates, and none once the book is cleared.
    candidate_txs: HashMap<TxHash, Transaction>,
}

impl ProducerState {
    /// Forgets the transactions of `candidate_txs` that no remembered candidate lists: after
    /// the book forgot a candidate, for its cap or with all the others.
    fn forget_unlisted_candidate_txs(&mut self) {
        if self.candidate_txs.is_empty() {
            return;
        }
        let listed_tx_ids = self.candidates.listed_tx_ids();
        self.candidate_txs
            .retain(|tx_id, _| listed_tx_ids.contains(tx_id));
    }
}

/// The node state machine. `S` is the storage, `R` holds the consensus rules the protocol
/// defers to.
pub struct Node<S, R> {
    config: NodeConfig,
    storage: S,
    rules: R,
    chain: ChainIndex,
    executor: Executor,
    pool: TxPool,
    waiting: Waiting,
    pending: PendingBlocks,
    first_seen_at_height: HashMap<Height, BlockHash>,
    /// Blocks that failed stateless validation (design §5.2).
    invalid_blocks: RecentSet<BlockHash>,
    invalid_signatures: RecentSet<(TxHash, AuthorizationDigest)>,
    /// Announced blocks not yet relayed to everyone (design §2.5 steps 6–7).
    relay: HashMap<BlockHash, Relay>,
    /// Blocks announced to at least one peer, so that a tip reached by sync is announced once
    /// the node is caught up (design §3.6) and never twice.
    announced: RecentSet<BlockHash>,
    in_flight: HashMap<TxHash, InFlightRequest>,
    /// Transactions inbound peers announced that the node may not ask them for yet, with
    /// those announcers, first announcer first (design §2.2 step 3).
    delayed_requests: HashMap<TxHash, Vec<PeerId>>,
    /// The transactions of `delayed_requests` by the [`Action::DelayTxRequests`] that ends
    /// their delay. Each is in one batch.
    delayed_batches: HashMap<u64, Vec<TxHash>>,
    next_delayed_batch: u64,
    peers: HashMap<PeerId, Peer>,
    /// IP → `banned_at` (design §5.1, `bans`).
    bans: HashMap<IpAddr, u64>,
    /// Transactions of blocks disconnected since the last tip change (design §5.2).
    returning: Vec<TxHash>,
    /// Accounts changed by blocks applied or reverted since the last tip change (design §5.2).
    touched: BTreeSet<Address>,
    /// Whether a block was undone since the last tip change: the gas of any pool transaction
    /// may have risen, so the whole pool is checked again (design §5.3 E6).
    undone_since_tip_change: bool,
    producer: Option<ProducerState>,
    /// Whether the tip is known to be the best stored block (design §4.5 step 10). It is
    /// after every fork choice; it is not at a start, since a stop between storing a block and
    /// connecting it leaves a better block behind.
    tip_is_best_stored_block: bool,
    /// Whether the tip was the best stored block when the node started, found by one search
    /// then. It was not if a stop landed between storing a block and connecting it; fork
    /// choice does not read this, and searches in its first run either way.
    tip_was_best_stored_block_at_start: bool,
    metrics: NodeMetrics,
    actions: Vec<Action>,
    /// For each peer, the index in `actions` of the last message queued to its control
    /// connection since the actions were last drained: an announcement or a request of
    /// transactions joins it when it is of the same kind ([`Self::send`]).
    last_control_send: HashMap<PeerId, usize>,
    /// The verifier of the network's proof format (design §8.8); `None` for a node that was
    /// given none, which accepts no proof.
    proof_verifier: Option<Arc<dyn ProofVerifier + Send + Sync>>,
    /// Where the node's proven chain ends (design §8.4).
    proven_tip: ProvenTip,
    /// How many times `proven_tip` was set since the node started. What the node derived of
    /// a listing while this had one value holds only while it still has it: the listing was
    /// folded onto the proven chain as it was then.
    num_proven_tip_changes: u64,
    /// How many proofs the node asked to have verified since it started: the next one's name.
    num_proof_checks: u64,
    /// The listings over blocks the node holds whose proofs are being verified, each with
    /// who gave it (design §8.5): at most one from a peer, since the node asks for no ranges
    /// while one waits here.
    extensions_awaiting_verdict: HashMap<ProofCheckId, (Extension, ListingOrigin)>,
    /// The request for proven ranges a peer has not answered yet (design §8.5): one at a
    /// time.
    proven_ranges_request: Option<ProvenRangesRequest>,
    /// When each peer was last asked for proven ranges, in seconds since the Unix epoch.
    proven_ranges_asked_at: HashMap<PeerId, u64>,
    /// When a peer at each address was last asked for proven ranges, for the addresses asked
    /// within the last [`PROVEN_RANGES_ASK_INTERVAL_SECS`]. It outlives the peer, so that one
    /// that reconnects is not asked sooner than one that stayed.
    proven_ranges_asked_at_ip: HashMap<IpAddr, u64>,
    /// The peers that let a request for proven ranges pass its deadline and have not answered
    /// since. None is asked again until its answer comes: a reply names no request, so the
    /// answer to a second request could not be told from the late answer to the first.
    proven_ranges_unanswered: HashSet<PeerId>,
    /// The interval the node is syncing from proofs, if it is (design §8.5): one at a time.
    interval_sync: Option<IntervalSync>,
    /// The syncs of an interval started at the tip, and the peers that declined one there
    /// (design §8.5): the node syncs by signatures only once every peer with more work has
    /// declined, or once it started `MAX_INTERVAL_SYNCS_PER_TIP` of them.
    interval_attempts: IntervalAttempts,
    /// The range end up to which the node has replaced the signatures its proven chain covers
    /// since it started, and its height (design §8.7); genesis at a start.
    replaced_signatures_to: (BlockHash, Height),
}

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    /// Starts a node from `storage`, rebuilding every cache (design §5.3 E9), or writes genesis
    /// and the genesis accounts on an empty storage (design §6.6). `now` is seconds since the
    /// Unix epoch.
    ///
    /// # Panics
    ///
    /// If `config` fails [`NodeConfig::validate`].
    pub fn new(config: NodeConfig, mut storage: S, rules: R, now: u64) -> Self {
        config.validate().expect("invalid node config");
        let chain = match ChainIndex::from_storage(&storage) {
            Some(chain) => chain,
            None => {
                let chain = ChainIndex::new(config.genesis);
                let tip = chain.tip();
                let mut ops = vec![
                    WriteOp::PutBlock {
                        block_hash: tip.hash,
                        stored: StoredHeader {
                            header: config.genesis,
                            height: Height::GENESIS,
                            total_work: tip.total_work,
                            status: BlockStatus::Stored,
                        },
                        aux_pow: None,
                        tx_list: vec![],
                    },
                    WriteOp::ConnectTip { tip },
                ];
                ops.extend(config.genesis_accounts.iter().map(|(address, balance)| {
                    WriteOp::PutStateRow(StateRow::Account(
                        *address,
                        AccountRecord {
                            balance: Amount(*balance),
                            nonce: Nonce(0),
                            alert_level: AlertLevel::None,
                            alert_raised_at: 0,
                        },
                    ))
                }));
                storage.write(ops);
                chain
            }
        };
        let producer = config.producer.map(|producer_config| ProducerState {
            template: None,
            last_shared: None,
            built_block: None,
            last_rebuild: 0,
            dirty: false,
            candidates: CandidateBook::new(producer_config.candidate_cap),
            candidate_txs: HashMap::new(),
        });
        let bans = storage
            .bans()
            .into_iter()
            .filter(|(_, banned_at)| Self::ban_end(&config, *banned_at) > now)
            .collect();
        let proven_tip = ProvenTip::from_storage(&storage, &chain);
        let genesis = (chain.genesis_hash(), Height::GENESIS);
        let start_tip = chain.tip().hash;
        let tip_was_best_stored_block_at_start = chain.best_block(Some(start_tip)) == start_tip;
        let mut node = Self {
            executor: Executor::new(config.account_cache_size),
            pool: TxPool::new(config.pool_limits),
            waiting: Waiting::new(config.waiting_limits),
            invalid_blocks: RecentSet::new(config.invalid_cache_size),
            invalid_signatures: RecentSet::new(config.invalid_cache_size),
            config,
            storage,
            rules,
            chain,
            pending: PendingBlocks::new(),
            first_seen_at_height: HashMap::new(),
            relay: HashMap::new(),
            announced: RecentSet::new(FIRST_SEEN_RETENTION as usize),
            in_flight: HashMap::new(),
            delayed_requests: HashMap::new(),
            delayed_batches: HashMap::new(),
            next_delayed_batch: 0,
            peers: HashMap::new(),
            bans,
            returning: Vec::new(),
            touched: BTreeSet::new(),
            undone_since_tip_change: false,
            producer,
            tip_is_best_stored_block: false,
            tip_was_best_stored_block_at_start,
            metrics: NodeMetrics::default(),
            actions: Vec::new(),
            last_control_send: HashMap::new(),
            proof_verifier: None,
            proven_tip,
            num_proven_tip_changes: 0,
            num_proof_checks: 0,
            extensions_awaiting_verdict: HashMap::new(),
            proven_ranges_request: None,
            proven_ranges_asked_at: HashMap::new(),
            proven_ranges_asked_at_ip: HashMap::new(),
            proven_ranges_unanswered: HashSet::new(),
            interval_sync: None,
            interval_attempts: IntervalAttempts::at(genesis.0),
            replaced_signatures_to: genesis,
        };
        // The pool: its members are checked against the state again; no authorization is
        // verified.
        let mut members = node.storage.pool_members();
        members.sort();
        for (tx_id, first_seen) in members {
            let Some(transaction) = node.storage.tx(tx_id) else {
                node.storage
                    .write(vec![WriteOp::DeletePoolMember { tx_id }]);
                continue;
            };
            // The membership stays until the transaction is placed, so that its rows change in
            // one write whatever the outcome, and a crash in between leaves it a member.
            let placement = node.place(
                transaction,
                Offer {
                    from: None,
                    announce: false,
                    seen: first_seen,
                },
                now,
            );
            // Back in the pool: entering it wrote the membership again. Otherwise (refused, or
            // waiting in memory) the membership goes, and the row with it unless a stored block
            // includes it, so that every row of `txs` stays in the pool or in a stored block
            // (design §5.1). No pending block exists yet.
            if placement != Placement::Pool {
                let mut ops = vec![WriteOp::DeletePoolMember { tx_id }];
                if node.storage.blocks_including(tx_id).is_empty() {
                    ops.push(WriteOp::DeleteTx { tx_id });
                }
                node.storage.write(ops);
            }
        }
        // Nothing to clean up: the transactions held only for pending blocks were in memory,
        // and went with them.
        node.tip_changed(true, now);
        node
    }

    pub const fn config(&self) -> &NodeConfig {
        &self.config
    }

    pub const fn storage(&self) -> &S {
        &self.storage
    }

    /// Gives the storage back, e.g. to restart a node on it (design §5.3 E9).
    pub fn into_storage(self) -> S {
        self.storage
    }

    pub const fn chain(&self) -> &ChainIndex {
        &self.chain
    }

    pub const fn pool(&self) -> &TxPool {
        &self.pool
    }

    pub const fn waiting(&self) -> &Waiting {
        &self.waiting
    }

    pub const fn pending(&self) -> &PendingBlocks {
        &self.pending
    }

    pub fn metrics(&self) -> NodeMetrics {
        NodeMetrics {
            held_bytes: self.pending.held_bytes() as u64,
            ..self.metrics
        }
    }

    pub fn tip(&self) -> ChainTip {
        self.chain.tip()
    }

    /// The account's record at the tip (design §4.2, `view`).
    pub fn account(&self, address: Address) -> AccountRecord {
        self.executor.view(&self.storage, address)
    }

    /// The config row of the account at `address` at the tip, with its config in force at the
    /// tip's timestamp, the time admission judges a transaction at. Without a stored row,
    /// the account has its initial config. For display: a rule reads a config through
    /// [`crate::tx_execution`].
    ///
    /// # Errors
    ///
    /// [`ConfigRowError`] for a row that gives no config in force: the state breaks its own
    /// rule.
    pub fn account_config(&self, address: Address) -> Result<ConfigAtTip, ConfigRowError> {
        let timestamp = self.tip_timestamp();
        let Some(row) = self.storage.account_config(address) else {
            return Ok(ConfigAtTip::initial(address, timestamp));
        };
        let params = &self.config.delay_params;
        let in_force = row.in_force(timestamp, params, |watchtower| self.account(watchtower))?;
        let pending_change_timing =
            row.pending_change_timing_for_display(timestamp, params, |watchtower| {
                self.account(watchtower)
            })?;
        Ok(ConfigAtTip {
            row,
            timestamp,
            in_force,
            pending_change_timing,
        })
    }

    /// Whether the tip is the best block the node stores (design §4.5 step 10), so that its
    /// state is the latest the node can show. It is after every fork choice. After a start it
    /// is too, unless a stop landed between storing a block and connecting it: then it is not
    /// until the first fork choice, which the next stored block starts.
    pub const fn tip_is_best_stored_block(&self) -> bool {
        self.tip_is_best_stored_block || self.tip_was_best_stored_block_at_start
    }

    /// Where the node holds `tx_id`: in a block of the current chain, with its position there;
    /// else in the pool or the waiting cache; else nowhere it can tell.
    pub fn tx_placement(&self, tx_id: TxHash) -> TxPlacement {
        for block_hash in self.storage.blocks_including(tx_id) {
            if !self.chain.is_on_main_chain(block_hash) {
                continue;
            }
            let (Some(stored), Some(tx_list)) = (
                self.chain.get(block_hash),
                self.storage.block_txs(block_hash),
            ) else {
                continue;
            };
            if let Some(position) = tx_list.iter().position(|entry| entry.tx_id == tx_id) {
                return TxPlacement::Included {
                    block_hash,
                    height: stored.height,
                    position,
                };
            }
        }
        if self.pool.contains(tx_id) {
            return TxPlacement::Pool {
                price_below_base: self.pool.eligible_priority_fee(tx_id).is_none(),
            };
        }
        if self.waiting.contains(tx_id) {
            return TxPlacement::Waiting;
        }
        TxPlacement::Unknown
    }

    /// Where the delayed transfer requested by `tx_id` stands at the tip, from its entries in
    /// the status index and its sender's cancel count ([`transfer_status::delayed_status`]):
    /// `None` for a transaction that requested no delayed transfer on the current chain; else
    /// its state, waiting, released or dropped.
    ///
    /// # Errors
    ///
    /// [`DelayedStatusError`] for entries, or a sender's config row, that the node's own
    /// writes should not have left.
    pub fn delayed_status(
        &self,
        tx_id: TxHash,
    ) -> Result<Option<DelayedStatus>, DelayedStatusError> {
        transfer_status::delayed_status(
            self.storage.transfer_status(tx_id),
            |block_hash| {
                self.chain
                    .get(*block_hash)
                    .filter(|_| self.chain.is_on_main_chain(*block_hash))
                    .map(|stored| stored.height.0)
            },
            |sender| {
                self.storage
                    .account_config(sender)
                    .map(|row| row.cancel_count())
            },
        )
    }

    /// What the block `block_hash` of the current chain did with the transfer `tx_id` it
    /// includes, from the status index: [`TransferEffect::Delayed`], with the release time
    /// the request set, when the block holds the transfer's request; else
    /// [`TransferEffect::Paid`]. A later reschedule does not change it: [`Self::delayed_status`]
    /// gives the time at the tip.
    pub fn transfer_effect(&self, tx_id: TxHash, block_hash: BlockHash) -> TransferEffect {
        self.storage
            .transfer_status(tx_id)
            .into_iter()
            .find_map(|(entry_block, entry)| match entry {
                TransferStatusEntry::Requested(request) if entry_block == block_hash => {
                    Some(TransferEffect::Delayed {
                        release_time: request.release_time,
                    })
                }
                TransferStatusEntry::Requested(_) | TransferStatusEntry::Examined(_) => None,
            })
            // The rule, not a substitute: every block of the current chain holds the request
            // of each transfer it queued, so a transfer without one was paid.
            .unwrap_or(TransferEffect::Paid)
    }

    pub fn peer(&self, peer: PeerId) -> Option<&Peer> {
        self.peers.get(&peer)
    }

    pub fn num_peers(&self) -> usize {
        self.peers.len()
    }

    /// The connected peers by who opened the connection; the two counts add up to
    /// [`Self::num_peers`].
    pub fn peer_counts(&self) -> PeerCounts {
        let num_inbound = self
            .peers
            .values()
            .filter(|peer| peer.direction == Direction::Inbound)
            .count();
        PeerCounts {
            num_inbound,
            num_outbound: self
                .peers
                .len()
                .checked_sub(num_inbound)
                .expect("the inbound peers are among the peers counted"),
        }
    }

    /// The current template, if the node is producing blocks.
    pub fn template(&self) -> Option<&Template> {
        self.producer
            .as_ref()
            .and_then(|producer| producer.template.as_ref())
    }

    /// Whether `ip` is banned at `now` (design §4.8).
    pub fn is_banned(&self, ip: IpAddr, now: u64) -> bool {
        self.bans
            .get(&ip)
            .is_some_and(|banned_at| Self::ban_end(&self.config, *banned_at) > now)
    }

    /// The bans that last beyond `now`, sorted by IP, each with the time it ends at, in
    /// seconds since the Unix epoch and exclusive: the IP is banned at every time before it.
    /// After a start these are the bans loaded from storage (design §5.3 E9 step 4), which
    /// whoever dials and accepts connections for the node has to be told, since
    /// [`Action::Ban`] is emitted only when a ban is made.
    pub fn active_bans(&self, now: u64) -> Vec<(IpAddr, u64)> {
        let mut active_bans: Vec<(IpAddr, u64)> = self
            .bans
            .iter()
            .map(|(ip, banned_at)| (*ip, Self::ban_end(&self.config, *banned_at)))
            .filter(|(_, ban_end)| *ban_end > now)
            .collect();
        active_bans.sort();
        active_bans
    }

    /// The first second at which a ban made at `banned_at` no longer holds: the one rule for
    /// when a ban ends, for the bans loaded at a start and for those made since.
    const fn ban_end(config: &NodeConfig, banned_at: u64) -> u64 {
        banned_at.saturating_add(config.ban_duration_secs)
    }

    /// Whether no peer is mid-sync (design §3.7): the node produces blocks only then.
    pub fn is_synced(&self) -> bool {
        self.interval_sync.is_none() && self.peers.values().all(|peer| !peer.is_syncing())
    }

    /// Takes the actions emitted since the last call, in order.
    pub fn drain_actions(&mut self) -> Vec<Action> {
        self.last_control_send.clear();
        std::mem::take(&mut self.actions)
    }

    // Events.

    /// The connection to a new peer is up: send our `Handshake` (design §2.1).
    pub fn peer_connected(&mut self, peer: PeerId, ip: IpAddr, direction: Direction, now: u64) {
        if self.is_banned(ip, now) {
            self.actions.push(Action::Disconnect {
                peer,
                reason: DisconnectReason::Banned,
            });
            return;
        }
        self.peers.insert(
            peer,
            Peer::new(ip, direction, self.config.known_inventory_size),
        );
        let tip = self.chain.tip();
        self.send(
            peer,
            Message::Handshake(Handshake {
                version: self.config.max_version,
                network: self.config.network,
                relay_txs: self.config.relay_txs,
                tip: tip.hash,
                work: tip.total_work,
            }),
        );
    }

    /// The transport lost the peer.
    pub fn peer_disconnected(&mut self, peer: PeerId, now: u64) {
        self.remove_peer(peer, now);
    }

    /// A message arrived from `peer`.
    pub fn handle_message(&mut self, peer: PeerId, message: Message, now: u64) {
        if !self.peers.contains_key(&peer) {
            return;
        }
        if let Message::Handshake(handshake) = message {
            self.on_handshake(peer, handshake, now);
            return;
        }
        if !self.peers[&peer].is_handshaken() {
            self.disconnect(peer, DisconnectReason::MessageBeforeHandshake, now);
            return;
        }
        match message {
            Message::Handshake(_) => unreachable!("handled above"),
            Message::TxAnnounce(tx_ids) => self.on_tx_announce(peer, &tx_ids, now),
            Message::GetTxs(tx_ids) => self.on_get_txs(peer, &tx_ids),
            Message::GetListedTxs(entries) => self.on_get_listed_txs(peer, &entries),
            Message::Txs(reply) => self.on_txs(peer, reply, now),
            Message::BlockAnnounce(block) => {
                self.known(peer, block.hash().0);
                self.on_block(peer, block, BlockOrigin::Announce, now);
            }
            Message::GetHeaders(request) => self.on_get_headers(peer, &request, now),
            Message::Headers(headers) => self.on_headers(peer, headers, now),
            Message::GetBlockTxIds(block_hashes) => self.on_get_block_tx_ids(peer, &block_hashes),
            Message::BlockTxIds(reply) => self.on_block_tx_ids(peer, reply, now),
            Message::GetBodies(tx_ids) => self.on_get_bodies(peer, &tx_ids),
            Message::Bodies(reply) => self.on_bodies(peer, reply, now),
            Message::GetProvenRanges(after) => self.on_get_proven_ranges(peer, after),
            Message::ProvenRanges(reply) => self.on_proven_ranges(peer, reply, now),
        }
        self.forget_past_held_cap(now);
    }

    /// The clock: request timeouts, forgetting pending blocks, the pool's and the waiting
    /// cache's time limits, template refresh.
    pub fn tick(&mut self, now: u64) {
        // A peer that owes a sync reply keeps the node from producing blocks (design §3.7), so it is
        // given up on, in the order of the peer IDs.
        let mut overdue_peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, state)| state.is_sync_reply_overdue(now))
            .map(|(peer, _)| *peer)
            .collect();
        overdue_peers.sort();
        for peer in overdue_peers {
            self.disconnect(peer, DisconnectReason::SyncRequestTimedOut, now);
        }

        let timed_out: Vec<TxHash> = self
            .in_flight
            .iter()
            .filter(|(_, request)| request.deadline <= now)
            .map(|(tx_id, _)| *tx_id)
            .collect();
        for tx_id in timed_out {
            self.retry_from_fallback(tx_id, now);
        }

        let cutoff = now.saturating_sub(
            self.config
                .pending_forget_intervals
                .saturating_mul(self.config.block_interval_secs),
        );
        for block_hash in self.pending.received_before(cutoff) {
            if self.pending.contains(block_hash) {
                self.drop_pending_subtree(block_hash, false, now);
            }
        }
        // After the timeouts above, which may just have given a request up, and after the
        // blocks too old to ask for are gone.
        self.ask_announcers_again(now);

        // A sync can wait with no request in flight: for the peer's backlog to drain, which
        // counts the pending blocks it announced. Those end without an event that names the
        // sync (they are forgotten above, or another peer completes them), so the sync is
        // looked at again here. Whatever it then asks for has a deadline.
        let mut syncing_peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, state)| state.is_syncing())
            .map(|(peer, _)| *peer)
            .collect();
        syncing_peers.sort();
        for peer in syncing_peers {
            self.schedule_sync(peer, now);
        }

        if self.age_out(now) {
            self.template_may_change(now);
        }
        self.interval_sync_tick(now);
        self.proven_ranges_tick(now);
        self.replace_signatures_tick();

        if let Some(producer) = &self.producer
            && let Some(producer_config) = self.config.producer
            && now.saturating_sub(producer.last_rebuild) >= producer_config.rebuild_interval_secs
            && (producer.dirty || producer.template.is_some())
        {
            self.rebuild_template(now, true);
        }
        // Last: aging the pool can move transactions a pending block lists into `held`.
        self.forget_past_held_cap(now);
    }

    // Handshake (design §2.1).

    fn on_handshake(&mut self, peer: PeerId, handshake: Handshake, now: u64) {
        if self.peers[&peer].is_handshaken() {
            self.disconnect(peer, DisconnectReason::DuplicateHandshake, now);
            return;
        }
        if handshake.network != self.config.network {
            self.disconnect(
                peer,
                DisconnectReason::WrongNetwork {
                    theirs: handshake.network,
                },
                now,
            );
            return;
        }
        let agreed = handshake.version.min(self.config.max_version);
        if agreed < self.config.min_version {
            self.disconnect(
                peer,
                DisconnectReason::NoCommonVersion {
                    theirs: handshake.version,
                },
                now,
            );
            return;
        }
        let state = self.peers.get_mut(&peer).expect("checked above");
        state.relay_txs = Some(handshake.relay_txs);
        state.version = Some(agreed);
        state.claimed_tip = Some(handshake.tip);
        state.claimed_work = handshake.work;
        if handshake.work > self.chain.tip().total_work {
            self.start_sync_with(peer, now);
            // Mining stops while a sync is under way (design §3.7).
            self.rebuild_template(now, false);
        }
    }

    // Peers and sending.

    fn send(&mut self, peer: PeerId, message: Message) {
        let hashes: Vec<Digest> = match &message {
            Message::TxAnnounce(tx_ids) => tx_ids.iter().map(|tx_id| tx_id.0).collect(),
            Message::BlockAnnounce(block) => vec![block.hash().0],
            Message::Txs(reply) => reply.txs.iter().map(|tx| tx.tx_hash().0).collect(),
            _ => Vec::new(),
        };
        debug_assert!(
            !matches!(&message, Message::TxAnnounce(tx_ids) if tx_ids.len() > MAX_TX_IDS_PER_ANNOUNCE)
        );
        if let Some(state) = self.peers.get_mut(&peer) {
            for hash in hashes {
                state.known_inventory.insert(hash);
            }
        }
        if message.channel() == Channel::Control {
            // A transaction announcement or request joins the control message queued to the
            // peer just before it, up to the list's limit (design §2, "One message for
            // many IDs"). One event can announce or ask for many transactions one at a time: a
            // reply of a block's transactions puts each in the pool, and a peer that goes away
            // hands each of its requests to a fallback. One message per transaction fills the
            // peer's send queue, and the service drops a peer whose queue is full. Only
            // consecutive messages join, so the order stays as sent.
            if let Some(&index) = self.last_control_send.get(&peer)
                && let Some(Action::Send {
                    message: queued, ..
                }) = self.actions.get_mut(index)
                && append_tx_ids(queued, &message)
            {
                return;
            }
            self.last_control_send.insert(peer, self.actions.len());
        }
        self.actions.push(Action::Send { peer, message });
    }

    /// Records that `peer` has `hash`.
    fn known(&mut self, peer: PeerId, hash: Digest) {
        if let Some(state) = self.peers.get_mut(&peer) {
            state.known_inventory.insert(hash);
        }
    }

    /// Handshaken peers, skipping those known to have `hash`, in id order.
    fn handshaken_peers(&self, except_known: Option<Digest>) -> Vec<PeerId> {
        let mut peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, peer)| peer.is_handshaken())
            .filter(|(_, peer)| {
                except_known.is_none_or(|hash| !peer.known_inventory.contains(&hash))
            })
            .map(|(id, _)| *id)
            .collect();
        peers.sort();
        peers
    }

    /// Pool peers other than `except` not known to have `hash`, in id order.
    fn pool_peers(&self, except: Option<PeerId>, hash: Digest) -> Vec<PeerId> {
        let mut peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(id, peer)| Some(**id) != except && peer.is_pool_peer())
            .filter(|(_, peer)| !peer.known_inventory.contains(&hash))
            .map(|(id, _)| *id)
            .collect();
        peers.sort();
        peers
    }

    /// Handshaken peers without a pool not known to have `hash`, in id order.
    fn non_pool_peers(&self, hash: Digest) -> Vec<PeerId> {
        let mut peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, peer)| {
                peer.is_handshaken()
                    && !peer.is_pool_peer()
                    && !peer.known_inventory.contains(&hash)
            })
            .map(|(id, _)| *id)
            .collect();
        peers.sort();
        peers
    }

    fn disconnect(&mut self, peer: PeerId, reason: DisconnectReason, now: u64) {
        self.remove_peer(peer, now);
        self.actions.push(Action::Disconnect { peer, reason });
    }

    /// Design §4.8, ban: only for an invalid authorization, and the peer that sent it. The
    /// node's policy, not a protocol rule.
    fn ban(&mut self, peer: PeerId, now: u64) {
        let Some(state) = self.peers.get(&peer) else {
            return;
        };
        let ip = state.ip;
        self.bans.insert(ip, now);
        self.storage
            .write(vec![WriteOp::PutBan { ip, banned_at: now }]);
        self.actions.push(Action::Ban {
            peer,
            ip,
            until: Self::ban_end(&self.config, now),
        });
        self.remove_peer(peer, now);
    }

    /// Forgets a peer: its in-flight requests move to their fallbacks.
    fn remove_peer(&mut self, peer: PeerId, now: u64) {
        if self.peers.remove(&peer).is_none() {
            return;
        }
        let mut to_retry = Vec::new();
        for (tx_id, request) in &mut self.in_flight {
            request.forget(peer);
            if request.asked == peer {
                to_retry.push(*tx_id);
            }
        }
        for tx_id in to_retry {
            self.retry_from_fallback(tx_id, now);
        }
        self.forget_proven_ranges_peer(peer);
        self.interval_attempts.forget(peer);
        self.forget_interval_sync_peer(peer, now);
        if self.producer.is_some() && self.is_synced() {
            self.rebuild_template(now, false);
        }
    }
}

/// Appends the IDs or entries of `message` to `queued` when both are transaction
/// announcements, both requests for any copy or both requests for listed copies, and they fit
/// under the kind's limit ([`MAX_TX_IDS_PER_ANNOUNCE`], [`MAX_TX_IDS_PER_REQUEST`]). Returns
/// whether they were appended; `queued` is unchanged otherwise.
fn append_tx_ids(queued: &mut Message, message: &Message) -> bool {
    match (queued, message) {
        (Message::TxAnnounce(queued_ids), Message::TxAnnounce(tx_ids)) => {
            append_within(queued_ids, tx_ids, MAX_TX_IDS_PER_ANNOUNCE)
        }
        (Message::GetTxs(queued_ids), Message::GetTxs(tx_ids)) => {
            append_within(queued_ids, tx_ids, MAX_TX_IDS_PER_REQUEST)
        }
        (Message::GetListedTxs(queued_entries), Message::GetListedTxs(entries)) => {
            append_within(queued_entries, entries, MAX_TX_IDS_PER_REQUEST)
        }
        _ => false,
    }
}

/// Appends `items` to `queued` if the two fit under `limit` together. Returns whether they
/// were appended; `queued` is unchanged otherwise.
fn append_within<T: Clone>(queued: &mut Vec<T>, items: &[T], limit: usize) -> bool {
    if queued.len() + items.len() > limit {
        return false;
    }
    queued.extend_from_slice(items);
    true
}

/// The account a block's application or reversal changes by writing `row`: the address the
/// row is under. `None` for a row of the queue of delayed transfers and for its counter, which
/// are under no address, and which no block a node applies writes yet.
fn touched_address(row: &StateRow) -> Option<Address> {
    match row {
        StateRow::Account(address, _) | StateRow::AccountConfig(address, _) => Some(*address),
        StateRow::DelayedTransfer(..) | StateRow::DelayedSequence(_) => None,
    }
}

/// Timestamps strictly increase along a chain, so the chain's time never goes back and a
/// difficulty period never measures a negative time. None is above [`MAX_BLOCK_TIMESTAMP`],
/// so every time a rule computes from one fits a `u64`.
fn check_timestamp(header: &BlockHeader, parent: &StoredHeader) -> Result<(), HeaderRefusal> {
    if header.timestamp <= parent.header.timestamp {
        return Err(HeaderRefusal::Violation(
            DisconnectReason::TimestampNotAfterParent,
        ));
    }
    if header.timestamp > MAX_BLOCK_TIMESTAMP {
        return Err(HeaderRefusal::Violation(
            DisconnectReason::TimestampPastBound,
        ));
    }
    Ok(())
}

/// The stateless rules one transaction of a block must meet (design §4.1): the second half of
/// the Price rule and the Amount rule.
fn check_tx_rules(header: &BlockHeader, action: &ActionBody) -> Result<(), BlockRuleFailure> {
    if *action.price < u128::from(header.base_price) {
        return Err(BlockRuleFailure::PriceBelowBase);
    }
    if let TxAction::Transfers(transfers) = &action.action
        && !have_positive_amounts(transfers.as_slice())
    {
        return Err(BlockRuleFailure::NonPositiveAmount);
    }
    Ok(())
}

/// Whether `new` is above `old` by at least `bump_percent` percent, and strictly above it:
/// `new − old ≥ ⌈old × bump_percent / 100⌉`, computed exactly for every `u128`. A `priority` is
/// not bounded by the sender's balance, so the values can be too large to multiply by 100.
fn is_bumped(new: u128, old: u128, bump_percent: u64) -> bool {
    let Some(increase) = new.checked_sub(old).filter(|increase| *increase > 0) else {
        return false;
    };
    let bump_percent = u128::from(bump_percent);
    // old × bump / 100 = (old / 100) × bump + (old % 100) × bump / 100; the second term is
    // below 100 × 2^64, and only it has a fraction to round up.
    let whole = (old / 100).checked_mul(bump_percent);
    let rounded_up_rest = (old % 100 * bump_percent).div_ceil(100);
    // A required increase beyond a `u128` is one no `new` reaches.
    whole
        .and_then(|whole| whole.checked_add(rounded_up_rest))
        .is_some_and(|required_increase| increase >= required_increase)
}

/// Whether `copy`, a transaction whose signatures verified, may be written to `txs`: when the
/// node holds no row of it, or a row of its body alone written with the keys that signed the
/// copy, which gives way to it as in E1 (design §8.7). Any other row stays as it is: the
/// `tx_id` covers the body alone, so the copy may be signed by other keys of the account than
/// those the row has, and the row is the copy of the pool or of the blocks stored with it (a
/// row holds one copy, design item 35).
fn may_write_copy<S: Storage>(storage: &S, copy: &Transaction) -> bool {
    !storage.has_tx(copy.tx_hash()) || replaces_its_body_alone_row(storage, copy)
}

/// Whether the node holds a `txs` row of `copy`'s body alone written with the keys that
/// signed `copy`, a transaction whose signatures verified: such a row gives way to it (design
/// §8.7). Only to a copy of those keys, which a proof covers and which execution reads when a
/// reorg applies the row's block again.
fn replaces_its_body_alone_row<S: Storage>(storage: &S, copy: &Transaction) -> bool {
    storage.proven_signers(copy.tx_hash()) == Some(RecordSigners::of_transaction(copy))
}

/// The keys of the `txs` row of `tx_id`: those of its signatures, or for a row of its body
/// alone the keys it was written with (design §8.7). `None` when the node holds no row of it.
fn row_signers<S: Storage>(storage: &S, tx_id: TxHash) -> Option<RecordSigners> {
    storage.proven_signers(tx_id).or_else(|| {
        storage
            .tx(tx_id)
            .map(|row| RecordSigners::of_transaction(&row))
    })
}

#[cfg(test)]
#[path = "node_test.rs"]
mod tests;
