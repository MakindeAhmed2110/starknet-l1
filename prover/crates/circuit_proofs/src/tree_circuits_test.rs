//! Building a config's three circuits: the standard config's leaf is on a 2^25-row trace under
//! 2^23-row folds, the insecure test format's leaf has a larger layout than its folds, and a
//! config whose circuits do not fit is refused with the circuit and the component at fault.
//!
//! Building the standard circuits takes about 10 GB and committing to them about 19 GB, over a
//! CI runner's 7 GB, so only ignored tests build them, which whoever changes a circuit or a
//! config runs (`--run-ignored all`).

use circuit_common::finalize::{ComponentSizes, raw_component_sizes};
use circuit_common::preprocessed::layout_and_pcs_config;
use circuit_multiverifier::verify::shared_config;
use circuit_prover::prover::BaseColumnPool;
use stwo::core::fri::FriConfig;

use starknet_pq_proof_verifier::{AuthorizationProofConfig, ProofFormat};

use crate::stwo_backend::fold_shape;
use crate::tree_circuits::{SetupError, TreeCircuit, TreeCircuits, circuit_keys};

#[test]
fn test_the_standard_leaf_is_on_a_2_25_row_trace_and_the_folds_on_2_23() {
    // As the commitment configs say, which are computed from the targets, so no circuit is built.
    let config = AuthorizationProofConfig::STANDARD;
    let lifting_log_size = |target_sizes| {
        let (_, pcs_config) = layout_and_pcs_config(target_sizes, config.fri_config);
        pcs_config.trace_lifting_log_size
    };
    // Lifted to the trace size times the blowup of 2.
    assert_eq!(
        [
            lifting_log_size(&config.leaf_target_sizes),
            lifting_log_size(&config.fold_target_sizes)
        ],
        [26, 24]
    );
}

#[test]
#[ignore = "builds the standard circuits, about 10 GB, over a CI runner's 7 GB: run it with --run-ignored all"]
fn test_the_standard_circuits_have_their_targets_layouts() {
    let circuits =
        TreeCircuits::build(&AuthorizationProofConfig::STANDARD).expect("the config fits");
    let leaf_layout = &circuits.leaf_shared_config.preprocessed_column_log_sizes;
    let fold_layout = &circuits.fold_shared_config.preprocessed_column_log_sizes;
    assert_eq!(&circuits.leaf.preprocessed_trace.log_sizes(), leaf_layout);
    assert_eq!(
        &circuits.leaf_fold.preprocessed_trace.log_sizes(),
        fold_layout
    );
    assert_eq!(&circuits.fold.preprocessed_trace.log_sizes(), fold_layout);
    assert_eq!(
        [&circuits.leaf, &circuits.leaf_fold, &circuits.fold]
            .map(|circuit| circuit.trace_log_size()),
        [25, 23, 23]
    );
    // The two folds verify children of different layouts, so they are two circuits.
    assert!(circuits.leaf_fold != circuits.fold);
}

#[test]
fn test_the_insecure_test_leaf_has_a_larger_layout_than_its_folds() {
    let circuits =
        TreeCircuits::build(&ProofFormat::InsecureTest.config()).expect("the config fits");
    let leaf_layout = &circuits.leaf_shared_config.preprocessed_column_log_sizes;
    let fold_layout = &circuits.fold_shared_config.preprocessed_column_log_sizes;
    assert!(leaf_layout != fold_layout);
    assert_eq!(&circuits.leaf.preprocessed_trace.log_sizes(), leaf_layout);
    assert_eq!(
        &circuits.leaf_fold.preprocessed_trace.log_sizes(),
        fold_layout
    );
    assert_eq!(&circuits.fold.preprocessed_trace.log_sizes(), fold_layout);
    // A fixed column of 2^20 rows sets the trace size of all three.
    assert_eq!(
        [&circuits.leaf, &circuits.leaf_fold, &circuits.fold]
            .map(|circuit| circuit.trace_log_size()),
        [20, 20, 20]
    );
    // The two folds verify children of different layouts, so they are two circuits.
    assert!(circuits.leaf_fold != circuits.fold);
}

