//! Deterministic fake data for tests, simulations and demos: fake accounts, signed fake
//! transactions with the account records that fund them, and the seeded byte stream behind them.
//!
//! Everything here is deterministic from a seed, so a failing test reproduces exactly. Signatures
//! are real SLH-DSA or SLH-BLAKE2s signatures by fake keys.
//! The randomness is not secret, so nothing here is fit for production keys.

mod fake_account;
mod proof_vector;
mod rng;
mod tx_generator;

pub use fake_account::FakeAccount;
pub use proof_vector::proof_vector_inputs;
pub use rng::FakeRng;
pub use tx_generator::{
    FAKE_NETWORK, FakeAction, FakeTxGenerator, MAX_FAKE_PRICE, MAX_FAKE_PRIORITY, MIN_FAKE_PRICE,
    funded_action_record, funded_guarded_action_record,
};
