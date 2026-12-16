//! Where a verified transaction goes (design §4.4 steps 4 and 5): the checks against the state at
//! the tip, the pool and its replacements, the waiting cache, the copies the node holds, and
//! aging out.

use core::cmp::Ordering;
use ledger_core::{GasAmount, GasPrice};

use crate::hash::{Address, TxHash};
use crate::message::Message;
use crate::pool::PoolEntry;
use crate::rules::ConsensusRules;
use crate::storage::{Storage, WriteOp};
use crate::transaction::{
    ActionBody, Transaction, TransactionBody, authorization_digest, size_bytes,
};
use crate::tx_execution::{TxFailure, check_body};
use crate::tx_list_entry::TxListEntry;

use crate::node::{
    Node, NotAdmitted, Offer, Placement, Refusal, RuleRefusal, SubmitOutcome, is_bumped,
    replaces_its_body_alone_row, row_signers,
};

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    pub(super) fn admit_submitted(
        &mut self,
        transaction: Transaction,
        announce: bool,
        now: u64,
    ) -> SubmitOutcome {
        let tx_id = transaction.tx_hash();
        if self.pool.contains(tx_id) {
            return SubmitOutcome::Placed(Placement::Pool);
        }
        if self.waiting.contains(tx_id) {
            return SubmitOutcome::Placed(Placement::Waiting);
        }
        let offer = Offer {
            from: None,
            announce,
            seen: now,
        };
        // A copy held on a proof alone, outside the current chain, is replaced by this one if
        // its signature verifies, below (design §8.7): its own bytes may verify nothing.
        if self.is_stored_or_held(tx_id) {
            if self.is_included(tx_id) {
                return SubmitOutcome::AlreadyIncluded;
            }
            // Held with its authorization: placed as held. Held on a proof alone, which keeps
            // the body only (design §8.7): this copy replaces it below if its signature verifies.
            // Not in the pool (checked above) nor in a block of the current chain. A held copy
            // signed by other keys than this one that is refused for a rule may be a block's
            // copy signed by keys that are not the account's: this copy is then judged on its
            // own (E1 step 3).
            if let Some(held) = self.held_only(tx_id) {
                let is_other_copy =
                    TxListEntry::of_transaction(&held) != TxListEntry::of_transaction(&transaction);
                let placement = self.offer_held_copy(held, offer, now);
                if let Placement::Refused(Refusal::RuleNotMet(_)) = placement {
                    if is_other_copy {
                        // This copy is judged, and counted, in the held one's place.
                        return self.admit_offered(transaction, offer, now);
                    }
                    // Signed by this copy's keys, the held one's refusal is this one's.
                    self.metrics.txs_refused += 1;
                }
                return SubmitOutcome::Placed(placement);
            }
        }
        self.admit_offered(transaction, offer, now)
    }

    /// The rest of [`Self::admit_submitted`], for a copy judged on its own: its checks, its
    /// authorization and its placement (design §4.4 steps 2 to 5).
    fn admit_offered(&mut self, transaction: Transaction, offer: Offer, now: u64) -> SubmitOutcome {
        let tx_id = transaction.tx_hash();
        let outcome = match self.check_offered_tx(&transaction) {
            Err(NotAdmitted::NeverIncludable) => SubmitOutcome::NeverIncludable,
            Err(NotAdmitted::Refused(refusal)) => {
                SubmitOutcome::Placed(Placement::Refused(refusal))
            }
            Err(NotAdmitted::InvalidSignature) => SubmitOutcome::InvalidSignature,
            Ok(()) => SubmitOutcome::Placed(self.accept_verified(transaction, offer, now)),
        };
        // A request in flight for the transaction is still needed while a pending block misses
        // a copy of it: the peer asked may hold the copy that block lists (design §4.4 step 3),
        // and its answer is awaited, not dropped.
        if !self.pending.misses(tx_id) {
            self.in_flight.remove(&tx_id);
        }
        outcome
    }

    /// The stateless limits a transaction must be within to ever be in a block (design §4.4
    /// step 2): every signature it carries is of a scheme the network accepts, and its body is
    /// one a block can hold ([`Self::is_body_includable`]).
    pub(super) fn is_includable(&self, transaction: &Transaction) -> bool {
        let Transaction::Action { authorization, .. } = transaction;
        let schemes = self.config.signature_schemes;
        authorization
            .iter()
            .all(|signature| schemes.contains(signature.scheme()))
            && self.is_body_includable(transaction.action_body())
    }

    /// [`Self::is_includable`] of a body without its authorization (design §8.7): everything
    /// but the scheme, which the authorization names. The body is for this network, keeps the
    /// rules it is held to on its own (`ActionBody::check`, the Amount rule among them), and
    /// a transfer names a recipient.
    pub(super) fn is_body_includable(&self, action: &ActionBody) -> bool {
        check_body(self.config.network, action).is_ok()
    }

    /// The state checks of admission (design §4.4 step 4, `ACCOUNT_TX_DESIGN.md` 4.5) against
    /// the tip: every rule of execution, with the most the transaction can pay in place of
    /// its fee, on the tip's state at the tip's own timestamp. No release phase runs first,
    /// and the clock is not read, so every node on the tip judges a transaction alike. A
    /// transaction whose standing the next block's timestamp or release phase changes is
    /// misjudged: one they make valid is refused, and its wallet offers it again a block
    /// later; one they make invalid is admitted, fails in a template and is dropped there.
    /// The keys of its signatures are read and the signatures are not: these checks read a
    /// few rows, so they come before the authorization. Returns the transaction's gas at the
    /// tip's state.
    pub(super) fn check_state(&self, transaction: &Transaction) -> Result<GasAmount, Refusal> {
        match self.executor.check_action_at_tip(
            &self.storage,
            &self.config.execution_params(),
            self.tip_timestamp(),
            transaction.action_body(),
            TxListEntry::of_transaction(transaction).keys,
        ) {
            Ok(outcome) => Ok(outcome.gas),
            Err(TxFailure::Nonce { expected, found }) if found < expected => Err(Refusal::Expired),
            Err(TxFailure::Nonce { .. }) => Err(Refusal::NonceAhead),
            Err(TxFailure::Balance) => Err(Refusal::BalanceNotCovered),
            Err(failure) => Err(Refusal::RuleNotMet(failure)),
        }
    }

    /// Design §4.4 steps 2 to 5 for a transaction the node does not hold, whoever offers it:
    /// a peer in a reply or the node's own user. One function, so that the two cannot come
    /// to disagree; what each does with a transaction that is not admitted is its own.
    ///
    /// Step 2: one no block can ever include is not admitted. Step 4: the state checks and
    /// the replacement margin, which cost little, come before the authorization. They are
    /// skipped for a copy a pending block lists, signed by the keys the block names (step 3):
    /// the block needs it whatever the tip's state says of it, and the block's state
    /// validation checks those keys. A copy signed by other keys is not the block's and is
    /// checked as any other. A transaction built in memory can name a different signer set
    /// in its body and authorization. It skips the state checks and fails authorization in
    /// step 5. Decoding rejects that mismatch before admission.
    ///
    /// Steps 3 and 5 never keep an invalid authorization. The ID covers the body alone,
    /// so keeping an invalid copy would let it stand in for the real
    /// transaction in every block that lists the ID. `metrics.txs_refused` and
    /// `metrics.invalid_signatures` are counted here.
    pub(super) fn check_offered_tx(
        &mut self,
        transaction: &Transaction,
    ) -> Result<(), NotAdmitted> {
        if !self.is_includable(transaction) {
            return Err(NotAdmitted::NeverIncludable);
        }
        // A copy a pending block lists skips the state checks, since the block may hold its
        // sender's earlier transactions.
        if transaction.check_signer_set_matches().is_ok()
            && !self
                .pending
                .lists_entry(&TxListEntry::of_transaction(transaction))
            && let Err(refusal) = self.check_before_authorization(transaction)
        {
            self.metrics.txs_refused += 1;
            return Err(NotAdmitted::Refused(refusal));
        }
        if !self.authorization_verifies(transaction) {
            self.metrics.invalid_signatures += 1;
            return Err(NotAdmitted::InvalidSignature);
        }
        Ok(())
    }

    /// What admission checks before the authorization (design §4.4 step 4): the
    /// state checks, then the replacement margin. A transaction with the nonce of its sender's
    /// pool transaction goes on only if it would replace that one; any other is refused here,
    /// with its authorization not looked at.
    fn check_before_authorization(&self, transaction: &Transaction) -> Result<(), Refusal> {
        self.check_state(transaction)?;
        if self.replaces_pool_tx(transaction.action_body()) == Some(false) {
            return Err(Refusal::MarginNotMet);
        }
        Ok(())
    }

    /// Whether `body` would replace its sender's pool transaction (`ACCOUNT_TX_DESIGN.md`,
    /// 4.5). One signed by a stronger signer set does, whatever the prices. One signed by the
    /// same set does when both `price` and `priority` are higher by the margin, the fields
    /// themselves and not what the two transactions would pay. One signed by a weaker set
    /// does not, at any price: a stronger set could then take the place back for nothing,
    /// and the two would replace each other without end. `None` when the pool holds no
    /// transaction of the sender.
    pub(super) fn replaces_pool_tx(&self, body: &ActionBody) -> Option<bool> {
        let pooled = self.pool.get(self.pool.of_sender(body.sender)?)?;
        Some(
            match body
                .signer_set
                .strength()
                .cmp(&pooled.signer_set.strength())
            {
                Ordering::Greater => true,
                Ordering::Equal => {
                    self.bumps(body.price, pooled.price)
                        && self.bumps(body.priority, pooled.priority)
                }
                Ordering::Less => false,
            },
        )
    }

    /// The part of the Authorization rule (design §4.1) that reads no state: every signature
    /// the transaction carries, the owner's, the guardian's or both as its signer set says,
    /// verifies on the transaction hash under the key it comes with
    /// ([`Transaction::verify_signatures`]).
    /// Whether those keys are the ones the configs in force ask for is execution's check.
    /// Checked once, on arrival; an invalid verdict is kept (across a reorg: design §4.9,
    /// open). `metrics.signatures_verified` counts each signature checked, whether or not it
    /// verifies.
    pub(super) fn authorization_verifies(&mut self, transaction: &Transaction) -> bool {
        let num_signatures = transaction.num_signatures();
        let verdict_key = (transaction.tx_hash(), authorization_digest(transaction));
        if self.invalid_signatures.contains(&verdict_key) {
            return false;
        }
        // A metric: a count of signatures, at most two for each transaction.
        self.metrics.signatures_verified += num_signatures as u64;
        let signatures_valid = transaction.verify_signatures().is_ok();
        if !signatures_valid {
            self.invalid_signatures.insert(verdict_key);
        }
        signatures_valid
    }

    /// E1 for a transaction whose authorization verified: the hold for the pending blocks that
    /// list it, those blocks' validation, and its place against the state.
    pub(super) fn accept_verified(
        &mut self,
        transaction: Transaction,
        offer: Offer,
        now: u64,
    ) -> Placement {
        let tx_id = transaction.tx_hash();
        let entry = TxListEntry::of_transaction(&transaction);
        // A copy held as its body alone gives way to this one, whose signature verified
        // (design §8.7): it is then pooled and served like any verified transaction.
        if replaces_its_body_alone_row(&self.storage, &transaction) {
            self.storage.write(vec![WriteOp::PutTx {
                transaction: transaction.clone(),
            }]);
        }
        // A copy a pending block lists, signed by the keys the block names, is held for that
        // block's validation whatever happens next (design §4.4 step 3): a competing branch may
        // need it. In memory, as the block is: it reaches `txs` with the block, or with the
        // pool. A `txs` row of the same keys is that copy already; one of other keys is not.
        if self.pending.lists_entry(&entry)
            && row_signers(&self.storage, tx_id) != Some(entry.signers())
        {
            self.pending.hold(transaction.clone());
        }
        // The blocks that waited for it go first: if one of them joins the chain, the
        // transaction is included, and is neither pooled nor announced on its own.
        for block_hash in self.pending.tx_arrived(&entry) {
            self.try_validate(block_hash, now);
        }
        if self.is_included(tx_id) {
            return Placement::Refused(Refusal::Expired);
        }
        self.place(transaction, offer, now)
    }

    /// Design §4.4 steps 4 and 5: where a verified transaction goes, judged against the state
    /// at the tip. An account has a single live transaction, the one with its next free nonce:
    /// the pool holds it, and a verified same-nonce transaction that does not replace it waits.
    /// A nonce ahead is refused. A transaction that arrives on its own does not get here unless
    /// it would replace the pool's ([`Self::check_before_authorization`]); the ones that wait
    /// were verified for another reason. A copy that enters the pool becomes the `txs` row of
    /// its body, in place of a row signed by other keys: that row is the copy of a block off
    /// the current chain or of a body alone, which execution does not read, since a block runs
    /// under the keys its list names (design item 35, E1 step 3).
    pub(super) fn place(&mut self, transaction: Transaction, offer: Offer, now: u64) -> Placement {
        self.place_copy(transaction, offer, now, RuleRefusal::Counted)
    }

    /// Offers a verified copy the node holds out of the pool to the pool again
    /// ([`Self::place`]). It may be a block's copy signed by keys that are not the account's: a
    /// refusal for a rule then gives way to another copy of the transaction, announced or
    /// submitted, which is judged and counted in its place (E1 step 3). So that refusal is not
    /// counted in `metrics.txs_refused`; a caller that reports it as its outcome counts it.
    pub(super) fn offer_held_copy(
        &mut self,
        held: Transaction,
        offer: Offer,
        now: u64,
    ) -> Placement {
        self.place_copy(held, offer, now, RuleRefusal::GivesWay)
    }

    /// [`Self::place`], counting a refusal for a rule as `rule_refusal` says.
    fn place_copy(
        &mut self,
        transaction: Transaction,
        offer: Offer,
        now: u64,
        rule_refusal: RuleRefusal,
    ) -> Placement {
        let tx_id = transaction.tx_hash();
        if self.pool.contains(tx_id) {
            return Placement::Pool;
        }
        let body = transaction.action_body();
        let sender = body.sender;
        let placement = match self.check_state(&transaction) {
            Err(refusal) => Placement::Refused(refusal),
            Ok(gas) => {
                let entry = PoolEntry {
                    sender,
                    nonce: *body.nonce,
                    signer_set: body.signer_set,
                    gas,
                    price: body.price,
                    priority: body.priority,
                    size_bytes: size_bytes(&transaction),
                    first_seen: offer.seen,
                    announced_by: offer.from.into_iter().collect(),
                };
                if let Some(pool_tx) = self.pool.of_sender(sender) {
                    let replaces = self.replaces_pool_tx(body) == Some(true);
                    if replaces {
                        // The replaced transaction is valid too: another producer may put
                        // it in a block, so it waits.
                        let replaced = self.storage.tx(pool_tx);
                        let replaced_entry = self.remove_from_pool(pool_tx);
                        if let (Some(replaced), Some(replaced_entry)) = (replaced, replaced_entry) {
                            self.waiting.insert(
                                replaced,
                                replaced_entry.sender,
                                replaced_entry.first_seen,
                            );
                        }
                        self.enter_pool(transaction, entry, offer, now)
                    } else {
                        self.wait(transaction, sender, offer.seen)
                    }
                } else {
                    let fee = self.pool.priority_fee(entry.price, entry.priority);
                    match self.pool.room_for(entry.size_bytes, fee) {
                        None => Placement::Refused(Refusal::PoolFull),
                        Some(evicted) => {
                            // E7: an evicted transaction is dropped, not moved to `waiting`.
                            let mut ops = Vec::new();
                            for evicted_tx in evicted {
                                if self.pool.evict(evicted_tx).is_some() {
                                    self.push_pool_deletion_ops(evicted_tx, &mut ops);
                                }
                            }
                            if !ops.is_empty() {
                                self.storage.write(ops);
                            }
                            self.enter_pool(transaction, entry, offer, now)
                        }
                    }
                }
            }
        };
        match placement {
            Placement::Pool => self.metrics.txs_pooled += 1,
            Placement::Waiting => self.metrics.txs_waiting += 1,
            Placement::Refused(Refusal::RuleNotMet(_)) if rule_refusal == RuleRefusal::GivesWay => {
            }
            Placement::Refused(_) => self.metrics.txs_refused += 1,
        }
        placement
    }

    /// Whether `new` is above `old` by at least the replacement margin (`replace_bump`).
    fn bumps(&self, new: GasPrice, old: GasPrice) -> bool {
        is_bumped(new, old, self.config.replace_bump_percent)
    }

    /// Puts a transaction in the pool: memory, tables, the announcement and the template.
    fn enter_pool(
        &mut self,
        transaction: Transaction,
        entry: PoolEntry,
        offer: Offer,
        now: u64,
    ) -> Placement {
        let tx_id = transaction.tx_hash();
        // In the pool, the copy in `txs` is the one that counts. A copy of other keys held for
        // a pending block stays held: the block needs it.
        self.waiting.remove(tx_id);
        self.pending
            .unhold(&TxListEntry::of_transaction(&transaction));
        self.storage.write(vec![
            WriteOp::PutTx { transaction },
            WriteOp::PutPoolMember {
                tx_id,
                first_seen: entry.first_seen,
            },
        ]);
        self.pool.insert(tx_id, entry);
        if offer.announce {
            for peer in self.pool_peers(offer.from, tx_id.0) {
                self.send(peer, Message::TxAnnounce(vec![tx_id]));
            }
        }
        self.template_may_change(now);
        Placement::Pool
    }

    /// Puts a verified transaction of account `sender` in `waiting`, received at `received`.
    fn wait(&mut self, transaction: Transaction, sender: Address, received: u64) -> Placement {
        if self.waiting.contains(transaction.tx_hash())
            || self.waiting.insert(transaction, sender, received)
        {
            Placement::Waiting
        } else {
            Placement::Refused(Refusal::WaitingFull)
        }
    }

    /// A verified transaction the node holds, whatever its keys: the pool's, held for pending
    /// blocks, in `txs`, or in `waiting`. The pool's copy, in `txs`, goes first: it is the one
    /// the node announced, and a pending block may hold a copy signed by other keys (design
    /// §4.4 step 3). Out of the pool, the held map is read first: a held copy then costs no
    /// storage read.
    pub(super) fn held_tx(&self, tx_id: TxHash) -> Option<Transaction> {
        if self.pool.contains(tx_id) {
            return self.storage.tx(tx_id);
        }
        self.pending
            .held(tx_id)
            .cloned()
            .or_else(|| self.storage.tx(tx_id))
            .or_else(|| self.waiting.get(tx_id).cloned())
    }

    /// The copy of `entry`'s transaction signed by its keys, where the node holds it: held for
    /// a pending block, in `txs` or in `waiting`.
    pub(super) fn held_copy(&self, entry: &TxListEntry) -> Option<Transaction> {
        let signed_by_entry_keys =
            |transaction: &Transaction| TxListEntry::of_transaction(transaction) == *entry;
        self.pending
            .held_copy(entry)
            .cloned()
            .or_else(|| self.storage.tx(entry.tx_id).filter(signed_by_entry_keys))
            .or_else(|| {
                self.waiting
                    .get(entry.tx_id)
                    .filter(|copy| signed_by_entry_keys(copy))
                    .cloned()
            })
    }

    /// The body of a transaction the node holds, with or without its authorization (design
    /// §8.7): what the stateless block rules and execution read.
    pub(crate) fn held_body(&self, tx_id: TxHash) -> Option<TransactionBody> {
        self.pending
            .held(tx_id)
            .map(Transaction::body)
            .or_else(|| self.storage.tx_body(tx_id))
            .or_else(|| self.waiting.get(tx_id).map(Transaction::body))
    }

    /// Whether the node holds the transaction outside `waiting`: in `txs`, or for pending
    /// blocks.
    pub(super) fn is_stored_or_held(&self, tx_id: TxHash) -> bool {
        self.pending.holds(tx_id) || self.storage.has_tx(tx_id)
    }

    /// Whether the pool or `waiting` holds a copy of the transaction, or a block of the current
    /// chain includes it: another copy then has nowhere to go (design §4.4). A copy held only
    /// for a block, pending or off the current chain, or as a body alone (§8.7) is not settled:
    /// its keys may not be the account's, so another copy may still be pooled.
    pub(super) fn has_settled_copy(&self, tx_id: TxHash) -> bool {
        self.pool.contains(tx_id) || self.waiting.contains(tx_id) || self.is_included(tx_id)
    }

    /// A transaction held with its authorization only for a pending block or with a side-chain
    /// block: verified, but neither in the pool nor in a block of the current chain. Offered to
    /// the pool when it is submitted locally or announced by a peer. `None` for one held as its
    /// body alone, on a proof (design §8.7).
    fn held_only(&self, tx_id: TxHash) -> Option<Transaction> {
        if let Some(held) = self.pending.held(tx_id) {
            return Some(held.clone());
        }
        if self.pool.contains(tx_id) || self.is_included(tx_id) {
            return None;
        }
        self.storage.tx(tx_id)
    }

    /// Whether a block of the current chain includes the transaction.
    pub(super) fn is_included(&self, tx_id: TxHash) -> bool {
        self.storage
            .blocks_including(tx_id)
            .into_iter()
            .any(|(block, _)| self.chain.is_on_main_chain(block))
    }

    /// Removes a transaction from the pool and its rows from the tables.
    pub(super) fn remove_from_pool(&mut self, tx_id: TxHash) -> Option<PoolEntry> {
        let entry = self.pool.remove(tx_id)?;
        let mut ops = Vec::new();
        self.push_pool_deletion_ops(tx_id, &mut ops);
        self.storage.write(ops);
        Some(entry)
    }

    /// The writes that take a transaction already removed from the pool off the tables: its
    /// pool membership, and its data unless a stored block references it (design §5.1). If a
    /// pending block lists its entry, it is held for that block in memory from here on; one
    /// that lists it signed by other keys still misses that copy.
    fn push_pool_deletion_ops(&mut self, tx_id: TxHash, ops: &mut Vec<WriteOp>) {
        ops.push(WriteOp::DeletePoolMember { tx_id });
        if self.storage.blocks_including(tx_id).is_empty() {
            if self.pending.lists(tx_id)
                && let Some(transaction) = self.storage.tx(tx_id)
            {
                self.pending.hold(transaction);
            }
            ops.push(WriteOp::DeleteTx { tx_id });
        }
    }

    /// The time limits (design §5.3 E6, Age): `waiting_ttl` and `pool_tx_ttl`. Housekeeping,
    /// not expiry: a dropped transaction is still valid if another producer includes it.
    /// Returns whether the pool changed.
    pub(super) fn age_out(&mut self, now: u64) -> bool {
        self.waiting
            .drop_received_before(now.saturating_sub(self.waiting.limits().ttl_secs));
        let old = self
            .pool
            .first_seen_before(now.saturating_sub(self.config.pool_tx_ttl_secs));
        for tx_id in &old {
            self.remove_from_pool(*tx_id);
        }
        self.pool.release_eviction_fee_if_room();
        !old.is_empty()
    }
}
