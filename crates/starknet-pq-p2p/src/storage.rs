//! The node's tables (design §5.1) behind a general trait, with an in-memory implementation.
//!
//! The executor sees only [`StateStorage`]. The current rules read `accounts`,
//! `account_policy_states`, `delayed_transfers` and `delayed_meta`. Storage also persists
//! `watcher_history` and its undo records. The executor still reads alerts from
//! account records. [`Storage`] extends this interface with the other node tables.
//!
//! The tables are authoritative and every in-memory map of the node is a cache of them: the
//! node rebuilds its maps from a [`Storage`] at start (design §5.3 E9). The writes of one event
//! go in a single [`Storage::write`] call, which an implementation applies atomically; the
//! state rows a block changes are written in the same call as the head move, so the execution
//! state always matches the head. Reads are infallible: an implementation whose medium fails has
//! no recovery path and must abort the process, as Bitcoin Core does.
//!
//! [`MemoryStorage`] is the implementation here, for tests and for runs that keep nothing; the
//! disk implementation is the `starknet-pq-storage` crate.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::identity;
use std::net::IpAddr;

use ledger_core::Action;
pub use ledger_core::{
    AccountPolicyState, AccountRecord, DelayedTransfer, DelayedTransferKey, WatcherState,
};

use crate::authorization_record::{AuthorizationRecord, RecordSigners, SignerKeys};
use crate::block::BlockHeader;
use crate::chain_proof::ChainProof;
use crate::hash::{Address, BlockHash, TxHash};
use crate::proven_range::ProvenRange;
use crate::release_outcome::ReleaseListEntry;
use crate::transaction::{ActionBody, Transaction};
use crate::transfer_status::{TransferEffect, TransferStatusEntry};
use crate::tx_list_entry::{TxListEntry, listed_tx_hashes};
use crate::units::Height;
use starknet_pq_pow::aux_pow::AuxPow;
use starknet_pq_pow::work::Work;

/// What is known about a stored block's validity (design §5.1, `headers.status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockStatus {
    /// Passed stateless validation. Its state is checked only when it joins the current chain.
    Stored,
    /// Failed state validation, or descends from a block that did. Permanent.
    StateInvalid,
}

/// The body at one position and its effect at inclusion. Effects are available
/// only for transfers on the current chain when decoded bodies were requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockBody {
    /// Signed fields fetched from local storage.
    pub body: ActionBody,
    /// Original transfer outcome, independent of later release or rescheduling.
    pub effect: Option<TransferEffect>,
}

impl BlockBody {
    /// Read the inclusion row only for a known transfer on the current chain.
    pub fn new(
        body: ActionBody,
        canonical: Option<BlockHash>,
        requested: impl FnOnce(BlockHash) -> bool,
    ) -> Self {
        let effect = canonical
            .filter(|_| matches!(body.payload, Action::Transfer(..)))
            .map(|hash| {
                if requested(hash) {
                    TransferEffect::Delayed
                } else {
                    TransferEffect::Paid
                }
            });
        Self { body, effect }
    }
}

/// A block that passed stateless validation, as stored: table `headers` (design §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredHeader {
    pub header: BlockHeader,
    pub height: Height,
    /// Work of the chain ending at this block, genesis included.
    pub total_work: Work,
    pub status: BlockStatus,
}

/// The current chain's head: table `chain_meta` (design §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainHead {
    pub hash: BlockHash,
    pub height: Height,
    pub total_work: Work,
}

/// One row of the execution state, key and value together, so that a write can never pair
/// the key of one table with a value of another (design §4.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateRow {
    /// `accounts[address] = record`. The empty record (no balance, nonce zero, no alert) is
    /// the absent row.
    Account(Address, AccountRecord),
    /// Full policy, cancellation count and pending change. Initial accounts have no row.
    AccountPolicyState(Address, Option<AccountPolicyState>),
    /// `delayed_transfers[key] = delayed_transfer`: a transfer that waits in the queue of
    /// delayed transfers, under its release time and its sequence number
    /// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 2.1). `None` is the absent row.
    DelayedTransfer(DelayedTransferKey, Option<DelayedTransfer>),
    /// `delayed_meta.next_sequence_number = number`: the sequence number that the next
    /// transfer put in the queue takes. 0 is the absent row: the counter starts there.
    DelayedSequence(u64),
    /// The current alert and retained raises of one watcher. The default is an absent row.
    Watcher(Address, WatcherState),
}

