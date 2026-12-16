//! One signature for a proof to cover: the transaction it signs, and the key with its signature.

use ledger_core::{Authorization, Decode, DecodeError, Encode, Reader, Transaction, TxHash};
use starknet_pq_authorization_proof::AuthorizationEntry;

/// A signature on a transaction, as a prover takes it: the transaction's hash, which the
/// signature signs, and the key with its signature. Whose key it is, and whether it may sign
/// for the transaction's account, is not the prover's to say: the proof states that this key
/// signed this transaction ([`Self::entry`]), and a node compares the key's hash with the
/// account's definition in its state (design §8.3).
///
/// Encoded as the transaction hash, then the authorization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxSignature {
    pub tx_hash: TxHash,
    pub authorization: Authorization,
}

impl TxSignature {
    /// The signature of `transaction` when it carries exactly one, the owner's alone or the
    /// guardian's alone (`Transaction::sole_signature`), on the transaction's hash. `None` for
    /// a transaction both sign: it has two signatures, each a [`TxSignature`] of its own.
    pub fn of_transaction(transaction: &Transaction) -> Option<Self> {
        Some(Self {
            tx_hash: transaction.tx_hash(),
            authorization: transaction.sole_signature()?.clone(),
        })
    }

    /// What a proof states of this signature: the transaction hash with the hash of the key.
    pub fn entry(&self) -> AuthorizationEntry {
        AuthorizationEntry {
            tx_hash: self.tx_hash,
            key_hash: self.authorization.public_key().key_hash(),
        }
    }
}

impl Encode for TxSignature {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_hash.encode_to(out);
        self.authorization.encode_to(out);
    }
}

impl Decode for TxSignature {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            tx_hash: TxHash::decode_from(reader)?,
            authorization: Authorization::decode_from(reader)?,
        })
    }
}

#[cfg(test)]
#[path = "tx_signature_test.rs"]
mod tx_signature_test;
