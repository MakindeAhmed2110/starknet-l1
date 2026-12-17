//! [`Storage`] in a redb database file.
//!
//! One [`Storage::write`] call is one redb write transaction, so it is applied whole or not at
//! all, also across a crash. A write that changes the chain or the execution state is synced to
//! disk before the call returns. A write that only changes the transaction pool or the bans, or
//! holds a transaction, is not: it reaches the disk with the next synced write, and a crash
//! before that loses it, which costs a pooled transaction its place or a transaction a fetch
//! again, and nothing else. Any block written later is synced, and with it the rows its
//! transactions were held in.
//!
//! redb is enough for the demo's load: one writer, tens of writes a second, few deletes. A
//! production network may want another engine (for example RocksDB, for its write throughput
//! and compression); it would be another implementation of the same trait.
//!
//! The trait's reads and writes are infallible. A failure of the file or a row that does not
//! decode leaves nothing to continue on, so the process is aborted.

use core::fmt;
use std::net::IpAddr;
use std::path::Path;

use ledger_core::encoding::{Decode, DecodeError, Encode, Reader, decode_exact};
use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountPolicyState, AccountRecord, ActionBody, DELAYED_TRANSFER_KEY_BYTES, DelayedTransfer,
    DelayedTransferKey, PublicKey, RoleLists, WatcherState,
};
use redb::{
    Database, Durability, MultimapTableDefinition, ReadTransaction, ReadableDatabase,
    ReadableTable, TableDefinition,
};
use starknet_pq_p2p::authorization_record::{AuthorizationRecord, RecordSigners, SignerKeys};
use starknet_pq_p2p::chain_proof::ChainProof;
use starknet_pq_p2p::hash::{Address, BlockHash, TxHash};
use starknet_pq_p2p::proven_range::ProvenRange;
use starknet_pq_p2p::release_outcome::ReleaseListEntry;
use starknet_pq_p2p::storage::{
    BlockBody, BlockUndo, ChainHead, StateRow, StateStorage, Storage, StoredHeader, WriteOp,
};
use starknet_pq_p2p::transfer_status::TransferStatusEntry;
use starknet_pq_p2p::tx_list_entry::TxListEntry;
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::aux_pow::AuxPow;
use tracing::error;

use crate::table_rows::{
    ban_key, decode_account, decode_block_records, decode_block_releases, decode_block_signer_keys,
    decode_block_undo, decode_chain_head, decode_stored_header, decode_tx_list, encode_account,
    encode_block_records, encode_block_releases, encode_block_signer_keys, encode_block_undo,
    encode_chain_head, encode_stored_header, encode_tx_list,
};

type HashKey = &'static [u8; 32];

const TXS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("txs");
const POOL_MEMBERS: TableDefinition<'_, HashKey, u64> = TableDefinition::new("pool_members");
const HEADERS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("headers");
/// A block's AuxPoW, in its protocol encoding. Genesis has no row.
const AUX_POWS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("aux_pows");
/// A block's transaction list, each hash with the public keys of the block's copy.
const BLOCK_TXS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("block_txs");
const TX_BLOCKS: MultimapTableDefinition<'_, HashKey, (HashKey, u32)> =
    MultimapTableDefinition::new("tx_blocks");
const MAIN_CHAIN: TableDefinition<'_, u64, HashKey> = TableDefinition::new("main_chain");
const ACCOUNTS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("accounts");
/// Address → stored policy with tagged public keys, cancellation count and any pending change.
/// Accounts using the initial rules have no row.
const ACCOUNT_POLICY_STATES: TableDefinition<'_, HashKey, &[u8]> =
    TableDefinition::new("account_policy_states");
/// Watcher address → current level with its bounded history of strict increases.
const WATCHER_HISTORY: TableDefinition<'_, HashKey, &[u8]> =
    TableDefinition::new("watcher_history");
/// The key of a delayed transfer, its release time then its sequence number, each big-endian →
/// the encoded transfer that waits in the queue (`docs/agents/ACCOUNT_TX_DESIGN.md`, 2.1). The
/// table's order is the order of its key bytes, which is the queue's.
const DELAYED_TRANSFERS: TableDefinition<'_, &[u8; DELAYED_TRANSFER_KEY_BYTES], &[u8]> =
    TableDefinition::new("delayed_transfers");
/// The one row of the queue's counter, under [`NEXT_SEQUENCE_NUMBER_KEY`]; no row while it is
/// 0.
const DELAYED_META: TableDefinition<'_, &str, u64> = TableDefinition::new("delayed_meta");
/// The `delayed_meta` row of the sequence number that the next transfer put in the queue takes.
const NEXT_SEQUENCE_NUMBER_KEY: &str = "next_sequence_number";
const BLOCK_UNDO: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("block_undo");
const BANS: TableDefinition<'_, &str, u64> = TableDefinition::new("bans");
const CHAIN_META: TableDefinition<'_, &str, &[u8]> = TableDefinition::new("chain_meta");
/// `tx_hash` → the block hash a `txs` row without an authorization is marked with; no row for one
/// authorized by its signature (design §8.7).
const PROVEN_TXS: TableDefinition<'_, HashKey, HashKey> = TableDefinition::new("proven_txs");
/// The keys that signed a transaction held without its authorization, by transaction hash: a
/// row for each row of `proven_txs`, written and deleted with it.
const PROVEN_SIGNERS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("proven_signers");
/// `tx_hash` → the encoded body of a `txs` row without an authorization (design §8.7): `txs`
/// holds the rows with one.
const TX_BODIES: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("tx_bodies");