impl StateRow {
    /// The row's table and its key in it.
    pub const fn key(&self) -> StateRowKey {
        match self {
            Self::Account(address, _) => StateRowKey::Account(*address),
            Self::AccountPolicyState(address, _) => StateRowKey::AccountPolicyState(*address),
            Self::DelayedTransfer(key, _) => StateRowKey::DelayedTransfer(*key),
            Self::DelayedSequence(_) => StateRowKey::DelayedSequence,
            Self::Watcher(address, _) => StateRowKey::Watcher(*address),
        }
    }

    /// Whether the value is the one an absent row reads as: writing this row deletes it.
    pub fn is_absent(&self) -> bool {
        match self {
            Self::Account(_, record) => *record == AccountRecord::default(),
            Self::AccountPolicyState(_, policy_state) => policy_state.is_none(),
            Self::DelayedTransfer(_, delayed_transfer) => delayed_transfer.is_none(),
            Self::DelayedSequence(next_sequence_number) => *next_sequence_number == 0,
            Self::Watcher(_, watcher) => watcher.history().increases().is_empty(),
        }
    }
}

/// The table of a state row and the row's key in it. Key order, which the entries of a
/// [`BlockUndo`] are in, is the order of this type: by table in the order of the variants,
/// then by the key within the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StateRowKey {
    /// The row of `accounts` at this address.
    Account(Address),
    /// The row of `account_policy_states` at this address.
    AccountPolicyState(Address),
    /// The row of `delayed_transfers` under this key. The rows of the table are in the order
    /// of their keys: by release time, then by sequence number.
    DelayedTransfer(DelayedTransferKey),
    /// The one row of `delayed_meta`: the next sequence number.
    DelayedSequence,
    /// The watcher history row keyed by the watcher's own address.
    Watcher(Address),
}

/// What a block of the current chain did to the execution state, kept so that the block can
/// be undone: table `block_undo` (design §4.2, §5.1). Reverting the block writes every row
/// back as it was, which deletes the rows the block created.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BlockUndo {
    /// The state rows the block wrote, each as it was before the block, in key order
    /// ([`StateRowKey`]): one entry per row, however many times the block wrote it. A row
    /// that was absent before the block has the absent value ([`StateRow::is_absent`]).
    pub rows_before: Vec<StateRow>,
}

