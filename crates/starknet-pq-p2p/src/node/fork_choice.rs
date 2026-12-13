//! Fork choice and state validation (design §4.6, §5.3 E4 to E8): moving to the best chain,
//! connecting and disconnecting blocks, and placing again the transactions a move touched.

use std::collections::{BTreeMap, HashSet};

use crate::authorization_record::RecordSigners;
use crate::executor::SignedBody;
use crate::hash::{Address, BlockHash, TxHash};
use crate::message::Message;
use crate::release_outcome::{ReleaseEffect, ReleaseListEntry};
use crate::rules::ConsensusRules;
use crate::storage::{BlockStatus, Storage, WriteOp};
use crate::transaction::{Transaction, TransactionBody};
use crate::tx_list_entry::listed_tx_ids;

use crate::node::{Action, FIRST_SEEN_RETENTION, Node, Offer, Relay, touched_address};

impl<S: Storage, R: ConsensusRules> Node<S, R> {
    /// Moves the node to the stored chain with the most work that holds no invalid block,
    /// validating the state of every block it connects (design §4.6). A block that fails is
    /// marked invalid with its descendants and fork choice runs again over all stored chains;
    /// it ends because every round marks at least one block.
    ///
    /// `stored_block` is the block just stored, the reason fork choice runs. The tip was the
    /// best stored block when fork choice last ended, so `stored_block` is the only one that
    /// can beat it now, and the stored blocks are not searched. If a block of its branch then
    /// fails, the node goes back to where it stood, again without a search: nothing else had
    /// more work, and the failed block takes `stored_block` with it. Only the first fork
    /// choice after a start searches, when the tip is not yet known to be the best.
    pub(super) fn activate_best_chain(&mut self, stored_block: BlockHash, now: u64) {
        let start = self.chain.tip().hash;
        let mut moved = false;
        let mut reorged = false;
        let mut connected = Vec::new();
        let tip_was_best_stored_block = self.tip_is_best_stored_block;
        let mut best = if !tip_was_best_stored_block {
            self.best_stored_block(start)
        } else if self.chain.beats_tip(stored_block) {
            stored_block
        } else {
            start
        };
        debug_assert_eq!(
            best,
            self.chain.best_block(Some(start)),
            "the block just stored and the tip are the only candidates"
        );
        while let Some(path) = self.chain.path_to(best) {
            reorged |= !path.disconnect.is_empty();
            moved |= !path.disconnect.is_empty();
            for block_hash in path.disconnect {
                self.disconnect_block(block_hash);
            }
            let mut failed = false;
            for block_hash in path.connect {
                if self.connect_block(block_hash, now) {
                    connected.push(block_hash);
                    moved = true;
                } else {
                    failed = true;
                    break;
                }
            }
            if !failed {
                break;
            }
            best = if tip_was_best_stored_block {
                // The switch was to the branch of `stored_block`. The failed block is marked
                // invalid with its descendants, `stored_block` among them. What is left of
                // the branch was stored before and did not beat `start` then, and a tie goes
                // to `start`.
                debug_assert_eq!(
                    start,
                    self.chain.best_block(Some(start)),
                    "after a failed switch the block the node stood on is the best again"
                );
                start
            } else {
                // The first fork choice after a start: the search may have chosen a branch
                // other than that of `stored_block`, and what the failed block left of it,
                // or a third branch, can still beat `start`. So the search runs again.
                self.best_stored_block(start)
            };
        }
        self.tip_is_best_stored_block = true;
        if !moved {
            return;
        }
        let new_tip = self.chain.tip().hash != start;
        if reorged && new_tip {
            self.metrics.reorgs += 1;
        }
        // Design §2.5 step 7, once for the whole switch: a block that joined the chain goes to
        // non-pool peers if it was forwarded on arrival, to all peers if it was not.
        for block_hash in connected {
            if !self.chain.is_on_main_chain(block_hash) {
                continue;
            }
            let Some(relay) = self.relay.remove(&block_hash) else {
                continue;
            };
            self.announced.insert(block_hash);
            let block = self.relayed(block_hash);
            let peers = match relay {
                Relay::ForwardedToPoolPeers => self.non_pool_peers(block_hash.0),
                Relay::NotForwarded => self.handshaken_peers(Some(block_hash.0)),
            };
            for peer in peers {
                self.send(peer, Message::BlockAnnounce(block.clone()));
            }
        }
        self.tip_changed(new_tip, now);
    }

