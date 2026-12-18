//! Where a verified transaction goes (design §4.4 steps 4 and 5): the checks against the state at
//! the head, the pool and its replacements, the waiting cache, the copies the node holds, and
//! aging out.

use crate::pool_replacement::{PoolAction, ReplacementBid, ReplacementRefusal};
use ledger_core::{Action, GasAmount, GasPrice, PolicyRef, SchemeSet};

use crate::hash::{Address, TxHash};
use crate::message::Message;
use crate::node::fast_sync::count_of;
use crate::pool::{CheckedBid, PoolEntry};
use crate::rules::ConsensusRules;
use crate::storage::{Storage, WriteOp};
use crate::transaction::{ActionBody, Transaction, authorization_digest, size_bytes};
use crate::tx_execution::{TxFailure, check_body};
use crate::tx_list_entry::TxListEntry;

use crate::node::{
    CopySource, Node, NotAdmitted, Offer, Placement, Refusal, SubmitOutcome,
    replaces_its_body_alone_row, row_signers,
};

/// Network-wide admission requirements.
#[derive(Clone, Copy, Debug)]
pub struct AdmissionRules {
    pub signature_schemes: SchemeSet,
    min_price: GasPrice,
}

impl AdmissionRules {
    /// Validate `body` against the network rules, including the minimum price.
    pub fn check_body(&self, body: &ActionBody) -> Result<(), TxFailure> {
        check_body(self.signature_schemes, body)?;
        if body.price < self.min_price {
            return Err(TxFailure::PriceBelowMinimum);
        }
        Ok(())
    }
}

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    /// What [`Self::submit_transaction`] answers for `transaction` from the checks that come
    /// before its authorization (design §4.4 steps 2 and 4), for a caller that verifies a
    /// submitted authorization itself, off the node's own work, and would otherwise verify one
    /// that fails them: an exact retry of a transaction the node placed, one a block of the
    /// current chain includes, one no block can ever include, one the state at the tip refuses.
    /// `None` means submitting it verifies its authorization: it passed those checks; the node
    /// stores its body, alone or held for a block off the current chain, and judges it on its
    /// own when it is submitted; or the replacement margin refuses it, an answer that names the
    /// sender's pool transaction and so waits for an authorization by the sender's keys. Nothing
    /// is verified here, and nothing is placed; a refusal is counted as submitting it counts one.
    pub fn outcome_before_authorization(
        &mut self,
        transaction: &Transaction,
    ) -> Option<SubmitOutcome> {
        let tx_hash = transaction.tx_hash(self.config.network);
        // As in `admit_submitted`: an exact retry keeps its placement, and a copy with another
        // authorization is judged on its own below.
        if let Some((held, placement)) = self.local_copy(tx_hash) {
            if held.authorization == transaction.authorization {
                return Some(SubmitOutcome::Placed(placement));
            }
        } else if self.is_stored_or_held(tx_hash) {
            if self.is_included(tx_hash) {
                return Some(SubmitOutcome::AlreadyIncluded);
            }
            // A copy held for a block, or a body stored alone, is offered in this one's place,
            // and its own standing decides.
            return None;
        }
        match self.check_before_signatures(transaction) {
            Ok(())
            // A replacement refusal names the sender's pool transaction, which only a caller
            // with the sender's keys learns.
            | Err(NotAdmitted::Refused(
                Refusal::ReplacementUnderpriced | Refusal::ReplacementNotAllowed,
            )) => None,
            Err(not_admitted) => {
                if matches!(not_admitted, NotAdmitted::Refused(_)) {
                    self.metrics.txs_refused += 1;
                }
                Some(outcome_not_admitted(not_admitted))
            }
        }
    }

    pub fn admission_rules(&self) -> AdmissionRules {
        AdmissionRules {
            signature_schemes: self.config.signature_schemes,
            min_price: self.rules.base_price_rule().minimum(),
        }
    }

    pub(super) fn admit_submitted(
        &mut self,
        transaction: Transaction,
        announce: bool,
        now: u64,
    ) -> SubmitOutcome {
        let tx_hash = transaction.tx_hash(self.config.network);
        let offer = Offer {
            from: None,
            announce,
            seen: now,
        };
        // Only an exact retry can reuse the earlier admission decision. The transaction hash
        // identifies the body alone, so another authorization needs its own checks.
        if let Some((held, placement)) = self.local_copy(tx_hash) {
            if held.authorization == transaction.authorization {
                return SubmitOutcome::Placed(placement);
            }
            return self.admit_offered(transaction, offer, now);
        }
        // A copy held on a proof alone, outside the current chain, is replaced by this one if
        // its signature verifies, below (design §8.7): its own bytes may verify nothing.
        if self.is_stored_or_held(tx_hash) {
            if self.is_included(tx_hash) {
                return SubmitOutcome::AlreadyIncluded;
            }
            // Held with its authorization: placed as held. Held on a proof alone, which keeps
            // the body only (design §8.7): this copy replaces it below if its signature verifies.
            // Not in the pool (checked above) nor in a block of the current chain. A held copy
            // signed by other keys than this one that is refused for a rule may be a block's
            // copy signed by keys that are not the account's: this copy is then judged on its
            // own (E1 step 3).
            if let Some(held) = self.held_only(tx_hash) {
                let is_other_copy = TxListEntry::of_transaction(&held, self.config.network)
                    != TxListEntry::of_transaction(&transaction, self.config.network);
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

    /// The copy admitted locally, excluding copies held only for a block.
    fn local_copy(&self, tx_hash: TxHash) -> Option<(Transaction, Placement)> {
        if self.pool.contains(tx_hash) {
            return self.storage.tx(tx_hash).map(|tx| (tx, Placement::Pool));
        }
        self.waiting
            .get(tx_hash)
            .cloned()
            .map(|tx| (tx, Placement::Waiting))
    }

    /// The rest of [`Self::admit_submitted`], for a copy judged on its own: its checks, its
    /// authorization and its placement (design §4.4 steps 2 to 5).
    fn admit_offered(&mut self, transaction: Transaction, offer: Offer, now: u64) -> SubmitOutcome {
        let tx_hash = transaction.tx_hash(self.config.network);
        let outcome = match self.check_offered_tx(&transaction) {
            Err(not_admitted) => outcome_not_admitted(not_admitted),
            Ok(()) => self.accept_verified(transaction, offer, now),
        };
        // A request in flight for the transaction is still needed while a pending block misses
        // a copy of it: the peer asked may hold the copy that block lists (design §4.4 step 3),
        // and its answer is awaited, not dropped.
        if !self.pending.misses(tx_hash) {
            self.in_flight.remove(&tx_hash);
        }
        outcome
    }

    /// Checks the body and signature schemes against the network rules (§4.4).
    pub(super) fn check_includable(&self, transaction: &Transaction) -> Result<(), TxFailure> {
        let rules = self.admission_rules();
        rules.check_body(&transaction.body)?;
        transaction
            .authorization
            .check_schemes(rules.signature_schemes)
            .map_err(|_| TxFailure::DisabledScheme)
    }

    /// Fast sync can check a body without its authorization (design §8.7).
    pub(super) fn is_body_includable(&self, action: &ActionBody) -> bool {
        self.admission_rules().check_body(action).is_ok()
    }

    /// The state checks of admission (design §4.4 step 4, `ACCOUNT_TX_DESIGN.md` 4.5) against
    /// the head: every rule of execution, with the most the transaction can pay in place of
    /// its fee, on the head's state at the head's own timestamp. No release phase runs first,
    /// and the clock is not read, so every node on the head judges a transaction alike. A
    /// transaction whose standing the next block's timestamp or release phase changes is
    /// misjudged: one they make valid is refused, and its wallet offers it again a block
    /// later; one they make invalid is admitted, fails in a template and is dropped there.
    /// The keys of its signatures are read and the signatures are not: these checks read a
    /// few rows, so they come before the authorization. Returns the transaction's gas at the
    /// head's state.
    pub(super) fn check_state(&self, transaction: &Transaction) -> Result<GasAmount, Refusal> {
        match self.executor.check_action_at_head(
            &self.storage,
            &self.config.execution_params(),
            self.chain.head_timestamp(),
            &transaction.body,
            &transaction.authorization.signers(),
        ) {
            Ok(outcome) => Ok(outcome.gas),
            Err(TxFailure::Nonce { expected, found }) if found < expected => Err(Refusal::Expired),
            Err(TxFailure::Nonce { .. }) => Err(Refusal::NonceTooHigh),
            Err(TxFailure::Balance) => Err(Refusal::InsufficientFunds),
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
    /// the block needs it whatever the head's state says of it, and the block's state
    /// validation checks those keys. A copy signed by other keys is not the block's and is
    /// checked as any other. Each role list must use canonical key order.
    ///
    /// Steps 3 and 5 never keep an invalid authorization. The hash excludes signatures,
    /// so keeping an invalid copy would let it stand in for the real
    /// transaction in every block that lists the hash. `metrics.txs_refused` and
    /// `metrics.invalid_signatures` are counted here.
    pub(super) fn check_offered_tx(
        &mut self,
        transaction: &Transaction,
    ) -> Result<(), NotAdmitted> {
        if let Err(not_admitted) = self.check_before_signatures(transaction) {
            if matches!(not_admitted, NotAdmitted::Refused(_)) {
                self.metrics.txs_refused += 1;
            }
            return Err(not_admitted);
        }
        if !self.authorization_verifies(transaction) {
            self.metrics.invalid_signatures += 1;
            return Err(NotAdmitted::InvalidSignature);
        }
        Ok(())
    }

    /// Admission's checks before the authorization (design §4.4 steps 2 and 4): whether a block
    /// can ever include `transaction`, then, unless a pending block lists it, the state checks
    /// and the replacement margin. One function for admission and for a submission's early
    /// answer ([`Self::outcome_before_authorization`]), so that the two cannot come to disagree.
    /// Its callers count a refusal they report.
    fn check_before_signatures(&mut self, transaction: &Transaction) -> Result<(), NotAdmitted> {
        self.check_includable(transaction)
            .map_err(NotAdmitted::NeverIncludable)?;
        // A copy a pending block lists skips the state checks, since the block may hold its
        // sender's earlier transactions.
        let entry = TxListEntry::of_transaction(transaction, self.config.network);
        if !self.pending.lists_entry(&entry)
            && let Err(refusal) = self.check_state_and_replacement(transaction, entry.tx_hash)
        {
            return Err(NotAdmitted::Refused(refusal));
        }
        Ok(())
    }

    /// Admission's checks on the head's state (design §4.4 step 4): the state checks, then the
    /// replacement margin. A transaction with the nonce of its sender's
    /// pool transaction goes on only if it would replace that one; any other is refused here,
    /// with its authorization not looked at.
    fn check_state_and_replacement(
        &mut self,
        transaction: &Transaction,
        tx_hash: TxHash,
    ) -> Result<(), Refusal> {
        self.check_state(transaction)?;
        // A new authorization for a known body does not bid against itself or the
        // transaction that displaced it into waiting.
        if let Some(id) = self.pool.of_sender(transaction.sender())
            && id != tx_hash
            && !self.waiting.contains(tx_hash)
        {
            self.replacement(&transaction.body, id)?;
        }
        Ok(())
    }

    /// Check both bids on the same head. Return the hash to move to waiting if the
    /// offer wins and is authorized. A stale incumbent skips waiting.
    fn replacement(&mut self, body: &ActionBody, id: TxHash) -> Result<Option<TxHash>, Refusal> {
        let head = self.chain.head().hash;
        let cached = self.pool.get(id).and_then(|entry| entry.checked_bid);
        let policy_state = self.account_policy_state(body.sender);
        let active = policy_state
            .active
            .as_ref()
            .map_or(PolicyRef::Initial, PolicyRef::Stored);
        let bid = |body: &ActionBody| {
            let action = match &body.payload {
                Action::Transfer(index, _) => PoolAction::Transfer(
                    active
                        .transfer_triplets()
                        .get(usize::from(index.get()))?
                        .delay(),
                ),
                Action::ChangePolicy(index, _) => PoolAction::ChangePolicy(
                    active
                        .change_policy_triplets()
                        .get(usize::from(index.get()))?
                        .delay(),
                ),
                Action::Alert(_) => PoolAction::Alert,
            };
            Some(ReplacementBid {
                action,
                price: body.price,
                priority: body.priority,
            })
        };
        let old = if let Some(checked) = cached.filter(|checked| checked.head == head) {
            checked.bid
        } else {
            let incumbent = self.storage.tx(id).ok_or(Refusal::ReplacementNotAllowed)?;
            let old = if self.check_state(&incumbent).is_ok() {
                Some(bid(&incumbent.body).ok_or(Refusal::ReplacementNotAllowed)?)
            } else {
                None
            };
            self.pool.record_bid(id, CheckedBid { head, bid: old });
            old
        };
        let Some(old) = old else {
            return Ok(None);
        };
        bid(body)
            .ok_or(Refusal::ReplacementNotAllowed)?
            .replaces(
                old,
                self.config.replace_bump_percent,
                self.config.delay_params.tip_caps(),
            )
            .map_err(|reason| match reason {
                ReplacementRefusal::NotAllowed => Refusal::ReplacementNotAllowed,
                ReplacementRefusal::Underpriced => Refusal::ReplacementUnderpriced,
            })?;
        Ok(Some(id))
    }

    /// Check every signature over the same network-bound digest.
    pub(super) fn authorization_verifies(&mut self, transaction: &Transaction) -> bool {
        let id = transaction.tx_hash(self.config.network);
        let key = (id, authorization_digest(transaction));
        if self.valid_signatures.contains(&key) {
            return true;
        }
        if self.invalid_signatures.contains(&key) {
            return false;
        }
        self.metrics.signatures_verified += count_of(transaction.num_signatures());
        let signatures_valid = transaction
            .authorization
            .verify_signatures(&id, self.config.signature_schemes)
            .is_ok();
        if signatures_valid {
            self.valid_signatures.insert(key);
        } else {
            self.invalid_signatures.insert(key);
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
    ) -> SubmitOutcome {
        let tx_hash = transaction.tx_hash(self.config.network);
        let entry = TxListEntry::of_transaction(&transaction, self.config.network);
        // A copy held as its body alone gives way to this one, whose signature verified
        // (design §8.7): it is then pooled and served like any verified transaction.
        if replaces_its_body_alone_row(&self.storage, &transaction, self.config.network) {
            self.storage.write(vec![WriteOp::PutTx {
                tx_hash,
                transaction: transaction.clone(),
            }]);
        }
        // A copy a pending block lists, signed by the keys the block names, is held for that
        // block's validation whatever happens next (design §4.4 step 3): a competing branch may
        // need it. In memory, as the block is: it reaches `txs` with the block, or with the
        // pool. A `txs` row of the same keys is that copy already; one of other keys is not.
        if self.pending.lists_entry(&entry)
            && row_signers(&self.storage, tx_hash) != Some(entry.signers())
        {
            self.pending.hold(transaction.clone(), self.config.network);
        }
        // The blocks that waited for it go first: if one of them joins the chain, the
        // transaction is included, and is neither pooled nor announced on its own.
        self.validate_waiting_blocks(&entry, now);
        if self.is_included(tx_hash) {
            return SubmitOutcome::AlreadyIncluded;
        }
        // Pending blocks may have changed the head. Keep a valid local copy, but let a
        // valid new authorization replace a stale one without a fee bump.
        if offer.from.is_none()
            && let Some((held, placement)) = self.local_copy(tx_hash)
        {
            if let Err(refusal) = self.check_state(&transaction) {
                self.metrics.txs_refused += 1;
                return SubmitOutcome::Placed(Placement::Refused(refusal));
            }
            if self.check_state(&held).is_ok() {
                return SubmitOutcome::Placed(placement);
            }
            let result = self.place_copy(transaction, offer, now, CopySource::Reauthorized);
            if !matches!(result, Placement::Refused(_)) {
                self.pending.hold(held, self.config.network);
            }
            return SubmitOutcome::Placed(result);
        }
        SubmitOutcome::Placed(self.place(transaction, offer, now))
    }

    /// Design §4.4 steps 4 and 5: where a verified transaction goes, judged against the state
    /// at the head. An account has a single live transaction, the one with its next free nonce:
    /// the pool holds it, and a verified same-nonce transaction that does not replace it waits.
    /// A nonce ahead is refused. A transaction that arrives on its own does not get here unless
    /// it would replace the pool's ([`Self::check_state_and_replacement`]); the ones that wait
    /// were verified for another reason. A copy that enters the pool becomes the `txs` row of
    /// its body, in place of a row signed by other keys: that row is the copy of a block off
    /// the current chain or of a body alone, which execution does not read, since a block runs
    /// under the keys its list names (design item 35, E1 step 3).
    pub(super) fn place(&mut self, transaction: Transaction, offer: Offer, now: u64) -> Placement {
        self.place_copy(transaction, offer, now, CopySource::Offered)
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
        self.place_copy(held, offer, now, CopySource::Held)
    }

    /// Place a verified copy, preserving the original until the new copy fits.
    pub(super) fn place_copy(
        &mut self,
        transaction: Transaction,
        offer: Offer,
        now: u64,
        source: CopySource,
    ) -> Placement {
        let tx_hash = transaction.tx_hash(self.config.network);
        if source != CopySource::Reauthorized && self.pool.contains(tx_hash) {
            return Placement::Pool;
        }
        let body = &transaction.body;
        let sender = body.sender;
        let placement = match self.check_state(&transaction) {
            Err(refusal) => Placement::Refused(refusal),
            Ok(gas) => {
                let entry = PoolEntry {
                    sender,
                    nonce: body.nonce,
                    gas,
                    price: body.price,
                    priority: body.priority,
                    size_bytes: size_bytes(&transaction),
                    first_seen: offer.seen,
                    announced_by: offer.from.into_iter().collect(),
                    checked_bid: None,
                };
                if self.pool.of_sender(sender).is_some() || source == CopySource::Reauthorized {
                    self.place_replacement(tx_hash, transaction, entry, offer, now, source)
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
            Placement::Refused(Refusal::RuleNotMet(_)) if source == CopySource::Held => {}
            Placement::Refused(_) => self.metrics.txs_refused += 1,
        }
        placement
    }

    /// Recheck the bid after pending block validation and check capacity before moving
    /// either copy. Only an offer from a new sender can evict unrelated transactions.
    fn place_replacement(
        &mut self,
        tx_hash: TxHash,
        transaction: Transaction,
        entry: PoolEntry,
        offer: Offer,
        now: u64,
        source: CopySource,
    ) -> Placement {
        let incumbent = self.pool.of_sender(entry.sender);
        let displaced = match incumbent {
            Some(id) if id != tx_hash => match self.replacement(&transaction.body, id) {
                Ok(displaced) => displaced,
                Err(_) => {
                    if source == CopySource::Reauthorized {
                        self.waiting.remove(tx_hash);
                    }
                    return self.wait(transaction, entry.sender, offer.seen);
                }
            },
            _ => None,
        };
        if !self.pool.fits_replacement(incumbent, entry.size_bytes) {
            // E6 already took this entry out of waiting. Restore its original age.
            if source == CopySource::Waiting {
                return self.wait(transaction, entry.sender, offer.seen);
            }
            return Placement::Refused(Refusal::PoolFull);
        }
        self.waiting.remove(tx_hash);
        if let Some(id) = incumbent {
            if id == tx_hash {
                // enter_pool overwrites this same hash's storage rows together.
                self.pool.remove(id);
            } else {
                let replaced = displaced.and_then(|tx| self.storage.tx(tx));
                let old = self.remove_from_pool(id);
                if let (Some(tx), Some(old)) = (replaced, old) {
                    self.waiting.insert(id, tx, old.sender, old.first_seen);
                }
            }
        }
        self.enter_pool(transaction, entry, offer, now)
    }

    /// Puts a transaction in the pool: memory, tables, the announcement and the template.
    fn enter_pool(
        &mut self,
        transaction: Transaction,
        entry: PoolEntry,
        offer: Offer,
        now: u64,
    ) -> Placement {
        let tx_hash = transaction.tx_hash(self.config.network);
        // In the pool, the copy in `txs` is the one that counts. A copy of other keys held for
        // a pending block stays held: the block needs it.
        self.waiting.remove(tx_hash);
        self.pending.unhold(&TxListEntry::of_transaction(
            &transaction,
            self.config.network,
        ));
        self.storage.write(vec![
            WriteOp::PutTx {
                tx_hash,
                transaction,
            },
            WriteOp::PutPoolMember {
                tx_hash,
                first_seen: entry.first_seen,
            },
        ]);
        self.pool.insert(tx_hash, entry);
        if offer.announce {
            for peer in self.pool_peers(offer.from, tx_hash.0) {
                self.send(peer, Message::TxAnnounce(vec![tx_hash]));
            }
        }
        self.template_may_change(now);
        Placement::Pool
    }

    /// Puts a verified transaction of account `sender` in `waiting`, received at `received`.
    fn wait(&mut self, transaction: Transaction, sender: Address, received: u64) -> Placement {
        let tx_hash = transaction.tx_hash(self.config.network);
        if self.waiting.contains(tx_hash)
            || self.waiting.insert(tx_hash, transaction, sender, received)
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
    pub(super) fn held_tx(&self, tx_hash: TxHash) -> Option<Transaction> {
        if self.pool.contains(tx_hash) {
            return self.storage.tx(tx_hash);
        }
        self.pending
            .held(tx_hash)
            .cloned()
            .or_else(|| self.storage.tx(tx_hash))
            .or_else(|| self.waiting.get(tx_hash).cloned())
    }

    /// The copy of `entry`'s transaction signed by its keys, where the node holds it: held for
    /// a pending block, in `txs` or in `waiting`.
    pub(super) fn held_copy(&self, entry: &TxListEntry) -> Option<Transaction> {
        let signed_by_entry_keys = |transaction: &Transaction| {
            TxListEntry::of_transaction(transaction, self.config.network) == *entry
        };
        self.pending
            .held_copy(entry)
            .cloned()
            .or_else(|| self.storage.tx(entry.tx_hash).filter(signed_by_entry_keys))
            .or_else(|| {
                self.waiting
                    .get(entry.tx_hash)
                    .filter(|copy| signed_by_entry_keys(copy))
                    .cloned()
            })
    }

    /// The body of a transaction the node holds, with or without its authorization (design
    /// §8.7): what the stateless block rules and execution read.
    pub(crate) fn held_body(&self, tx_hash: TxHash) -> Option<ActionBody> {
        self.pending
            .held(tx_hash)
            .map(|tx| tx.body.clone())
            .or_else(|| self.storage.tx_body(tx_hash))
            .or_else(|| self.waiting.get(tx_hash).map(|tx| tx.body.clone()))
    }

    /// Whether the node holds the transaction outside `waiting`: in `txs`, or for pending
    /// blocks.
    pub(super) fn is_stored_or_held(&self, tx_hash: TxHash) -> bool {
        self.pending.holds(tx_hash) || self.storage.has_tx(tx_hash)
    }

    /// Whether the pool or `waiting` holds a copy of the transaction, or a block of the current
    /// chain includes it: another copy then has nowhere to go (design §4.4). A copy held only
    /// for a block, pending or off the current chain, or as a body alone (§8.7) is not settled:
    /// its keys may not be the account's, so another copy may still be pooled.
    pub(super) fn has_settled_copy(&self, tx_hash: TxHash) -> bool {
        self.pool.contains(tx_hash) || self.waiting.contains(tx_hash) || self.is_included(tx_hash)
    }

    /// A transaction held with its authorization only for a pending block or with a side-chain
    /// block: verified, but neither in the pool nor in a block of the current chain. Offered to
    /// the pool when it is submitted locally or announced by a peer. `None` for one held as its
    /// body alone, on a proof (design §8.7).
    fn held_only(&self, tx_hash: TxHash) -> Option<Transaction> {
        if let Some(held) = self.pending.held(tx_hash) {
            return Some(held.clone());
        }
        if self.pool.contains(tx_hash) || self.is_included(tx_hash) {
            return None;
        }
        self.storage.tx(tx_hash)
    }

    /// Whether a block of the current chain includes the transaction.
    pub(super) fn is_included(&self, tx_hash: TxHash) -> bool {
        self.tx_inclusion(tx_hash).is_some()
    }

    /// Removes a transaction from the pool and its rows from the tables.
    pub(super) fn remove_from_pool(&mut self, tx_hash: TxHash) -> Option<PoolEntry> {
        let entry = self.pool.remove(tx_hash)?;
        let mut ops = Vec::new();
        self.push_pool_deletion_ops(tx_hash, &mut ops);
        self.storage.write(ops);
        Some(entry)
    }

    /// The writes that take a transaction already removed from the pool off the tables: its
    /// pool membership, and its data unless a stored block references it (design §5.1). If a
    /// pending block lists its entry, it is held for that block in memory from here on; one
    /// that lists it signed by other keys still misses that copy.
    fn push_pool_deletion_ops(&mut self, tx_hash: TxHash, ops: &mut Vec<WriteOp>) {
        ops.push(WriteOp::DeletePoolMember { tx_hash });
        if self.storage.blocks_including(tx_hash).is_empty() {
            if self.pending.lists(tx_hash)
                && let Some(transaction) = self.storage.tx(tx_hash)
            {
                self.pending.hold(transaction, self.config.network);
            }
            ops.push(WriteOp::DeleteTx { tx_hash });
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
        for tx_hash in &old {
            self.remove_from_pool(*tx_hash);
        }
        self.pool.release_eviction_fee_if_room();
        !old.is_empty()
    }
}

/// What a submission is answered when admission does not take it.
fn outcome_not_admitted(not_admitted: NotAdmitted) -> SubmitOutcome {
    match not_admitted {
        NotAdmitted::NeverIncludable(reason) => SubmitOutcome::NeverIncludable(reason),
        NotAdmitted::Refused(refusal) => SubmitOutcome::Placed(Placement::Refused(refusal)),
        NotAdmitted::InvalidSignature => SubmitOutcome::InvalidSignature,
    }
}
