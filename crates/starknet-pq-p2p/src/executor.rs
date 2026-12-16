//! The executor (design §4.2): the account state after the current tip, and the two operations
//! that move it with the tip.
//!
//! The state lives in the tables `accounts`, `account_configs`, `delayed_transfers` and
//! `delayed_meta`; the executor keeps a cache of account records in front of the first, and
//! reads the others from the storage. It reads the execution state alone, through
//! [`StateStorage`]: executing a block needs the state and the block, and nothing of node
//! storage. [`Executor::apply_kinds`] is a block's state validation: it runs the release
//! phase, checks the rules of each transaction in order and the Gas rule on the block, and
//! either changes the state or reports the block invalid and leaves the state untouched. It
//! also returns the block's undo record: every state row the block wrote, as it
//! was before the block. [`Executor::revert`] undoes the tip block from that record, which the
//! caller reads from node storage. Both return the writes, which the node puts in the same
//! storage write as the tip move.
//!
//! Gas is a function of a transaction's body and of the state it executes against (design
//! §4.1): a transfer to an address with no record creates the record and pays for it. A record
//! exists exactly when it is not the empty one, since amounts and the reward are positive.
//!
//! What a transaction pays (design §4.2, §6.4): its gas at the block's base price, which is
//! burned, and its gas at its priority fee, which goes to the block's producer.

use ledger_core::{GasAmount, GasPrice};
use std::collections::HashMap;

use crate::block::BlockHeader;
use crate::block_state::BlockState;
use crate::hash::{Address, Digest, TxHash};
use crate::release_outcome::{ReleaseListEntry, outcomes_of, release_commitment};
use crate::release_phase::run_release_phase;
use crate::rules::ConsensusRules;
use crate::storage::{AccountRecord, BlockUndo, StateRow, StateStorage, WriteOp};
use crate::transaction::{ActionBody, Amount, TransactionBody};
use crate::transfer_status::TransferStatusEntry;
use crate::tx_execution::{
    ExecutionParams, Pricing, ResolvedSigners, Signers, TxFailure, TxOutcome, execute_signed_tx,
    execute_tx,
};
use crate::tx_list_entry::TxListEntry;

/// Why a block failed state validation (design §4.1): the rule, and for a transaction's rule
/// the index of the transaction that failed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateFailure {
    /// The header's `gas_used` is not the sum of the gas of its transactions, which is `found`.
    GasMismatch {
        header_gas_used: GasAmount,
        found: u128,
    },
    /// The header's `gas_used` is above `block_gas_limit`.
    GasAboveLimit,
    /// The header differs from `expected`, the root of the block's final release outcomes
    /// ([`release_commitment`](crate::release_outcome::release_commitment)).
    ReleaseCommitmentMismatch { expected: Digest },
    /// A balance or a nonce would overflow.
    Overflow { index: usize },
    /// A transaction of the account design is invalid at its point ([`Executor::apply_kinds`]).
    Tx { index: usize, failure: TxFailure },
    /// The release phase of the block found the state breaking one of its own rules
    /// ([`Executor::apply_kinds`]): no block is valid on such a state.
    Release { failure: TxFailure },
}

/// What a block that a producer builds holds of a selection, and what its header must carry
/// of its execution ([`Executor::block_fields`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockFields {
    /// The header's `gas_used`: the sum of the gas of the transactions the block holds, at most
    /// the block gas limit.
    pub gas_used: GasAmount,
    /// The header's `release_commitment`: the commitment to the final outcomes of the block's
    /// release phase.
    pub release_commitment: Digest,
    /// What the transactions the block holds pay its reward address above the block reward
    /// (design §6.4): the sum over them of gas times priority fee, at most `u128::MAX`.
    pub priority_fees: u128,
    /// The indices, ascending, of the transactions of the selection that the block leaves
    /// out. It holds the others, in the selection's order.
    pub left_out: Vec<usize>,
    /// The indices, ascending, of those of `left_out` that failed a rule of execution. The
    /// others passed and did not fit: the gas limit, or the sum of the priority fees.
    pub failed: Vec<usize>,
}

