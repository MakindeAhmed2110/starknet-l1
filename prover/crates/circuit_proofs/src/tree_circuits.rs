//! The three circuits of an authorization proof tree, built once per config: the leaf, which
//! verifies `leaf_signatures` signatures; the leaf fold, which verifies two leaf proofs; and the
//! fold, which verifies two proofs of either fold (see
//! `starknet_pq_proof_verifier::authorization_tree`). The leaf is padded to the config's leaf
//! target sizes and both folds to its fold target sizes, and each must then have the
//! preprocessed layout its target prescribes, which is the layout the fold above it expects of
//! its children. The two folds share theirs, as in the proving repo's homogeneous recursion (its
//! `CanonicalCircuit`); the leaf may have a larger one, since a fold's rows grow little with the
//! size of the proofs it verifies.
//!
//! A prover commits to the three once ([`TreeCircuits::commit`]): every proof of a circuit opens
//! the same commitment to its preprocessed trace, so no proof makes it again.

use core::fmt;

use circuit_common::finalize::{ComponentSizes, raw_component_sizes};
use circuit_common::preprocessed::{PreprocessedCircuit, layout_and_pcs_config};
use circuit_multiverifier::verify::{SharedConfig, shared_config};
use circuit_prover::prover::{BaseColumnPool, SimdBackend};
use circuits::context::FinalizedContext;
use circuits::ivalue::NoValue;
use circuits_stark_verifier::order_hash_map::OrderedHashMap;
use starknet_pq_proof_verifier::authorization_tree::TreeHashes;
use starknet_pq_proof_verifier::{AuthorizationProofConfig, CircuitKeys};
use stwo::core::fri::FriConfig;
use stwo::core::pcs::PcsConfig;
use stwo::core::vcs::blake2_hash::Blake2sHash;
use stwo::prover::poly::twiddles::TwiddleTree;
use stwo_constraint_framework::preprocessed_columns::PreProcessedColumnId;

use crate::authorization_circuit::leaf_shape;
use crate::stwo_backend::{
    CommittedCircuit, commit_circuit, fold_shape, pad_and_preprocess, precompute_twiddles,
};

/// One of the tree's three circuits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeCircuit {
    Leaf,
    LeafFold,
    Fold,
}

/// Why a config cannot build a tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// `leaf_signatures` is zero.
    NoLeafSignatures,
    /// `circuit` needs `rows` rows of `component` before padding, over its target's `target`.
    CircuitExceedsTarget {
        circuit: TreeCircuit,
        component: &'static str,
        rows: usize,
        target: usize,
    },
    /// Padded to its target, `circuit` does not have the layout the target prescribes, which
    /// the fold above it expects of its children.
    LayoutMismatch { circuit: TreeCircuit },
}

impl fmt::Display for SetupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLeafSignatures => {
                write!(formatter, "a leaf must verify at least one signature")
            }
            Self::CircuitExceedsTarget {
                circuit,
                component,
                rows,
                target,
            } => write!(
                formatter,
                "the {circuit:?} circuit needs {rows} {component} rows, over the target's {target}"
            ),
            Self::LayoutMismatch { circuit } => write!(
                formatter,
                "padded to its target, the {circuit:?} circuit does not have the target's layout"
            ),
        }
    }
}

impl std::error::Error for SetupError {}

/// The three circuits of a tree, padded and preprocessed, not yet committed to.
pub(crate) struct TreeCircuits {
    pub config: AuthorizationProofConfig,
    /// The layout and commitment config of a leaf proof, as the leaf fold verifies it.
    pub leaf_shared_config: SharedConfig,
    /// The layout and commitment config of a proof of either fold, as the fold verifies it: that
    /// of every proof a verifier is given.
    pub fold_shared_config: SharedConfig,
    pub leaf: PreprocessedCircuit,
    pub leaf_fold: PreprocessedCircuit,
    pub fold: PreprocessedCircuit,
}

