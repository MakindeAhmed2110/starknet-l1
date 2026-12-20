//! Fixed public inputs and fake signing keys for the committed two-signature proof.

use starknet_pq_ledger_core::{SignatureScheme, SigningKey, TxHash};

use crate::FakeRng;

/// The proof covers two transaction hashes, independent of how a transaction encodes today.
/// Keep these inputs shared between the stable verifier and the proof reproduction test.
/// The hashes are the first two transaction hashes from generator seed 41 at commit 3badc821.
pub fn proof_vector_inputs() -> [(TxHash, SigningKey); 2] {
    let first = TxHash::from([
        0x3b, 0xe9, 0x71, 0xce, 0xa1, 0xc1, 0x09, 0xe8, 0x12, 0xa6, 0xbf, 0x1f, 0xb5, 0xfa, 0x91,
        0xd4, 0x26, 0x00, 0xa7, 0x05, 0xdd, 0x20, 0xae, 0x4c, 0x3f, 0xc9, 0xc5, 0x3e, 0x78, 0x03,
        0x30, 0xdf,
    ]);
    let second = TxHash::from([
        0x67, 0xe3, 0x10, 0xf7, 0xc3, 0x8d, 0xba, 0x4a, 0x8c, 0x0b, 0x24, 0x21, 0x9f, 0x24, 0x3f,
        0xca, 0xf4, 0xc9, 0x8a, 0x19, 0x2b, 0xfe, 0x9b, 0x19, 0x28, 0xef, 0x2d, 0xc1, 0x7e, 0x0d,
        0x98, 0x7b,
    ]);
    // The first fake account drew 48 bytes, then five u64 draws for the action kind,
    // delay, nonce, price and priority. The second account therefore starts at byte 88.
    let mut stream = FakeRng::from_seed(41);
    let scheme = SignatureScheme::SlhBlake2s128s;
    let first_key = SigningKey::from_seed(scheme, &stream.bytes(scheme.seed_bytes()))
        .expect("the fake stream supplies a full seed");
    stream.bytes(5 * 8);
    let second_key = SigningKey::from_seed(scheme, &stream.bytes(scheme.seed_bytes()))
        .expect("the fake stream supplies a full seed");
    [(first, first_key), (second, second_key)]
}