/// `after` → the encoded range of the proven chain that starts after that block (design §8.4).
const PROVEN_RANGES: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("proven_ranges");
/// Block hash → the records of the block's transactions, in block order (design §8.2).
const BLOCK_RECORDS: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("block_records");
/// Block hash → the keys that signed each of the block's transactions
/// ([`encode_block_signer_keys`]), for a block of the current chain above genesis.
const BLOCK_SIGNER_KEYS: TableDefinition<'_, HashKey, &[u8]> =
    TableDefinition::new("block_signer_keys");
/// Block hash → each row the block's release phase examined, with its hash and local effect
/// ([`encode_block_releases`]), for every block of the current chain above genesis. A local
/// table, not state.
const BLOCK_RELEASES: TableDefinition<'_, HashKey, &[u8]> = TableDefinition::new("block_releases");
/// The hash of the transaction that requested a delayed transfer, then the hash of a block of
/// the current chain → what the block did with the transfer, encoded as
/// [`TransferStatusEntry`] encodes, for every transfer that waits a block of the current chain
/// requested or examined. The status index
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4): a local table, not state.
const TRANSFER_STATUS: TableDefinition<'_, &[u8; TRANSFER_STATUS_KEY_BYTES], &[u8]> =
    TableDefinition::new("transfer_status");
/// The bytes of a `transfer_status` key: a transaction hash and a block hash.
const TRANSFER_STATUS_KEY_BYTES: usize = 64;
/// The height a checkpoint ends at → the encoded chain proof (design §8.4).
const CHECKPOINTS: TableDefinition<'_, u64, &[u8]> = TableDefinition::new("checkpoints");

const HEAD_KEY: &str = "head";
/// The `chain_meta` row of the node's latest chain proof (design §8.4); absent while it holds
/// none.
const LATEST_CHAIN_PROOF_KEY: &str = "latest_chain_proof";
const NETWORK_PARAMS_KEY: &str = "network_params";
/// File signature and version of the tables and row encodings.
const FORMAT_VERSION_KEY: &str = "storage_format";
pub const FORMAT_VERSION: u64 = 1;

fn format_marker(version: u64) -> [u8; 12] {
    let mut marker = [0; 12];
    marker[..4].copy_from_slice(b"SNPQ");
    marker[4..].copy_from_slice(&version.to_be_bytes());
    marker
}

/// Why a database file could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// The file could not be created or opened: an I/O error, a file that is not a redb
    /// database, or one that another process holds open.
    Database(redb::DatabaseError),
    /// The tables could not be created or read.
    Tables(redb::Error),
    /// The file marker is invalid or absent (empty `found`).
    FormatVersion { found: Vec<u8> },
}

impl fmt::Display for OpenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "{error}"),
            Self::Tables(error @ redb::Error::TableTypeMismatch { .. }) => write!(
                formatter,
                "{error}, this build requires a fresh data directory for the current storage layout"
            ),
            Self::Tables(error) => write!(formatter, "{error}"),
            Self::FormatVersion { found } => write!(
                formatter,
                "the storage has an incompatible format marker {found:?}, this build reads version \
                 {FORMAT_VERSION}"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

/// The file holds the chain of a network with other parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherNetwork {
    /// The parameters the file was first bound to.
    pub stored: Vec<u8>,
}

/// Whose format a database file is in, as its `chain_meta` rows say.
enum StoredFormat {
    /// This build's: [`FORMAT_VERSION`], or a new file.
    ThisBuild,
    /// Another version, `found`.
    Other { found: Vec<u8> },
}

/// The tables in a redb database file.
#[derive(Debug)]
pub struct RedbStorage {
    database: Database,
}

