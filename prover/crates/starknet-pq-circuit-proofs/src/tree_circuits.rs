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
//! A prover commits to the three once ([`TreeProvers::commit`]): every proof of a circuit opens
//! the same commitment to its preprocessed trace, so no proof makes it again.

use core::fmt;

use circuit_common::finalize::{ComponentSizes, raw_component_sizes};
use circuit_common::preprocessed::layout_and_pcs_config;
use circuit_verifier::multiverifier::{SharedConfig, shared_config};
use circuits::context::FinalizedContext;
use circuits::ivalue::NoValue;
use circuits_stark_verifier::order_hash_map::OrderedHashMap;
use starknet_pq_proof_verifier::authorization_tree::TreeHashes;
use starknet_pq_proof_verifier::{AuthorizationProofConfig, CircuitKeys};
use stwo::core::fri::FriParams;
use stwo::core::pcs::PcsConfig;
use stwo::core::vcs::blake2_hash::Blake2sHash;
use stwo_constraint_framework::preprocessed_columns::PreProcessedColumnId;

use crate::authorization_circuit::leaf_shape;
use crate::stwo_backend::{Caches, CircuitProver, fold_shape, pad_and_build_prover};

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

/// The provers of the three circuits of a tree, padded and preprocessed, and the twiddles and
/// column pool they share: everything about proving a node that does not depend on what the
/// node proves. Each commits to its preprocessed trace once, on [`Self::commit`] or its first
/// use, and every proof opens that commitment.
pub(crate) struct TreeProvers {
    pub config: AuthorizationProofConfig,
    /// The layout and commitment config of a leaf proof, as the leaf fold verifies it.
    pub leaf_shared_config: SharedConfig,
    /// The layout and commitment config of a proof of either fold, as the fold verifies it: that
    /// of every proof a verifier is given.
    pub fold_shared_config: SharedConfig,
    pub leaf: CircuitProver,
    pub leaf_fold: CircuitProver,
    pub fold: CircuitProver,
}

impl TreeProvers {
    /// Builds and checks the provers of the three circuits of `config`'s tree.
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
        let leaf_shared_config = shared_config_of(&config.leaf_target_sizes, config.fri_params);
        let fold_shared_config = shared_config_of(&config.fold_target_sizes, config.fri_params);
        let caches = Caches::default();
        let prover = |circuit, context, target_sizes, shared_config| {
            checked_prover(
                circuit,
                context,
                target_sizes,
                shared_config,
                config.fri_params,
                &caches,
            )
        };
        let leaf = prover(
            TreeCircuit::Leaf,
            leaf_shape(config.leaf_signatures),
            &config.leaf_target_sizes,
            &leaf_shared_config,
        )?;
        let leaf_fold = prover(
            TreeCircuit::LeafFold,
            fold_shape(&leaf_shared_config),
            &config.fold_target_sizes,
            &fold_shared_config,
        )?;
        let fold = prover(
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

    /// Commits to the three circuits' preprocessed traces, the costly part of setup. The leaf's
    /// first: the shared twiddle cache keeps the twiddles of the largest domain asked of it and
    /// serves the smaller ones from them, so when the leaf's trace is the largest, as under both
    /// pinned formats, its twiddles are computed once for all three.
    pub(crate) fn commit(&self) {
        // A prover makes its commitment on the first call for its root and keeps it.
        for prover in [&self.leaf, &self.leaf_fold, &self.fold] {
            prover.preprocessed_root();
        }
    }

    /// What proving and verifying need of the circuits: their hashes, the fold's root, and the
    /// folds' layout.
    pub(crate) fn keys(&self) -> TreeKeys {
        TreeKeys {
            hashes: TreeHashes {
                leaf_signatures: self.config.leaf_signatures,
                leaf_circuit_hash: self.leaf.circuit_hash().0,
                leaf_fold_circuit_hash: self.leaf_fold.circuit_hash().0,
                fold_circuit_hash: self.fold.circuit_hash().0,
            },
            preprocessed_column_log_sizes: self
                .fold_shared_config
                .preprocessed_column_log_sizes
                .clone(),
            pcs_config: self.fold_shared_config.pcs_config,
            fold_root: self.fold.preprocessed_root(),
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
    let TreeProvers {
        leaf,
        leaf_fold,
        fold,
        ..
    } = TreeProvers::build(config)?;
    // One commitment at a time, the leaf's first as in `TreeProvers::commit`: only the hashes
    // are kept, so each prover is dropped before the next commits.
    let circuit_hash = |prover: CircuitProver| prover.circuit_hash().0;
    let leaf_circuit_hash = circuit_hash(leaf);
    let leaf_fold_circuit_hash = circuit_hash(leaf_fold);
    Ok(CircuitKeys {
        leaf_circuit_hash,
        leaf_fold_circuit_hash,
        fold_circuit_hash: fold.circuit_hash().0,
        fold_root: fold.preprocessed_root().0,
    })
}

/// The layout and commitment config of a proof of a circuit padded to `target_sizes`, as a fold
/// verifies it.
fn shared_config_of(target_sizes: &ComponentSizes, fri_params: FriParams) -> SharedConfig {
    let (layout, pcs_config) = layout_and_pcs_config(target_sizes, fri_params);
    shared_config(layout, pcs_config)
}

/// The prover of `context` padded to `target_sizes`, under `fri_params` and with `caches`,
/// once it is checked to fit them and to have, after padding, the layout of `shared_config`,
/// the one they prescribe.
fn checked_prover(
    circuit: TreeCircuit,
    context: FinalizedContext<NoValue>,
    target_sizes: &ComponentSizes,
    shared_config: &SharedConfig,
    fri_params: FriParams,
    caches: &Caches,
) -> Result<CircuitProver, SetupError> {
    check_fits(circuit, &raw_component_sizes(&context), target_sizes)?;
    let prover = pad_and_build_prover(context, target_sizes, fri_params, caches);
    let layout = prover.preprocessed_circuit().preprocessed_trace.log_sizes();
    if layout != shared_config.preprocessed_column_log_sizes {
        return Err(SetupError::LayoutMismatch { circuit });
    }
    Ok(prover)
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