impl TreeCircuits {
    /// Builds and checks the three circuits of `config`'s tree.
    ///
    /// # Errors
    ///
    /// [`SetupError::NoLeafSignatures`] if `config.leaf_signatures` is zero;
    /// [`SetupError::CircuitExceedsTarget`] for the first component of the leaf, then of the leaf
    /// fold, then of the fold, that does not fit its target sizes; [`SetupError::LayoutMismatch`]
    /// if a circuit padded to its target does not have the layout the target prescribes.
    pub(crate) fn build(config: &AuthorizationProofConfig) -> Result<Self, SetupError> {
        if config.leaf_signatures == 0 {
            return Err(SetupError::NoLeafSignatures);
        }
        let leaf_shared_config = shared_config_of(&config.leaf_target_sizes, config.fri_config);
        let fold_shared_config = shared_config_of(&config.fold_target_sizes, config.fri_config);
        let leaf = padded(
            TreeCircuit::Leaf,
            leaf_shape(config.leaf_signatures),
            &config.leaf_target_sizes,
            &leaf_shared_config,
        )?;
        let leaf_fold = padded(
            TreeCircuit::LeafFold,
            fold_shape(&leaf_shared_config),
            &config.fold_target_sizes,
            &fold_shared_config,
        )?;
        let fold = padded(
            TreeCircuit::Fold,
            fold_shape(&fold_shared_config),
            &config.fold_target_sizes,
            &fold_shared_config,
        )?;
        Ok(Self {
            config: config.clone(),
            leaf_shared_config,
            fold_shared_config,
            leaf,
            leaf_fold,
            fold,
        })
    }

    /// The trace size of the largest of the three circuits, which the twiddles are computed
    /// for: an FFT on a smaller circuit's domain reads the end of them.
    fn max_trace_log_size(&self) -> u32 {
        self.leaf
            .trace_log_size()
            .max(self.leaf_fold.trace_log_size())
            .max(self.fold.trace_log_size())
    }

    /// Commits to the three circuits' preprocessed traces, the costly part of setup: what a
    /// prover proves against. The twiddles are computed here too. All are made once, and every
    /// proof borrows them.
    pub(crate) fn commit(self, base_column_pool: &BaseColumnPool<SimdBackend>) -> CommittedTree {
        // A commitment config lifts every tree to its circuit's trace size, so the leaf's is its
        // own; the folds share theirs.
        let leaf_pcs_config = &self.leaf_shared_config.pcs_config;
        let fold_pcs_config = &self.fold_shared_config.pcs_config;
        let twiddles = precompute_twiddles(self.max_trace_log_size(), fold_pcs_config);
        let leaf = commit_circuit(self.leaf, &twiddles, base_column_pool, leaf_pcs_config);
        let leaf_fold =
            commit_circuit(self.leaf_fold, &twiddles, base_column_pool, fold_pcs_config);
        let fold = commit_circuit(self.fold, &twiddles, base_column_pool, fold_pcs_config);
        CommittedTree {
            config: self.config,
            leaf_shared_config: self.leaf_shared_config,
            fold_shared_config: self.fold_shared_config,
            twiddles,
            leaf,
            leaf_fold,
            fold,
        }
    }
}

/// The three circuits of a tree with the commitments to their preprocessed traces, and the
/// twiddles of the largest one's trace size: everything about proving a node that does not
/// depend on what the node proves. The commitments are kept as long as the prover.
pub(crate) struct CommittedTree {
    pub config: AuthorizationProofConfig,
    /// The layout and commitment config of a leaf proof, as the leaf fold verifies it.
    pub leaf_shared_config: SharedConfig,
    /// The layout and commitment config of a proof of either fold, as the fold verifies it.
    pub fold_shared_config: SharedConfig,
    pub twiddles: TwiddleTree<SimdBackend>,
    pub leaf: CommittedCircuit,
    pub leaf_fold: CommittedCircuit,
    pub fold: CommittedCircuit,
}

impl CommittedTree {
    /// What proving and verifying need of the circuits: their hashes, the fold's root, and the
    /// folds' layout.
    pub(crate) fn keys(&self) -> TreeKeys {
        TreeKeys {
            hashes: TreeHashes {
                leaf_signatures: self.config.leaf_signatures,
                leaf_circuit_hash: self.leaf.circuit_hash.0,
                leaf_fold_circuit_hash: self.leaf_fold.circuit_hash.0,
                fold_circuit_hash: self.fold.circuit_hash.0,
            },
            preprocessed_column_log_sizes: self
                .fold_shared_config
                .preprocessed_column_log_sizes
                .clone(),
            pcs_config: self.fold_shared_config.pcs_config,
            fold_root: self.fold.preprocessed_root,
        }
    }
}

/// What the prover and the verifier keep of a tree's circuits: a few kilobytes.
pub(crate) struct TreeKeys {
    pub hashes: TreeHashes,
    /// The folds' layout: that of every proof given to combine.
    pub preprocessed_column_log_sizes: OrderedHashMap<PreProcessedColumnId, u32>,
    pub pcs_config: PcsConfig,
    pub fold_root: Blake2sHash,
}

