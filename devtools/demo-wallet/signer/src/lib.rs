//! The demo wallet's signer: `ledger_core` compiled to WebAssembly, so the browser derives a
//! devnet's funded accounts and builds, prices, signs and decodes actions (transfers, config
//! changes and alerts, signed by the owner, by the owner and the guardian, or by the guardian
//! alone) with the code the node runs. For development and testing on devnets only: keys live
//! in the browser's memory, and anyone can derive a devnet's funded keys.
//!
//! Values cross to JavaScript as JSON strings, in the node API's conventions: amounts as
//! decimal strings (a `u128` does not fit a JavaScript number), hashes, addresses and byte
//! strings as `0x` and lowercase hex.
//!
//! It builds version 1 transactions with `ledger_core::transaction_kinds`.

mod action;
mod decimal_amount;
mod definition_fields;
mod funded_account;
mod hex_bytes;
mod js_api;
mod mnemonic_account;
mod seed_key;
mod transaction_view;
mod wallet_account;

pub use action::{
    ActionError, ActionKindRequest, ActionPreview, ActionRequest, PreviewContext, SignedAction,
    SignerSetName, TransferLine, action_body, preview_action, sign_action,
};
pub use decimal_amount::{AmountError, parse_amount};
pub use definition_fields::{DefinitionFieldError, change_from_view, definition_from_view};
pub use funded_account::{FUNDED_KEY_TAG, funded_seed};
pub use hex_bytes::{HexError, from_hex, from_hex_capped, parse_address, parse_digest, to_hex};
pub use js_api::{WalletKey, block_gas_limit, decode_transaction_json, seed_length};
pub use mnemonic_account::{
    AccountIndex, AccountIndexError, BIP39_SEED_BYTES, MAX_ACCOUNT_INDEX, key_of_mnemonic_account,
};
pub use seed_key::{SeedKeyError, key_from_seed_hex};
pub use transaction_view::{
    ChangeView, DefinitionView, GuardianChange, RecoveryChange, SignerView, TransactionView,
    TransferView, change_view, definition_view, view_transaction,
};
pub use wallet_account::WalletAccount;