/// One write to the tables. A [`Storage::write`] applies its operations in order, atomically.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOp {
    /// `txs[transaction.tx_hash()] = transaction`: a transaction whose signature verified. It
    /// replaces a row without an authorization.
    PutTx {
        tx_hash: TxHash,
        transaction: Transaction,
    },
    /// `txs[body.tx_hash()] = body`, without an authorization, marked with the block hash
    /// `after` and with `signers`, the keys that signed it (design §8.7). It replaces a row
    /// with an authorization, which is then discarded. Fast sync writes it for a transaction a
    /// chain proof covers, with the block the transaction's range starts after as the mark
    /// (design §8.5, §8.7) and the keys the proof covers: what executing the transaction
    /// checks in place of its signatures, in whichever block holds it.
    PutProvenBody {
        tx_hash: TxHash,
        body: ActionBody,
        signers: RecordSigners,
        after: BlockHash,
    },
    DeleteTx {
        tx_hash: TxHash,
    },
    /// `pool_members[tx_hash] = first_seen` (seconds since the Unix epoch).
    PutPoolMember {
        tx_hash: TxHash,
        first_seen: u64,
    },
    DeletePoolMember {
        tx_hash: TxHash,
    },
    /// A block that passed stateless validation: `headers`, `aux_pows`, `block_txs` and the
    /// `tx_blocks` reverse index.
    PutBlock {
        block_hash: BlockHash,
        stored: StoredHeader,
        /// The block's proof of work; `None` for genesis alone, which has none.
        aux_pow: Option<Box<AuxPow>>,
        /// The block's transaction list, each hash with the public keys of the block's copy:
        /// kept so that the commitment can be recomputed and served once the signatures are
        /// gone.
        tx_list: Vec<TxListEntry>,
    },
    /// `headers[block_hash].status = status` (design §5.3 E8).
    SetBlockStatus {
        block_hash: BlockHash,
        status: BlockStatus,
    },
    /// The head advances by one block: `main_chain[head.height] = head.hash` and `chain_meta.head =
    /// head`, as one op so the two can never be written apart (design §5.3 E4).
    ConnectHead {
        head: ChainHead,
    },
    /// The head retreats by one block: `main_chain[new_head.height + 1]` is deleted and
    /// `chain_meta.head = new_head` (design §5.3 E5).
    DisconnectHead {
        new_head: ChainHead,
    },
    /// Writes the state row, or deletes it when its value is the absent one
    /// ([`StateRow::is_absent`]).
    PutStateRow(StateRow),
    /// `block_undo[block_hash] = undo`, in the write that connects the block (design §5.3 E4).
    PutBlockUndo {
        block_hash: BlockHash,
        undo: BlockUndo,
    },
    /// Deletes `block_undo[block_hash]`, in the write that disconnects the block (design §5.3
    /// E5).
    DeleteBlockUndo {
        block_hash: BlockHash,
    },
    /// `block_signer_keys[block_hash] = signer_keys`, in the write that connects the block:
    /// the keys that signed each of its transactions, in block order, as bits under the
    /// policies in force at the transaction's point in the block (design §8.2).
    PutBlockSignerKeys {
        block_hash: BlockHash,
        signer_keys: Vec<SignerKeys>,
    },
    /// Deletes `block_signer_keys[block_hash]`, in the write that disconnects the block.
    DeleteBlockSignerKeys {
        block_hash: BlockHash,
    },
    /// `block_releases[block_hash] = releases`, in the write that connects the block: each
    /// delayed transfer its release phase examined, in order, with its hash and local effect
    /// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4). A local table, not state.
    PutBlockReleases {
        block_hash: BlockHash,
        releases: Vec<ReleaseListEntry>,
    },
    /// Deletes `block_releases[block_hash]`, in the write that disconnects the block.
    DeleteBlockReleases {
        block_hash: BlockHash,
    },
    /// `transfer_status[(tx_hash, block_hash)] = entry`, in the write that connects the block:
    /// what it did with the delayed transfer `tx_hash` requested, its request or its release
    /// phase's outcome (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4). A local table, not state.
    PutTransferStatus {
        tx_hash: TxHash,
        block_hash: BlockHash,
        entry: TransferStatusEntry,
    },
    /// Deletes `transfer_status[(tx_hash, block_hash)]`, if it is there, in the write that
    /// disconnects the block.
    DeleteTransferStatus {
        tx_hash: TxHash,
        block_hash: BlockHash,
    },
    /// `bans[ip] = banned_at` (seconds since the Unix epoch).
    PutBan {
        ip: IpAddr,
        banned_at: u64,
    },
    /// `proven_ranges[range.after] = range` (design §8.4): a range of the proven chain, keyed
    /// by the block before it.
    PutProvenRange {
        range: ProvenRange,
    },
    /// Deletes `proven_ranges[after]`.
    DeleteProvenRange {
        after: BlockHash,
    },
    /// `block_records[block_hash] = records` (design §8.2): one record per transaction of the
    /// block, in block order.
    PutBlockRecords {
        block_hash: BlockHash,
        records: Vec<AuthorizationRecord>,
    },
    /// Deletes `block_records[block_hash]`.
    DeleteBlockRecords {
        block_hash: BlockHash,
    },
    /// `checkpoints[chain_proof.last_height] = chain_proof` (design §8.4): a chain proof that
    /// is kept. One a height: checkpoints end on the current chain.
    PutCheckpoint {
        chain_proof: ChainProof,
    },
    /// Deletes `checkpoints[last_height]`.
    DeleteCheckpoint {
        last_height: Height,
    },
    /// Stores the node's latest chain proof, in place of the one before (design §8.4).
    PutChainProof {
        chain_proof: ChainProof,
    },
    /// Deletes the node's latest chain proof, if it holds one.
    DeleteChainProof,
}

/// The reads of the execution state: what the rules read when a block is applied. The
/// executor is given this trait and no other, so it cannot read node storage.
pub trait StateStorage {
    /// The account's record after the head; the empty record for an address with no row.
    fn account(&self, address: Address) -> AccountRecord;

    /// The stored policy with its scheme-tagged public keys, the cancellation count and
    /// any pending policy change. An account without a row uses the initial policy.
    fn account_policy_state(&self, address: Address) -> Option<AccountPolicyState>;

    /// A watcher that has never raised an alert reads as the empty state.
    fn watcher(&self, address: Address) -> WatcherState;

    /// The first row of the queue of delayed transfers at or after `from`, with its key: the
    /// row of the least key that is not below `from`. `None` when the queue holds no row
    /// there. The head of the queue is the first row at or after the least key, release time
    /// 0 and sequence number 0.
    fn first_delayed_transfer(
        &self,
        from: DelayedTransferKey,
    ) -> Option<(DelayedTransferKey, DelayedTransfer)>;

    /// The sequence number that the next transfer put in the queue takes; 0 before any was.
    fn next_delayed_sequence_number(&self) -> u64;
}