/// A block that passed [`Executor::apply_kinds`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedBlock {
    /// Every state row the block wrote, then its undo record, then the keys that signed its
    /// transactions ([`WriteOp::PutBlockSignerKeys`]), then its list of releases
    /// ([`WriteOp::PutBlockReleases`]).
    pub writes: Vec<WriteOp>,
    /// The keys that signed each of the block's transactions, in block order.
    pub signers: Vec<ResolvedSigners>,
    /// Every hash and local effect in examination order, including reschedules.
    /// Only final outcomes enter the header commitment.
    pub releases: Vec<ReleaseListEntry>,
}

/// A transaction of the account design as a block executes it: its body, and the keys whose
/// signatures on it were verified or proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedBody<'a> {
    pub body: &'a TransactionBody,
    pub signers: Signers,
}

impl<'a> SignedBody<'a> {
    /// The active transaction format permits exactly one key per signing role.
    pub(crate) fn from_entry(body: &'a TransactionBody, entry: &TxListEntry) -> Option<Self> {
        Some(Self {
            body,
            signers: entry.signers().as_signers()?,
        })
    }
}

/// The account state after the tip, as a cache over the `accounts` table.
#[derive(Debug)]
pub struct Executor {
    cache: HashMap<Address, AccountRecord>,
    cache_capacity: usize,
}

impl Executor {
    /// An executor whose cache holds at most `cache_capacity` records.
    pub fn new(cache_capacity: usize) -> Self {
        Self {
            cache: HashMap::new(),
            cache_capacity,
        }
    }

    /// The account's record at the tip.
    pub fn view(&self, storage: &impl StateStorage, address: Address) -> AccountRecord {
        self.cache
            .get(&address)
            .cloned()
            .unwrap_or_else(|| storage.account(address))
    }