    /// The best stored block by a search of all of them, preferring `stood_on` among equals
    /// ([`ChainIndex::best_block`](crate::chain::ChainIndex::best_block)).
    fn best_stored_block(&mut self, stood_on: BlockHash) -> BlockHash {
        self.metrics.stored_block_scans += 1;
        self.chain.best_block(Some(stood_on))
    }

    /// The ordered transaction IDs of a stored block.
    fn stored_block_tx_ids(&self, block_hash: BlockHash) -> Vec<TxHash> {
        listed_tx_ids(
            &self
                .storage
                .block_txs(block_hash)
                .expect("a stored block's transaction list is stored with it"),
        )
    }

    /// The stored transactions `tx_ids`, those of a stored block or of the pool, in the same
    /// order, each as its body and the keys that signed it: what executing them reads.
    /// The keys of a transaction held with its authorization, which the node verified, are
    /// those of its signatures. One held as its body alone (design §8.7) has the keys its row
    /// was written with, which a proof the node verified covers: they signed the transaction
    /// whichever block holds it.
    ///
    /// Read in one go ([`Storage::signed_bodies`]): a block holds up to thousands. A pool
    /// transaction is read the same way, for a template.
    pub(crate) fn stored_signed_bodies(
        &self,
        tx_ids: &[TxHash],
    ) -> Vec<(TransactionBody, RecordSigners)> {
        self.storage
            .signed_bodies(tx_ids)
            .into_iter()
            .map(|signed_body| {
                signed_body.expect("the transactions of a stored block and of the pool are stored")
            })
            .collect()
    }

    /// E5: reverts the tip block and takes it off the current chain.
    fn disconnect_block(&mut self, block_hash: BlockHash) {
        let tip = self.chain.tip();
        assert_eq!(tip.hash, block_hash, "disconnect: not the tip");
        let header = self
            .chain
            .get(block_hash)
            .expect("the tip is stored")
            .header;
        let tx_ids = self.stored_block_tx_ids(block_hash);
        // The executor reads no node storage: the undo record is read here and handed to it.
        let undo = self
            .storage
            .block_undo(block_hash)
            .expect("disconnect: a block of the current chain has an undo record");
        // The accounts the reversal changes are those of the rows it writes back.
        self.touched
            .extend(undo.rows_before.iter().filter_map(touched_address));
        // The block's entries in the status index are of its transactions and of the
        // transfers its release phase examined, which its list of releases names.
        let mut transfer_ids = tx_ids.clone();
        transfer_ids.extend(
            self.storage
                .block_releases(block_hash)
                .expect(
                    "disconnect: a block of the current chain above genesis has its list of \
                     releases",
                )
                .iter()
                .map(|release| release.outcome.tx_id),
        );
        let mut ops = self.executor.revert(&header, undo, &transfer_ids);
        self.undone_since_tip_change = true;
        // What the block takes with it of the proven chain (design §8.6), in the same write.
        let proven_drops = self.proven_drops_at_disconnect(tip.height);
        let drops_proven_rows = !proven_drops.is_empty();
        ops.extend(proven_drops);
        self.chain.disconnect_tip();
        ops.push(WriteOp::DisconnectTip {
            new_tip: self.chain.tip(),
        });
        self.storage.write(ops);
        if drops_proven_rows {
            self.proven_chain_cut_back();
        }
        self.metrics.blocks_disconnected += 1;
        self.metrics.txs_disconnected += tx_ids.len() as u64;
        self.returning.extend(tx_ids);
    }