/// The node's tables (design §5.1): the execution state, and node storage, which holds what
/// arrived from the network and what the node decided about it.
pub trait Storage: StateStorage {
    /// Applies `ops` in order as one atomic write.
    fn write(&mut self, ops: Vec<WriteOp>);

    /// The transaction with its authorization; `None` for no row, or a row whose authorization
    /// a proof replaced (design §8.7).
    fn tx(&self, tx_hash: TxHash) -> Option<Transaction>;

    /// Read the selected copies in order. Process each row immediately so a
    /// template can retain the keys and body without buffering every signature.
    /// The callback receives `None` for missing rows and for rows whose authorization
    /// a proof replaced (design §8.7).
    fn map_txs<T>(&self, tx_hashes: &[TxHash], map: impl Fn(Option<Transaction>) -> T) -> Vec<T> {
        tx_hashes
            .iter()
            .map(|tx_hash| map(self.tx(*tx_hash)))
            .collect()
    }

    /// Read each signed transaction in order. Missing or proof-only rows return `None`.
    fn txs(&self, tx_hashes: &[TxHash]) -> Vec<Option<Transaction>> {
        self.map_txs(tx_hashes, identity)
    }

    /// The transaction's body, with or without its authorization; `None` for no row.
    fn tx_body(&self, tx_hash: TxHash) -> Option<ActionBody>;

    /// [`Self::tx_body`] of each of `tx_hashes`, in their order: an implementation on disk reads
    /// them in one go.
    fn tx_bodies(&self, tx_hashes: &[TxHash]) -> Vec<Option<ActionBody>> {
        tx_hashes
            .iter()
            .map(|tx_hash| self.tx_body(*tx_hash))
            .collect()
    }

    /// Read a block's body slots in order. Pass the canonical inclusion hash only
    /// when transfer effects are requested. Disk storage shares one snapshot.
    fn block_bodies(
        &self,
        tx_hashes: &[TxHash],
        canonical: Option<BlockHash>,
    ) -> Vec<Option<BlockBody>> {
        tx_hashes
            .iter()
            .map(|&tx_hash| {
                let body = self.tx_body(tx_hash)?;
                Some(BlockBody::new(body, canonical, |hash| {
                    self.transfer_status(tx_hash)
                        .into_iter()
                        .any(|(block, entry)| {
                            block == hash && matches!(entry, TransferStatusEntry::Requested { .. })
                        })
                }))
            })
            .collect()
    }

    /// Whether `txs` holds the transaction, with or without its authorization: the verdict
    /// that it is authorized (design §4.0), by its signature or by a proof. An invalid verdict
    /// is kept in memory instead, keyed by the transaction hash and the hash of the
    /// authorization bytes that failed.
    fn has_tx(&self, tx_hash: TxHash) -> bool;

    /// The block hash the `txs` row of `tx_hash` is marked with, for a row that holds no
    /// authorization; `None` for a row authorized by its signature, or no row (design §8.7).
    fn proven_by(&self, tx_hash: TxHash) -> Option<BlockHash>;

    /// The keys that signed the transaction whose `txs` row holds no authorization, as the
    /// row was written with them; `None` for a row authorized by its signature, or no row
    /// (design §8.7).
    fn proven_signers(&self, tx_hash: TxHash) -> Option<RecordSigners>;

    /// Each of `tx_hashes`, in their order, as a block executes it: its body and the keys that
    /// signed it; `None` for no row. The keys of a row with its authorization are those of
    /// its signatures, which the node verified before it wrote the row. A row without one has
    /// the keys it was written with ([`Self::proven_signers`]), which a proof the node
    /// verified covers. An implementation on disk reads them in one go.
    fn signed_bodies(&self, tx_hashes: &[TxHash]) -> Vec<Option<(ActionBody, RecordSigners)>> {
        tx_hashes
            .iter()
            .map(|tx_hash| {
                if let Some(transaction) = self.tx(*tx_hash) {
                    let signers = RecordSigners::of_transaction(&transaction);
                    return Some((transaction.body, signers));
                }
                let body = self.tx_body(*tx_hash)?;
                let signers = self
                    .proven_signers(*tx_hash)
                    .expect("a row without an authorization is written with the keys that signed");
                Some((body, signers))
            })
            .collect()
    }

    /// Every `pool_members` entry with its `first_seen`.
    fn pool_members(&self) -> Vec<(TxHash, u64)>;

    /// Every stored transaction, in the pool or not, in no particular order. It reads the
    /// whole table, transactions with their authorizations, so the node never calls it; tests
    /// and tools do.
    fn tx_hashes(&self) -> Vec<TxHash>;

    fn header(&self, block_hash: BlockHash) -> Option<StoredHeader>;

