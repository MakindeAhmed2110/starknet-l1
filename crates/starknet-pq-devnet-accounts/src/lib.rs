//! The accounts a devnet funds at genesis: the key seed of each, which anyone can derive from
//! the network ID and the account's index, and the policy it starts with.
//!
//! The devnet node builds its genesis from them, and the demo wallet's signer, compiled to
//! WebAssembly, derives the same keys in a browser, so this crate depends on
//! `starknet-pq-ledger-core` alone. The seeds are public: nothing here is fit for an account of
//! value.

mod funded_account;

pub use funded_account::{
    FUNDED_KEY_TAG, RECOVERED_ACCOUNT_INDEX, devnet_seed, funded_policy, funded_seed,
    has_long_delay,
};