impl RedbStorage {
    /// Opens the database file at `path`, creating it with empty tables if it does not exist.
    ///
    /// # Errors
    ///
    /// See [`OpenError`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let database = Database::create(path).map_err(OpenError::Database)?;
        match Self::create_tables(&database).map_err(OpenError::Tables)? {
            StoredFormat::ThisBuild => Ok(Self { database }),
            StoredFormat::Other { found } => Err(OpenError::FormatVersion { found }),
        }
    }

    /// Binds the file to a network: the first call stores `params`, the caller's description
    /// of everything a chain depends on that the tables do not hold themselves, and every
    /// later call, on this open or a later one, must give the same bytes.
    ///
    /// # Errors
    ///
    /// The file is bound to other parameters.
    pub fn bind_to_network(&mut self, params: &[u8]) -> Result<(), OtherNetwork> {
        match or_abort("chain_meta", self.try_bind_to_network(params)) {
            Some(stored) if stored != params => Err(OtherNetwork { stored }),
            _ => Ok(()),
        }
    }

    /// The parameters the file was bound to before this call, storing `params` if none.
    fn try_bind_to_network(&self, params: &[u8]) -> Result<Option<Vec<u8>>, redb::Error> {
        let transaction = self.database.begin_write()?;
        let stored = {
            let mut chain_meta = transaction.open_table(CHAIN_META)?;
            let stored = chain_meta
                .get(NETWORK_PARAMS_KEY)?
                .map(|row| row.value().to_vec());
            if stored.is_none() {
                chain_meta.insert(NETWORK_PARAMS_KEY, params)?;
            }
            stored
        };
        transaction.commit()?;
        Ok(stored)
    }

    /// Creates the tables a new file lacks, so that reads never meet a missing table, and
    /// says whose format the file is in; a new file gets this build's. A file of another
    /// format is left as it is: nothing is created, migrated or deleted in a file this build
    /// refuses.
    fn create_tables(database: &Database) -> Result<StoredFormat, redb::Error> {
        let transaction = database.begin_write()?;
        let is_new = transaction.list_tables()?.next().is_none()
            && transaction.list_multimap_tables()?.next().is_none();
        let marker = format_marker(FORMAT_VERSION);
        {
            let mut meta = transaction.open_table(CHAIN_META)?;
            if is_new {
                meta.insert(FORMAT_VERSION_KEY, marker.as_slice())?;
            } else {
                // Only an empty database may acquire a marker. On refusal the transaction
                // rolls back, including any table created by open_table.
                let stored = meta.get(FORMAT_VERSION_KEY)?;
                let found = stored.as_ref().map_or(&[][..], |row| row.value());
                if found != marker {
                    return Ok(StoredFormat::Other {
                        found: found.to_vec(),
                    });
                }
            }
        }
        {
            transaction.open_table(TXS)?;
            transaction.open_table(POOL_MEMBERS)?;
            transaction.open_table(HEADERS)?;
            transaction.open_table(AUX_POWS)?;
            transaction.open_table(BLOCK_TXS)?;
            transaction.open_multimap_table(TX_BLOCKS)?;
            transaction.open_table(MAIN_CHAIN)?;
            transaction.open_table(ACCOUNTS)?;
            transaction.open_table(ACCOUNT_POLICY_STATES)?;
            transaction.open_table(WATCHER_HISTORY)?;
            transaction.open_table(DELAYED_TRANSFERS)?;
            transaction.open_table(DELAYED_META)?;
            transaction.open_table(BLOCK_UNDO)?;
            transaction.open_table(BLOCK_SIGNER_KEYS)?;
            transaction.open_table(BLOCK_RELEASES)?;
            transaction.open_table(TRANSFER_STATUS)?;
            transaction.open_table(BANS)?;
            transaction.open_table(PROVEN_RANGES)?;
            transaction.open_table(BLOCK_RECORDS)?;
            transaction.open_table(CHECKPOINTS)?;
            transaction.open_table(PROVEN_TXS)?;
            transaction.open_table(PROVEN_SIGNERS)?;
            transaction.open_table(TX_BODIES)?;
        }
        transaction.commit()?;
        Ok(StoredFormat::ThisBuild)
    }

    fn try_write(&self, ops: Vec<WriteOp>) -> Result<(), redb::Error> {
        let mut transaction = self.database.begin_write()?;
        let durability = if ops.iter().any(must_survive_a_crash) {
            Durability::Immediate
        } else {
            Durability::None
        };
        transaction.set_durability(durability)?;
        {
            let mut txs = transaction.open_table(TXS)?;
            let mut pool_members = transaction.open_table(POOL_MEMBERS)?;
            let mut headers = transaction.open_table(HEADERS)?;
            let mut aux_pows = transaction.open_table(AUX_POWS)?;
            let mut block_txs = transaction.open_table(BLOCK_TXS)?;
            let mut tx_blocks = transaction.open_multimap_table(TX_BLOCKS)?;
            let mut main_chain = transaction.open_table(MAIN_CHAIN)?;
            let mut accounts = transaction.open_table(ACCOUNTS)?;
            let mut account_policy_states = transaction.open_table(ACCOUNT_POLICY_STATES)?;
            let mut watchers = transaction.open_table(WATCHER_HISTORY)?;
            let mut delayed_transfers = transaction.open_table(DELAYED_TRANSFERS)?;
            let mut delayed_meta = transaction.open_table(DELAYED_META)?;
            let mut block_undo = transaction.open_table(BLOCK_UNDO)?;
            let mut block_signer_keys = transaction.open_table(BLOCK_SIGNER_KEYS)?;
            let mut block_releases = transaction.open_table(BLOCK_RELEASES)?;
            let mut transfer_status = transaction.open_table(TRANSFER_STATUS)?;
            let mut bans = transaction.open_table(BANS)?;
            let mut chain_meta = transaction.open_table(CHAIN_META)?;
            let mut proven_txs = transaction.open_table(PROVEN_TXS)?;
            let mut proven_signers = transaction.open_table(PROVEN_SIGNERS)?;
            let mut tx_bodies = transaction.open_table(TX_BODIES)?;
            let mut proven_ranges = transaction.open_table(PROVEN_RANGES)?;
            let mut block_records = transaction.open_table(BLOCK_RECORDS)?;
            let mut checkpoints = transaction.open_table(CHECKPOINTS)?;
            for op in ops {
                match op {
                    WriteOp::PutTx {
                        transaction,
                        tx_hash,
                    } => {
                        proven_txs.remove(tx_hash.as_bytes())?;
                        proven_signers.remove(tx_hash.as_bytes())?;
                        tx_bodies.remove(tx_hash.as_bytes())?;
                        txs.insert(tx_hash.as_bytes(), transaction.encode().as_slice())?;
                    }
                    WriteOp::PutProvenBody {
                        tx_hash,
                        body,
                        signers,
                        after,
                    } => {
                        proven_txs.insert(tx_hash.as_bytes(), after.as_bytes())?;
                        proven_signers.insert(tx_hash.as_bytes(), signers.encode().as_slice())?;
                        txs.remove(tx_hash.as_bytes())?;
                        tx_bodies.insert(tx_hash.as_bytes(), body.encode().as_slice())?;
                    }
                    WriteOp::DeleteTx { tx_hash } => {
                        txs.remove(tx_hash.as_bytes())?;
                        tx_bodies.remove(tx_hash.as_bytes())?;
                        proven_txs.remove(tx_hash.as_bytes())?;
                        proven_signers.remove(tx_hash.as_bytes())?;
                    }
                    WriteOp::PutPoolMember {
                        tx_hash,
                        first_seen,
                    } => {
                        pool_members.insert(tx_hash.as_bytes(), first_seen)?;
                    }
                    WriteOp::DeletePoolMember { tx_hash } => {
                        pool_members.remove(tx_hash.as_bytes())?;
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
                            tx_blocks.insert(
                                entry.tx_hash.as_bytes(),
                                (block_hash.as_bytes(), position),
                            )?;
                        }
                        if let Some(aux_pow) = aux_pow {
                            aux_pows.insert(block_hash.as_bytes(), aux_pow.encode().as_slice())?;
                        }
                        headers.insert(
                            block_hash.as_bytes(),
                            encode_stored_header(&stored).as_slice(),
                        )?;
                        block_txs
                            .insert(block_hash.as_bytes(), encode_tx_list(&tx_list).as_slice())?;
                    }
                    WriteOp::SetBlockStatus { block_hash, status } => {
                        let stored = headers
                            .get(block_hash.as_bytes())?
                            .map(|row| decoded("headers", row.value(), decode_stored_header));
                        if let Some(stored) = stored {
                            let stored = StoredHeader { status, ..stored };
                            headers.insert(
                                block_hash.as_bytes(),
                                encode_stored_header(&stored).as_slice(),
                            )?;
                        }
                    }
                    WriteOp::ConnectHead { head } => {
                        main_chain.insert(head.height.0, head.hash.as_bytes())?;
                        chain_meta.insert(HEAD_KEY, encode_chain_head(&head).as_slice())?;
                    }
                    WriteOp::DisconnectHead { new_head } => {
                        main_chain.remove(new_head.height.0 + 1)?;
                        chain_meta.insert(HEAD_KEY, encode_chain_head(&new_head).as_slice())?;
                    }
                    WriteOp::PutStateRow(row) => {
                        let absent = row.is_absent();
                        match row {
                            StateRow::Account(address, _) if absent => {
                                accounts.remove(address.as_bytes())?;
                            }
                            StateRow::Account(address, record) => {
                                accounts.insert(
                                    address.as_bytes(),
                                    encode_account(&record).as_slice(),
                                )?;
                            }
                            StateRow::AccountPolicyState(address, None) => {
                                account_policy_states.remove(address.as_bytes())?;
                            }
                            StateRow::AccountPolicyState(address, Some(policy_state)) => {
                                account_policy_states
                                    .insert(address.as_bytes(), policy_state.encode().as_slice())?;
                            }
                            StateRow::Watcher(address, _) if absent => {
                                watchers.remove(address.as_bytes())?;
                            }
                            StateRow::Watcher(address, watcher) => {
                                watchers.insert(address.as_bytes(), watcher.encode().as_slice())?;
                            }
                            StateRow::DelayedTransfer(key, None) => {
                                delayed_transfers.remove(&key.to_bytes())?;
                            }
                            StateRow::DelayedTransfer(key, Some(delayed_transfer)) => {
                                delayed_transfers.insert(
                                    &key.to_bytes(),
                                    delayed_transfer.encode().as_slice(),
                                )?;
                            }
                            StateRow::DelayedSequence(_) if absent => {
                                delayed_meta.remove(NEXT_SEQUENCE_NUMBER_KEY)?;
                            }
                            StateRow::DelayedSequence(next_sequence_number) => {
                                delayed_meta
                                    .insert(NEXT_SEQUENCE_NUMBER_KEY, next_sequence_number)?;
                            }
                        }
                    }
                    WriteOp::PutBlockUndo { block_hash, undo } => {
                        block_undo
                            .insert(block_hash.as_bytes(), encode_block_undo(&undo).as_slice())?;
                    }
                    WriteOp::DeleteBlockUndo { block_hash } => {
                        block_undo.remove(block_hash.as_bytes())?;
                    }
                    WriteOp::PutBlockSignerKeys {
                        block_hash,
                        signer_keys,
                    } => {
                        block_signer_keys.insert(
                            block_hash.as_bytes(),
                            encode_block_signer_keys(&signer_keys).as_slice(),
                        )?;
                    }
                    WriteOp::DeleteBlockSignerKeys { block_hash } => {
                        block_signer_keys.remove(block_hash.as_bytes())?;
                    }
                    WriteOp::PutBlockReleases {
                        block_hash,
                        releases,
                    } => {
                        block_releases.insert(
                            block_hash.as_bytes(),
                            encode_block_releases(&releases).as_slice(),
                        )?;
                    }
                    WriteOp::DeleteBlockReleases { block_hash } => {
                        block_releases.remove(block_hash.as_bytes())?;
                    }
                    WriteOp::PutTransferStatus {
                        tx_hash,
                        block_hash,
                        entry,
                    } => {
                        transfer_status.insert(
                            &transfer_status_key(tx_hash, block_hash),
                            entry.encode().as_slice(),
                        )?;
                    }
                    WriteOp::DeleteTransferStatus {
                        tx_hash,
                        block_hash,
                    } => {
                        transfer_status.remove(&transfer_status_key(tx_hash, block_hash))?;
                    }
                    WriteOp::PutBan { ip, banned_at } => {
                        bans.insert(ban_key(ip).as_str(), banned_at)?;
                    }
                    WriteOp::PutProvenRange { range } => {
                        proven_ranges.insert(range.after.as_bytes(), range.encode().as_slice())?;
                    }
                    WriteOp::DeleteProvenRange { after } => {
                        proven_ranges.remove(after.as_bytes())?;
                    }
                    WriteOp::PutBlockRecords {
                        block_hash,
                        records,
                    } => {
                        block_records.insert(
                            block_hash.as_bytes(),
                            encode_block_records(&records).as_slice(),
                        )?;
                    }
                    WriteOp::DeleteBlockRecords { block_hash } => {
                        block_records.remove(block_hash.as_bytes())?;
                    }
                    WriteOp::PutCheckpoint { chain_proof } => {
                        checkpoints
                            .insert(chain_proof.last_height.0, chain_proof.encode().as_slice())?;
                    }
                    WriteOp::DeleteCheckpoint { last_height } => {
                        checkpoints.remove(last_height.0)?;
                    }
                    WriteOp::PutChainProof { chain_proof } => {
                        chain_meta
                            .insert(LATEST_CHAIN_PROOF_KEY, chain_proof.encode().as_slice())?;
                    }
                    WriteOp::DeleteChainProof => {
                        chain_meta.remove(LATEST_CHAIN_PROOF_KEY)?;
                    }
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The row of `key` in a table of encoded rows, decoded.
    fn row<T, E: From<DecodeError> + fmt::Display>(
        &self,
        table: TableDefinition<'_, HashKey, &[u8]>,
        name: &'static str,
        key: &[u8; 32],
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, E>,
    ) -> Option<T> {
        or_abort(name, self.try_row(table, key)).map(|bytes| decoded(name, &bytes, decode))
    }

    fn try_row(
        &self,
        table: TableDefinition<'_, HashKey, &[u8]>,
        key: &[u8; 32],
    ) -> Result<Option<Vec<u8>>, redb::Error> {
        let table = self.database.begin_read()?.open_table(table)?;
        Ok(table.get(key)?.map(|row| row.value().to_vec()))
    }

    fn try_map_txs<T>(
        &self,
        tx_hashes: &[TxHash],
        map: impl Fn(Option<Transaction>) -> T,
    ) -> Result<Vec<T>, redb::Error> {
        let table = self.database.begin_read()?.open_table(TXS)?;
        let mut rows = Vec::with_capacity(tx_hashes.len());
        for tx_hash in tx_hashes {
            let row = table.get(tx_hash.as_bytes())?;
            rows.push(map(
                row.map(|bytes| or_abort("txs", decode_exact(bytes.value())))
            ));
        }
        Ok(rows)
    }

    /// The first row of `delayed_transfers` whose key is `from` or after it, as its bytes.
    fn try_first_delayed_transfer(
        &self,
        from: DelayedTransferKey,
    ) -> Result<Option<DelayedTransferRowBytes>, redb::Error> {
        let table = self.database.begin_read()?.open_table(DELAYED_TRANSFERS)?;
        // The table is ordered by its key bytes, which order as the keys do.
        let mut rows = table.range::<&[u8; DELAYED_TRANSFER_KEY_BYTES]>(&from.to_bytes()..)?;
        Ok(match rows.next() {
            None => None,
            Some(row) => {
                let (key, delayed_transfer) = row?;
                Some((*key.value(), delayed_transfer.value().to_vec()))
            }
        })
    }

    fn try_next_delayed_sequence_number(&self) -> Result<Option<u64>, redb::Error> {
        let table = self.database.begin_read()?.open_table(DELAYED_META)?;
        Ok(table.get(NEXT_SEQUENCE_NUMBER_KEY)?.map(|row| row.value()))
    }

    /// The body of each of `tx_hashes`, from `txs` or from `tx_bodies`, in one read transaction.
    fn try_map_bodies<T>(
        read: &ReadTransaction,
        tx_hashes: &[TxHash],
        map: impl Fn(TxHash, ActionBody) -> T,
    ) -> Result<Vec<Option<T>>, redb::Error> {
        let (txs, tx_bodies) = (read.open_table(TXS)?, read.open_table(TX_BODIES)?);
        let mut bodies = Vec::with_capacity(tx_hashes.len());
        for tx_hash in tx_hashes {
            let body = match txs.get(tx_hash.as_bytes())? {
                // A signed copy starts with the body. Leave the entire authorization unread.
                Some(row) => Some(or_abort(
                    "txs",
                    ActionBody::decode_from(&mut Reader::new(row.value())),
                )),
                None => tx_bodies
                    .get(tx_hash.as_bytes())?
                    .map(|row| or_abort("tx_bodies", decode_exact(row.value()))),
            };
            bodies.push(body.map(|body| map(*tx_hash, body)));
        }
        Ok(bodies)
    }

    /// The body of each of `tx_hashes` and the keys that signed it, in one read transaction:
    /// from `txs`, or from `tx_bodies` and `proven_signers`.
    fn try_signed_bodies(
        &self,
        tx_hashes: &[TxHash],
    ) -> Result<Vec<Option<(ActionBody, RecordSigners)>>, redb::Error> {
        let read = self.database.begin_read()?;
        let (txs, tx_bodies) = (read.open_table(TXS)?, read.open_table(TX_BODIES)?);
        let proven_signers = read.open_table(PROVEN_SIGNERS)?;
        let mut signed_bodies = Vec::with_capacity(tx_hashes.len());
        for tx_hash in tx_hashes {
            if let Some(row) = txs.get(tx_hash.as_bytes())? {
                let signed = decoded("txs", row.value(), |reader| {
                    let body = ActionBody::decode_from(reader)?;
                    let signers = RoleLists::<StoredSigner>::decode_from(reader)?;
                    Ok::<_, DecodeError>((body, RecordSigners::of_signatures(&signers)))
                });
                signed_bodies.push(Some(signed));
                continue;
            }
            let Some(body_row) = tx_bodies.get(tx_hash.as_bytes())? else {
                signed_bodies.push(None);
                continue;
            };
            let body = or_abort("tx_bodies", decode_exact(body_row.value()));
            let signers_row = proven_signers
                .get(tx_hash.as_bytes())?
                .expect("a row without an authorization is written with the keys that signed");
            let signers = or_abort("proven_signers", decode_exact(signers_row.value()));
            signed_bodies.push(Some((body, signers)));
        }
        Ok(signed_bodies)
    }

    fn try_has_tx(&self, tx_hash: TxHash) -> Result<bool, redb::Error> {
        let read = self.database.begin_read()?;
        Ok(read.open_table(TXS)?.get(tx_hash.as_bytes())?.is_some()
            || read
                .open_table(TX_BODIES)?
                .get(tx_hash.as_bytes())?
                .is_some())
    }

    fn try_headers(&self) -> Result<Vec<(BlockHash, Vec<u8>)>, redb::Error> {
        let table = self.database.begin_read()?.open_table(HEADERS)?;
        let mut rows = Vec::new();
        for row in table.iter()? {
            let (block_hash, stored) = row?;
            rows.push((
                BlockHash::from(*block_hash.value()),
                stored.value().to_vec(),
            ));
        }
        Ok(rows)
    }

    fn try_tx_hashes(&self) -> Result<Vec<TxHash>, redb::Error> {
        let read = self.database.begin_read()?;
        let mut tx_hashes = Vec::new();
        for table in [TXS, TX_BODIES] {
            for row in read.open_table(table)?.iter()? {
                tx_hashes.push(TxHash::from(*row?.0.value()));
            }
        }
        Ok(tx_hashes)
    }

    fn try_pool_members(&self) -> Result<Vec<(TxHash, u64)>, redb::Error> {
        let table = self.database.begin_read()?.open_table(POOL_MEMBERS)?;
        let mut members = Vec::new();
        for row in table.iter()? {
            let (tx_hash, first_seen) = row?;
            members.push((TxHash::from(*tx_hash.value()), first_seen.value()));
        }
        Ok(members)
    }

    /// Each entry of `transfer_status` of `tx_hash`, with its block's hash and its bytes, in
    /// the order of the hashes.
    fn try_transfer_status(
        &self,
        tx_hash: TxHash,
    ) -> Result<Vec<(BlockHash, Vec<u8>)>, redb::Error> {
        let table = self.database.begin_read()?.open_table(TRANSFER_STATUS)?;
        let first = transfer_status_key(tx_hash, BlockHash::from([0; 32]));
        let last = transfer_status_key(tx_hash, BlockHash::from([0xff; 32]));
        let mut entries = Vec::new();
        for row in table.range::<&[u8; TRANSFER_STATUS_KEY_BYTES]>(&first..=&last)? {
            let (key, entry) = row?;
            let (_, block_hash) = key.value().split_at(32);
            let block_hash: [u8; 32] = block_hash
                .try_into()
                .expect("a key of 64 bytes ends with a block hash of 32");
            entries.push((BlockHash::from(block_hash), entry.value().to_vec()));
        }
        Ok(entries)
    }

    fn try_blocks_including(&self, tx_hash: TxHash) -> Result<Vec<(BlockHash, u32)>, redb::Error> {
        let table = self.database.begin_read()?.open_multimap_table(TX_BLOCKS)?;
        let mut blocks = Vec::new();
        for inclusion in table.get(tx_hash.as_bytes())? {
            let inclusion = inclusion?;
            let (hash, position) = inclusion.value();
            blocks.push((BlockHash::from(*hash), position));
        }
        Ok(blocks)
    }

    fn try_main_chain_at(&self, height: Height) -> Result<Option<BlockHash>, redb::Error> {
        let table = self.database.begin_read()?.open_table(MAIN_CHAIN)?;
        Ok(table
            .get(height.0)?
            .map(|row| BlockHash::from(*row.value())))
    }

    fn try_head(&self) -> Result<Option<Vec<u8>>, redb::Error> {
        let table = self.database.begin_read()?.open_table(CHAIN_META)?;
        Ok(table.get(HEAD_KEY)?.map(|row| row.value().to_vec()))
    }

    fn try_proven_by(&self, tx_hash: TxHash) -> Result<Option<BlockHash>, redb::Error> {
        let table = self.database.begin_read()?.open_table(PROVEN_TXS)?;
        Ok(table
            .get(tx_hash.as_bytes())?
            .map(|after| BlockHash::from(*after.value())))
    }

    fn try_checkpoint(&self, last_height: Height) -> Result<Option<Vec<u8>>, redb::Error> {
        let table = self.database.begin_read()?.open_table(CHECKPOINTS)?;
        Ok(table.get(last_height.0)?.map(|row| row.value().to_vec()))
    }

    fn try_checkpoint_heights(&self) -> Result<Vec<Height>, redb::Error> {
        let table = self.database.begin_read()?.open_table(CHECKPOINTS)?;
        let mut heights = Vec::new();
        // The table is ordered by its key, the height.
        for row in table.iter()? {
            heights.push(Height(row?.0.value()));
        }
        Ok(heights)
    }

    fn try_latest_chain_proof(&self) -> Result<Option<Vec<u8>>, redb::Error> {
        let table = self.database.begin_read()?.open_table(CHAIN_META)?;
        Ok(table
            .get(LATEST_CHAIN_PROOF_KEY)?
            .map(|row| row.value().to_vec()))
    }

    fn try_bans(&self) -> Result<Vec<(String, u64)>, redb::Error> {
        let table = self.database.begin_read()?.open_table(BANS)?;
        let mut bans = Vec::new();
        for row in table.iter()? {
            let (ip, banned_at) = row?;
            bans.push((ip.value().to_owned(), banned_at.value()));
        }
        Ok(bans)
    }
}

impl StateStorage for RedbStorage {
    fn account(&self, address: Address) -> AccountRecord {
        self.row(ACCOUNTS, "accounts", address.as_bytes(), decode_account)
            .unwrap_or_default()
    }

    fn account_policy_state(&self, address: Address) -> Option<AccountPolicyState> {
        self.row(
            ACCOUNT_POLICY_STATES,
            "account_policy_states",
            address.as_bytes(),
            AccountPolicyState::decode_from,
        )
    }

    fn watcher(&self, address: Address) -> WatcherState {
        self.row(
            WATCHER_HISTORY,
            "watcher_history",
            address.as_bytes(),
            WatcherState::decode_from,
        )
        .unwrap_or_default()
    }

    fn first_delayed_transfer(
        &self,
        from: DelayedTransferKey,
    ) -> Option<(DelayedTransferKey, DelayedTransfer)> {
        or_abort("delayed_transfers", self.try_first_delayed_transfer(from)).map(|(key, row)| {
            (
                DelayedTransferKey::from_bytes(key),
                decoded("delayed_transfers", &row, DelayedTransfer::decode_from),
            )
        })
    }

    fn next_delayed_sequence_number(&self) -> u64 {
        // The counter with no row is 0, where it starts: that is the rule, and no substitute
        // for a missing value.
        or_abort("delayed_meta", self.try_next_delayed_sequence_number()).unwrap_or(0)
    }
}

impl Storage for RedbStorage {
    fn write(&mut self, ops: Vec<WriteOp>) {
        or_abort("a write", self.try_write(ops));
    }

    fn tx(&self, tx_hash: TxHash) -> Option<Transaction> {
        or_abort("txs", self.try_row(TXS, tx_hash.as_bytes()))
            .map(|bytes| or_abort("txs", decode_exact(&bytes)))
    }

    /// One read transaction for all of `tx_hashes`. Rows without an authorization are in
    /// `tx_bodies`, so they read `None` here.
    fn map_txs<T>(&self, tx_hashes: &[TxHash], map: impl Fn(Option<Transaction>) -> T) -> Vec<T> {
        or_abort("txs", self.try_map_txs(tx_hashes, map))
    }

    /// One read transaction over both tables.
    fn tx_body(&self, tx_hash: TxHash) -> Option<ActionBody> {
        self.tx_bodies(&[tx_hash]).pop().flatten()
    }

    /// One read transaction for all of `tx_hashes`.
    fn tx_bodies(&self, tx_hashes: &[TxHash]) -> Vec<Option<ActionBody>> {
        let read = or_abort("reading bodies", self.database.begin_read());
        or_abort(
            "txs and tx_bodies",
            Self::try_map_bodies(&read, tx_hashes, |_, body| body),
        )
    }

    fn block_bodies(
        &self,
        tx_hashes: &[TxHash],
        canonical: Option<BlockHash>,
    ) -> Vec<Option<BlockBody>> {
        let read = or_abort("reading block bodies", self.database.begin_read());
        let status =
            canonical.map(|_| or_abort("transfer_status", read.open_table(TRANSFER_STATUS)));
        let bodies = Self::try_map_bodies(&read, tx_hashes, |tx_hash, body| {
            BlockBody::new(body, canonical, |hash| {
                let table = status
                    .as_ref()
                    .expect("canonical read opens transfer_status");
                let key = transfer_status_key(tx_hash, hash);
                or_abort("transfer_status", table.get(&key)).is_some_and(|row| {
                    matches!(
                        decoded(
                            "transfer_status",
                            row.value(),
                            TransferStatusEntry::decode_from
                        ),
                        TransferStatusEntry::Requested { .. }
                    )
                })
            })
        });
        or_abort("txs and tx_bodies", bodies)
    }

    /// One read transaction over both tables.
    fn has_tx(&self, tx_hash: TxHash) -> bool {
        or_abort("txs and tx_bodies", self.try_has_tx(tx_hash))
    }

    fn proven_by(&self, tx_hash: TxHash) -> Option<BlockHash> {
        or_abort("proven_txs", self.try_proven_by(tx_hash))
    }

    fn proven_signers(&self, tx_hash: TxHash) -> Option<RecordSigners> {
        or_abort(
            "proven_signers",
            self.try_row(PROVEN_SIGNERS, tx_hash.as_bytes()),
        )
        .map(|bytes| or_abort("proven_signers", decode_exact(&bytes)))
    }

    /// One read transaction for all of `tx_hashes`, over the three tables.
    fn signed_bodies(&self, tx_hashes: &[TxHash]) -> Vec<Option<(ActionBody, RecordSigners)>> {
        or_abort(
            "txs, tx_bodies and proven_signers",
            self.try_signed_bodies(tx_hashes),
        )
    }

    fn pool_members(&self) -> Vec<(TxHash, u64)> {
        or_abort("pool_members", self.try_pool_members())
    }

    fn tx_hashes(&self) -> Vec<TxHash> {
        or_abort("txs", self.try_tx_hashes())
    }

    fn header(&self, block_hash: BlockHash) -> Option<StoredHeader> {
        self.row(
            HEADERS,
            "headers",
            block_hash.as_bytes(),
            decode_stored_header,
        )
    }

    fn aux_pow(&self, block_hash: BlockHash) -> Option<AuxPow> {
        self.row(
            AUX_POWS,
            "aux_pows",
            block_hash.as_bytes(),
            AuxPow::decode_from,
        )
    }

    fn headers(&self) -> Vec<(BlockHash, StoredHeader)> {
        or_abort("headers", self.try_headers())
            .into_iter()
            .map(|(block_hash, bytes)| {
                (block_hash, decoded("headers", &bytes, decode_stored_header))
            })
            .collect()
    }

    fn block_txs(&self, block_hash: BlockHash) -> Option<Vec<TxListEntry>> {
        self.row(
            BLOCK_TXS,
            "block_txs",
            block_hash.as_bytes(),
            decode_tx_list,
        )
    }

    fn blocks_including(&self, tx_hash: TxHash) -> Vec<(BlockHash, u32)> {
        or_abort("tx_blocks", self.try_blocks_including(tx_hash))
    }

    fn main_chain_at(&self, height: Height) -> Option<BlockHash> {
        or_abort("main_chain", self.try_main_chain_at(height))
    }

    fn head(&self) -> Option<ChainHead> {
        or_abort("chain_meta", self.try_head())
            .map(|bytes| decoded("chain_meta", &bytes, decode_chain_head))
    }

    fn block_undo(&self, block_hash: BlockHash) -> Option<BlockUndo> {
        self.row(
            BLOCK_UNDO,
            "block_undo",
            block_hash.as_bytes(),
            decode_block_undo,
        )
    }

    fn block_signer_keys(&self, block_hash: BlockHash) -> Option<Vec<SignerKeys>> {
        self.row(
            BLOCK_SIGNER_KEYS,
            "block_signer_keys",
            block_hash.as_bytes(),
            decode_block_signer_keys,
        )
    }

    fn block_releases(&self, block_hash: BlockHash) -> Option<Vec<ReleaseListEntry>> {
        self.row(
            BLOCK_RELEASES,
            "block_releases",
            block_hash.as_bytes(),
            decode_block_releases,
        )
    }

    fn transfer_status(&self, tx_hash: TxHash) -> Vec<(BlockHash, TransferStatusEntry)> {
        or_abort("transfer_status", self.try_transfer_status(tx_hash))
            .into_iter()
            .map(|(block_hash, bytes)| {
                (
                    block_hash,
                    decoded("transfer_status", &bytes, TransferStatusEntry::decode_from),
                )
            })
            .collect()
    }

    fn bans(&self) -> Vec<(IpAddr, u64)> {
        or_abort("bans", self.try_bans())
            .into_iter()
            .map(|(ip, banned_at)| (or_abort("bans", ip.parse()), banned_at))
            .collect()
    }

    fn proven_range(&self, after: BlockHash) -> Option<ProvenRange> {
        self.row(
            PROVEN_RANGES,
            "proven_ranges",
            after.as_bytes(),
            ProvenRange::decode_from,
        )
    }

    fn block_records(&self, block_hash: BlockHash) -> Option<Vec<AuthorizationRecord>> {
        self.row(
            BLOCK_RECORDS,
            "block_records",
            block_hash.as_bytes(),
            decode_block_records,
        )
    }

    fn checkpoint(&self, last_height: Height) -> Option<ChainProof> {
        or_abort("checkpoints", self.try_checkpoint(last_height))
            .map(|bytes| or_abort("checkpoints", decode_exact(&bytes)))
    }

    fn checkpoint_heights(&self) -> Vec<Height> {
        or_abort("checkpoints", self.try_checkpoint_heights())
    }

    fn chain_proof(&self) -> Option<ChainProof> {
        or_abort("chain_meta", self.try_latest_chain_proof())
            .map(|bytes| or_abort("chain_meta", decode_exact(&bytes)))
    }
}

/// A row of `delayed_transfers` as the file holds it: the key bytes and the row bytes.
type DelayedTransferRowBytes = ([u8; DELAYED_TRANSFER_KEY_BYTES], Vec<u8>);

/// Whether a write holding the op is synced to disk before it returns: one that changes the
/// chain or the execution state, or what the node holds of the proven chain, which is written
/// with the state it authorizes (design §8.5 step 6) and dropped with the blocks it covers. The
/// pool, the bans and a held transaction cost only a fetch when lost.
const fn must_survive_a_crash(op: &WriteOp) -> bool {
    match op {
        WriteOp::PutTx { .. }
        | WriteOp::PutProvenBody { .. }
        | WriteOp::DeleteTx { .. }
        | WriteOp::PutPoolMember { .. }
        | WriteOp::DeletePoolMember { .. }
        | WriteOp::PutBan { .. } => false,
        WriteOp::PutBlock { .. }
        | WriteOp::SetBlockStatus { .. }
        | WriteOp::ConnectHead { .. }
        | WriteOp::DisconnectHead { .. }
        | WriteOp::PutStateRow(_)
        | WriteOp::PutBlockUndo { .. }
        | WriteOp::DeleteBlockUndo { .. }
        | WriteOp::PutBlockSignerKeys { .. }
        | WriteOp::DeleteBlockSignerKeys { .. }
        | WriteOp::PutBlockReleases { .. }
        | WriteOp::DeleteBlockReleases { .. }
        | WriteOp::PutTransferStatus { .. }
        | WriteOp::DeleteTransferStatus { .. }
        | WriteOp::PutProvenRange { .. }
        | WriteOp::DeleteProvenRange { .. }
        | WriteOp::PutBlockRecords { .. }
        | WriteOp::DeleteBlockRecords { .. }
        | WriteOp::PutCheckpoint { .. }
        | WriteOp::DeleteCheckpoint { .. }
        | WriteOp::PutChainProof { .. }
        | WriteOp::DeleteChainProof => true,
    }
}

/// A signer read from a stored authorization. Keep the key and consume its signature
/// without allocating or copying the signature bytes.
struct StoredSigner(PublicKey);

impl Decode for StoredSigner {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let key = PublicKey::decode_from(reader)?;
        reader.take(key.scheme().signature_bytes())?;
        Ok(Self(key))
    }
}

impl AsRef<PublicKey> for StoredSigner {
    fn as_ref(&self) -> &PublicKey {
        &self.0
    }
}

fn or_abort<T, E: fmt::Display>(doing: &str, result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => {
            error!(target: "storage", %error, "storage failed on {doing}; aborting");
            std::process::abort()
        }
    }
}

/// The `transfer_status` key of the entry of block `block_hash` for the transfer `tx_hash`
/// requested: the transaction's hash, then the block's hash, so that one transfer's entries are one
/// range.
fn transfer_status_key(tx_hash: TxHash, block_hash: BlockHash) -> [u8; TRANSFER_STATUS_KEY_BYTES] {
    let mut key = [0; TRANSFER_STATUS_KEY_BYTES];
    key[..32].copy_from_slice(tx_hash.as_bytes());
    key[32..].copy_from_slice(block_hash.as_bytes());
    key
}

/// A whole row, decoded.
fn decoded<T, E: From<DecodeError> + fmt::Display>(
    table: &str,
    bytes: &[u8],
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, E>,
) -> T {
    let mut reader = Reader::new(bytes);
    let row = decode(&mut reader).and_then(|row| match reader.remaining_len() {
        0 => Ok(row),
        num_bytes => Err(DecodeError::TrailingBytes { num_bytes }.into()),
    });
    or_abort(table, row)
}

#[cfg(test)]
#[path = "redb_storage_test.rs"]
mod tests;