    /// Applies the block after the tip: the release phase ([`crate::release_phase`]) on the
    /// state the parent left, then
    /// `transactions` in order, each with the keys that signed it, then the producer's income.
    /// The header's `release_commitment` must be the commitment to the final outcomes of the phase.
    /// The rules of each transaction are [`crate::tx_execution`]'s, in a block of the header's
    /// timestamp and base price. Executing reads bodies and signers only: a signature is
    /// verified, or proven, before. On success the state is the one after the block, and the
    /// returned writes hold every state row the block wrote, then its undo record, the same
    /// rows as they were before the block, in key order, then the keys that signed each
    /// transaction, as bits under the configs in force at its point, the block's list of
    /// releases, and its entries in the status index: one for each transfer it requested that
    /// waits, and one for each row its release phase examined. On failure the state is
    /// unchanged.
    pub fn apply_kinds(
        &mut self,
        storage: &impl StateStorage,
        rules: &impl ConsensusRules,
        params: &ExecutionParams,
        block_gas_limit: GasAmount,
        header: &BlockHeader,
        transactions: &[SignedBody<'_>],
    ) -> Result<AppliedBlock, StateFailure> {
        let pricing = Pricing::InBlock {
            base_price: header.base_price,
        };
        let mut state = BlockState::new(self, storage);
        let releases = run_release_phase(&mut state, params, header.timestamp)
            .map_err(|failure| StateFailure::Release { failure })?;
        check_release_commitment(header, release_commitment(&outcomes_of(&releases)))?;
        let ExecutedTransactions {
            block_totals,
            signers,
            delayed_requests,
        } = execute_transactions(&mut state, params, pricing, header.timestamp, transactions)?;
        close_block(&mut state, rules, block_gas_limit, header, block_totals)?;
        let (rows, rows_before) = state.into_rows();
        let block_hash = header.hash();
        let mut writes = self.write_block(header, rows, rows_before);
        writes.push(WriteOp::PutBlockSignerKeys {
            block_hash,
            signer_keys: signers.iter().map(|signers| signers.signer_keys).collect(),
        });
        writes.push(WriteOp::PutBlockReleases {
            block_hash,
            releases: releases.clone(),
        });
        let requested = delayed_requests.into_iter().map(|(tx_hash, release_time)| {
            (tx_hash, TransferStatusEntry::Requested { release_time })
        });
        let examined = releases.iter().map(|release| {
            (
                release.tx_hash,
                TransferStatusEntry::Examined(release.effect),
            )
        });
        writes.extend(requested.chain(examined).map(|(tx_hash, entry)| {
            WriteOp::PutTransferStatus {
                tx_hash,
                block_hash,
                entry,
            }
        }));
        Ok(AppliedBlock {
            writes,
            signers,
            releases,
        })
    }

    /// The block a producer builds after the tip from `selection`, stamped `now`, in seconds
    /// since the Unix epoch, at `base_price`: which of the selection it holds, and what
    /// [`Self::apply_kinds`] requires of its header. The release phase runs, then the
    /// selection in order, once, each transaction against the state the phase and the ones
    /// the block holds left. A transaction that fails there is left out, with nothing it
    /// wrote kept, and so is one whose priority fee would overflow the sum of the block's.
    /// The first transaction whose gas would take the block's above `block_gas_limit` is left
    /// out with every one after it. Nothing is written.
    ///
    /// # Errors
    ///
    /// [`StateFailure::Release`] when the release phase finds the state breaking one of its
    /// rules: no block on this tip at this time is valid.
    pub fn block_fields(
        &self,
        storage: &impl StateStorage,
        params: &ExecutionParams,
        block_gas_limit: GasAmount,
        base_price: GasPrice,
        now: u64,
        selection: &[SignedBody<'_>],
    ) -> Result<BlockFields, StateFailure> {
        let mut state = BlockState::new(self, storage);
        let releases = run_release_phase(&mut state, params, now)
            .map_err(|failure| StateFailure::Release { failure })?;
        let pricing = Pricing::InBlock { base_price };
        let mut gas = GasAmount(0);
        let mut priority_fees = 0u128;
        let mut left_out = Vec::new();
        let mut failed = Vec::new();
        for (index, transaction) in selection.iter().enumerate() {
            let Ok(outcome) = execute_tx(
                &mut state,
                params,
                pricing,
                now,
                transaction.body.action_body(),
                transaction.signers,
            ) else {
                // A failed transaction left the state as it was.
                left_out.push(index);
                failed.push(index);
                continue;
            };
            let gas_with = gas
                .checked_add(outcome.gas)
                .filter(|gas_with| *gas_with <= block_gas_limit);
            let priority_fees_with = priority_fees.checked_add(outcome.priority_fee);
            let (Some(gas_with), Some(priority_fees_with)) = (gas_with, priority_fees_with) else {
                // The transaction passed and is not held: its writes, the ones since the
                // checkpoint its execution made, are taken back.
                state.rollback();
                left_out.push(index);
                if gas_with.is_none() {
                    left_out.extend(index + 1..selection.len());
                    break;
                }
                continue;
            };
            (gas, priority_fees) = (gas_with, priority_fees_with);
        }
        Ok(BlockFields {
            gas_used: gas,
            release_commitment: release_commitment(&outcomes_of(&releases)),
            priority_fees,
            left_out,
            failed,
        })
    }

    /// The rows the release phase of a block after the tip stamped `now`, in seconds since
    /// the Unix epoch, would examine, in order: each with its hash and local effect. The
    /// final outcomes are what the block's `release_commitment` commits to. Nothing is written.
    ///
    /// # Errors
    ///
    /// [`StateFailure::Release`] when the phase finds the state breaking one of its rules.
    pub fn releases(
        &self,
        storage: &impl StateStorage,
        params: &ExecutionParams,
        now: u64,
    ) -> Result<Vec<ReleaseListEntry>, StateFailure> {
        let mut state = BlockState::new(self, storage);
        run_release_phase(&mut state, params, now)
            .map_err(|failure| StateFailure::Release { failure })
    }

    /// Checks one transaction of the account design against the state at the tip, as
    /// admission does (design §4.4 step 4): every rule of [`crate::tx_execution`], with the
    /// most the transaction can pay in place of its fee, in a block that would be stamped
    /// `now`, in seconds since the Unix epoch. No release phase runs first: the check is
    /// against the tip's state as it is. Returns what it would take: its gas at the tip's
    /// state, and whether it would wait. Nothing is written.
    pub fn check_kind_at_tip(
        &self,
        storage: &impl StateStorage,
        params: &ExecutionParams,
        now: u64,
        transaction: SignedBody<'_>,
    ) -> Result<TxOutcome, TxFailure> {
        let TransactionBody::Action(body) = transaction.body;
        self.check_action_at_tip(storage, params, now, body, transaction.signers)
    }

    /// [`Self::check_kind_at_tip`] of the action with `body`, signed by `signers`: for a
    /// caller that holds the body inside a transaction, which borrows it and copies nothing.
    pub fn check_action_at_tip(
        &self,
        storage: &impl StateStorage,
        params: &ExecutionParams,
        now: u64,
        body: &ActionBody,
        signers: Signers,
    ) -> Result<TxOutcome, TxFailure> {
        let mut state = BlockState::new(self, storage);
        execute_tx(&mut state, params, Pricing::AtMost, now, body, signers)
    }

    /// The writes of a block that passed: the rows it wrote, which also go to the cache, and
    /// then its undo record, the same rows as they were before the block.
    fn write_block(
        &mut self,
        header: &BlockHeader,
        rows: Vec<StateRow>,
        rows_before: Vec<StateRow>,
    ) -> Vec<WriteOp> {
        let mut ops = self.commit(rows);
        ops.push(WriteOp::PutBlockUndo {
            block_hash: header.hash(),
            undo: BlockUndo { rows_before },
        });
        ops
    }

    /// Reverts the tip block, whose header is `header`, from `undo`, its undo record: every
    /// row the block wrote is written back as it was before the block, which deletes a row
    /// that was absent. The state is then the one after the parent. The returned writes hold
    /// the state rows and then delete the undo record, the keys that signed the block's
    /// transactions, its list of releases, and its entry in the status index for each of
    /// `transfer_hashes`: the hashes of its transactions and of the transfers its release phase
    /// examined, which an entry of the block can only be of. A hash the block has no entry for
    /// deletes nothing. No transaction is read, and neither is the state.
    pub fn revert(
        &mut self,
        header: &BlockHeader,
        undo: BlockUndo,
        transfer_hashes: &[TxHash],
    ) -> Vec<WriteOp> {
        let block_hash = header.hash();
        let mut ops = self.commit(undo.rows_before);
        ops.push(WriteOp::DeleteBlockUndo { block_hash });
        ops.push(WriteOp::DeleteBlockSignerKeys { block_hash });
        ops.push(WriteOp::DeleteBlockReleases { block_hash });
        ops.extend(
            transfer_hashes
                .iter()
                .map(|&tx_hash| WriteOp::DeleteTransferStatus {
                    tx_hash,
                    block_hash,
                }),
        );
        ops
    }

    /// Returns `rows` as writes, in key order, and moves the account rows among them into the
    /// cache. A row of another state table is written and not cached.
    fn commit(&mut self, mut rows: Vec<StateRow>) -> Vec<WriteOp> {
        let num_account_rows = rows
            .iter()
            .filter(|row| matches!(row, StateRow::Account(..)))
            .count();
        if self.cache.len().saturating_add(num_account_rows) > self.cache_capacity {
            self.cache.clear();
        }
        rows.sort_by_key(StateRow::key);
        rows.into_iter()
            .map(|row| {
                if self.cache_capacity > 0 {
                    match &row {
                        StateRow::Account(address, record) => {
                            self.cache.insert(*address, record.clone());
                        }
                        // The cache holds account records alone: a row of another state
                        // table is read from the storage each time.
                        StateRow::AccountConfig(..)
                        | StateRow::Watcher(..)
                        | StateRow::DelayedTransfer(..)
                        | StateRow::DelayedSequence(_) => {}
                    }
                }
                WriteOp::PutStateRow(row)
            })
            .collect()
    }
}

/// What the transactions of a block came to.
#[derive(Clone, Copy, Debug)]
struct BlockTotals {
    num_txs: usize,
    /// The sum of their gas.
    gas_sum: u128,
    /// The sum of the producer's part of their fees.
    priority_fees: u128,
}

/// What the transactions of a block came to: their totals, the keys that signed each, and
/// each transfer that waits, with its hash, in block order.
struct ExecutedTransactions {
    block_totals: BlockTotals,
    signers: Vec<ResolvedSigners>,
    delayed_requests: Vec<(TxHash, u64)>,
}

/// Executes `transactions` in order against `state`, in a block stamped `now` under `pricing`,
/// and returns what they came to, or the failure of the first that fails.
fn execute_transactions(
    state: &mut BlockState<'_, impl StateStorage>,
    params: &ExecutionParams,
    pricing: Pricing,
    now: u64,
    transactions: &[SignedBody<'_>],
) -> Result<ExecutedTransactions, StateFailure> {
    let mut gas_sum = 0u128;
    let mut priority_fees = 0u128;
    let mut signers = Vec::with_capacity(transactions.len());
    let mut delayed_requests = Vec::new();
    for (index, transaction) in transactions.iter().enumerate() {
        let (outcome, tx_signers) = execute_signed_tx(
            state,
            params,
            pricing,
            now,
            transaction.body.action_body(),
            transaction.signers,
        )
        .map_err(|failure| StateFailure::Tx { index, failure })?;
        gas_sum += u128::from(outcome.gas.0);
        priority_fees = priority_fees
            .checked_add(outcome.priority_fee)
            .ok_or(StateFailure::Overflow { index })?;
        signers.push(tx_signers);
        if let Some(release_time) = outcome.release_time {
            delayed_requests.push((transaction.body.tx_hash(), release_time));
        }
    }
    let block_totals = BlockTotals {
        num_txs: transactions.len(),
        gas_sum,
        priority_fees,
    };
    Ok(ExecutedTransactions {
        block_totals,
        signers,
        delayed_requests,
    })
}

/// Check the header against `expected`, the root of the block's final release outcomes.
fn check_release_commitment(header: &BlockHeader, expected: Digest) -> Result<(), StateFailure> {
    if header.release_commitment != expected {
        return Err(StateFailure::ReleaseCommitmentMismatch { expected });
    }
    Ok(())
}

/// What follows a block's last transaction: the Gas rule on the block, then the producer's
/// income.
fn close_block(
    state: &mut BlockState<'_, impl StateStorage>,
    rules: &impl ConsensusRules,
    block_gas_limit: GasAmount,
    header: &BlockHeader,
    block_totals: BlockTotals,
) -> Result<(), StateFailure> {
    // The Gas rule on the block: the header's `gas_used` is the sum, within the limit.
    if block_totals.gas_sum != u128::from(header.gas_used.0) {
        return Err(StateFailure::GasMismatch {
            header_gas_used: header.gas_used,
            found: block_totals.gas_sum,
        });
    }
    if header.gas_used > block_gas_limit {
        return Err(StateFailure::GasAboveLimit);
    }
    // The reward and the priority fees are credited after the transactions: the producer
    // cannot spend them in the same block.
    let overflow = StateFailure::Overflow {
        index: block_totals.num_txs,
    };
    let income = block_totals
        .priority_fees
        .checked_add(rules.block_reward(header))
        .ok_or(overflow)?;
    let mut producer = state.account(header.reward_address);
    producer.balance = Amount(producer.balance.checked_add(income).ok_or(overflow)?);
    state.set_account(header.reward_address, producer);
    Ok(())
}

#[cfg(test)]
#[path = "executor_test.rs"]
mod tests;