    /// E4: applies a stored child of the tip, which is its state validation, and makes it the
    /// tip. Returns false if the block fails (E8): it is marked invalid with its descendants
    /// and the state is unchanged.
    fn connect_block(&mut self, block_hash: BlockHash, now: u64) -> bool {
        let stored = *self.chain.get(block_hash).expect("a stored block");
        let header = stored.header;
        let tx_list = self
            .storage
            .block_txs(block_hash)
            .expect("a stored block's transaction list is stored with it");
        let tx_ids = listed_tx_ids(&tx_list);
        // The block executes under the keys its list names, which its commitment covers,
        // whatever the keys of the `txs` rows of its transactions (design §4.4 step 3).
        let bodies: Vec<TransactionBody> = self
            .storage
            .tx_bodies(&tx_ids)
            .into_iter()
            .map(|body| body.expect("the transactions of a stored block are stored"))
            .collect();
        let signed_bodies: Vec<SignedBody<'_>> = bodies
            .iter()
            .zip(&tx_list)
            .map(|(body, entry)| SignedBody {
                body,
                signers: entry.keys,
            })
            .collect();
        let applied = self.executor.apply_kinds(
            &self.storage,
            &self.rules,
            &self.config.execution_params(),
            self.config.block_gas_limit,
            &header,
            &signed_bodies,
        );
        let Ok(applied) = applied else {
            self.state_invalid(block_hash, now);
            return false;
        };
        let mut ops = applied.writes;
        // The accounts the block changes are those of the state rows it writes: its
        // senders, its recipients and the address its reward goes to.
        self.touched.extend(ops.iter().filter_map(|op| match op {
            WriteOp::PutStateRow(row) => touched_address(row),
            _ => None,
        }));
        self.chain.connect(block_hash);
        ops.push(WriteOp::ConnectTip {
            tip: self.chain.tip(),
        });
        for tx_id in tx_ids.iter().copied() {
            if self.pool.remove(tx_id).is_some() {
                ops.push(WriteOp::DeletePoolMember { tx_id });
            }
            self.waiting.remove(tx_id);
        }
        self.storage.write(ops);
        self.metrics.blocks_connected += 1;
        self.metrics.txs_connected += tx_ids.len() as u64;
        self.count_releases(&applied.releases);
        true
    }

    /// A block joined the current chain with `releases`: their outcomes are counted.
    pub(crate) fn count_releases(&mut self, releases: &[ReleaseListEntry]) {
        for release in releases {
            // Metrics: a count of outcomes, which decides nothing.
            let counter = match release.outcome.effect {
                ReleaseEffect::Released => &mut self.metrics.releases_released,
                ReleaseEffect::Rescheduled { .. } => &mut self.metrics.releases_rescheduled,
                ReleaseEffect::DroppedCanceled => &mut self.metrics.releases_dropped_canceled,
                ReleaseEffect::DroppedInsufficientFunds => {
                    &mut self.metrics.releases_dropped_insufficient_funds
                }
            };
            *counter += 1;
        }
    }

    /// E8: a block failed state validation. The verdict is permanent: it depends only on the
    /// block and its ancestors.
    fn state_invalid(&mut self, block_hash: BlockHash, now: u64) {
        self.metrics.state_invalid_blocks += 1;
        let marked = self.chain.mark_invalid(block_hash);
        self.storage.write(
            marked
                .iter()
                .map(|hash| WriteOp::SetBlockStatus {
                    block_hash: *hash,
                    status: BlockStatus::StateInvalid,
                })
                .collect(),
        );
        for hash in marked {
            self.relay.remove(&hash);
            for child in self.pending.take_children(hash) {
                self.drop_pending_subtree(child, true, now);
            }
        }
    }

