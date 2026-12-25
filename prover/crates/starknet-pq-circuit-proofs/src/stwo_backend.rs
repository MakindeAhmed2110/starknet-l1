//! The steps every circuit in this crate shares: padding a finalized circuit to its tree's target
//! sizes and building its prover, which commits to the circuit once (every proof of it opens the
//! commitment), proving it, folding two proofs in the multiverifier, and reading a serialized
//! proof.

use std::sync::Arc;

use circuit_common::finalize::{ComponentSizes, pad_to_targets};
use circuit_prover::prover::prepare_circuit_proof_for_circuit_verifier;
use circuit_serialize::deserialize::deserialize_proof_with_config;
use circuit_serialize::serialize::CircuitSerialize;
use circuit_verifier::multiverifier::{
    CircuitVerifierInput, SharedConfig, build_multiverifier_circuit,
    build_multiverifier_context_from_shared_config,
};
use circuit_verifier::statement::circuit_verifier_proof_config;
use circuits::context::FinalizedContext;
use circuits::hash::HashValue;
use circuits::ivalue::{IValue, NoValue};
use circuits_stark_verifier::order_hash_map::OrderedHashMap;
use circuits_stark_verifier::proof::Proof;
use starknet_pq_ledger_core::Digest;
use stwo::core::fields::qm31::QM31;
use stwo::core::fri::FriParams;
use stwo::core::pcs::PcsConfig;
use stwo::core::vcs::blake2_hash::Blake2sHash;
use stwo::core::vcs_lifted::blake2_merkle::Blake2sMerkleChannel;
use stwo::prover::ProvingError;
use stwo::prover::backend::simd::SimdBackend;
use stwo::prover::caches::ProverCaches;
use stwo_constraint_framework::preprocessed_columns::PreProcessedColumnId;

/// The proving repo's prover of one padded circuit, over the BLAKE2s Merkle channel the circuit
/// verifier reads: the circuit's preprocessed trace, its FRI parameters and the shared caches.
/// It commits to the trace the first time it is asked for its root, its circuit hash or a proof,
/// and keeps the commitment for every later one.
pub(crate) type CircuitProver = circuit_prover::prover::CircuitProver<Blake2sMerkleChannel>;

/// The twiddles and the column pool the circuits of a tree share, through their provers.
pub(crate) type Caches = Arc<ProverCaches<SimdBackend>>;

/// A proof of one node of a tree, in the form a fold verifies it: the proof, its circuit's
/// preprocessed root, and its public output.
#[derive(Clone)]
pub(crate) struct ProvenNode {
    pub proof: Proof<QM31>,
    pub preprocessed_root: Blake2sHash,
    pub output_digest: HashValue<QM31>,
}

/// The prover of `context` padded to `target_sizes`, with its preprocessed trace, under
/// `fri_params` and with `caches`.
pub(crate) fn pad_and_build_prover<Value: IValue>(
    mut context: FinalizedContext<Value>,
    target_sizes: &ComponentSizes,
    fri_params: FriParams,
    caches: &Caches,
) -> CircuitProver {
    pad_to_targets(&mut context, target_sizes);
    // The prover pads each component to a power of two, which the targets already are, so it
    // leaves the context as padded here: the same as `prove_padded` pads a witness.
    CircuitProver::with_caches(&mut context, fri_params, Arc::clone(caches))
}

/// Pads `context`, whose wires all hold values, to `target_sizes` and proves it against
/// `prover`, the prover of its circuit at those sizes.
pub(crate) fn prove_padded(
    mut context: FinalizedContext<QM31>,
    target_sizes: &ComponentSizes,
    prover: &CircuitProver,
) -> Result<ProvenNode, ProvingError> {
    pad_to_targets(&mut context, target_sizes);
    let circuit_proof = prover.prove_circuit(context.values())?;
    let (proof, public_data) = prepare_circuit_proof_for_circuit_verifier(circuit_proof);
    Ok(ProvenNode {
        proof,
        preprocessed_root: prover.preprocessed_root(),
        output_digest: public_data.output_digest,
    })
}

/// The fold circuit without values: a multiverifier that verifies two proofs of circuits with
/// `shared_config`'s layout.
pub(crate) fn fold_shape(shared_config: &SharedConfig) -> FinalizedContext<NoValue> {
    build_multiverifier_context_from_shared_config(shared_config)
}

/// The fold circuit that verifies `left` and then `right`, with every wire's value.
pub(crate) fn fold_with_witness(
    left: &ProvenNode,
    right: &ProvenNode,
    shared_config: &SharedConfig,
) -> FinalizedContext<QM31> {
    let input = |node: &ProvenNode| CircuitVerifierInput {
        proof: node.proof.clone(),
        preprocessed_root: HashValue::from(node.preprocessed_root),
        output_digest: node.output_digest.clone(),
    };
    build_multiverifier_circuit(vec![input(left), input(right)], shared_config)
}

/// `proof`'s bytes in the circuit verifier's format.
pub(crate) fn serialize_proof(proof: &Proof<QM31>) -> Vec<u8> {
    let mut proof_bytes = Vec::new();
    proof.serialize(&mut proof_bytes);
    proof_bytes
}

/// The bytes are not exactly one proof in the circuit's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MalformedProof;

/// `proof_bytes` as exactly one proof of the circuit with `preprocessed_column_log_sizes`,
/// proven under `pcs_config`. Nothing is verified.
pub(crate) fn deserialize_proof(
    proof_bytes: &[u8],
    preprocessed_column_log_sizes: &OrderedHashMap<PreProcessedColumnId, u32>,
    pcs_config: PcsConfig,
) -> Result<Proof<QM31>, MalformedProof> {
    let proof_config = circuit_verifier_proof_config(preprocessed_column_log_sizes, &pcs_config);
    let mut remaining = proof_bytes;
    let proof =
        deserialize_proof_with_config(&mut remaining, &proof_config).map_err(|_| MalformedProof)?;
    if !remaining.is_empty() {
        return Err(MalformedProof);
    }
    Ok(proof)
}

/// A node's public output as the fold reads it.
pub(crate) fn output_value(output_digest: &Digest) -> HashValue<QM31> {
    HashValue::from(Blake2sHash(*output_digest.as_bytes()))
}
