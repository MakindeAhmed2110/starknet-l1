//! The hash `H` as the peer protocol uses it, and the hash-sized identifiers.
//!
//! The hash, its digest and the identifiers of accounts, transactions and blocks are the
//! ledger crate's, so that every party computes the same values. The hash function is
//! BLAKE2s-256 today; everything here hashes through the ledger crate's `LedgerHasher`,
//! `hash_encoded` and `hash_pair`, so the choice is the ledger crate's alone.

use starknet_pq_ledger_core::impl_digest_newtype;
pub use starknet_pq_ledger_core::{
    Address, BlockHash, DIGEST_BYTES, Digest, DomainTag, MAX_DOMAIN_TAG_BYTES, TxHash,
};

/// `H` over a transaction's authorization bytes. With the transaction hash, it keys the
/// invalid-signature verdicts.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct AuthorizationDigest(pub Digest);

impl_digest_newtype!(AuthorizationDigest);

#[cfg(test)]
#[path = "hash_test.rs"]
mod hash_test;
