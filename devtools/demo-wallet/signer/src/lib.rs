//! The demo wallet's signer: `starknet-pq-ledger-core` compiled to WebAssembly, so the browser
//! derives a devnet's funded accounts and builds, prices, signs and decodes actions (transfers,
//! policy changes and alerts, signed by the owner's keys, by the owner's and the guardian's, or by
//! the guardian's alone, as many keys in each list as the account's rules ask) with the code the
//! node runs. For development and testing on devnets only: keys live in the browser's memory,
//! and anyone can derive a devnet's funded keys.
//!
//! Values cross to JavaScript as JSON strings, in the node API's conventions: amounts as
//! decimal strings (a `u128` does not fit a JavaScript number), hashes, addresses and byte
//! strings as `0x` and lowercase hex.
//!
//! It builds version 1 transactions with `starknet_pq_ledger_core::transaction`.

mod action;
mod decimal_amount;
#[cfg(test)]
mod funded_account_test;
mod hex_bytes;
mod invalid_policy;
mod js_api;
mod mnemonic_account;
mod policy_fields;
mod seed_key;
mod transaction_view;
mod wallet_account;

pub use action::{
    ActionError, ActionKindRequest, ActionPreview, ActionRequest, PreviewContext, SignedAction,
    SignerRole, SigningMode, TransferLine, add_signature, encode_action, preview_action, tx_body,
    unsigned_transaction,
};
pub use decimal_amount::{AmountError, parse_amount};
pub use hex_bytes::{HexError, from_hex, from_hex_capped, parse_address, parse_digest, to_hex};
pub use js_api::{
    WalletKey, block_gas_limit, check_policy, decode_transaction_json, encode_invalid_policy,
    seed_length,
};
pub use mnemonic_account::{
    AccountIndex, AccountIndexError, BIP39_SEED_BYTES, MAX_ACCOUNT_INDEX, key_of_mnemonic_account,
};
pub use policy_fields::{PolicyFieldError, policy_from_view};
pub use seed_key::{SeedKeyError, key_from_seed_hex};
pub use starknet_pq_devnet_accounts::{FUNDED_KEY_TAG, funded_seed};
pub use transaction_view::{
    KeyView, LogicalKeyView, PolicyView, SignerView, TransactionView, TransferView, TripletView,
    policy_view, view_transaction,
};
pub use wallet_account::WalletAccount;
