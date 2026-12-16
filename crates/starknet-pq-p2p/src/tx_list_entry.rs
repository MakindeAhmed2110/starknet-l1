//! The transaction hash commits the body. The block separately commits the signed
//! copy through the ordered public keys for both roles (working design §6.1).

use ledger_core::{
    BoundedVec, DIGEST_LEN, Decode, DecodeError, Encode, MAX_LOGICAL_KEYS, PublicKey, Reader,
    RoleLists, TxHash,
};

use crate::authorization_record::RecordSigners;
use crate::transaction::Transaction;

/// The transaction hash followed by sender keys and then guardian keys.
/// Each list starts with its own count. Each key includes its scheme tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TxListEntry {
    pub tx_hash: TxHash,
    pub keys: RoleLists<PublicKey>,
}

impl TxListEntry {
    /// The ID and two empty lists. Execution checks the required signer counts.
    pub const MIN_ENCODED_BYTES: usize = DIGEST_LEN + 2;
    const KEY_BYTES: usize = 1 + DIGEST_LEN;

    /// Each of the two lists holds at most twelve tagged 32-byte public keys.
    pub const MAX_ENCODED_BYTES: usize = Self::MIN_ENCODED_BYTES
        + 2 * BoundedVec::<PublicKey, MAX_LOGICAL_KEYS>::MAX_LEN * Self::KEY_BYTES;

    /// Bytes occupied in a block's transaction list.
    pub fn encoded_len(&self) -> usize {
        Self::MIN_ENCODED_BYTES
            + (self.keys.sender().len() + self.keys.guardian().len()) * Self::KEY_BYTES
    }

    /// Collect the keys of the signatures carried by this copy, without verifying them.
    pub fn of_transaction(transaction: &Transaction) -> Self {
        let keys = transaction
            .account_authorization()
            .as_ref()
            .map(|auth| auth.public_key().clone())
            .into();
        Self {
            tx_hash: transaction.tx_hash(),
            keys,
        }
    }

    /// An empty entry or multiple keys in one role cannot match a signed
    /// transaction in the current signer-set format.
    pub(crate) fn fits_signer_set(&self) -> bool {
        matches!(
            (self.keys.sender(), self.keys.guardian()),
            ([_], []) | ([], [_]) | ([_], [_])
        )
    }

    /// Key hashes for account execution and the authorization records.
    pub fn signers(&self) -> RecordSigners {
        RecordSigners {
            owner: self.keys.sender().iter().map(PublicKey::key_hash).collect(),
            custodian: self
                .keys
                .guardian()
                .iter()
                .map(PublicKey::key_hash)
                .collect(),
        }
    }
}

impl Encode for TxListEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_hash.encode_to(out);
        self.keys.encode_to(out);
    }
}

impl Decode for TxListEntry {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            tx_hash: TxHash::decode_from(reader)?,
            keys: RoleLists::decode_from(reader)?,
        })
    }
}

/// The hashes of `tx_list`, in its order.
pub fn listed_tx_hashes(tx_list: &[TxListEntry]) -> Vec<TxHash> {
    tx_list.iter().map(|entry| entry.tx_hash).collect()
}

#[cfg(test)]
pub(crate) mod test_support {
    use ledger_core::{BoundedVec, PublicKey, RoleLists, SignatureScheme, TxHash};
    use proptest::prelude::*;

    use crate::tx_list_entry::TxListEntry;

    pub(crate) fn keys(sender: &[u8], guardian: &[u8]) -> RoleLists<PublicKey> {
        let list = |bytes: &[u8]| {
            let keys = bytes
                .iter()
                .map(|&b| PublicKey::new(SignatureScheme::SlhBlake2s128s, &[b; 32]).unwrap())
                .collect();
            BoundedVec::new(keys).unwrap()
        };
        RoleLists::new(list(sender), list(guardian)).unwrap()
    }

    pub(crate) fn arb_entry_keys() -> impl Strategy<Value = RoleLists<PublicKey>> {
        let list = || {
            prop::collection::btree_set(any::<u8>(), 0..=3)
                .prop_map(|set| set.into_iter().collect::<Vec<_>>())
        };
        (list(), list()).prop_map(|(sender, guardian)| keys(&sender, &guardian))
    }

    pub(crate) fn entry_of_hash(tx_hash: TxHash) -> TxListEntry {
        TxListEntry {
            tx_hash,
            keys: keys(&[0xaa], &[]),
        }
    }
}

#[cfg(test)]
#[path = "tx_list_entry_test.rs"]
mod tx_list_entry_test;
