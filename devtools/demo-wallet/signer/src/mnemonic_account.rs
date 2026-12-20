//! The signing key of an account that comes from a mnemonic, by the convention of
//! `docs/WALLET_KEY_DERIVATION.md`, so that every wallet given one mnemonic shows the same
//! accounts. This is the convention's reference implementation, on `starknet-pq-ledger-core`'s key
//! generation; the document's test vectors are checked against it.
//!
//! ```text
//! S    = BIP-39 seed of (mnemonic, passphrase), 64 bytes
//! K    = key of the SLIP-0021 node m/<label> of S
//!        label = "Starknet L1 account:" || <scheme name> || ":" || decimal(account_index)
//! seed = HMAC-SHA512(K, "<scheme name> keygen")[0..48]
//! ```
//!
//! The path is one label, so the node is a child of the master node: a device that gives an
//! application the key of such a child and nothing else of the tree can follow it.
//!
//! It starts from `S`: turning a mnemonic into its seed is BIP-39's, with that standard's own
//! test vectors. `K` and the keygen seed are wiped when they are dropped. The HMAC states
//! between them are not, which is enough for a tool that holds devnet keys only.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha512;
use starknet_pq_ledger_core::{SignatureScheme, SigningKey};
use zeroize::Zeroizing;

/// Bytes of a BIP-39 seed.
pub const BIP39_SEED_BYTES: usize = 64;
/// The largest account index, inclusive: `2^31 - 1`, as a BIP-32 index that is not hardened.
pub const MAX_ACCOUNT_INDEX: u32 = 0x7fff_ffff;

/// What every account's SLIP-0021 label starts with.
const ACCOUNT_LABEL_PREFIX: &[u8] = b"Starknet L1 account:";
/// What stands between the scheme's name and the account index in an account's label. No
/// scheme's name holds it and no index does, so a label reads one way. It is not a slash, which
/// SLIP-0021 writes between the labels of a path: the label is one, not a path of three.
const ACCOUNT_LABEL_SEPARATOR: u8 = b':';
/// What follows the scheme's name in the message that gives the keygen seed.
const KEYGEN_SUFFIX: &[u8] = b" keygen";
/// Key of SLIP-0021's master node.
const SLIP21_MASTER_KEY: &[u8] = b"Symmetric key seed";
/// Bytes of an HMAC-SHA512 output, which is a SLIP-0021 node.
const NODE_BYTES: usize = 64;
/// Bytes of a SLIP-0021 node's key, the second half of the node.
const NODE_KEY_BYTES: usize = 32;

/// The index of an account under one mnemonic and one scheme: at most [`MAX_ACCOUNT_INDEX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountIndex(u32);

impl AccountIndex {
    /// The account index `index`.
    ///
    /// # Errors
    ///
    /// [`AccountIndexError`] if `index` is above [`MAX_ACCOUNT_INDEX`].
    pub const fn new(index: u32) -> Result<Self, AccountIndexError> {
        if index > MAX_ACCOUNT_INDEX {
            return Err(AccountIndexError { found: index });
        }
        Ok(Self(index))
    }

    /// The index as a number.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// An account index above [`MAX_ACCOUNT_INDEX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountIndexError {
    /// The index that was refused.
    pub found: u32,
}

impl fmt::Display for AccountIndexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "an account index is at most {MAX_ACCOUNT_INDEX}, and this one is {}",
            self.found
        )
    }
}

impl std::error::Error for AccountIndexError {}

/// HMAC-SHA512 under `key` of the concatenation of `message_parts`.
fn hmac_sha512(key: &[u8], message_parts: &[&[u8]]) -> Zeroizing<[u8; NODE_BYTES]> {
    let mut mac =
        Hmac::<Sha512>::new_from_slice(key).expect("HMAC takes a key of any length (RFC 2104)");
    for message_part in message_parts {
        mac.update(message_part);
    }
    Zeroizing::new(mac.finalize().into_bytes().into())
}

/// The key of the SLIP-0021 node of `master_secret` at the path `labels`, outermost first: the
/// master node is `HMAC-SHA512("Symmetric key seed", master_secret)`, a child is
/// `HMAC-SHA512(parent[0..32], 0x00 || label)`, and a node's key is its last 32 bytes.
fn slip21_node_key(master_secret: &[u8], labels: &[&[u8]]) -> Zeroizing<[u8; NODE_KEY_BYTES]> {
    let mut node = hmac_sha512(SLIP21_MASTER_KEY, &[master_secret]);
    for label in labels {
        node = hmac_sha512(&node[..NODE_KEY_BYTES], &[&[0x00], label]);
    }
    let mut node_key = Zeroizing::new([0u8; NODE_KEY_BYTES]);
    node_key.copy_from_slice(&node[NODE_KEY_BYTES..]);
    node_key
}

/// The SLIP-0021 label of account `account_index` under `scheme`: the prefix, the scheme's name,
/// the separator, then the index in decimal ASCII with no leading zero, so index 0 is `"0"`.
/// Every byte of it is printable ASCII. It does not hold the `0x00` that SLIP-0021 puts before
/// a label.
fn account_label(scheme: SignatureScheme, account_index: AccountIndex) -> Vec<u8> {
    [
        ACCOUNT_LABEL_PREFIX,
        scheme.name().as_bytes(),
        &[ACCOUNT_LABEL_SEPARATOR],
        account_index.get().to_string().as_bytes(),
    ]
    .concat()
}

/// `K` of the module's formula: the key of the node of account `account_index` under `scheme`,
/// a child of the master node.
fn account_node_key(
    bip39_seed: &[u8; BIP39_SEED_BYTES],
    scheme: SignatureScheme,
    account_index: AccountIndex,
) -> Zeroizing<[u8; NODE_KEY_BYTES]> {
    slip21_node_key(bip39_seed, &[&account_label(scheme, account_index)])
}

/// The HMAC-SHA512 output whose first `scheme.seed_bytes()` bytes are the keygen seed of the
/// account whose node key is `account_node_key`.
fn keygen_seed_source(
    account_node_key: &[u8; NODE_KEY_BYTES],
    scheme: SignatureScheme,
) -> Zeroizing<[u8; NODE_BYTES]> {
    hmac_sha512(account_node_key, &[scheme.name().as_bytes(), KEYGEN_SUFFIX])
}

// The keygen seed is the start of one HMAC-SHA512 output, so every scheme's seed must fit in
// one. A scheme with a longer seed stops the build here, until the convention says how its seed
// is made.
const _: () = {
    let mut scheme_position = 0;
    while scheme_position < SignatureScheme::ALL.len() {
        assert!(SignatureScheme::ALL[scheme_position].seed_bytes() <= NODE_BYTES);
        scheme_position += 1;
    }
};

/// The signing key of account `account_index` of `scheme` under the mnemonic whose BIP-39 seed
/// is `bip39_seed`. The same inputs give the same key on every network: no network is in the
/// derivation.
pub fn key_of_mnemonic_account(
    bip39_seed: &[u8; BIP39_SEED_BYTES],
    scheme: SignatureScheme,
    account_index: AccountIndex,
) -> SigningKey {
    let account_node_key = account_node_key(bip39_seed, scheme, account_index);
    let keygen_seed_source = keygen_seed_source(&account_node_key, scheme);
    SigningKey::from_seed(scheme, &keygen_seed_source[..scheme.seed_bytes()])
        .expect("the seed given is scheme.seed_bytes() long, which is all from_seed asks")
}

#[cfg(test)]
#[path = "mnemonic_account_test.rs"]
mod mnemonic_account_test;
