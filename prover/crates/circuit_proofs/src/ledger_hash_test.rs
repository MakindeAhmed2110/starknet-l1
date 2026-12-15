//! The in-circuit ledger hash against the native one, on the same tags and data.

use circuit_common::N_RESERVED;
use circuits::context::{Context, Var};
use circuits::ivalue::IValue;
use ledger_core::authorization::ADDRESS_TAG;
use ledger_core::{LedgerHash, LedgerHasher};
use starknet_pq_authorization_proof::AUTHORIZATION_LIST_TAG;
use stwo::core::fields::qm31::QM31;

use crate::byte_wires::guess_bytes;
use crate::ledger_hash::ledger_hash;

#[test]
fn test_ledger_hash_gadget_matches_the_native_ledger_hash() {
    // The two tags the leaf circuit hashes under, and data lengths on both sides of a word and
    // of a 64-byte block, the empty data included.
    for domain in [ADDRESS_TAG, AUTHORIZATION_LIST_TAG] {
        for num_bytes in [0, 1, 3, 4, 33, 63, 64, 65, 200] {
            let data: Vec<u8> = (0..num_bytes)
                .map(|index| u8::try_from((index * 41 + 5) % 256).expect("below 256"))
                .collect();
            let mut context = Context::<QM31>::new(N_RESERVED);
            let data_bytes = guess_bytes(&mut context, &data);
            let digest = ledger_hash(&mut context, domain, &data_bytes);
            let expected = LedgerHasher::hash(domain, &data);
            for (index, word) in expected.as_bytes().chunks_exact(4).enumerate() {
                let word = u32::from_le_bytes(word.try_into().expect("4-byte chunk"));
                assert_eq!(
                    context.get(*digest.0[index].raw()),
                    *QM31::pack_u32(word).raw(),
                    "{} with {num_bytes} bytes, word {index}",
                    domain.as_str()
                );
            }
            let outputs: Vec<Var> = digest.0.iter().map(|word| *word.raw()).collect();
            context.set_outputs(&outputs);
            assert!(
                context.finalize(false).is_circuit_valid(),
                "{} with {num_bytes} bytes",
                domain.as_str()
            );
        }
    }
}