    /// The AuxPoW a stored block was written with; `None` for genesis and for a block not stored.
    fn aux_pow(&self, block_hash: BlockHash) -> Option<AuxPow>;

    /// Every stored block, current chain and side chains, in no particular order.
    fn headers(&self) -> Vec<(BlockHash, StoredHeader)>;

    /// The ordered transaction list of a stored block, each hash with the public keys of the
    /// block's copy.
    fn block_txs(&self, block_hash: BlockHash) -> Option<Vec<TxListEntry>>;

    /// A stored block's transactions, in block order, each the copy its entry names, with its
    /// authorization: what a prover proves the block from. `None` for a block not stored, or
    /// one of whose transactions no row holds that copy: the row holds the body alone (design
    /// §8.7), or a copy signed by other keys than the entry names (item 35, E3).
    fn block_copies(&self, block_hash: BlockHash) -> Option<Vec<Transaction>> {
        self.block_copies_with_conflicts(block_hash, |_| {})
    }

    /// Like `block_copies`, reporting every entry whose signed row belongs to another fork.
    /// A proof-only row has no signature by design and stays compact (design §8.7).
    fn block_copies_with_conflicts(
        &self,
        block_hash: BlockHash,
        mut conflict: impl FnMut(TxListEntry),
    ) -> Option<Vec<Transaction>> {
        let entries = self.block_txs(block_hash)?;
        let mut copies = self.txs(&listed_tx_hashes(&entries));
        for (copy, entry) in copies.iter_mut().zip(entries) {
            if let Some(tx) = copy
                && tx.authorization.signers() != entry.keys
            {
                *copy = None;
                conflict(entry);
            }
        }
        copies.into_iter().collect()
    }

    /// Each stored block containing `tx_hash` and its zero-based position there, across forks.
    fn blocks_including(&self, tx_hash: TxHash) -> Vec<(BlockHash, u32)>;

    fn main_chain_at(&self, height: Height) -> Option<BlockHash>;

    /// `None` before the first start wrote genesis.
    fn head(&self) -> Option<ChainHead>;

    /// The undo record of a block of the current chain; `None` for any other block.
    fn block_undo(&self, block_hash: BlockHash) -> Option<BlockUndo>;

    /// The keys that signed each transaction of a block of the current chain above genesis,
    /// in block order (design §8.2); `None` for genesis, which holds no transaction, and for
    /// any other block.
    fn block_signer_keys(&self, block_hash: BlockHash) -> Option<Vec<SignerKeys>>;

    /// Each delayed transfer the release phase of a block of the current chain above genesis
    /// examined, in order, including reschedules. The hash identifies the status row
    /// to delete on disconnect. Returns `None` for genesis and other branches.
    fn block_releases(&self, block_hash: BlockHash) -> Option<Vec<ReleaseListEntry>>;

    /// What each block of the current chain did with the delayed transfer `tx_hash` requested,
    /// with the block's hash, in the order of the hashes, not of the chain
    /// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4): empty for a transaction that requested no
    /// transfer that waits, or one no block of the chain included.
    fn transfer_status(&self, tx_hash: TxHash) -> Vec<(BlockHash, TransferStatusEntry)>;

    fn bans(&self) -> Vec<(IpAddr, u64)>;

    /// The range of the proven chain that starts after the block `after` (design §8.4).
    fn proven_range(&self, after: BlockHash) -> Option<ProvenRange>;

    /// The records of a block's transactions, in block order (design §8.2); `None` for a block
    /// the node holds no records of.
    fn block_records(&self, block_hash: BlockHash) -> Option<Vec<AuthorizationRecord>>;

    /// The checkpoint that ends at height `last_height` (design §8.4).
    fn checkpoint(&self, last_height: Height) -> Option<ChainProof>;

    /// The heights every checkpoint ends at, increasing.
    fn checkpoint_heights(&self) -> Vec<Height>;

    /// The node's latest chain proof, if it holds one (design §8.4).
    fn chain_proof(&self) -> Option<ChainProof>;
}

