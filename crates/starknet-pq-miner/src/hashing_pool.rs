//! The hashing threads of a miner that is given its work: operating system threads that each
//! run a [`HashingThread`] on extra nonces of its own, all on the work the pool was last
//! given, and send every proof they find to one receiver.
//!
//! A pool starts idle. [`HashingPool::set_work`] gives all threads the same work, or none; a
//! thread takes it up after the batch it is hashing. The threads end when the pool is dropped;
//! a thread that waits for room for its proof ends once it has sent it. A thread that hashes
//! also ends, after its batch, when the receiver of the proofs is dropped.

use core::num::{NonZeroU16, NonZeroU32};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::{io, thread};

use starknet_pq_pow::aux_pow::AuxPow;
use tokio::sync::mpsc::{Receiver, Sender, channel};

use crate::hashing_thread::{AuxWork, ExtraNonceRun, HashingThread, StepOutcome};

/// Proofs that wait for the receiver before a thread that found another waits too. A proof is
/// never dropped: a thread whose proof has no room stops hashing until there is room.
pub const FOUND_PROOFS_CAPACITY: usize = 16;

/// What a pool hashes with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashingPoolConfig {
    /// How many threads hash.
    pub num_threads: NonZeroU16,
    /// Where the extra nonces of this process start ([`ExtraNonceRun::split`]): a random
    /// draw, one per process.
    pub process_start: u64,
    /// Header nonces a thread hashes before it looks for other work.
    pub batch_size: NonZeroU32,
}

/// A proof a thread found, with the work it is a proof for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundProof {
    pub work: AuxWork,
    pub aux_pow: AuxPow,
}

/// Counters a pool keeps.
#[derive(Debug, Default)]
pub struct HashingStats {
    /// PoW hashes computed, by all threads.
    pub hashes: AtomicU64,
}

/// What the pool and its threads share.
#[derive(Debug)]
struct WorkBoard {
    posted: Mutex<PostedWork>,
    /// Signalled when `posted` changes.
    changed: Condvar,
}

impl WorkBoard {
    /// The posted work. A thread that panicked held no half-written value: every write under
    /// the lock is one assignment, so a poisoned lock is read as it is.
    fn lock(&self) -> MutexGuard<'_, PostedWork> {
        self.posted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
struct PostedWork {
    /// `None`: the threads are idle.
    work: Option<AuxWork>,
    /// Set when the pool is dropped: the threads end.
    is_closed: bool,
}

/// The handle of the threads (see the module documentation). Dropping it ends them.
#[derive(Debug)]
pub struct HashingPool {
    board: Arc<WorkBoard>,
}

impl HashingPool {
    /// Starts the threads of `config`, idle, and gives the receiver of their proofs. Every
    /// thread adds the hashes it computes to `stats`.
    ///
    /// # Errors
    ///
    /// The operating system refused a thread. The threads started before it end.
    pub fn spawn(
        config: HashingPoolConfig,
        stats: &Arc<HashingStats>,
    ) -> io::Result<(Self, Receiver<FoundProof>)> {
        let board = Arc::new(WorkBoard {
            posted: Mutex::new(PostedWork {
                work: None,
                is_closed: false,
            }),
            changed: Condvar::new(),
        });
        // Built before the first thread starts: when a later thread is refused, dropping the
        // pool ends the threads already running.
        let pool = Self {
            board: Arc::clone(&board),
        };
        let (found_tx, found_rx) = channel(FOUND_PROOFS_CAPACITY);
        let extra_nonce_runs = ExtraNonceRun::split(config.process_start, config.num_threads);
        for (thread_index, extra_nonces) in extra_nonce_runs.into_iter().enumerate() {
            let board = Arc::clone(&board);
            let found_tx = found_tx.clone();
            let stats = Arc::clone(stats);
            thread::Builder::new()
                .name(format!("hashing-{thread_index}"))
                .spawn(move || {
                    hash_posted_work(&board, extra_nonces, config.batch_size, &found_tx, &stats);
                })?;
        }
        Ok((pool, found_rx))
    }

    /// Gives every thread `work`, or with `None` leaves them idle. A thread takes it up after
    /// the batch it is hashing, so a proof for earlier work can still arrive after this call.
    pub fn set_work(&self, work: Option<AuxWork>) {
        self.board.lock().work = work;
        self.board.changed.notify_all();
    }
}

impl Drop for HashingPool {
    fn drop(&mut self) {
        self.board.lock().is_closed = true;
        self.board.changed.notify_all();
    }
}

/// One thread of a pool: hashes the work posted on `board` a batch at a time and sends each
/// proof to `found`, until the pool is dropped, or the receiver of `found` is while the
/// thread hashes.
fn hash_posted_work(
    board: &WorkBoard,
    extra_nonces: ExtraNonceRun,
    batch_size: NonZeroU32,
    found: &Sender<FoundProof>,
    stats: &HashingStats,
) {
    let mut hashing_thread: Option<HashingThread> = None;
    // Work no job can commit to: the thread waits for other work.
    let mut work_without_job: Option<AuxWork> = None;
    loop {
        let work = {
            let mut posted = board.lock();
            loop {
                if posted.is_closed {
                    return;
                }
                match posted.work {
                    Some(work) if Some(work) != work_without_job => break work,
                    _ => {
                        posted = board
                            .changed
                            .wait(posted)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                }
            }
        };
        work_without_job = None;
        if found.is_closed() {
            // Nobody takes the proofs any more.
            return;
        }
        let hashing_thread = match &mut hashing_thread {
            Some(hashing_thread) => {
                hashing_thread.set_work(work);
                hashing_thread
            }
            None => hashing_thread.insert(HashingThread::new(work, extra_nonces, batch_size)),
        };
        let step = hashing_thread.step();
        // A counter for the status line and the metrics: it wraps.
        stats.hashes.fetch_add(step.num_hashes, Ordering::Relaxed);
        match step.outcome {
            StepOutcome::Found(aux_pow) => {
                if found.blocking_send(FoundProof { work, aux_pow }).is_err() {
                    return;
                }
            }
            StepOutcome::NoJob => work_without_job = Some(work),
            StepOutcome::NothingFound | StepOutcome::ExtraNonceSpent => {}
        }
    }
}

#[cfg(test)]
#[path = "hashing_pool_test.rs"]
mod hashing_pool_test;
