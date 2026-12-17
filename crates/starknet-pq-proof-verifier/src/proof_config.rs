//! What an authorization proof tree is built from. The prover and the verifier must use the same
//! config: it fixes the tree's three circuits, and with them the layout of the leaves' proofs and
//! that of the folds', which every proof a verifier is given has.

use circuit_common::finalize::ComponentSizes;
use stwo::core::fri::FriConfig;

/// The parameters of an authorization proof tree.
///
/// The tree has three circuits (see `authorization_tree`): the leaf, padded to
/// `leaf_target_sizes`; the leaf fold, which verifies two leaf proofs; and the fold, which
/// verifies two proofs of either fold. Both folds are padded to `fold_target_sizes`, so they
/// share one layout and the fold verifies a proof of either alike. A leaf may be larger than a
/// fold: a fold's rows grow little with the size of the proofs it verifies. Every circuit must
/// fit its sizes, which whoever builds them checks: the prover.
#[derive(Clone, Debug, PartialEq)]
pub struct AuthorizationProofConfig {
    /// Signatures one leaf proof verifies, at least 1.
    pub leaf_signatures: usize,
    /// FRI config of every proof of the tree.
    pub fri_config: FriConfig,
    /// Rows of each component the leaf is padded to, each a power of two.
    pub leaf_target_sizes: ComponentSizes,
    /// Rows of each component both folds are padded to, each a power of two: the layout of
    /// every proof a verifier is given.
    pub fold_target_sizes: ComponentSizes,
}

impl AuthorizationProofConfig {
    /// The config proofs are made and checked with.
    ///
    /// - FRI: the config guarantees at least 100 bits of proven security in the Johnson radius
    ///   regime. At rate 1/2 a query gives log2(1 / sqrt(1/2)) = 0.5 bit, so the query phase
    ///   gives 153 × 0.5 + 27 bits of grinding = 103.5 bits. That count does not yet include the
    ///   commit phase, whose 24 bits of grinding the TODO below adds (design §8.1).
    /// - Folds: a 2^23-row trace. Verifying two leaf proofs at this FRI config takes 5,998,080
    ///   BLAKE2s G-gate rows, 4,068,061 of `qm31_ops`, 1,088,886 of `m31_to_u32`, 599,808 of
    ///   `triple_xor` and 125,844 of `eq`, which the fold targets are sized for; verifying two
    ///   fold proofs takes fewer (5,336,800 G-gate rows).
    /// - Leaf: 99 signatures on a 2^25-row trace, the most it holds. A signature takes 338,400
    ///   G-gate rows (and 80 for the list), so 99 take 33,501,680 of the 2^25; 100 would not
    ///   fit. A leaf is padded to its targets whatever it holds, and its proof is folded at once
    ///   by the leaf fold, so no proof a verifier sees has its size.
    pub const STANDARD: Self = Self {
        leaf_signatures: 99,
        // TODO(leo-starkware): add 24 bit grinding in the commit phase of FRI once the stwo dependency is bumped.
        fri_config: FriConfig {
            pow_bits: 27,
            log_blowup_factor: 1,
            log_last_layer_degree_bound: 0,
            n_queries: 153,
            fold_step: 4,
        },
        leaf_target_sizes: ComponentSizes {
            eq: 1 << 20,
            qm31_ops: 1 << 23,
            m31_to_u32: 1 << 19,
            triple_xor: 1 << 22,
            blake_g_gate: 1 << 25,
        },
        fold_target_sizes: ComponentSizes {
            eq: 1 << 17,
            qm31_ops: 1 << 22,
            m31_to_u32: 1 << 21,
            triple_xor: 1 << 20,
            blake_g_gate: 1 << 23,
        },
    };
}