impl TreeKeys {
    /// The part of the keys a verifier needs.
    pub(crate) const fn circuit_keys(&self) -> CircuitKeys {
        CircuitKeys {
            leaf_circuit_hash: self.hashes.leaf_circuit_hash,
            leaf_fold_circuit_hash: self.hashes.leaf_fold_circuit_hash,
            fold_circuit_hash: self.hashes.fold_circuit_hash,
            fold_root: self.fold_root.0,
        }
    }
}

/// The keys of the three circuits of `config`'s tree, from building them and committing to
/// their preprocessed traces, which takes seconds: what a verifier of `config`'s proofs is made
/// with, and what a node pins per format.
///
/// # Errors
///
/// The [`SetupError`] of a config whose circuits do not fit their targets.
pub fn circuit_keys(config: &AuthorizationProofConfig) -> Result<CircuitKeys, SetupError> {
    let circuits = TreeCircuits::build(config)?;
    let base_column_pool = BaseColumnPool::new();
    let twiddles = precompute_twiddles(
        circuits.max_trace_log_size(),
        &circuits.fold_shared_config.pcs_config,
    );
    let TreeCircuits {
        leaf_shared_config,
        fold_shared_config,
        leaf,
        leaf_fold,
        fold,
        ..
    } = circuits;
    // One commitment at a time, each under its circuit's commitment config: only the hashes are
    // kept, so each is dropped before the next is made.
    let circuit_hash = |circuit, pcs_config| {
        commit_circuit(circuit, &twiddles, &base_column_pool, pcs_config)
            .circuit_hash
            .0
    };
    let leaf_circuit_hash = circuit_hash(leaf, &leaf_shared_config.pcs_config);
    let leaf_fold_circuit_hash = circuit_hash(leaf_fold, &fold_shared_config.pcs_config);
    let fold = commit_circuit(
        fold,
        &twiddles,
        &base_column_pool,
        &fold_shared_config.pcs_config,
    );
    Ok(CircuitKeys {
        leaf_circuit_hash,
        leaf_fold_circuit_hash,
        fold_circuit_hash: fold.circuit_hash.0,
        fold_root: fold.preprocessed_root.0,
    })
}

/// The layout and commitment config of a proof of a circuit padded to `target_sizes`, as a fold
/// verifies it.
fn shared_config_of(target_sizes: &ComponentSizes, fri_config: FriConfig) -> SharedConfig {
    let (layout, pcs_config) = layout_and_pcs_config(target_sizes, fri_config);
    shared_config(layout, pcs_config)
}

/// `context` padded to `target_sizes` and preprocessed, once it is checked to fit them and to
/// have, after padding, the layout of `shared_config`, the one they prescribe.
fn padded(
    circuit: TreeCircuit,
    context: FinalizedContext<NoValue>,
    target_sizes: &ComponentSizes,
    shared_config: &SharedConfig,
) -> Result<PreprocessedCircuit, SetupError> {
    check_fits(circuit, &raw_component_sizes(&context), target_sizes)?;
    let preprocessed = pad_and_preprocess(context, target_sizes);
    if preprocessed.preprocessed_trace.log_sizes() != shared_config.preprocessed_column_log_sizes {
        return Err(SetupError::LayoutMismatch { circuit });
    }
    Ok(preprocessed)
}

/// Checks every component of `rows` against `target_sizes`, in the order padding visits them.
fn check_fits(
    circuit: TreeCircuit,
    rows: &ComponentSizes,
    target_sizes: &ComponentSizes,
) -> Result<(), SetupError> {
    let components = [
        ("eq", rows.eq, target_sizes.eq),
        ("qm31_ops", rows.qm31_ops, target_sizes.qm31_ops),
        ("triple_xor", rows.triple_xor, target_sizes.triple_xor),
        ("m31_to_u32", rows.m31_to_u32, target_sizes.m31_to_u32),
        ("blake_g_gate", rows.blake_g_gate, target_sizes.blake_g_gate),
    ];
    match components
        .into_iter()
        .find(|(_, component_rows, target)| component_rows > target)
    {
        Some((component, rows, target)) => Err(SetupError::CircuitExceedsTarget {
            circuit,
            component,
            rows,
            target,
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "tree_circuits_test.rs"]
mod tree_circuits_test;