/// The tables in process memory. Lost on exit.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    /// The `txs` rows with their authorization.
    txs: HashMap<TxHash, Transaction>,
    /// The `txs` rows without one: bodies a proof authorized (design §8.7).
    tx_bodies: HashMap<TxHash, ActionBody>,
    /// `tx_hash` → the block hash its row without an authorization is marked with; absent for
    /// a row authorized by its signature.
    proven_txs: HashMap<TxHash, (BlockHash, RecordSigners)>,
    proven_ranges: HashMap<BlockHash, ProvenRange>,
    block_records: HashMap<BlockHash, Vec<AuthorizationRecord>>,
    checkpoints: BTreeMap<Height, ChainProof>,
    chain_proof: Option<ChainProof>,
    pool_members: HashMap<TxHash, u64>,
    headers: HashMap<BlockHash, StoredHeader>,
    aux_pows: HashMap<BlockHash, AuxPow>,
    block_txs: HashMap<BlockHash, Vec<TxListEntry>>,
    tx_blocks: HashMap<TxHash, HashSet<(BlockHash, u32)>>,
    main_chain: BTreeMap<Height, BlockHash>,
    head: Option<ChainHead>,
    accounts: HashMap<Address, AccountRecord>,
    account_policy_states: HashMap<Address, AccountPolicyState>,
    watchers: HashMap<Address, WatcherState>,
    /// The queue of delayed transfers, in the order of its keys.
    delayed_transfers: BTreeMap<DelayedTransferKey, DelayedTransfer>,
    next_delayed_sequence_number: u64,
    block_undo: HashMap<BlockHash, BlockUndo>,
    block_signer_keys: HashMap<BlockHash, Vec<SignerKeys>>,
    block_releases: HashMap<BlockHash, Vec<ReleaseListEntry>>,
    transfer_status: BTreeMap<(TxHash, BlockHash), TransferStatusEntry>,
    bans: HashMap<IpAddr, u64>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of rows in `txs`, with or without an authorization.
    pub fn num_txs(&self) -> usize {
        self.txs.len() + self.tx_bodies.len()
    }

    /// Number of rows in `accounts`.
    pub fn num_accounts(&self) -> usize {
        self.accounts.len()
    }

    /// Every row of the execution state, in key order.
    pub fn state_rows(&self) -> Vec<StateRow> {
        let mut rows: Vec<StateRow> = self
            .accounts
            .iter()
            .map(|(address, record)| StateRow::Account(*address, record.clone()))
            .chain(
                self.account_policy_states
                    .iter()
                    .map(|(address, policy_state)| {
                        StateRow::AccountPolicyState(*address, Some(policy_state.clone()))
                    }),
            )
            .chain(
                self.watchers
                    .iter()
                    .map(|(address, watcher)| StateRow::Watcher(*address, watcher.clone())),
            )
            .chain(
                self.delayed_transfers
                    .iter()
                    .map(|(key, delayed_transfer)| {
                        StateRow::DelayedTransfer(*key, Some(delayed_transfer.clone()))
                    }),
            )
            .chain(
                (self.next_delayed_sequence_number != 0)
                    .then_some(StateRow::DelayedSequence(self.next_delayed_sequence_number)),
            )
            .collect();
        rows.sort_by_key(StateRow::key);
        rows
    }

    /// Number of rows in `block_undo`.
    pub fn num_block_undos(&self) -> usize {
        self.block_undo.len()
    }
}

impl StateStorage for MemoryStorage {
    fn account(&self, address: Address) -> AccountRecord {
        self.accounts.get(&address).cloned().unwrap_or_default()
    }

    fn account_policy_state(&self, address: Address) -> Option<AccountPolicyState> {
        self.account_policy_states.get(&address).cloned()
    }

    fn watcher(&self, address: Address) -> WatcherState {
        self.watchers.get(&address).cloned().unwrap_or_default()
    }

    fn first_delayed_transfer(
        &self,
        from: DelayedTransferKey,
    ) -> Option<(DelayedTransferKey, DelayedTransfer)> {
        self.delayed_transfers
            .range(from..)
            .next()
            .map(|(key, delayed_transfer)| (*key, delayed_transfer.clone()))
    }

    fn next_delayed_sequence_number(&self) -> u64 {
        self.next_delayed_sequence_number
    }
}

