//! Account records: what the state holds for an address.

use crate::transaction::{Amount, Nonce};

/// The balance and nonce of one account. The policy and watcher history have their own rows.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct AccountRecord {
    /// The STRK the account holds and can spend, in base units.
    pub balance: Amount,
    /// The nonce the account's next transaction must carry.
    pub nonce: Nonce,
}

#[cfg(test)]
#[path = "account_test.rs"]
mod account_test;
