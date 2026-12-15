//! Block production (design §6.5, §6.8): the template a producer builds on the tip, the
//! candidates it makes for the reward addresses miners name, and storing its own block once a
//! proof of work comes for one.

use ledger_core::GasPrice;
use std::collections::HashSet;
use std::sync::Arc;

use crate::candidate_book::Candidate;
use crate::executor::SignedBody;
use crate::hash::{Address, BlockHash, TxHash};
use crate::merkle::tx_list_root;
use crate::pool::priority_fee;
use crate::producer::{
    BlockContent, BuiltBlock, SharedTemplate, Template, TemplateCandidate, select_transactions,
};
use crate::rules::ConsensusRules;
use crate::storage::{BlockStatus, Storage, StoredHeader, WriteOp};
use crate::tx_list_entry::TxListEntry;
use starknet_pq_pow::aux_pow::{AuxPow, AuxPowError};
use starknet_pq_pow::submitted_aux_pow::{SubmittedAuxPowError, read_submitted_aux_pow};

use crate::node::{
    Action, AddressCandidate, AuxProofRefusal, CandidateRefusal, Node, NotStored, ProducerState,
    Relay,
};

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    /// The block candidate that pays `reward_address`, for a caller that mines it (design
    /// §6.8); `now` is in seconds since the Unix epoch. It is a header of the producer's
    /// template for that address, stamped at the template's time, so it costs one header
    /// hash: no transaction is chosen or executed for it. The time is the template's because
    /// what the block releases and what its transactions do depend on it.
    ///
    /// While a tip stands, an address is answered with the candidate it was answered with
    /// before, timestamp included, unless one of two things happened. At least the refresh
    /// time ([`crate::config::ProducerConfig::candidate_refresh`]) passed since that
    /// candidate was made and the template's transactions are no longer the candidate's; or
    /// a transaction of the candidate left the pool, evicted or replaced, so that its block
    /// might not be stored (design §6.5). The address then gets a new candidate, and the
    /// earlier ones stay remembered, since a proof of work may still come for them. The
    /// clock alone makes no new candidate. A new tip, or block production that stops,
    /// forgets every candidate.
    pub fn candidate_for(
        &mut self,
        reward_address: Address,
        now: u64,
    ) -> Result<AddressCandidate, CandidateRefusal> {
        // A sync may have started since the template was last rebuilt (design §3.7).
        if !self.is_synced() {
            return Err(CandidateRefusal::NoTemplate);
        }
        // A template that holds a transaction the pool lost is rebuilt before a candidate
        // is made of it, without waiting for the next tick.
        if self
            .producer_template()
            .is_some_and(|shared| self.holds_a_transaction_the_pool_lost(shared))
        {
            self.rebuild_template(now, false);
        }
        let (Some(producer_config), Some(shared)) =
            (self.config.producer, self.producer_template().cloned())
        else {
            return Err(CandidateRefusal::NoTemplate);
        };
        let producer = self
            .producer
            .as_ref()
            .expect("a node with a template is a producer");
        let refresh_secs = producer_config.candidate_refresh.get();
        let standing = producer
            .candidates
            .latest_of(reward_address)
            .filter(|latest| {
                // A local timer: a clock that went back counts as no time passed.
                let refresh_passed = now.saturating_sub(latest.made_at()) >= refresh_secs;
                (latest.template().tx_list == shared.tx_list || !refresh_passed)
                    && !self.holds_a_transaction_the_pool_lost(latest.template())
            })
            .cloned();
        if let Some(candidate) = standing {
            let credit = self.credit_of(&candidate)?;
            return Ok(Self::address_candidate_of(&candidate, credit, None));
        }
        // As for a template: a block stamped further ahead of the clock than nodes accept
        // is not built yet (design §6.3). The candidate is stamped at the template's time,
        // which was in the bound when the template was built, so this refuses only a clock
        // that went back.
        if shared.timestamp > now.saturating_add(self.config.max_future_timestamp_secs) {
            return Err(CandidateRefusal::NoTemplate);
        }
        let candidate = Candidate::new(shared, reward_address, now);
        // Before the candidate is remembered: a refusal changes nothing.
        let credit = self.credit_of(&candidate)?;
        let producer = self.producer.as_mut().expect("checked above");
        let insertion = producer.candidates.insert(candidate.clone());
        if insertion.forgotten.is_some() {
            producer.forget_unlisted_candidate_txs();
        }
        Ok(Self::address_candidate_of(
            &candidate,
            credit,
            insertion.forgotten,
        ))
    }

    /// What the block of `candidate` credits its reward address (design §6.4).
    fn credit_of(&self, candidate: &Candidate) -> Result<u128, CandidateRefusal> {
        candidate
            .template()
            .content
            .priority_fees
            .checked_add(self.rules.block_reward(candidate.header()))
            .ok_or(CandidateRefusal::IncomeOverflows)
    }

    fn address_candidate_of(
        candidate: &Candidate,
        credit: u128,
        forgotten: Option<BlockHash>,
    ) -> AddressCandidate {
        AddressCandidate {
            block_hash: candidate.block_hash(),
            header: *candidate.header(),
            height: candidate.template().height,
            credit,
            forgotten,
        }
    }

    /// What the candidates of the producer's template share; `None` while the node has no
    /// template: it is not a producer, is syncing, or block production is stopped.
    pub(super) fn producer_template(&self) -> Option<&Arc<SharedTemplate>> {
        let producer = self.producer.as_ref()?;
        producer.template.as_ref()?;
        Some(
            producer
                .last_shared
                .as_ref()
                .expect("a producer with a template keeps the shared part it was made from"),
        )
    }

    /// Whether a transaction of `template` is no longer in the pool: it was evicted or
    /// replaced since the template was built.
    fn holds_a_transaction_the_pool_lost(&self, template: &SharedTemplate) -> bool {
        template
            .tx_list
            .iter()
            .any(|entry| !self.pool.contains(entry.tx_id))
    }

    /// The candidate whose block hash is `block_hash`, if this producer made it for a reward
    /// address on the current tip ([`Node::candidate_for`]) and still remembers it.
    pub fn address_candidate(&self, block_hash: BlockHash) -> Option<&Candidate> {
        self.producer.as_ref()?.candidates.get(block_hash)
    }

    /// A proof of work came for the candidate `block_hash`, which [`Node::candidate_for`]
    /// answered with (design §6.8); `aux_pow_bytes` are the proof as pool software sends it
    /// ([`read_submitted_aux_pow`]), and `now` is in seconds since the Unix epoch. When the proof
    /// passes the AuxPoW check of design §6.1, which includes that it names the chain's slot of
    /// the aux tree, the candidate's block is stored with the AuxPoW the proof reads as,
    /// becomes the tip and is relayed (design §6.5). Returns the block's hash, which is
    /// `block_hash`.
    ///
    /// The candidate is looked up before the proof is read, as Namecoin's `submitauxblock`
    /// does. A proof that fails says nothing about the candidate, which stays held: another
    /// proof may still complete it.
    ///
    /// # Errors
    ///
    /// An [`AuxProofRefusal`]; the node is then as it was, but for
    /// [`AuxProofRefusal::NotConnected`], where the block is stored and is not the tip.
    pub fn aux_proof_submitted(
        &mut self,
        block_hash: BlockHash,
        aux_pow_bytes: &[u8],
        now: u64,
    ) -> Result<BlockHash, AuxProofRefusal> {
        // As for a candidate: a sync may have started since the template was last rebuilt
        // (design §3.7).
        if !self.is_synced() {
            return Err(AuxProofRefusal::Syncing);
        }
        let tip_hash = self.chain.tip().hash;
        let template = self
            .address_candidate(block_hash)
            .filter(|candidate| candidate.header().parent_hash == tip_hash)
            .map(|candidate| {
                SharedTemplate::clone(candidate.template())
                    .into_template(candidate.reward_address())
            })
            .ok_or(AuxProofRefusal::UnknownCandidate)?;
        let aux_pow = read_submitted_aux_pow(aux_pow_bytes).map_err(|error| match error {
            // A transaction that reads and is no coinbase is a proof that fails, as the
            // reference nodes answer one, not bytes that are no proof.
            SubmittedAuxPowError::NotACoinbase(not_a_coinbase) => {
                AuxProofRefusal::ProofFails(AuxPowError::NotACoinbase(not_a_coinbase))
            }
            undecodable => AuxProofRefusal::Undecodable(undecodable),
        })?;
        let chain_id = self.rules.chain_id();
        aux_pow
            .check(&block_hash, chain_id, template.header.difficulty_target)
            .map_err(AuxProofRefusal::ProofFails)?;
        self.store_own_block(template, aux_pow, now)
            .map_err(|not_stored| match not_stored {
                NotStored::TransactionGone => AuxProofRefusal::TransactionGone,
                NotStored::NotConnected => AuxProofRefusal::NotConnected,
            })
    }

    /// Stores the block of `template`, a candidate on the current tip, with `aux_pow`, which the
    /// caller checked, and makes it the tip.
    fn store_own_block(
        &mut self,
        template: Template,
        aux_pow: AuxPow,
        now: u64,
    ) -> Result<BlockHash, NotStored> {
        let header = template.header;
        let block_hash = header.hash();
        let tip = self.chain.tip();
        // A second AuxPoW of a block that is stored and did not become the tip: its state
        // validation failed, and another AuxPoW does not change that.
        if self.chain.contains(block_hash) {
            return Err(NotStored::NotConnected);
        }
        // The candidate's transactions were in the pool when it was built; one may have left it
        // since (replaced, failed in a later template, or aged out) and lost its row. It is
        // written again from where the node still holds it, in the same write as the block: a
        // stored block's transactions are in `txs` (design §5.1).
        let candidate_txs = self
            .producer
            .as_ref()
            .map(|producer| &producer.candidate_txs);
        let candidate_tx = |tx_id: &TxHash| candidate_txs.and_then(|txs| txs.get(tx_id));
        let gone = template.tx_list.iter().any(|entry| {
            !self.storage.has_tx(entry.tx_id)
                && self.pending.held_copy(entry).is_none()
                && !self.waiting.contains(entry.tx_id)
                && candidate_tx(&entry.tx_id).is_none()
        });
        if gone {
            return Err(NotStored::TransactionGone);
        }
        let mut ops = Vec::new();
        for entry in &template.tx_list {
            let tx_id = &entry.tx_id;
            if self.storage.has_tx(*tx_id) {
                continue;
            }
            if let Some(transaction) = self.pending.unhold(entry) {
                ops.push(WriteOp::PutTx { transaction });
            } else if let Some(transaction) = self.waiting.get(*tx_id) {
                ops.push(WriteOp::PutTx {
                    transaction: transaction.clone(),
                });
            } else if let Some(transaction) = candidate_tx(tx_id) {
                ops.push(WriteOp::PutTx {
                    transaction: transaction.clone(),
                });
            }
        }
        let stored = StoredHeader {
            header,
            height: template.height,
            total_work: tip.total_work.plus(header.difficulty_target.work()),
            status: BlockStatus::Stored,
        };
        ops.push(WriteOp::PutBlock {
            block_hash,
            stored,
            aux_pow: Some(Box::new(aux_pow)),
            tx_list: template.tx_list,
        });
        self.storage.write(ops);
        self.chain.insert(block_hash, stored);
        self.first_seen_at_height
            .entry(template.height)
            .or_insert(block_hash);
        // We validated it ourselves: it goes to all peers once it is connected.
        self.relay.insert(block_hash, Relay::NotForwarded);
        self.activate_best_chain(Some(block_hash), now);
        // A new tip drops expired pool transactions, which may move to `held`.
        self.forget_past_held_cap(now);
        if self.chain.is_on_main_chain(block_hash) {
            Ok(block_hash)
        } else {
            Err(NotStored::NotConnected)
        }
    }

    /// The pool changed: rebuild now if allowed, else at the next tick (design §6.5, at most
    /// once per rebuild interval).
    pub(super) fn template_may_change(&mut self, now: u64) {
        let Some(producer_config) = self.config.producer else {
            return;
        };
        let Some(producer) = &mut self.producer else {
            return;
        };
        if now.saturating_sub(producer.last_rebuild) >= producer_config.rebuild_interval_secs {
            self.rebuild_template(now, false);
        } else {
            producer.dirty = true;
        }
    }

    /// The tip's timestamp, in seconds since the Unix epoch: the time admission judges a
    /// transaction at.
    pub(super) fn tip_timestamp(&self) -> u64 {
        self.chain
            .get(self.chain.tip().hash)
            .expect("tip is stored")
            .header
            .timestamp
    }

    /// The timestamp of a block this node would build on the tip at `now`, both in seconds
    /// since the Unix epoch: `now`, or one second after the tip's where the tip is stamped at
    /// `now` or ahead of it, since every header is stamped after its parent.
    pub(super) fn next_block_timestamp(&self, now: u64) -> u64 {
        let tip_header = self
            .chain
            .get(self.chain.tip().hash)
            .expect("tip is stored")
            .header;
        // One second after a tip stamped `MAX_BLOCK_TIMESTAMP` is past what a block may be
        // stamped: execution refuses it, so nothing is built on that tip.
        now.max(tip_header.timestamp.checked_add(1).expect(
            "a stored header's timestamp is at most MAX_BLOCK_TIMESTAMP, which is below u64::MAX",
        ))
    }

    /// The block on the tip stamped `timestamp` at `base_price` that is selected from
    /// `selected`, pool transactions in the order of selection: what it holds, its gas, its
    /// `release_commitment` and its priority fees, found by running the release phase and then the transactions
    /// from the tip's state, once ([`Executor::block_fields`], `ACCOUNT_TX_DESIGN.md`, 4.5).
    /// A transaction that fails there is left out and returned, for the pool to drop. So are
    /// the first whose gas would take the block's above the limit and every one after it, and
    /// one whose priority fee would overflow the sum of the block's; they did not fail, and
    /// stay in the pool. `None` where the release phase itself fails, which no block on this
    /// tip at this time passes.
    ///
    /// The last block worked out is taken where it is for the same tip, the same selection
    /// and a timestamp in the same cell of the time grid: nothing is executed, and no
    /// transaction is returned as failed.
    ///
    /// [`Executor::block_fields`]: crate::executor::Executor::block_fields
    pub(super) fn template_block(
        &self,
        producer: &ProducerState,
        selected: Vec<TxHash>,
        base_price: GasPrice,
        timestamp: u64,
    ) -> Option<(BuiltBlock, Vec<TxHash>)> {
        let tip = self.chain.tip();
        let grid_cell = self
            .config
            .delay_params
            .delay_bounds()
            .time_grid()
            .cell(timestamp);
        if let Some(built_before) = producer.built_block.as_ref()
            && built_before
                .block_for(tip.hash, &selected, grid_cell)
                .is_some()
        {
            return Some((built_before.clone(), Vec::new()));
        }
        let signed = self.stored_signed_bodies(&selected);
        let signed_bodies: Vec<SignedBody<'_>> = signed
            .iter()
            .map(|(body, signers)| SignedBody {
                body,
                signers: signers.as_signers().expect(
                    "a stored transaction's signers are one key per signer: its row is written \
                     from its signatures or from a block's list entry",
                ),
            })
            .collect();
        // The one failure is the release phase's: no block on this tip at this time.
        let fields = self
            .executor
            .block_fields(
                &self.storage,
                &self.config.execution_params(),
                self.config.block_gas_limit,
                base_price,
                timestamp,
                &signed_bodies,
            )
            .ok()?;
        // The selection without the transactions that failed, and the transactions the block
        // holds: the selection without those that did not fit either. Both lists of indices
        // are ascending, and `failed` is part of `left_out`: each index is looked for once.
        let mut failed_indices = fields.failed.iter().copied().peekable();
        let mut left_out = fields.left_out.iter().copied().peekable();
        // Each transaction the block holds is listed with the keys it was executed with.
        let mut selection = Vec::with_capacity(selected.len());
        let mut tx_list = Vec::with_capacity(selected.len());
        let mut failed = Vec::new();
        for (index, (tx_id, (_, signers))) in selected.into_iter().zip(&signed).enumerate() {
            let is_held = left_out.next_if_eq(&index).is_none();
            if failed_indices.next_if_eq(&index).is_some() {
                failed.push(tx_id);
                continue;
            }
            selection.push(tx_id);
            if is_held {
                tx_list.push(TxListEntry::of_signers(tx_id, signers).expect(
                    "a pool transaction is stored with its authorization, which carries the \
                     signatures of one signer set: the owner's, the guardian's, or one of each",
                ));
            }
        }
        let content = BlockContent {
            gas: fields.gas,
            tx_list_commitment: tx_list_root(&tx_list),
            release_commitment: fields.release_commitment,
            priority_fees: fields.priority_fees,
        };
        let built = BuiltBlock {
            parent: tip.hash,
            selection,
            grid_cell,
            tx_list,
            content,
        };
        Some((built, failed))
    }

    /// Builds the next template and emits it if it changed, or if `force` (a new tip or
    /// timestamp). Emits `Template(None)` when block production must stop: while the node is
    /// not synced, when the difficulty rule cannot say the target of the tip's child, or while
    /// a block on the tip would be stamped further ahead of the clock than nodes accept.
    ///
    /// The selection is made again every time; the block's gas, its release commitment and
    /// the root of its transaction list are computed only when the tip, the selection or the cell
    /// of the time grid changed ([`Self::template_block`]). A pool transaction that fails in the
    /// block is dropped from the pool and from the tables, like one evicted
    /// (`ACCOUNT_TX_DESIGN.md`, 4.5): it is not moved to `waiting`.
    pub(super) fn rebuild_template(&mut self, now: u64, force: bool) {
        let Some(producer_config) = self.config.producer else {
            return;
        };
        let Some(producer) = &self.producer else {
            return;
        };
        let tip = self.chain.tip();
        let tip_header = self.chain.get(tip.hash).expect("tip is stored");
        // A tip stamped ahead of this node's clock moves the block ahead with it; past the
        // bound no node would take the block yet, this one included, so none is built until
        // the clock catches up.
        let timestamp = self.next_block_timestamp(now);
        let stamped_in_bound =
            timestamp <= now.saturating_add(self.config.max_future_timestamp_secs);
        let built = (self.is_synced() && stamped_in_bound)
            .then_some(())
            .and_then(|()| {
                let header_base_price = self.rules.next_base_price(&tip_header.header);
                let base_price = GasPrice(u128::from(header_base_price));
                // Every ancestor of the tip is in the chain, so only a rule that reads further
                // than genesis gives no target here. There is then no block to build.
                let target = self
                    .rules
                    .next_target(tip_header, &|hash| self.chain.get(hash).copied())?;
                // Design §6.2: pool transactions that are mature and eligible, their `price` at
                // or above the base price. Each is valid on the tip's state and the pool has one
                // per sender, so any selection passes the Nonce and Balance rules.
                let mature_before = now.saturating_sub(producer_config.maturity_secs);
                let candidates: Vec<TemplateCandidate> = self
                    .pool
                    .iter()
                    .filter(|(_, entry)| entry.first_seen <= mature_before)
                    .filter_map(|(tx_id, entry)| {
                        let priority_fee = priority_fee(entry.price, entry.priority, base_price)?;
                        Some(TemplateCandidate {
                            tx_id: *tx_id,
                            gas: entry.gas,
                            priority_fee,
                            first_seen: entry.first_seen,
                        })
                    })
                    .collect();
                let (tx_ids, _) = select_transactions(
                    candidates,
                    self.config.block_gas_limit,
                    self.config.max_txs_per_block,
                );
                let (built_block, failed) =
                    self.template_block(producer, tx_ids, base_price, timestamp)?;
                let shared = Arc::new(SharedTemplate::new(
                    tip,
                    header_base_price,
                    target,
                    timestamp,
                    built_block.tx_list.clone(),
                    built_block.content,
                ));
                Some((shared, built_block, failed))
            });
        let (shared, built_block, failed) = match built {
            Some((shared, built_block, failed)) => (Some(shared), Some(built_block), failed),
            None => (None, None, Vec::new()),
        };
        let template = shared.as_ref().map(|shared| {
            SharedTemplate::clone(shared).into_template(producer_config.reward_address)
        });
        let changed = match (&producer.template, &template) {
            (None, None) => false,
            (Some(old), Some(new)) => !old.same_block(new),
            _ => true,
        };
        let producer = self.producer.as_mut().expect("checked above");
        if let Some(built_block) = built_block {
            producer.built_block = Some(built_block);
        }
        // A block held back for the clock is tried again at the next tick: nothing else
        // would rebuild a template that is not there.
        producer.dirty = !stamped_in_bound;
        if changed || force {
            // The candidates made for reward addresses are of the tip they were made on, and
            // of a producer that produces (design §6.5, §6.8).
            let on_the_same_tip = producer
                .last_shared
                .as_ref()
                .is_some_and(|last_shared| last_shared.parent_hash == tip.hash);
            if template.is_none() || !on_the_same_tip {
                producer.candidates.clear();
            }
            if let Some(template) = &template {
                producer.last_shared = shared;
                producer.template = Some(template.clone());
            } else {
                producer.template = None;
            }
            producer.forget_unlisted_candidate_txs();
            producer.last_rebuild = now;
            self.actions.push(Action::Template(template));
        }
        let mut freed_senders = Vec::new();
        // Read once for all of them, and not at all in the common case of none.
        let listed_tx_ids = if failed.is_empty() {
            HashSet::new()
        } else {
            self.producer
                .as_ref()
                .map(|producer| producer.candidates.listed_tx_ids())
                .unwrap_or_default()
        };
        for failed_tx in failed {
            if listed_tx_ids.contains(&failed_tx) {
                self.keep_for_candidates(failed_tx);
            }
            if let Some(entry) = self.remove_from_pool(failed_tx) {
                self.metrics.txs_dropped_in_template += 1;
                freed_senders.push(entry.sender);
            }
        }
        // The account's place in the pool is free: a transaction of it that waits (one the
        // dropped transaction replaced, say) is placed again.
        for sender in freed_senders {
            if self.waiting.has_sender(sender) {
                self.place_again(sender, Vec::new(), now);
            }
        }
    }

    /// Keeps the body of `tx_id`, which leaves the pool for failing in a template and which a
    /// block candidate this producer remembers lists ([`ProducerState::candidate_txs`]).
    fn keep_for_candidates(&mut self, tx_id: TxHash) {
        let Some(transaction) = self.storage.tx(tx_id) else {
            return;
        };
        if let Some(producer) = self.producer.as_mut() {
            producer.candidate_txs.insert(tx_id, transaction);
        }
    }

    /// A stored or pending block as a header with height and work.
    pub(super) fn block_view(&self, block_hash: BlockHash) -> Option<StoredHeader> {
        if let Some(stored) = self.chain.get(block_hash) {
            return Some(*stored);
        }
        self.pending.get(block_hash).map(|pending| StoredHeader {
            header: pending.header,
            height: pending.height,
            total_work: pending.total_work,
            status: BlockStatus::Stored,
        })
    }
}