    /// E6: the chain moved, by one block or by a whole switch. `new_tip` is false when a
    /// failed switch brought the node back to the tip it started from: the pool is settled
    /// all the same, but nobody is told of a tip change.
    pub(super) fn tip_changed(&mut self, new_tip: bool, now: u64) {
        let tip = self.chain.tip();

        // Step 1: place again the transactions of every changed account, against the new
        // state: its pool transaction, its waiting transactions, and its returning
        // transactions that no block of the new chain includes; together, in nonce order.
        let mut returning: BTreeMap<Address, Vec<Transaction>> = BTreeMap::new();
        let mut seen: HashSet<TxHash> = HashSet::new();
        for tx_id in std::mem::take(&mut self.returning) {
            if !seen.insert(tx_id) || self.pool.contains(tx_id) || self.is_included(tx_id) {
                continue;
            }
            if let Some(transaction) = self.storage.tx(tx_id) {
                returning
                    .entry(transaction.sender())
                    .or_default()
                    .push(transaction);
            }
        }
        // The pool's order is by the priority fee at the next block's base price.
        let tip_header = self.chain.get(tip.hash).expect("tip is stored").header;
        self.pool
            .set_base_price(u128::from(self.rules.next_base_price(&tip_header)));
        let mut accounts = std::mem::take(&mut self.touched);
        accounts.extend(returning.keys().copied());
        if std::mem::take(&mut self.undone_since_tip_change) {
            // Undoing a block can remove a recipient's record, which raises the gas of a
            // transaction that pays it: every pool and waiting transaction is checked again.
            accounts.extend(self.pool.senders());
            accounts.extend(self.waiting.senders());
        }
        for account in accounts {
            let returned = returning.remove(&account).unwrap_or_default();
            self.place_again(account, returned, now);
        }

        // Steps 3–4: the time limits.
        self.age_out(now);

        self.first_seen_at_height
            .retain(|height, _| height.plus(FIRST_SEEN_RETENTION) >= tip.height);
        let (chain, pending) = (&self.chain, &self.pending);
        self.relay.retain(|hash, _| {
            let height = chain
                .get(*hash)
                .map(|stored| stored.height)
                .or_else(|| pending.get(*hash).map(|block| block.height));
            height.is_some_and(|height| height.plus(FIRST_SEEN_RETENTION) >= tip.height)
        });
        if new_tip {
            self.actions.push(Action::TipChanged(tip));
        }
        self.rebuild_template(now, true);
    }

    /// E6 step 1 for one account.
    pub(super) fn place_again(&mut self, account: Address, returned: Vec<Transaction>, now: u64) {
        let pool_tx = self.pool.of_sender(account);
        if returned.is_empty() && !self.waiting.has_sender(account) {
            // The common case: nothing but, at most, a pool transaction.
            let Some(pool_tx) = pool_tx else {
                return;
            };
            let gas = self
                .storage
                .tx(pool_tx)
                .and_then(|transaction| self.check_state(&transaction).ok());
            if let Some(gas) = gas {
                self.pool.set_gas(pool_tx, gas);
                return;
            }
        }
        // (transaction, offer): the pool's own is not announced again, a waiting one is
        // announced when it enters the pool, a returning one is not (one-shot propagation).
        let mut offers: Vec<(Transaction, Offer)> = Vec::new();
        if let Some(pool_tx) = pool_tx {
            let transaction = self.storage.tx(pool_tx);
            let entry = self.remove_from_pool(pool_tx);
            if let (Some(transaction), Some(entry)) = (transaction, entry) {
                offers.push((
                    transaction,
                    Offer {
                        from: None,
                        announce: false,
                        seen: entry.first_seen,
                    },
                ));
            }
        }
        for waiting in self.waiting.take_sender(account) {
            offers.push((
                waiting.transaction,
                Offer {
                    from: None,
                    announce: true,
                    seen: waiting.received,
                },
            ));
        }
        for transaction in returned {
            offers.push((
                transaction,
                Offer {
                    from: None,
                    announce: false,
                    seen: now,
                },
            ));
        }
        // Within a nonce the pool's own goes first: a tip change is no new offer, so another of
        // the sender's takes the slot only by the replacement margin, as on arrival.
        offers.sort_by_key(|(transaction, _)| {
            let body = transaction.action_body();
            let tx_id = transaction.tx_hash();
            let is_not_the_pool_tx = pool_tx != Some(tx_id);
            (
                body.nonce,
                is_not_the_pool_tx,
                core::cmp::Reverse(body.priority),
                tx_id,
            )
        });
        for (transaction, offer) in offers {
            self.place(transaction, offer, now);
        }
    }
}
