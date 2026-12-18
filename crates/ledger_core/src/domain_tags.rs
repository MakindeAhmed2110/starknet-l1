//! The domain tags of the protocol's hashes, in one place, so that a compile-time check sees
//! them all: no two are equal. The hash writes a tag's length before its bytes (see `hash`), so
//! two distinct tags never give one preimage prefix, and a hash under one tag is never a hash
//! under another.
//!
//! The list covers every tag of the ledger hash that a node, a wallet or the prover computes,
//! and the seven tags of SLH-BLAKE2s, which frame their inputs the same way with the same
//! BLAKE2s. Tags that derive the keys of test and development accounts stay with the crates
//! that use them: no protocol hash is computed under them.

use crate::hash::DomainTag;
use crate::slh_blake2s::{F_TAG, H_MSG_MGF1_TAG, H_MSG_TAG, H_TAG, PRF_MSG_TAG, PRF_TAG, T_TAG};

/// Domain tag of the transaction hash, over the network's ID and then the encoded body.
pub const TX_HASH_TAG: DomainTag = DomainTag::new("SNPQ/TX/v0");
/// Domain tag of an address: addr = H(`ADDRESS_TAG`, scheme tag || public key bytes).
pub const ADDRESS_TAG: DomainTag = DomainTag::new("SNPQ/ADDRESS/v0");
/// Domain tag of the digest of a transaction's authorization bytes, which keys signature
/// verdicts.
pub const AUTHORIZATION_DIGEST_TAG: DomainTag = DomainTag::new("SNPQ/AUTHORIZATION-BYTES/v0");
/// Domain tag of the digest of a list of authorization entries (design §8.1).
pub const AUTHORIZATION_LIST_TAG: DomainTag = DomainTag::new("SNPQ/AUTHORIZATION-LIST/v0");
/// Domain tag of the block hash.
pub const BLOCK_HASH_TAG: DomainTag = DomainTag::new("SNPQ/BLOCK/v0");
/// Domain tag of the digest of a network's config, which its genesis header carries in place
/// of a reward address (design §6.6).
pub const GENESIS_CONFIG_TAG: DomainTag = DomainTag::new("SNPQ/GENESIS-CONFIG/v0");
/// Domain tag of a leaf of the transaction list: `H(tag, tx_hash || signer_keys_hash)`.
pub const TX_LIST_LEAF_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/LEAF/v0");
/// Domain tag of an inner node of the transaction list: `H(tag, left || right)`.
pub const TX_LIST_NODE_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/NODE/v0");
/// Domain tag of the root of an empty transaction list: `H(tag)`.
pub const TX_LIST_EMPTY_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/EMPTY/v0");
/// Domain tag of the hash of a transaction's signers: both counted lists, in sender then
/// guardian order.
pub const SIGNERS_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/SIGNERS/v0");
/// Domain tag of a leaf of the release commitment: `H(tag, outcome)`.
pub const RELEASE_LEAF_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/LEAF/v0");
/// Domain tag of an inner node of the release commitment: `H(tag, left || right)`.
pub const RELEASE_NODE_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/NODE/v0");
/// Domain tag of the release commitment of a block with no final releases: `H(tag)`.
pub const RELEASE_EMPTY_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/EMPTY/v0");

/// Every tag the module doc names. A new tag of a protocol hash is defined above and added
/// here, and the check below then refuses it if it repeats one.
const PROTOCOL_TAGS: [DomainTag; 20] = [
    TX_HASH_TAG,
    ADDRESS_TAG,
    AUTHORIZATION_DIGEST_TAG,
    AUTHORIZATION_LIST_TAG,
    BLOCK_HASH_TAG,
    GENESIS_CONFIG_TAG,
    TX_LIST_LEAF_TAG,
    TX_LIST_NODE_TAG,
    TX_LIST_EMPTY_TAG,
    SIGNERS_TAG,
    RELEASE_LEAF_TAG,
    RELEASE_NODE_TAG,
    RELEASE_EMPTY_TAG,
    F_TAG,
    H_TAG,
    T_TAG,
    PRF_TAG,
    PRF_MSG_TAG,
    H_MSG_TAG,
    H_MSG_MGF1_TAG,
];

const _: () = {
    let mut first = 0;
    while first < PROTOCOL_TAGS.len() {
        let mut second = first + 1;
        while second < PROTOCOL_TAGS.len() {
            assert!(
                !same_text(
                    PROTOCOL_TAGS[first].as_str(),
                    PROTOCOL_TAGS[second].as_str()
                ),
                "two protocol hashes share a domain tag"
            );
            second += 1;
        }
        first += 1;
    }
};

/// Whether `left` and `right` are the same text, byte for byte. `==` on `str` is not usable in a
/// `const` context.
const fn same_text(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

#[cfg(test)]
#[path = "domain_tags_test.rs"]
mod domain_tags_test;
