//! Relaying transactions between peers (design §4.4): announces, requests with their delays and
//! timeouts, the replies, a wallet's submissions, and fetching the copies a pending block lists.

use std::collections::HashSet;
use std::collections::hash_map::Entry;

use crate::hash::{BlockHash, TxHash};
use crate::message::{BodiesReply, MAX_TX_IDS_PER_REQUEST, Message, TxsReply};
use crate::peer::{Direction, InFlightRequest};
use crate::pending::BlockOrigin;
use crate::rules::ConsensusRules;
use crate::storage::Storage;
use crate::transaction::Transaction;
use crate::tx_list_entry::TxListEntry;
use crate::units::{Height, PeerId};

use crate::node::{
    Action, DisconnectReason, Node, NotAdmitted, Offer, Placement, Refusal, SubmitOutcome,
};

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    /// A transaction handed to the node locally (a wallet's entry point, a test): verified and
    /// placed like one fetched from a peer, and announced if it enters the pool.
    pub fn submit_transaction(&mut self, transaction: Transaction, now: u64) -> SubmitOutcome {
        self.submit(transaction, true, now)
    }

    /// [`Self::submit_transaction`] for an originator that chooses who hears of the
    /// transaction first: if it is in the pool after the call, it is announced to `peer` alone
    /// (when `peer` is a connected pool peer), also if `peer` was told before. The other peers
    /// learn it from `peer`. Calling it again repeats the announcement.
    pub fn submit_transaction_to(
        &mut self,
        transaction: Transaction,
        peer: PeerId,
        now: u64,
    ) -> SubmitOutcome {
        let tx_id = transaction.tx_hash();
        let outcome = self.submit(transaction, false, now);
        if outcome == SubmitOutcome::Placed(Placement::Pool)
            && self
                .peers
                .get(&peer)
                .is_some_and(|peer| peer.is_pool_peer())
        {
            self.send(peer, Message::TxAnnounce(vec![tx_id]));
        }
        outcome
    }

    /// The connected peers that keep a pool, in ID order.
    pub fn pool_peer_ids(&self) -> Vec<PeerId> {
        let mut peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, peer)| peer.is_pool_peer())
            .map(|(id, _)| *id)
            .collect();
        peers.sort();
        peers
    }

    fn submit(&mut self, transaction: Transaction, announce: bool, now: u64) -> SubmitOutcome {
        let outcome = self.admit_submitted(transaction, announce, now);
        self.forget_past_held_cap(now);
        outcome
    }

    /// Announces a transaction of this node's pool again, to every pool peer, whether or not
    /// they were told before. For the transaction's originator (a wallet) when it is not
    /// included after a while: a peer that holds it ignores the announcement, one that lost it
    /// fetches it again. Returns whether the transaction is in the pool.
    pub fn rebroadcast_transaction(&mut self, tx_id: TxHash) -> bool {
        if !self.pool.contains(tx_id) {
            return false;
        }
        for peer in self.pool_peer_ids() {
            self.send(peer, Message::TxAnnounce(vec![tx_id]));
        }
        true
    }

    /// Design §4.3. Any peer may announce transactions. An announcement carries transaction
    /// IDs and nothing else: this decides which ones to fetch, and offers to the pool one the
    /// node holds only with a reverted or pending block (design §5.3 E10). A transaction's
    /// data is validated when it arrives ([`Self::on_tx_received`]).
    ///
    /// What memory knows is asked first, so that an announcement of a transaction in the pool,
    /// in `waiting` or in flight reads no storage. A transaction none of them has costs one
    /// read, which says whether it is stored.
    ///
    /// A transaction to fetch is asked of an outbound peer at once, and of an inbound peer
    /// only `inbound_tx_request_delay_millis` after it announced (design §2.2 step 3). Any
    /// address can connect inbound and announce every transaction first; asked at once and
    /// silent, it would hold each one back by `request_timeout_secs`.
    pub(super) fn on_tx_announce(&mut self, peer: PeerId, tx_ids: &[TxHash], now: u64) {
        let is_delayed = self.config.inbound_tx_request_delay_millis > 0
            && self
                .peers
                .get(&peer)
                .is_some_and(|state| state.direction == Direction::Inbound);
        self.handle_tx_announce(peer, tx_ids, is_delayed, now);
    }

    /// The delay of `batch` ended ([`Action::DelayTxRequests`]): each of its transactions is
    /// handled as if its inbound announcers, those still connected, announced it now, in the
    /// order they did. The first is asked unless the transaction arrived or was requested
    /// meanwhile, and the others are its fallbacks.
    pub fn delayed_tx_requests_due(&mut self, batch: u64, now: u64) {
        let Some(tx_ids) = self.delayed_batches.remove(&batch) else {
            return;
        };
        for tx_id in tx_ids {
            let Some(announcers) = self.delayed_requests.remove(&tx_id) else {
                continue;
            };
            for announcer in announcers {
                if self.peers.contains_key(&announcer) {
                    self.handle_tx_announce(announcer, &[tx_id], false, now);
                }
            }
        }
    }

    /// [`Self::on_tx_announce`]. With `is_delayed`, the transactions to fetch are not asked
    /// for: they wait in `delayed_requests`.
    fn handle_tx_announce(&mut self, peer: PeerId, tx_ids: &[TxHash], is_delayed: bool, now: u64) {
        let mut not_held_tx_ids = Vec::new();
        for tx_id in tx_ids {
            let tx_id = *tx_id;
            self.known(peer, tx_id.0);
            if let Some(announced_by) = self.pool.announced_by_mut(tx_id) {
                announced_by.insert(peer);
            }
            // A pending block that misses a copy of it makes the announcer a source of that
            // copy (design §4.5 step 1), whatever copy the node holds. A copy held out of the
            // pool is offered to it all the same, as below: the fetched copy may be the one the
            // block misses, which leaves this one out.
            if self.pending.misses(tx_id) {
                not_held_tx_ids.push(tx_id);
                // No copy settled ([`Self::has_settled_copy`]), with the storage read for
                // inclusion once; then the copy held for a pending block, or a row.
                if !self.pool.contains(tx_id)
                    && !self.waiting.contains(tx_id)
                    && !self.is_included(tx_id)
                {
                    let held_transaction = match self.pending.held(tx_id) {
                        Some(held) => Some(held.clone()),
                        None => self.storage.tx(tx_id),
                    };
                    if let Some(held_transaction) = held_transaction {
                        let offer = Offer {
                            from: Some(peer),
                            announce: true,
                            seen: now,
                        };
                        self.offer_held_copy(held_transaction, offer, now);
                    }
                }
                continue;
            }
            if self.pool.contains(tx_id) {
                continue;
            }
            if self.waiting.contains(tx_id) {
                continue;
            }
            if let Some(request) = self.in_flight.get_mut(&tx_id) {
                request.add_fallback(peer);
                continue;
            }
            if is_delayed && let Some(announcers) = self.delayed_requests.get_mut(&tx_id) {
                if !announcers.contains(&peer) {
                    announcers.push(peer);
                }
                continue;
            }
            if !self.is_stored_or_held(tx_id) {
                not_held_tx_ids.push(tx_id);
                continue;
            }
            // Held and not in the pool: in a block of the current chain, which leaves nothing
            // to do, or held only with a block that left the chain or for a pending block.
            // The data of such a transaction is here and its signatures verified when it was
            // held, so it is offered to the pool as it is: it could never return to the pool
            // from the network otherwise (design §5.4: "the wallet sends them again in turn").
            let held_transaction = if let Some(held) = self.pending.held(tx_id) {
                Some(held.clone())
            } else if self.is_included(tx_id) {
                continue;
            } else {
                self.storage.tx(tx_id)
            };
            if let Some(held_transaction) = held_transaction {
                let offer = Offer {
                    from: Some(peer),
                    announce: true,
                    seen: now,
                };
                // A block's copy may be signed by keys that are not the account's: refused
                // for a rule, it gives way to the announced copy, which is fetched (E1 step
                // 3). A refusal of the body alone would refuse that copy too, before its
                // signatures are verified.
                if let Placement::Refused(Refusal::RuleNotMet(_)) =
                    self.offer_held_copy(held_transaction, offer, now)
                {
                    not_held_tx_ids.push(tx_id);
                }
            } else if !self.pending.lists(tx_id) {
                // Held as its body alone, on a proof (design §8.7). Listed by no pending block
                // and in no block of the current chain, it counts as not held: a copy whose
                // signature verifies is fetched to replace it and be pooled.
                not_held_tx_ids.push(tx_id);
            }
        }
        if is_delayed {
            self.delay_tx_requests(peer, not_held_tx_ids);
        } else {
            self.request_txs_not_held(peer, not_held_tx_ids, now);
        }
    }

    /// Holds the requests for `tx_ids`, which the inbound `peer` announced, in one batch, and
    /// has the transport end its delay. One whose request is held already stays in its batch:
    /// a peer that repeats its announcement does not put the request off.
    fn delay_tx_requests(&mut self, peer: PeerId, tx_ids: Vec<TxHash>) {
        let mut batch_tx_ids = Vec::new();
        for tx_id in tx_ids {
            match self.delayed_requests.entry(tx_id) {
                Entry::Occupied(mut delayed) => {
                    if !delayed.get().contains(&peer) {
                        delayed.get_mut().push(peer);
                    }
                }
                Entry::Vacant(vacant) => {
                    vacant.insert(vec![peer]);
                    batch_tx_ids.push(tx_id);
                }
            }
        }
        if batch_tx_ids.is_empty() {
            return;
        }
        let batch = self.next_delayed_batch;
        self.next_delayed_batch += 1;
        self.delayed_batches.insert(batch, batch_tx_ids);
        self.actions.push(Action::DelayTxRequests {
            batch,
            delay_millis: self.config.inbound_tx_request_delay_millis,
        });
    }

    /// Design §2.3: every verified transaction the node holds, from `txs`, from the pending
    /// blocks' `held` or from `waiting`.
    pub(super) fn on_get_txs(&mut self, peer: PeerId, tx_ids: &[TxHash]) {
        let mut reply = TxsReply::default();
        for tx_id in tx_ids {
            // A transaction a proof authorized is not served: its signature was never verified
            // (design §2.3). Checked first, so such a body is never cloned.
            let served = match self.storage.proven_by(*tx_id) {
                Some(_) => None,
                None => self.held_tx(*tx_id),
            };
            match served {
                Some(transaction) => reply.txs.push(transaction),
                None => reply.not_found.push(*tx_id),
            }
        }
        self.send(peer, Message::Txs(reply));
    }

    /// Design §2.3: for each entry, the copy of its transaction signed by the entry's keys, if
    /// the node holds that copy: held for pending blocks, in `txs` or in `waiting`. A copy
    /// signed by other keys is never served for an entry: the requester takes only the copy
    /// it named (design §4.4 step 3).
    pub(super) fn on_get_listed_txs(&mut self, peer: PeerId, entries: &[TxListEntry]) {
        let mut reply = TxsReply::default();
        for entry in entries {
            // A transaction a proof authorized is not served, as in `on_get_txs`.
            let served = match self.storage.proven_by(entry.tx_id) {
                Some(_) => None,
                None => self.held_copy(entry),
            };
            match served {
                Some(transaction) => reply.txs.push(transaction),
                None => reply.not_found.push(entry.tx_id),
            }
        }
        self.send(peer, Message::Txs(reply));
    }

    /// Design §8.7, serving `GetBodies`: the body of every requested transaction the node
    /// holds, with or without its authorization, in `txs`, held for pending blocks, or in
    /// `waiting`. Any node serves bodies: a body is public, and the requester checks it by its
    /// hash.
    pub(super) fn on_get_bodies(&mut self, peer: PeerId, tx_ids: &[TxHash]) {
        let mut reply = BodiesReply::default();
        for tx_id in tx_ids {
            match self.held_body(*tx_id) {
                Some(body) => reply.bodies.push(body),
                None => reply.not_found.push(*tx_id),
            }
        }
        self.send(peer, Message::Bodies(reply));
    }

    pub(super) fn on_txs(&mut self, peer: PeerId, reply: TxsReply, now: u64) {
        // If a transaction gets the peer banned or disconnected, its other requests move to
        // their fallbacks, and the rest of the reply no longer matches a request to this peer.
        for transaction in reply.txs {
            if self.on_interval_transaction(peer, &transaction, now) {
                continue;
            }
            self.on_tx_received(peer, transaction, now);
        }
        // An ID named twice counts once: each `NotFound` of the asked peer declines the entry
        // asked for, and moves the request on (design §4.5 step 5).
        let mut not_found_seen: HashSet<TxHash> = HashSet::new();
        for tx_id in reply.not_found {
            if !not_found_seen.insert(tx_id) {
                continue;
            }
            self.on_interval_transaction_not_found(peer, tx_id, now);
            if self
                .in_flight
                .get(&tx_id)
                .is_some_and(|request| request.asked == peer)
            {
                self.on_asked_copy_not_found(tx_id, now);
            }
        }
    }

    /// The peer asked for `tx_id` holds no copy of the entry it was asked for. While a pending
    /// block misses the copy of another entry of the transaction, one the peer has not
    /// declined, the peer is asked for that one: two pending blocks may list the transaction
    /// under other keys, and the peer may hold either copy (design §4.5 step 5). Otherwise the
    /// request moves to its next fallback.
    fn on_asked_copy_not_found(&mut self, tx_id: TxHash, now: u64) {
        // A local deadline, which decides no block and no state: saturating is the safe side.
        let deadline = now.saturating_add(self.config.request_timeout_secs);
        let Some(request) = self.in_flight.get_mut(&tx_id) else {
            return;
        };
        if let Some(declined) = request.entry {
            request.declined.push(declined);
            if let Some(next) = self.pending.awaited_entry(tx_id, &request.declined) {
                request.entry = Some(next);
                request.deadline = deadline;
                let asked = request.asked;
                self.send(asked, Message::GetListedTxs(vec![next]));
                return;
            }
        }
        self.retry_from_fallback(tx_id, now);
    }

    /// Design §4.4 steps 1–5, up to the authorization; the rest is [`Self::accept_verified`].
    fn on_tx_received(&mut self, peer: PeerId, transaction: Transaction, now: u64) {
        let tx_id = transaction.tx_hash();
        let Some(request) = self
            .in_flight
            .get(&tx_id)
            .filter(|request| request.asked == peer)
        else {
            return;
        };
        let entry = TxListEntry::of_transaction(&transaction);
        // A copy signed by other keys than the request named is not its reply: it is refused
        // before any state is read, and the request waits for its reply or its deadline
        // (design §4.4 step 3). It is no violation: the peer may be answering an earlier
        // request for any copy of the transaction.
        if request.entry.is_some_and(|asked| asked != entry) {
            return;
        }
        self.known(peer, tx_id.0);
        // A copy a pending block misses is checked even where the node holds another copy of
        // the transaction: only a copy signed by the keys the block lists is the block's
        // (design §4.4 step 3).
        let is_awaited = self.pending.awaits(&entry);
        if !is_awaited && self.has_settled_copy(tx_id) {
            self.end_request(tx_id, now);
            return;
        }
        match self.check_offered_tx(&transaction) {
            // An honest node never forwards such a transaction.
            Err(NotAdmitted::NeverIncludable(_)) => {
                self.in_flight.remove(&tx_id);
                self.disconnect(peer, DisconnectReason::NeverIncludableTx, now);
                return;
            }
            // A refusal is no violation, and nothing is cached. A copy a pending block awaits
            // is never refused here: it skips the state checks.
            Err(NotAdmitted::Refused(_)) => {
                self.end_request(tx_id, now);
                return;
            }
            // E2. The ban is this node's policy (design §4.8). Banning forgets the peer, which
            // moves its requests to their fallbacks. An invalid authorization is never held:
            // the ID covers the body alone, so it would stand in for the real transaction in
            // every block that lists the ID.
            Err(NotAdmitted::InvalidSignature) => {
                self.ban(peer, now);
                return;
            }
            Ok(()) => {}
        }
        let offer = Offer {
            from: Some(peer),
            announce: true,
            seen: now,
        };
        self.accept_verified(transaction, offer, now);
        // Ended once the copy is held or placed: another pending block may still miss a copy
        // signed by other keys.
        self.end_request(tx_id, now);
    }

    /// Ends the request for `tx_id`, answered with a copy. While a pending block misses the
    /// transaction, the request moves to its next fallback instead: a copy signed by other keys
    /// than the block lists is not the block's (design §4.4 step 3), and the peer that sent it
    /// may hold no other.
    fn end_request(&mut self, tx_id: TxHash, now: u64) {
        if self.pending.misses(tx_id) {
            self.retry_from_fallback(tx_id, now);
        } else {
            self.in_flight.remove(&tx_id);
        }
    }

    /// Asks `peer` for `tx_ids`, transactions of which the caller knows the node lacks the copy
    /// it wants, such as the missing set of a pending block, whose IDs the node may hold signed
    /// by other keys, registering each in `in_flight`. A transaction already in flight gets
    /// `peer` as a fallback instead. One a pending block misses is asked for by its entry, with
    /// `GetListedTxs`, so that the peer answers with the copy the block lists or not at all;
    /// any other with `GetTxs` (design §4.5 step 5). It reads memory only, so a peer that
    /// repeats a message cannot make the node read its storage once for every transaction of
    /// a block.
    pub(super) fn request_txs_not_held(&mut self, peer: PeerId, tx_ids: Vec<TxHash>, now: u64) {
        let mut fresh_tx_ids: Vec<TxHash> = Vec::new();
        let mut fresh_entries: Vec<TxListEntry> = Vec::new();
        let deadline = now.saturating_add(self.config.request_timeout_secs);
        for tx_id in tx_ids {
            if let Some(request) = self.in_flight.get_mut(&tx_id) {
                // Asked by this call already, or before it.
                request.add_fallback(peer);
                continue;
            }
            let entry = self.pending.awaited_entry(tx_id, &[]);
            self.in_flight
                .insert(tx_id, InFlightRequest::new(peer, deadline, entry));
            match entry {
                Some(entry) => fresh_entries.push(entry),
                None => fresh_tx_ids.push(tx_id),
            }
        }
        for chunk in fresh_tx_ids.chunks(MAX_TX_IDS_PER_REQUEST) {
            self.send(peer, Message::GetTxs(chunk.to_vec()));
        }
        for chunk in fresh_entries.chunks(MAX_TX_IDS_PER_REQUEST) {
            self.send(peer, Message::GetListedTxs(chunk.to_vec()));
        }
    }

    /// `peer` showed that it has a block that is pending here, by announcing it or by listing
    /// its header in a sync: it is another source of the block's transactions (design §4.5
    /// step 1). The transactions still missing are asked of it; for one whose request is in
    /// flight it becomes a fallback instead. Without the request, a block whose first request
    /// was given up (`NotFound`, a timeout, a disconnect) would stay pending until forgotten.
    pub(super) fn fetch_missing_from(&mut self, peer: PeerId, block_hash: BlockHash, now: u64) {
        let Some(pending) = self.pending.get_mut(block_hash) else {
            return;
        };
        if !pending.announcers.contains(&peer) {
            pending.announcers.push(peer);
        }
        // `txs_asked_at` stays: a peer that repeats its announcement would otherwise put off,
        // for as long as it likes, the time the other announcers are asked again.
        // A transaction is missing until a copy signed by the keys the block lists arrives,
        // whatever other copy the node holds.
        let missing_tx_ids: Vec<TxHash> = pending.missing.iter().copied().collect();
        self.request_txs_not_held(peer, missing_tx_ids, now);
    }

    /// Asks the announcers of the announced blocks that still lack transactions for them
    /// again, each block once `request_timeout_secs` have passed since it arrived or since
    /// this last asked for it (design §4.5 step 5). A peer forwards a block before it holds the
    /// block's transactions (§2.5 step 6) and answers `NotFound` until it has fetched them,
    /// and nothing tells the node when that is: the transaction that completes the block
    /// there joins the chain with it and is not announced on its own. With no other announcer
    /// the request was given up, and the block stayed pending until it was forgotten.
    ///
    /// The earliest announcer still connected is asked and the later ones are its fallbacks;
    /// a transaction with a request in flight only gets them as fallbacks. A block that came
    /// by a header sync is left to its sync, which asks within its window.
    ///
    /// One call asks for at most `max_sync_txs_per_pass` transactions, in the order of the
    /// blocks' heights, so that a chain of pending blocks does not fill a peer's send queue;
    /// the first block is asked for whatever it lacks, and the rest wait for the next tick.
    pub(super) fn ask_announcers_again(&mut self, now: u64) {
        let mut due: Vec<(Height, BlockHash)> = self
            .pending
            .iter()
            .filter(|(_, pending)| {
                pending.origin == BlockOrigin::Announce
                    && !pending.missing.is_empty()
                    && now.saturating_sub(pending.txs_asked_at) >= self.config.request_timeout_secs
            })
            .map(|(block_hash, pending)| (pending.height, *block_hash))
            .collect();
        due.sort_unstable();
        let mut num_requested = 0;
        for (_, block_hash) in due {
            let Some(pending) = self.pending.get_mut(block_hash) else {
                continue;
            };
            if num_requested > 0
                && num_requested + pending.missing.len() > self.config.max_sync_txs_per_pass
            {
                break;
            }
            num_requested += pending.missing.len();
            pending.txs_asked_at = now;
            let missing_tx_ids: Vec<TxHash> = pending.missing.iter().copied().collect();
            let announcers = pending.announcers.clone();
            for announcer in announcers {
                if self.peers.contains_key(&announcer) {
                    self.request_txs_not_held(announcer, missing_tx_ids.clone(), now);
                }
            }
        }
    }

    /// `peer` listed, in a header sync, a block that is pending here: it is another source of
    /// the block's transactions (design §4.5 step 1). The block joins the peer's sync window,
    /// so what it lacks is asked of the peer as the window allows, `max_blocks_in_flight_per_peer`
    /// blocks at a time ([`Self::schedule_sync`]), like a block the sync brought itself.
    /// `num_asked_again` counts the blocks one listing has put back at the head of the queue.
    ///
    /// A peer's headers can cover every pending block at once, a thousand of them on a devnet
    /// node that catches up. Asking for all they lack in one go queued more messages than a
    /// peer's send queue holds: the service dropped the peer, at every redial.
    pub(super) fn sync_pending_from(
        &mut self,
        peer: PeerId,
        block_hash: BlockHash,
        num_asked_again: &mut usize,
    ) {
        let Some(pending) = self.pending.get_mut(block_hash) else {
            return;
        };
        if !pending.announcers.contains(&peer) {
            pending.announcers.push(peer);
        }
        if pending.missing.is_empty() {
            return;
        }
        let is_requested = pending
            .missing
            .iter()
            .any(|tx_id| self.in_flight.contains_key(tx_id));
        let Some(state) = self.peers.get_mut(&peer) else {
            return;
        };
        if state.sync_in_flight.contains(&block_hash) {
            // In the peer's window already. If no request is left for what it lacks, every one
            // was given up (`NotFound`, a timeout, a disconnect of the peer asked): the block
            // goes back to the head of the queue, behind those this listing put there before
            // it, so that the peer is asked again first for it, in chain order, and within
            // the caps of a pass like any other block.
            if !is_requested {
                state.sync_in_flight.remove(&block_hash);
                let position = (*num_asked_again).min(state.sync_queue.len());
                state.sync_queue.insert(position, block_hash);
                *num_asked_again += 1;
            }
        } else if !state.sync_queue.contains(&block_hash) {
            state.sync_queue.push_back(block_hash);
        }
    }

    /// Moves a request to its next connected fallback announcer, or drops it (design §5.3
    /// E10). The fallback is asked for the copy a pending block misses now, if one does, or
    /// for any copy, as [`Self::request_txs_not_held`] asks.
    pub(super) fn retry_from_fallback(&mut self, tx_id: TxHash, now: u64) {
        let Some(request) = self.in_flight.get_mut(&tx_id) else {
            return;
        };
        while let Some(next) = request.fallbacks.pop_front() {
            if self.peers.contains_key(&next) {
                request.asked = next;
                request.deadline = now.saturating_add(self.config.request_timeout_secs);
                request.declined.clear();
                request.entry = self.pending.awaited_entry(tx_id, &[]);
                let message = match request.entry {
                    Some(entry) => Message::GetListedTxs(vec![entry]),
                    None => Message::GetTxs(vec![tx_id]),
                };
                self.send(next, message);
                return;
            }
        }
        self.in_flight.remove(&tx_id);
    }
}