#[test]
fn test_a_leaf_on_a_larger_trace_than_its_folds_is_lifted_to_its_own_size() {
    // Four signatures need 1,353,680 G-gate rows, so a 2^21-row leaf under the folds' 2^20: its
    // commitment config lifts its trees to its own trace size, not the folds'.
    let config = AuthorizationProofConfig {
        leaf_signatures: 4,
        leaf_target_sizes: ComponentSizes {
            eq: 1 << 16,
            qm31_ops: 1 << 20,
            m31_to_u32: 1 << 17,
            triple_xor: 1 << 19,
            blake_g_gate: 1 << 21,
        },
        ..ProofFormat::InsecureTest.config()
    };
    let circuits = TreeCircuits::build(&config).expect("the config fits");
    assert_eq!(
        [&circuits.leaf, &circuits.leaf_fold, &circuits.fold]
            .map(|circuit| circuit.trace_log_size()),
        [21, 20, 20]
    );
    // Lifted to the trace size times the blowup of 2.
    assert_eq!(
        [&circuits.leaf_shared_config, &circuits.fold_shared_config]
            .map(|shared| shared.pcs_config.trace_lifting_log_size),
        [22, 21]
    );
}

#[test]
fn test_the_commitments_a_prover_keeps_give_the_pinned_keys() {
    // The commitments a prover makes once and opens in every proof are those the keys are of:
    // under the test format, whose three fit a CI runner's memory together, they give the keys a
    // node pins, the same as `circuit_keys`, which makes one commitment at a time.
    let format = ProofFormat::InsecureTest;
    let committed = TreeCircuits::build(&format.config())
        .expect("the config fits")
        .commit(&BaseColumnPool::new());
    let roots = [&committed.leaf, &committed.leaf_fold, &committed.fold]
        .map(|circuit| circuit.preprocessed_root);
    assert!(roots[0] != roots[1] && roots[1] != roots[2] && roots[0] != roots[2]);
    let keys = committed.keys();
    assert_eq!(keys.hashes.leaf_signatures, 1);
    assert_eq!(keys.fold_root, committed.fold.preprocessed_root);
    assert_eq!(keys.circuit_keys(), format.circuit_keys());
}

#[test]
fn test_the_standard_folds_take_these_rows_to_verify_two_proofs() {
    // What the standard config's fold targets are sized from, as
    // `test_each_signature_adds_the_same_rows` is the leaf's: verifying two leaf proofs at its
    // FRI config takes 5,998,080 G-gate rows, so the trace is 2^23, 4,068,061 `qm31_ops` rows,
    // of the 2^22, and 1,088,886 `m31_to_u32` rows, so 2^21 of them. Two fold proofs take
    // fewer of each.
    let config = AuthorizationProofConfig::STANDARD;
    let rows_to_verify = |child_target_sizes| {
        let (layout, pcs_config) = layout_and_pcs_config(child_target_sizes, config.fri_config);
        raw_component_sizes(&fold_shape(&shared_config(layout, pcs_config)))
    };
    assert_eq!(
        [
            rows_to_verify(&config.leaf_target_sizes),
            rows_to_verify(&config.fold_target_sizes),
        ],
        [
            ComponentSizes {
                eq: 125_844,
                qm31_ops: 4_068_061,
                m31_to_u32: 1_088_886,
                triple_xor: 599_808,
                blake_g_gate: 5_998_080,
            },
            ComponentSizes {
                eq: 122_376,
                qm31_ops: 3_711_242,
                m31_to_u32: 978_654,
                triple_xor: 533_680,
                blake_g_gate: 5_336_800,
            },
        ]
    );
}

