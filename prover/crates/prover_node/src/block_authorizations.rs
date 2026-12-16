//! What a prover takes of one block (design §8.2, §8.3): the record of each transaction and
//! the signatures a proof covers. A transaction is covered only when every signature it
//! carries is of [`PROVEN_SCHEME`]; one with a signature of another scheme the network accepts
//! is not covered, and nodes fetch it whole.

use circuit_proofs::TxSignature;
use starknet_pq_p2p::authorization_record::{AuthorizationRecord, SignerKeys, record_of};
use starknet_pq_p2p::transaction::Transaction;

use crate::chain_prover::PROVEN_SCHEME;

/// The records and the covered signatures of one block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlockAuthorizations {
    /// One per transaction, in block order.
    pub(crate) records: Vec<AuthorizationRecord>,
    /// The signatures of the covered transactions, in block order, and within a transaction
    /// the owner's, then the custodian's: the order of the entries (design §8.3).
    pub(crate) signatures: Vec<TxSignature>,
}

/// The records and covered signatures of a block whose transactions are `transactions` and
/// whose keys that signed each are `block_signer_keys`, as the node found them when it
/// executed the block, one per transaction: the caller checks that, and a mismatch panics here.
pub(crate) fn block_authorizations(
    transactions: &[Transaction],
    block_signer_keys: &[SignerKeys],
) -> BlockAuthorizations {
    assert_eq!(
        transactions.len(),
        block_signer_keys.len(),
        "the caller checks the signer keys are one per transaction"
    );
    let records: Vec<AuthorizationRecord> = transactions
        .iter()
        .zip(block_signer_keys)
        .map(|(transaction, &signer_keys)| {
            record_of(transaction, signer_keys, |scheme| scheme == PROVEN_SCHEME)
        })
        .collect();
    let signatures = transactions
        .iter()
        .zip(&records)
        .filter(|(_, record)| **record != AuthorizationRecord::NotCovered)
        .flat_map(|(transaction, _)| {
            let Transaction::Action { authorization, .. } = transaction;
            let tx_hash = transaction.tx_hash();
            authorization.iter().map(move |signature| TxSignature {
                tx_hash,
                authorization: signature.clone(),
            })
        })
        .collect();
    BlockAuthorizations {
        records,
        signatures,
    }
}

#[cfg(test)]
#[path = "block_authorizations_test.rs"]
mod block_authorizations_test;
