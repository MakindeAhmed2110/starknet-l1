//! Building a config's three circuits: the standard config's leaf is on a 2^25-row trace under
//! 2^23-row folds, the insecure test format's leaf has a larger layout than its folds, and a
//! config whose circuits do not fit is refused with the circuit and the component at fault.
//!
//! Building the standard circuits takes about 10 GB and committing to them about 19 GB, over a
//! CI runner's 7 GB, so only ignored tests build them, which whoever changes a circuit or a
//! config runs (`--run-ignored all`).

use circuit_common::finalize::{ComponentSizes, raw_component_sizes};
use circuit_common::preprocessed::layout_and_pcs_config;
use circuit_verifier::multiverifier::shared_config;
use circuits_stark_verifier::order_hash_map::OrderedHashMap;
use stwo::core::fri::FriParams;
use stwo_constraint_framework::preprocessed_columns::PreProcessedColumnId;

use starknet_pq_proof_verifier::{AuthorizationProofConfig, ProofFormat};

use crate::stwo_backend::{CircuitProver, fold_shape};
use crate::tree_circuits::{SetupError, TreeCircuit, TreeProvers, circuit_keys};

#[test]
fn test_the_standard_leaf_is_on_a_2_25_row_trace_and_the_folds_on_2_23() {
    // As the commitment configs say, which are computed from the targets, so no circuit is built.
    let config = AuthorizationProofConfig::STANDARD;
    let lifting_log_size = |target_sizes| {
        let (_, pcs_config) = layout_and_pcs_config(target_sizes, config.fri_params);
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
    let provers = TreeProvers::build(&AuthorizationProofConfig::STANDARD).expect("the config fits");
    let leaf_layout = &provers.leaf_shared_config.preprocessed_column_log_sizes;
    let fold_layout = &provers.fold_shared_config.preprocessed_column_log_sizes;
    assert_eq!(&layout(&provers.leaf), leaf_layout);
    assert_eq!(&layout(&provers.leaf_fold), fold_layout);
    assert_eq!(&layout(&provers.fold), fold_layout);
    assert_eq!(
        [&provers.leaf, &provers.leaf_fold, &provers.fold]
            .map(|prover| prover.preprocessed_circuit().trace_log_size()),
        [25, 23, 23]
    );
    // The two folds verify children of different layouts, so they are two circuits.
    assert!(provers.leaf_fold.preprocessed_circuit() != provers.fold.preprocessed_circuit());
}

#[test]
fn test_the_insecure_test_leaf_has_a_larger_layout_than_its_folds() {
    let provers = TreeProvers::build(&ProofFormat::InsecureTest.config()).expect("the config fits");
    let leaf_layout = &provers.leaf_shared_config.preprocessed_column_log_sizes;
    let fold_layout = &provers.fold_shared_config.preprocessed_column_log_sizes;
    assert!(leaf_layout != fold_layout);
    assert_eq!(&layout(&provers.leaf), leaf_layout);
    assert_eq!(&layout(&provers.leaf_fold), fold_layout);
    assert_eq!(&layout(&provers.fold), fold_layout);
    // A fixed column of 2^20 rows sets the trace size of all three.
    assert_eq!(
        [&provers.leaf, &provers.leaf_fold, &provers.fold]
            .map(|prover| prover.preprocessed_circuit().trace_log_size()),
        [20, 20, 20]
    );
    // The two folds verify children of different layouts, so they are two circuits.
    assert!(provers.leaf_fold.preprocessed_circuit() != provers.fold.preprocessed_circuit());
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
    let provers = TreeProvers::build(&config).expect("the config fits");
    assert_eq!(
        [&provers.leaf, &provers.leaf_fold, &provers.fold]
            .map(|prover| prover.preprocessed_circuit().trace_log_size()),
        [21, 20, 20]
    );
    // Lifted to the trace size times the blowup of 2.
    assert_eq!(
        [&provers.leaf_shared_config, &provers.fold_shared_config]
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
    let provers = TreeProvers::build(&format.config()).expect("the config fits");
    provers.commit();
    let roots =
        [&provers.leaf, &provers.leaf_fold, &provers.fold].map(|prover| prover.preprocessed_root());
    assert!(roots[0] != roots[1] && roots[1] != roots[2] && roots[0] != roots[2]);
    let keys = provers.keys();
    assert_eq!(keys.hashes.leaf_signatures, 1);
    assert_eq!(keys.fold_root, provers.fold.preprocessed_root());
    assert_eq!(keys.circuit_keys(), format.circuit_keys());
}

#[test]
fn test_the_standard_folds_take_these_rows_to_verify_two_proofs() {
    // What the standard config's fold targets are sized from, as
    // `test_each_signature_adds_the_same_rows` is the leaf's: verifying two leaf proofs at its
    // FRI config takes 6,000,800 G-gate rows, so the trace is 2^23, 4,061,835 `qm31_ops` rows,
    // of the 2^22, and 1,087,622 `m31_to_u32` rows, so 2^21 of them. Two fold proofs take
    // fewer of each.
    let config = AuthorizationProofConfig::STANDARD;
    let rows_to_verify = |child_target_sizes| {
        let (layout, pcs_config) = layout_and_pcs_config(child_target_sizes, config.fri_params);
        raw_component_sizes(&fold_shape(&shared_config(layout, pcs_config)))
    };
    assert_eq!(
        [
            rows_to_verify(&config.leaf_target_sizes),
            rows_to_verify(&config.fold_target_sizes),
        ],
        [
            ComponentSizes {
                eq: 125_922,
                qm31_ops: 4_061_835,
                m31_to_u32: 1_087_622,
                triple_xor: 600_080,
                blake_g_gate: 6_000_800,
            },
            ComponentSizes {
                eq: 122_454,
                qm31_ops: 3_705_250,
                m31_to_u32: 977_430,
                triple_xor: 533_952,
                blake_g_gate: 5_339_520,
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
        let (layout, pcs_config) = layout_and_pcs_config(child_target_sizes, config.fri_params);
        raw_component_sizes(&fold_shape(&shared_config(layout, pcs_config)))
    };
    assert_eq!(
        [
            rows_to_verify(&config.leaf_target_sizes),
            rows_to_verify(&config.fold_target_sizes),
        ],
        [
            ComponentSizes {
                eq: 4_648,
                qm31_ops: 113_579,
                m31_to_u32: 24_976,
                triple_xor: 14_016,
                blake_g_gate: 140_160,
            },
            ComponentSizes {
                eq: 4_648,
                qm31_ops: 113_580,
                m31_to_u32: 24_976,
                triple_xor: 14_016,
                blake_g_gate: 140_160,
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
        TreeProvers::build(&config).err(),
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
        TreeProvers::build(&config).err(),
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
        fri_params: FriParams {
            pow_bits: 27,
            log_blowup_factor: 1,
            log_last_layer_degree_bound: 0,
            n_queries: 200,
            fold_step: 4,
            fold_pow_bits: 0,
        },
        ..ProofFormat::InsecureTest.config()
    };
    assert_eq!(
        TreeProvers::build(&config).err(),
        Some(SetupError::CircuitExceedsTarget {
            circuit: TreeCircuit::LeafFold,
            component: "eq",
            rows: 154_690,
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

/// The layout of the preprocessed trace of `prover`'s circuit.
fn layout(prover: &CircuitProver) -> OrderedHashMap<PreProcessedColumnId, u32> {
    prover.preprocessed_circuit().preprocessed_trace.log_sizes()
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
