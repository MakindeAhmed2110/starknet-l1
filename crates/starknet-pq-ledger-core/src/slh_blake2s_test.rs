//! The BLAKE2s instantiation: its preimages spelled out byte by byte (no official vectors exist
//! for it), and signatures under it. The algorithms themselves are checked against the FIPS 205
//! vectors in `slh_dsa_test`.

#![expect(
    clippy::disallowed_types,
    reason = "checks SLH-BLAKE2s against BLAKE2s itself"
)]

use blake2::Digest as _;

use crate::slh_blake2s::{
    Blake2sSlh, F_TAG, H_MSG_MGF1_TAG, H_MSG_TAG, H_TAG, PRF_MSG_TAG, PRF_TAG, T_TAG, adrs_words,
};
use crate::slh_dsa::{
    Adrs, AdrsType, FAST_128, N, SMALL_128, SecretKey, SlhHash, keygen_internal, sign_internal,
    verify_internal,
};

/// BLAKE2s-256 of `parts`, concatenated, with no framing: the plain hash the instantiation is
/// built on.
fn blake2s(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = blake2::Blake2s256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

fn sample_adrs() -> Adrs {
    Adrs {
        layer: 3,
        tree: 0x0012_3456_789a_bcde,
        kind: AdrsType::Tree as u32,
        keypair: 0x1ff,
        chain_or_height: 7,
        hash_or_index: 0xdead_beef,
    }
}

#[test]
fn test_tags_are_pinned_and_eight_bytes() {
    let tags = [
        F_TAG,
        H_TAG,
        T_TAG,
        PRF_TAG,
        PRF_MSG_TAG,
        H_MSG_TAG,
        H_MSG_MGF1_TAG,
    ];
    let names: Vec<&str> = tags.iter().map(|tag| tag.as_str()).collect();
    assert_eq!(
        names,
        [
            "SLH-F/v0", "SLH-H/v0", "SLH-T/v0", "SLH-P/v0", "SLH-R/v0", "SLH-D/v0", "SLH-M/v0"
        ]
    );
}

#[test]
fn test_address_packs_into_five_little_endian_words() {
    assert_eq!(
        adrs_words(&sample_adrs()),
        [
            3 | (2 << 16),
            0x789a_bcde,
            0x0012_3456,
            0x1ff | (7 << 16),
            0xdead_beef
        ]
    );
}

#[test]
fn test_f_hashes_one_block_of_framing_seed_address_and_value() {
    let pk_seed = [0x11; N];
    let value = [0x22; N];
    let mut address = Vec::new();
    for word in [
        3u32 | (2 << 16),
        0x789a_bcde,
        0x0012_3456,
        0x1ff | (7 << 16),
        0xdead_beef,
    ] {
        address.extend(word.to_le_bytes());
    }
    let framing = [8u8, 0, 0, 0, b'S', b'L', b'H', b'-', b'F', b'/', b'v', b'0'];
    let preimage = [framing.as_slice(), &pk_seed, &address, &value].concat();
    // One BLAKE2s block: the circuit relies on it.
    assert_eq!(preimage.len(), 64);
    assert_eq!(
        Blake2sSlh::f(&pk_seed, &sample_adrs(), &value).as_slice(),
        &blake2s(&[&preimage])[..N]
    );
}

#[test]
fn test_h_t_prf_and_prf_msg_hash_their_inputs_under_their_tags() {
    let pk_seed = [0x11; N];
    let adrs = sample_adrs();
    let address: Vec<u8> = adrs_words(&adrs)
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let framing = |tag: &str| [[8u8, 0, 0, 0].as_slice(), tag.as_bytes()].concat();
    let (left, right) = ([0x33; N], [0x44; N]);
    assert_eq!(
        Blake2sSlh::h(&pk_seed, &adrs, &left, &right).as_slice(),
        &blake2s(&[&framing("SLH-H/v0"), &pk_seed, &address, &left, &right])[..N]
    );
    assert_eq!(
        Blake2sSlh::t(&pk_seed, &adrs, &[left, right, left]).as_slice(),
        &blake2s(&[
            &framing("SLH-T/v0"),
            &pk_seed,
            &address,
            &left,
            &right,
            &left
        ])[..N]
    );
    assert_eq!(
        Blake2sSlh::prf(&pk_seed, &[0x55; N], &adrs).as_slice(),
        &blake2s(&[&framing("SLH-P/v0"), &pk_seed, &address, &[0x55; N]])[..N]
    );
    assert_eq!(
        Blake2sSlh::prf_msg(&[0x66; N], &[0x77; N], b"message").as_slice(),
        &blake2s(&[&framing("SLH-R/v0"), &[0x66; N], &[0x77; N], b"message"])[..N]
    );
}

#[test]
fn test_h_msg_128s_is_the_first_thirty_bytes_of_one_call() {
    let digest = Blake2sSlh::h_msg(
        &[1; N],
        &[2; N],
        &[3; N],
        b"message",
        SMALL_128.digest_bytes,
    );
    let framing = [[8u8, 0, 0, 0].as_slice(), b"SLH-D/v0"].concat();
    assert_eq!(
        &digest[..30],
        &blake2s(&[&framing, &[1; N], &[2; N], &[3; N], b"message"])[..30]
    );
    // The buffer holds the longest digest of the sets; past this set's m it is zero.
    assert_eq!(&digest[30..], &[0; 4]);
}

#[test]
fn test_h_msg_128f_is_the_fips_sha2_shape_over_blake2s() {
    // 128f needs m = 34 bytes; BLAKE2s outputs 32. FIPS 205's SHA-2 shape (Section 11.2.1) with
    // BLAKE2s for SHA-256: the inputs are compressed once into a 32-byte inner digest under SLH-D,
    // then MGF1 under SLH-M stretches the seed R || PK.seed || inner, a 4-byte big-endian counter
    // per block. The output is BLAKE2s(seed || 0) then the first 2 bytes of BLAKE2s(seed || 1).
    let digest_bytes = FAST_128.digest_bytes;
    assert_eq!(digest_bytes, 34);
    let (randomizer, pk_seed, pk_root) = ([1u8; N], [2u8; N], [3u8; N]);
    let h_msg_output = Blake2sSlh::h_msg(&randomizer, &pk_seed, &pk_root, b"message", digest_bytes);
    let h_msg_framing = [[8u8, 0, 0, 0].as_slice(), b"SLH-D/v0"].concat();
    let mgf1_framing = [[8u8, 0, 0, 0].as_slice(), b"SLH-M/v0"].concat();
    let inner = blake2s(&[&h_msg_framing, &randomizer, &pk_seed, &pk_root, b"message"]);
    let seed = [randomizer.as_slice(), &pk_seed, &inner].concat();
    let block0 = blake2s(&[&mgf1_framing, &seed, &0u32.to_be_bytes()]);
    let block1 = blake2s(&[&mgf1_framing, &seed, &1u32.to_be_bytes()]);
    let expected: Vec<u8> = [block0.as_slice(), &block1[..2]].concat();
    assert_eq!(h_msg_output.as_slice(), expected.as_slice());
}

#[test]
fn test_blake2s_128f_signatures_verify_for_their_message_and_key_only() {
    let key = SecretKey {
        sk_seed: [4; N],
        sk_prf: [5; N],
        pk_seed: [6; N],
        pk_root: keygen_internal::<Blake2sSlh>(&FAST_128, &[4; N], &[6; N]),
    };
    let signature = sign_internal::<Blake2sSlh>(&FAST_128, b"message", &key, &key.pk_seed);
    assert_eq!(signature.len(), 17_088);
    assert!(verify_internal::<Blake2sSlh>(
        &FAST_128,
        b"message",
        &signature,
        &key.pk_seed,
        &key.pk_root
    ));
    assert!(!verify_internal::<Blake2sSlh>(
        &FAST_128,
        b"messagf",
        &signature,
        &key.pk_seed,
        &key.pk_root
    ));
    // A 128f signature does not verify under the default 128s path (wrong length).
    assert!(!verify_internal::<Blake2sSlh>(
        &SMALL_128,
        b"message",
        &signature,
        &key.pk_seed,
        &key.pk_root
    ));
}

#[test]
fn test_signatures_verify_for_their_message_and_key_only() {
    let key = SecretKey {
        sk_seed: [1; N],
        sk_prf: [2; N],
        pk_seed: [3; N],
        pk_root: keygen_internal::<Blake2sSlh>(&SMALL_128, &[1; N], &[3; N]),
    };
    let signature = sign_internal::<Blake2sSlh>(&SMALL_128, b"message", &key, &key.pk_seed);
    assert_eq!(signature.len(), SMALL_128.signature_bytes());
    assert!(verify_internal::<Blake2sSlh>(
        &SMALL_128,
        b"message",
        &signature,
        &key.pk_seed,
        &key.pk_root
    ));
    assert!(!verify_internal::<Blake2sSlh>(
        &SMALL_128,
        b"messagf",
        &signature,
        &key.pk_seed,
        &key.pk_root
    ));
    assert!(!verify_internal::<Blake2sSlh>(
        &SMALL_128,
        b"message",
        &signature,
        &key.pk_seed,
        &[0; N]
    ));
    // Every part of the signature matters: the randomizer, the FORS signature, and the last
    // XMSS signature's authentication path.
    for index in [0, N, SMALL_128.signature_bytes() - 1] {
        let mut tampered = signature.clone();
        tampered[index] ^= 1;
        assert!(
            !verify_internal::<Blake2sSlh>(
                &SMALL_128,
                b"message",
                &tampered,
                &key.pk_seed,
                &key.pk_root
            ),
            "byte {index}"
        );
    }
    // Deterministic: signing again gives the same bytes.
    assert_eq!(
        sign_internal::<Blake2sSlh>(&SMALL_128, b"message", &key, &key.pk_seed),
        signature
    );
}