impl Storage for MemoryStorage {
    fn write(&mut self, ops: Vec<WriteOp>) {
        for op in ops {
            match op {
                WriteOp::PutTx {
                    transaction,
                    tx_hash,
                } => {
                    self.proven_txs.remove(&tx_hash);
                    self.tx_bodies.remove(&tx_hash);
                    self.txs.insert(tx_hash, transaction);
                }
                WriteOp::PutProvenBody {
                    tx_hash,
                    body,
                    signers,
                    after,
                } => {
                    self.proven_txs.insert(tx_hash, (after, signers));
                    self.txs.remove(&tx_hash);
                    self.tx_bodies.insert(tx_hash, body);
                }
                WriteOp::DeleteTx { tx_hash } => {
                    self.txs.remove(&tx_hash);
                    self.tx_bodies.remove(&tx_hash);
                    self.proven_txs.remove(&tx_hash);
                }
                WriteOp::PutPoolMember {
                    tx_hash,
                    first_seen,
                } => {
                    self.pool_members.insert(tx_hash, first_seen);
                }
                WriteOp::DeletePoolMember { tx_hash } => {
                    self.pool_members.remove(&tx_hash);
                }
                WriteOp::PutBlock {
                    block_hash,
                    stored,
                    aux_pow,
                    tx_list,
                } => {
                    for (index, entry) in tx_list.iter().enumerate() {
                        let position =
                            u32::try_from(index).expect("the block transaction count fits u32");
                        self.tx_blocks
                            .entry(entry.tx_hash)
                            .or_default()
                            .insert((block_hash, position));
                    }
                    self.headers.insert(block_hash, stored);
                    if let Some(aux_pow) = aux_pow {
                        self.aux_pows.insert(block_hash, *aux_pow);
                    }
                    self.block_txs.insert(block_hash, tx_list);
                }
                WriteOp::SetBlockStatus { block_hash, status } => {
                    if let Some(stored) = self.headers.get_mut(&block_hash) {
                        stored.status = status;
                    }
                }
                WriteOp::ConnectHead { head } => {
                    self.main_chain.insert(head.height, head.hash);
                    self.head = Some(head);
                }
                WriteOp::DisconnectHead { new_head } => {
                    self.main_chain.remove(&(new_head.height + 1));
                    self.head = Some(new_head);
                }
                WriteOp::PutStateRow(row) => {
                    let absent = row.is_absent();
                    match row {
                        StateRow::Account(address, _) if absent => {
                            self.accounts.remove(&address);
                        }
                        StateRow::Account(address, record) => {
                            self.accounts.insert(address, record);
                        }
                        StateRow::AccountPolicyState(address, None) => {
                            self.account_policy_states.remove(&address);
                        }
                        StateRow::AccountPolicyState(address, Some(policy_state)) => {
                            self.account_policy_states.insert(address, policy_state);
                        }
                        StateRow::Watcher(address, _) if absent => {
                            self.watchers.remove(&address);
                        }
                        StateRow::Watcher(address, watcher) => {
                            self.watchers.insert(address, watcher);
                        }
                        StateRow::DelayedTransfer(key, None) => {
                            self.delayed_transfers.remove(&key);
                        }
                        StateRow::DelayedTransfer(key, Some(delayed_transfer)) => {
                            self.delayed_transfers.insert(key, delayed_transfer);
                        }
                        // The absent value is 0, where the counter starts.
                        StateRow::DelayedSequence(next_sequence_number) => {
                            self.next_delayed_sequence_number = next_sequence_number;
                        }
                    }
                }
                WriteOp::PutBlockUndo { block_hash, undo } => {
                    self.block_undo.insert(block_hash, undo);
                }
                WriteOp::DeleteBlockUndo { block_hash } => {
                    self.block_undo.remove(&block_hash);
                }
                WriteOp::PutBlockSignerKeys {
                    block_hash,
                    signer_keys,
                } => {
                    self.block_signer_keys.insert(block_hash, signer_keys);
                }
                WriteOp::DeleteBlockSignerKeys { block_hash } => {
                    self.block_signer_keys.remove(&block_hash);
                }
                WriteOp::PutBlockReleases {
                    block_hash,
                    releases,
                } => {
                    self.block_releases.insert(block_hash, releases);
                }
                WriteOp::DeleteBlockReleases { block_hash } => {
                    self.block_releases.remove(&block_hash);
                }
                WriteOp::PutTransferStatus {
                    tx_hash,
                    block_hash,
                    entry,
                } => {
                    self.transfer_status.insert((tx_hash, block_hash), entry);
                }
                WriteOp::DeleteTransferStatus {
                    tx_hash,
                    block_hash,
                } => {
                    self.transfer_status.remove(&(tx_hash, block_hash));
                }
                WriteOp::PutBan { ip, banned_at } => {
                    self.bans.insert(ip, banned_at);
                }
                WriteOp::PutProvenRange { range } => {
                    self.proven_ranges.insert(range.after, range);
                }
                WriteOp::DeleteProvenRange { after } => {
                    self.proven_ranges.remove(&after);
                }
                WriteOp::PutBlockRecords {
                    block_hash,
                    records,
                } => {
                    self.block_records.insert(block_hash, records);
                }
                WriteOp::DeleteBlockRecords { block_hash } => {
                    self.block_records.remove(&block_hash);
                }
                WriteOp::PutCheckpoint { chain_proof } => {
                    self.checkpoints
                        .insert(chain_proof.last_height, chain_proof);
                }
                WriteOp::DeleteCheckpoint { last_height } => {
                    self.checkpoints.remove(&last_height);
                }
                WriteOp::PutChainProof { chain_proof } => {
                    self.chain_proof = Some(chain_proof);
                }
                WriteOp::DeleteChainProof => {
                    self.chain_proof = None;
                }
            }
        }
    }

