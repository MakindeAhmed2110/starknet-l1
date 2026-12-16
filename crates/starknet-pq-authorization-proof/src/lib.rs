//! Authorization proofs as the peer protocol fixes them (design §8): the tag that names a
//! proof's format, the most bytes a proof takes, the entries a proof is of with the digest of
//! a list of them, the output of a proof, how many entries lie between two checkpoints, and
//! the [`ProofVerifier`] a node is given to check a proof.
//!
//! This crate does not know how a proof is made or checked: the prover workspace makes proofs,
//! and `starknet-pq-proof-verifier` checks them. It is apart from the peer protocol so that
//! those can depend on these values without building the protocol.

mod authorization_proof;
mod proof_verifier;

pub use authorization_proof::{
    AUTHORIZATION_ENTRY_BYTES, AUTHORIZATION_LIST_TAG, AuthorizationEntry, CHECKPOINT_CAPACITY,
    CHECKPOINT_ENTRIES, MAX_AUTHORIZATION_PROOF_BYTES, ProofBytes, ProofBytesError, ProofOutput,
    STANDARD_PROOF_FORMAT, authorization_list_hash,
};
pub use proof_verifier::ProofVerifier;
