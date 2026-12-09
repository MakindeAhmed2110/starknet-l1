//! One entry of a block's transaction list: a transaction's ID with the hashes of the keys
//! whose signatures the block's copy of it carries (design §6.1, "Which signed copy a block
//! holds").
//!
//! An ID is the hash of a body alone, and one body can be signed by several keys, so the ID
//! does not say which copy a block holds. The block's commitment is over the entries
//! ([`crate::merkle::tx_list_root`]), so it names the keys of each copy as well.

use ledger_core::{DIGEST_LEN, Decode, DecodeError, Encode, KeyHash, Reader, TxHash};

use crate::authorization_record::RecordSigners;
use crate::transaction::Transaction;

/// A transaction of a block's list: its ID, the hash of the owner's key that signed it, and
/// the hash of the guardian's key when the guardian co-signed.
///
/// Encoded as the ID, the owner's key hash, then one presence byte (0 or 1; no other decodes)
/// followed, when it is 1, by the guardian's key hash: [`Self::MIN_ENCODED_BYTES`] or
/// [`Self::MAX_ENCODED_BYTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TxListEntry {
    pub tx_id: TxHash,
    /// The hash of the key of the owner's signature.
    pub owner: KeyHash,
    /// The hash of the key of the guardian's signature; `None` for a copy the guardian did not
    /// co-sign.
    pub custodian: Option<KeyHash>,
}

impl TxListEntry {
    /// Encoded size of an entry without the guardian's key hash, in bytes.
    pub const MIN_ENCODED_BYTES: usize = 2 * DIGEST_LEN + 1;
    /// Encoded size of an entry with the guardian's key hash, in bytes.
    pub const MAX_ENCODED_BYTES: usize = Self::MIN_ENCODED_BYTES + DIGEST_LEN;

    /// The entry of `transaction` as signed: the keys of the signatures it carries, which this
    /// does not verify.
    pub fn of_transaction(transaction: &Transaction) -> Self {
        let authorization = transaction.account_authorization();
        Self {
            tx_id: transaction.tx_hash(),
            owner: authorization.owner.public_key().key_hash(),
            custodian: authorization
                .custody
                .as_ref()
                .map(|custody| custody.public_key().key_hash()),
        }
    }

    /// The entry of the transaction `tx_id` signed by `signers`, or `None` where they are not
    /// one owner key and at most one guardian key, as no transaction's signatures are.
    pub fn of_signers(tx_id: TxHash, signers: &RecordSigners) -> Option<Self> {
        let [owner] = signers.owner.as_slice() else {
            return None;
        };
        let custodian = match signers.custodian.as_slice() {
            [] => None,
            [custodian] => Some(*custodian),
            _ => return None,
        };
        Some(Self {
            tx_id,
            owner: *owner,
            custodian,
        })
    }

    /// The entry's keys as execution and the records take them.
    pub fn signers(&self) -> RecordSigners {
        RecordSigners {
            owner: vec![self.owner],
            custodian: self.custodian.into_iter().collect(),
        }
    }
}

impl Encode for TxListEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_id.encode_to(out);
        self.owner.encode_to(out);
        out.push(u8::from(self.custodian.is_some()));
        if let Some(custodian) = &self.custodian {
            custodian.encode_to(out);
        }
    }
}

impl Decode for TxListEntry {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let tx_id = TxHash::decode_from(reader)?;
        let owner = KeyHash::decode_from(reader)?;
        let custodian = if reader.read_bool("TxListEntry.custodian")? {
            Some(KeyHash::decode_from(reader)?)
        } else {
            None
        };
        Ok(Self {
            tx_id,
            owner,
            custodian,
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

    use super::TxListEntry;

    /// The entry of `tx_id` signed by the owner's key with hash `[0xaa; 32]` alone: for a test
    /// of a transaction it does not build.
    pub fn entry_of_id(tx_id: TxHash) -> TxListEntry {
        TxListEntry {
            tx_id,
            owner: KeyHash(Digest([0xaa; 32])),
            custodian: None,
        }
    }
}

#[cfg(test)]
#[path = "tx_list_entry_test.rs"]
mod tx_list_entry_test;