    fn tx(&self, tx_hash: TxHash) -> Option<Transaction> {
        self.txs.get(&tx_hash).cloned()
    }

    fn tx_body(&self, tx_hash: TxHash) -> Option<ActionBody> {
        self.txs
            .get(&tx_hash)
            .map(|transaction| transaction.body.clone())
            .or_else(|| self.tx_bodies.get(&tx_hash).cloned())
    }

    fn has_tx(&self, tx_hash: TxHash) -> bool {
        self.txs.contains_key(&tx_hash) || self.tx_bodies.contains_key(&tx_hash)
    }

    fn proven_by(&self, tx_hash: TxHash) -> Option<BlockHash> {
        self.proven_txs.get(&tx_hash).map(|(after, _)| *after)
    }

    fn proven_signers(&self, tx_hash: TxHash) -> Option<RecordSigners> {
        self.proven_txs
            .get(&tx_hash)
            .map(|(_, signers)| signers.clone())
    }

    fn pool_members(&self) -> Vec<(TxHash, u64)> {
        self.pool_members
            .iter()
            .map(|(tx_hash, first_seen)| (*tx_hash, *first_seen))
            .collect()
    }

    fn tx_hashes(&self) -> Vec<TxHash> {
        self.txs
            .keys()
            .chain(self.tx_bodies.keys())
            .copied()
            .collect()
    }

    fn header(&self, block_hash: BlockHash) -> Option<StoredHeader> {
        self.headers.get(&block_hash).copied()
    }

    fn aux_pow(&self, block_hash: BlockHash) -> Option<AuxPow> {
        self.aux_pows.get(&block_hash).cloned()
    }

    fn headers(&self) -> Vec<(BlockHash, StoredHeader)> {
        self.headers
            .iter()
            .map(|(hash, stored)| (*hash, *stored))
            .collect()
    }

    fn block_txs(&self, block_hash: BlockHash) -> Option<Vec<TxListEntry>> {
        self.block_txs.get(&block_hash).cloned()
    }

    fn blocks_including(&self, tx_hash: TxHash) -> Vec<(BlockHash, u32)> {
        self.tx_blocks
            .get(&tx_hash)
            .map(|blocks| blocks.iter().copied().collect())
            .unwrap_or_default()
    }

    fn main_chain_at(&self, height: Height) -> Option<BlockHash> {
        self.main_chain.get(&height).copied()
    }

    fn head(&self) -> Option<ChainHead> {
        self.head
    }

    fn block_undo(&self, block_hash: BlockHash) -> Option<BlockUndo> {
        self.block_undo.get(&block_hash).cloned()
    }

    fn block_signer_keys(&self, block_hash: BlockHash) -> Option<Vec<SignerKeys>> {
        self.block_signer_keys.get(&block_hash).cloned()
    }

    fn block_releases(&self, block_hash: BlockHash) -> Option<Vec<ReleaseListEntry>> {
        self.block_releases.get(&block_hash).cloned()
    }

    fn transfer_status(&self, tx_hash: TxHash) -> Vec<(BlockHash, TransferStatusEntry)> {
        self.transfer_status
            .range((tx_hash, BlockHash::from([0; 32]))..=(tx_hash, BlockHash::from([0xff; 32])))
            .map(|(&(_, block_hash), &entry)| (block_hash, entry))
            .collect()
    }

    fn bans(&self) -> Vec<(IpAddr, u64)> {
        self.bans
            .iter()
            .map(|(ip, banned_at)| (*ip, *banned_at))
            .collect()
    }

    fn proven_range(&self, after: BlockHash) -> Option<ProvenRange> {
        self.proven_ranges.get(&after).copied()
    }

    fn block_records(&self, block_hash: BlockHash) -> Option<Vec<AuthorizationRecord>> {
        self.block_records.get(&block_hash).cloned()
    }

    fn checkpoint(&self, last_height: Height) -> Option<ChainProof> {
        self.checkpoints.get(&last_height).cloned()
    }

    fn checkpoint_heights(&self) -> Vec<Height> {
        self.checkpoints.keys().copied().collect()
    }

    fn chain_proof(&self) -> Option<ChainProof> {
        self.chain_proof.clone()
    }
}

#[cfg(test)]
#[path = "storage_test.rs"]
mod tests;
