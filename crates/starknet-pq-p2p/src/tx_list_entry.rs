//! One entry of a block's transaction list: a transaction's ID with the hashes of the keys
//! whose signatures the block's copy of it carries (design §6.1, "Which signed copy a block
//! holds").
//!
//! An ID is the hash of a body alone, and one body can be signed by several keys, so the ID
//! does not say which copy a block holds. The block's commitment is over the entries
//! ([`crate::merkle::tx_list_root`]), so it names the keys of each copy as well.

use ledger_core::{
    AccountAuthorization, DIGEST_LEN, Decode, DecodeError, Encode, KeyHash, Reader, SignerSet,
    TxHash,
};

use crate::authorization_record::RecordSigners;
use crate::transaction::Transaction;

/// A transaction of a block's list: its ID, and the hashes of the keys whose signatures the
/// block's copy carries.
///
/// Encoded as the ID, then the keys ([`EntryKeys`]): [`Self::MIN_ENCODED_BYTES`] or
/// [`Self::MAX_ENCODED_BYTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TxListEntry {
    pub tx_id: TxHash,
    pub keys: EntryKeys,
}

/// The hashes of the keys whose signatures a copy carries, in the form of its signer set
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, part 1): one key per role that signs.
///
/// Encoded as the signer set's byte ([`SignerSet`]), then the owner's key hash when the set has
/// the owner's, then the guardian's when it has the guardian's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKeys {
    /// The owner's key alone.
    Owner(KeyHash),
    /// The owner's key, and the guardian's beside it.
    Both { owner: KeyHash, custodian: KeyHash },
    /// The guardian's key alone: a recovery.
    Guardian(KeyHash),
}

impl EntryKeys {
    /// The signer set whose keys these are.
    pub const fn signer_set(&self) -> SignerSet {
        match self {
            Self::Owner(_) => SignerSet::Owner,
            Self::Both { .. } => SignerSet::Both,
            Self::Guardian(_) => SignerSet::Guardian,
        }
    }

    /// The hash of the owner's key; `None` for the guardian's alone.
    pub const fn owner(&self) -> Option<KeyHash> {
        match self {
            Self::Owner(owner) | Self::Both { owner, .. } => Some(*owner),
            Self::Guardian(_) => None,
        }
    }

    /// The hash of the guardian's key; `None` for the owner's alone.
    pub const fn custodian(&self) -> Option<KeyHash> {
        match self {
            Self::Both { custodian, .. } | Self::Guardian(custodian) => Some(*custodian),
            Self::Owner(_) => None,
        }
    }
}

impl TxListEntry {
    /// Encoded size of an entry with one key hash, in bytes.
    pub const MIN_ENCODED_BYTES: usize = 2 * DIGEST_LEN + 1;
    /// Encoded size of an entry with both key hashes, in bytes.
    pub const MAX_ENCODED_BYTES: usize = Self::MIN_ENCODED_BYTES + DIGEST_LEN;

    /// The entry of `transaction` as signed: the keys of the signatures it carries, which this
    /// does not verify.
    pub fn of_transaction(transaction: &Transaction) -> Self {
        let key_hash =
            |authorization: &ledger_core::Authorization| authorization.public_key().key_hash();
        let keys = match transaction.account_authorization() {
            AccountAuthorization::Owner(owner) => EntryKeys::Owner(key_hash(owner)),
            AccountAuthorization::Both { owner, custody } => EntryKeys::Both {
                owner: key_hash(owner),
                custodian: key_hash(custody),
            },
            AccountAuthorization::Guardian(custody) => EntryKeys::Guardian(key_hash(custody)),
        };
        Self {
            tx_id: transaction.tx_hash(),
            keys,
        }
    }

    /// The entry of the transaction `tx_id` signed by `signers`, or `None` where they are not
    /// at most one key of each role and at least one key, as no transaction's signatures are.
    pub fn of_signers(tx_id: TxHash, signers: &RecordSigners) -> Option<Self> {
        let keys = match (signers.owner.as_slice(), signers.custodian.as_slice()) {
            ([owner], []) => EntryKeys::Owner(*owner),
            ([owner], [custodian]) => EntryKeys::Both {
                owner: *owner,
                custodian: *custodian,
            },
            ([], [custodian]) => EntryKeys::Guardian(*custodian),
            _ => return None,
        };
        Some(Self { tx_id, keys })
    }

    /// The entry's keys as execution and the records take them.
    pub fn signers(&self) -> RecordSigners {
        RecordSigners {
            owner: self.keys.owner().into_iter().collect(),
            custodian: self.keys.custodian().into_iter().collect(),
        }
    }
}

impl Encode for EntryKeys {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.signer_set().encode_to(out);
        for key_hash in self.owner().iter().chain(&self.custodian()) {
            key_hash.encode_to(out);
        }
    }
}

impl Decode for EntryKeys {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match SignerSet::decode_from(reader)? {
            SignerSet::Owner => Self::Owner(KeyHash::decode_from(reader)?),
            SignerSet::Both => Self::Both {
                owner: KeyHash::decode_from(reader)?,
                custodian: KeyHash::decode_from(reader)?,
            },
            SignerSet::Guardian => Self::Guardian(KeyHash::decode_from(reader)?),
        })
    }
}

impl Encode for TxListEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_id.encode_to(out);
        self.keys.encode_to(out);
    }
}

impl Decode for TxListEntry {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            tx_id: TxHash::decode_from(reader)?,
            keys: EntryKeys::decode_from(reader)?,
        })
    }
}

/// The IDs of `tx_list`, in its order.
pub fn listed_tx_ids(tx_list: &[TxListEntry]) -> Vec<TxHash> {
    tx_list.iter().map(|entry| entry.tx_id).collect()
}

#[cfg(test)]
pub(crate) mod test_support {
    use ledger_core::{Digest, KeyHash, TxHash};
    use proptest::prelude::*;

    use super::{EntryKeys, TxListEntry};

    /// The keys of a copy of any form, with any key hashes.
    pub fn arb_entry_keys() -> impl Strategy<Value = EntryKeys> {
        let key_hash = || any::<[u8; 32]>().prop_map(|bytes| KeyHash(Digest(bytes)));
        prop_oneof![
            key_hash().prop_map(EntryKeys::Owner),
            (key_hash(), key_hash())
                .prop_map(|(owner, custodian)| EntryKeys::Both { owner, custodian }),
            key_hash().prop_map(EntryKeys::Guardian),
        ]
    }

    /// The entry of `tx_id` signed by the owner's key with hash `[0xaa; 32]` alone: for a test
    /// of a transaction it does not build.
    pub fn entry_of_id(tx_id: TxHash) -> TxListEntry {
        TxListEntry {
            tx_id,
            keys: EntryKeys::Owner(KeyHash(Digest([0xaa; 32]))),
        }
    }
}

#[cfg(test)]
#[path = "tx_list_entry_test.rs"]
mod tx_list_entry_test;
