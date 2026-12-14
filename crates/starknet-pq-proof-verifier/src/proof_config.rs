//! What an authorization proof tree is built from. The prover and the verifier must use the same
//! config: it fixes both circuits of the tree, and with them every proof's layout.

use circuit_common::finalize::ComponentSizes;
use stwo::core::fri::FriConfig;

/// The parameters of an authorization proof tree.
///
/// Every circuit of the tree, the leaf and the fold, is padded to `target_sizes`, so every proof
/// has one layout and the fold verifies a leaf proof and a fold proof alike. Both circuits must
/// fit those sizes, which whoever builds them checks: the prover.
#[derive(Clone, Debug, PartialEq)]
pub struct AuthorizationProofConfig {
    /// Signatures one leaf proof verifies, at least 1.
    pub leaf_signatures: usize,
    /// FRI config of every proof of the tree.
    pub fri_config: FriConfig,
    /// Rows of each component every circuit of the tree is padded to, each a power of two.
    pub target_sizes: ComponentSizes,
}

impl AuthorizationProofConfig {
    /// The config proofs are made and checked with.
    ///
    /// - FRI: the config guarantees at least 100 bits of proven security in the Johnson radius
    ///   regime. At rate 1/2 a query gives log2(1 / sqrt(1/2)) = 0.5 bit, so the query phase
    ///   gives 153 × 0.5 + 27 bits of grinding = 103.5 bits. That count does not yet include the
    ///   commit phase, whose 24 bits of grinding the TODO below adds (design §8.1).
    /// - Target: a 2^23-row trace, which the fold sets: verifying two proofs at this FRI config
    ///   takes 5,336,800 BLAKE2s G-gate rows, 3,711,242 of `qm31_ops`, 978,654 of `m31_to_u32`,
    ///   533,680 of `triple_xor` and 122,376 of `eq`, which the targets are sized for.
    /// - Leaf: 22 signatures, the most those targets hold. A signature takes 5,869 `eq` rows and
    ///   338,400 G-gate rows (and 80 for the list), so 22 take 129,118 of the 2^17 `eq` rows and
    ///   7,444,880 of the 2^23 G-gate rows; 23 would not fit `eq`. A leaf is padded to the fold's
    ///   size whatever it holds.
    pub const STANDARD: Self = Self {
        leaf_signatures: 22,
        // TODO(leo-starkware): add 24 bit grinding in the commit phase of FRI once the stwo dependency is bumped.
        fri_config: FriConfig {
            pow_bits: 27,
            log_blowup_factor: 1,
            log_last_layer_degree_bound: 0,
            n_queries: 153,
            fold_step: 4,
        },
        target_sizes: ComponentSizes {
            eq: 1 << 17,
            qm31_ops: 1 << 22,
            m31_to_u32: 1 << 20,
            triple_xor: 1 << 20,
            blake_g_gate: 1 << 23,
        },
    };
}
