//! The proof formats, by the one-byte tag a proof names its format with (design §8.1), each
//! with the config its proofs are made and checked with and the keys of its circuits.

use circuit_common::finalize::ComponentSizes;
use ledger_core::DIGEST_BYTES;
use starknet_pq_authorization_proof::STANDARD_PROOF_FORMAT;
use stwo::core::fri::FriConfig;

use crate::authorization_verifier::CircuitKeys;
use crate::proof_config::AuthorizationProofConfig;

/// The tag of [`ProofFormat::InsecureTest`].
pub const INSECURE_TEST_PROOF_FORMAT: u8 = 255;

/// A proof format: the parameters of the proofs a network uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProofFormat {
    /// [`AuthorizationProofConfig::STANDARD`]: 103.5 bits in the query phase of FRI, a
    /// 1,185,676-byte proof, about 93 GiB to prove.
    Standard,
    /// One signature per leaf padded to 2^19 G-gate rows, folds padded to 2^18, and 4 FRI queries
    /// with 10 bits of grinding: **no security at all**. The same circuits and tree, with a leaf
    /// of a larger layout than its folds', for tests and local runs on a laptop; never for a
    /// network that settles anything. A prover peaks at up to 4.2 GB (on lists of 1, 4 and 8
    /// signatures, holding the three circuits' commitments). Its proof is 33,056 bytes.
    InsecureTest,
}

impl ProofFormat {
    /// Every format this build knows.
    pub const ALL: [Self; 2] = [Self::Standard, Self::InsecureTest];

    /// The tag proofs of this format carry.
    pub const fn tag(self) -> u8 {
        match self {
            Self::Standard => STANDARD_PROOF_FORMAT,
            Self::InsecureTest => INSECURE_TEST_PROOF_FORMAT,
        }
    }

    /// The parameters proofs of this format are made and checked with.
    pub fn config(self) -> AuthorizationProofConfig {
        match self {
            Self::Standard => AuthorizationProofConfig::STANDARD,
            Self::InsecureTest => AuthorizationProofConfig {
                leaf_signatures: 1,
                fri_config: FriConfig {
                    pow_bits: 10,
                    log_blowup_factor: 1,
                    log_last_layer_degree_bound: 0,
                    n_queries: 4,
                    fold_step: 4,
                },
                leaf_target_sizes: ComponentSizes {
                    eq: 1 << 14,
                    qm31_ops: 1 << 18,
                    m31_to_u32: 1 << 15,
                    triple_xor: 1 << 17,
                    blake_g_gate: 1 << 19,
                },
                // At 4 queries, verifying two proofs takes 140,320 G-gate rows, 118,925 of
                // `qm31_ops`, 25,752 of `m31_to_u32`, 14,032 of `triple_xor` and 4,810 of `eq`.
                fold_target_sizes: ComponentSizes {
                    eq: 1 << 13,
                    qm31_ops: 1 << 17,
                    m31_to_u32: 1 << 15,
                    triple_xor: 1 << 14,
                    blake_g_gate: 1 << 18,
                },
            },
        }
    }

    /// The keys of the three circuits of this format's tree, pinned: what the circuits built
    /// from [`Self::config`] give at the proving revision of the workspace's `Cargo.toml`. Tests
    /// of the prover workspace build the circuits and compare
    /// (`test_the_pinned_insecure_test_keys_are_those_of_its_circuits`, and
    /// `test_the_pinned_standard_keys_are_those_of_its_circuits`, ignored for the 19 GB it takes:
    /// run it with `--run-ignored all`); a change to a circuit, to a config or to the proving
    /// revision changes them, and is a new format unless no network runs the old one.
    pub const fn circuit_keys(self) -> CircuitKeys {
        match self {
            Self::Standard => CircuitKeys {
                leaf_circuit_hash: digest_of_hex(
                    b"642d4aa2dea84ee881e1cfb29709aa216bb65d2f3f2de3120b789fa9143f8f69",
                ),
                leaf_fold_circuit_hash: digest_of_hex(
                    b"7cf9b20b1b473c1bbb5a89d57b4defb24d3ac447f451b3d970b38c11f4769478",
                ),
                fold_circuit_hash: digest_of_hex(
                    b"b7f0ced025556b29319acf1ab7c17c34d139371cbc90dbf0498b08a2242d5444",
                ),
                fold_root: digest_of_hex(
                    b"9078333e3bc05c104dd59459d800f5b5a79c9fc72df19cb1661f75935090a95c",
                ),
            },
            Self::InsecureTest => CircuitKeys {
                leaf_circuit_hash: digest_of_hex(
                    b"c21865a758068824cc0d13a2f2a8c7f20c99d01bf5f079eb4ff252bf83c19acc",
                ),
                leaf_fold_circuit_hash: digest_of_hex(
                    b"777da9c3eaff7272871f710b3853260ae40130ce56ef1438571393802d73da8c",
                ),
                fold_circuit_hash: digest_of_hex(
                    b"d05c42946ae2a7271304a153a6c9e4d994d1d6bfad27d0b4876163fd1b6123f2",
                ),
                fold_root: digest_of_hex(
                    b"9edca0ae6d3b54f091a0c5231a513b362b3416191a04a21522966b69b5d5fe18",
                ),
            },
        }
    }
}

/// The 32 bytes that `hex` writes as 64 lowercase hexadecimal digits. For the constants of
/// this module, which are compared with other tools' output digit by digit.
///
/// # Panics
///
/// At compile time, if `hex` is not 64 digits of `0-9a-f`.
const fn digest_of_hex(hex: &[u8; 2 * DIGEST_BYTES]) -> [u8; DIGEST_BYTES] {
    const fn digit(character: u8) -> u8 {
        match character {
            b'0'..=b'9' => character - b'0',
            b'a'..=b'f' => character - b'a' + 10,
            _ => panic!("not a lowercase hexadecimal digit"),
        }
    }
    let mut bytes = [0; DIGEST_BYTES];
    let mut index = 0;
    while index < DIGEST_BYTES {
        bytes[index] = digit(hex[2 * index]) << 4 | digit(hex[2 * index + 1]);
        index += 1;
    }
    bytes
}

#[cfg(test)]
#[path = "proof_format_test.rs"]
mod proof_format_test;