#[test]
fn test_the_insecure_test_folds_take_these_rows_to_verify_two_proofs() {
    // What the insecure test format's fold targets are sized from: at 4 queries, verifying two
    // proofs of the leaf's 2^19-row layout, or of the folds' 2^18-row one, fits 2^18 G-gate rows,
    // 2^17 `qm31_ops` rows, 2^15 `m31_to_u32` rows, 2^14 `triple_xor` rows and 2^13 `eq` rows.
    let config = ProofFormat::InsecureTest.config();
    let rows_to_verify = |child_target_sizes| {
        let (layout, pcs_config) = layout_and_pcs_config(child_target_sizes, config.fri_config);
        raw_component_sizes(&fold_shape(&shared_config(layout, pcs_config)))
    };
    assert_eq!(
        [
            rows_to_verify(&config.leaf_target_sizes),
            rows_to_verify(&config.fold_target_sizes),
        ],
        [
            ComponentSizes {
                eq: 4_810,
                qm31_ops: 118_925,
                m31_to_u32: 25_752,
                triple_xor: 14_032,
                blake_g_gate: 140_320,
            },
            ComponentSizes {
                eq: 4_810,
                qm31_ops: 118_926,
                m31_to_u32: 25_752,
                triple_xor: 14_032,
                blake_g_gate: 140_320,
            },
        ]
    );
}

#[test]
fn test_a_leaf_of_no_signatures_is_refused() {
    let config = AuthorizationProofConfig {
        leaf_signatures: 0,
        ..AuthorizationProofConfig::STANDARD
    };
    assert_eq!(
        TreeCircuits::build(&config).err(),
        Some(SetupError::NoLeafSignatures)
    );
}

#[test]
fn test_a_leaf_over_the_target_is_refused() {
    // The standard leaf holds 99, the most that fit: 100 signatures need 33,840,080 G-gate rows,
    // over 2^25, though every other component fits. Components are checked in the order padding
    // visits them, before any is padded.
    let config = AuthorizationProofConfig {
        leaf_signatures: 100,
        ..AuthorizationProofConfig::STANDARD
    };
    assert_eq!(
        TreeCircuits::build(&config).err(),
        Some(SetupError::CircuitExceedsTarget {
            circuit: TreeCircuit::Leaf,
            component: "blake_g_gate",
            rows: 33_840_080,
            target: 1 << 25,
        })
    );
}

#[test]
fn test_a_fold_over_the_target_is_refused() {
    // At 200 queries, verifying two proofs does not fit the insecure test format's targets: the
    // leaf fold, checked before the fold, is refused.
    let config = AuthorizationProofConfig {
        fri_config: FriConfig {
            pow_bits: 27,
            log_blowup_factor: 1,
            log_last_layer_degree_bound: 0,
            n_queries: 200,
            fold_step: 4,
        },
        ..ProofFormat::InsecureTest.config()
    };
    assert_eq!(
        TreeCircuits::build(&config).err(),
        Some(SetupError::CircuitExceedsTarget {
            circuit: TreeCircuit::LeafFold,
            component: "eq",
            rows: 154_882,
            target: 1 << 13,
        })
    );
}

/// The keys a node pins for the insecure test format (design §8.8) are the keys of the circuits
/// this workspace builds from its config. A failure here means a circuit, a config or the proving
/// revision changed what the proofs are: pin the new keys only as a new format, or where no
/// network runs the old one.
#[test]
fn test_the_pinned_insecure_test_keys_are_those_of_its_circuits() {
    assert_pinned_keys_are_built(ProofFormat::InsecureTest);
}

/// [`test_the_pinned_insecure_test_keys_are_those_of_its_circuits`] for the standard format, whose
/// leaf takes more memory to commit to than a CI runner has.
#[test]
#[ignore = "commits to the standard circuits, about 19 GB, over a CI runner's 7 GB: run it with --run-ignored all"]
fn test_the_pinned_standard_keys_are_those_of_its_circuits() {
    assert_pinned_keys_are_built(ProofFormat::Standard);
}

/// Builds `format`'s circuits and fails, with the keys they give, unless those are the pinned
/// ones.
fn assert_pinned_keys_are_built(format: ProofFormat) {
    let built = circuit_keys(&format.config()).expect("the format's config fits");
    assert!(
        format.circuit_keys() == built,
        "the circuits give other keys than the pinned ones: {format:?}: leaf_circuit_hash {}, \
         leaf_fold_circuit_hash {}, fold_circuit_hash {}, fold_root {}",
        hex(&built.leaf_circuit_hash),
        hex(&built.leaf_fold_circuit_hash),
        hex(&built.fold_circuit_hash),
        hex(&built.fold_root),
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
