//! The BLAKE2s instantiation of SLH-DSA's six hash functions (FIPS 205 Section 4.1), with
//! BLAKE2s-256, the ledger's hash, in place of SHA-2 or SHAKE: verifying a signature is then a few
//! thousand BLAKE2s compressions, which a circuit proves with its native BLAKE2s gate. It serves
//! both parameter sets of `slh_dsa` (128s and 128f); the functions are
//! identical for the two, only `H_msg`'s output length differs.
//!
//! This is not a FIPS 205 instantiation, and no official vectors exist for it. The algorithms are
//! the `slh_dsa` module's, which pass the FIPS 205 vectors under SHAKE; only the instantiation
//! below is this repository's own. It follows FIPS 205's SHAKE instantiation (Section 11.1), every
//! function hashing its inputs concatenated, with two changes made for the circuit:
//!
//! 1. Each function is the ledger hash under its own 8-byte domain tag (see `hash`), so the
//!    framing before the inputs is 12 bytes and every input starts on a 32-bit word.
//! 2. The address is 20 bytes, five little-endian words, rather than FIPS 205's 32: the layer and
//!    the type share a word (low and high 16 bits), the tree takes two words (low, then high),
//!    the key pair and the chain address or tree height share a word, and the hash address or
//!    tree index takes the last. Every value either parameter set produces fits its field, which
//!    a compile-time check after [`adrs_words`] asserts.
//!
//! So `F(PK.seed, ADRS, M1)` hashes 12 + 16 + 20 + 16 = 64 bytes, one BLAKE2s block, as does
//! `PRF`; every output is cut to its first n = 16 bytes. `H_msg` returns the set's m bytes: for
//! 128s (m = 30) one truncated call under [`H_MSG_TAG`]; for 128f (m = 34), since one call gives
//! only 32, that call's digest seeds MGF1-BLAKE2s under [`H_MSG_MGF1_TAG`] in the FIPS 205 SHA-2
//! shape (see [`Blake2sSlh::h_msg`]). The hash is named here rather than through `LedgerHasher`,
//! since the circuit proves BLAKE2s and nothing else.
//!
//! `PRF` and `PRF_msg` take secrets: the buffers this module assembles them in are zeroized, but
//! the `blake2` hasher's own copy of its input is not, since `blake2` 0.10 has no zeroize support.

#![expect(
    clippy::disallowed_types,
    reason = "SLH-BLAKE2s is BLAKE2s by definition: it must not move with the ledger hash"
)]

use zeroize::{Zeroize, Zeroizing};

use crate::hash::{Blake2s256, DIGEST_BYTES, DomainTag, LedgerHash};
use crate::slh_dsa::{
    Adrs, AdrsType, FAST_128, LEN, MAX_MESSAGE_DIGEST_BYTES, N, Node, SMALL_128, SlhHash,
};

/// Domain tag of `F`, a chain step or FORS leaf.
pub const F_TAG: DomainTag = DomainTag::new("SLH-F/v0");
/// Domain tag of `H`, a tree node.
pub const H_TAG: DomainTag = DomainTag::new("SLH-H/v0");
/// Domain tag of `T_l`, a WOTS+ key or the FORS roots.
pub const T_TAG: DomainTag = DomainTag::new("SLH-T/v0");
/// Domain tag of `PRF`, a secret WOTS+ or FORS value.
pub const PRF_TAG: DomainTag = DomainTag::new("SLH-P/v0");
/// Domain tag of `PRF_msg`, the randomizer R.
pub const PRF_MSG_TAG: DomainTag = DomainTag::new("SLH-R/v0");
/// Domain tag of `H_msg`, the message digest.
pub const H_MSG_TAG: DomainTag = DomainTag::new("SLH-D/v0");
/// Domain tag of the MGF1 blocks that stretch `H_msg` past one digest (128f).
pub const H_MSG_MGF1_TAG: DomainTag = DomainTag::new("SLH-M/v0");

/// Words of an encoded address.
pub const ADRS_WORDS: usize = 5;

const _: () = {
    let tags = [
        F_TAG,
        H_TAG,
        T_TAG,
        PRF_TAG,
        PRF_MSG_TAG,
        H_MSG_TAG,
        H_MSG_MGF1_TAG,
    ];
    let mut index = 0;
    while index < tags.len() {
        assert!(
            tags[index].as_str().len() == 8,
            "8-byte tags keep inputs word-aligned"
        );
        index += 1;
    }
};

/// The address as five 32-bit words: layer | type << 16, the tree's low and high 32 bits,
/// key pair | (chain address or tree height) << 16, and the hash address or tree index. The four
/// fields that share a word fit 16 bits in every address the algorithms of `slh_dsa` build
/// under either parameter set, as the check after this function shows at compile time.
pub fn adrs_words(adrs: &Adrs) -> [u32; ADRS_WORDS] {
    let tree = adrs.tree.to_le_bytes();
    let (words, _) = tree.as_chunks::<4>();
    [
        adrs.layer | (adrs.kind << 16),
        u32::from_le_bytes(words[0]),
        u32::from_le_bytes(words[1]),
        adrs.keypair | (adrs.chain_or_height << 16),
        adrs.hash_or_index,
    ]
}

/// Values a 16-bit half of an address word holds: 0 to `HALF_WORD_VALUES - 1`.
const HALF_WORD_VALUES: usize = 1 << 16;

// The fields [`adrs_words`] packs in pairs stay under 16 bits for both parameter sets, so no two
// addresses share an encoding (FIPS 205 Section 4.2 gives each its own word). The layer is
// under d; the key pair indexes a leaf of one XMSS tree, under 2^h'; the chain address is
// under len, and a tree height is at most h' or a; the type is at most `ForsPrf`.
const _: () = {
    let parameter_sets = [&SMALL_128, &FAST_128];
    let mut index = 0;
    while index < parameter_sets.len() {
        let params = parameter_sets[index];
        assert!(params.layers <= HALF_WORD_VALUES, "a layer fits 16 bits");
        // An XMSS tree's height is then under 2^16 too.
        assert!(params.tree_height() <= 16, "a key pair fits 16 bits");
        assert!(
            params.fors_height < HALF_WORD_VALUES,
            "a FORS tree's height fits 16 bits"
        );
        index += 1;
    }
    assert!(LEN <= HALF_WORD_VALUES, "a chain address fits 16 bits");
    assert!(
        (AdrsType::ForsPrf as usize) < HALF_WORD_VALUES,
        "an address type fits 16 bits"
    );
};

/// The BLAKE2s instantiation of SLH-DSA's hash functions.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blake2sSlh;

impl SlhHash for Blake2sSlh {
    fn prf(pk_seed: &Node, sk_seed: &Node, adrs: &Adrs) -> Node {
        hash_n_fixed(PRF_TAG, pk_seed, adrs, [sk_seed])
    }

    fn prf_msg(sk_prf: &Node, opt_rand: &Node, message: &[u8]) -> Node {
        let data = Zeroizing::new([sk_prf.as_slice(), opt_rand, message].concat());
        truncate(Blake2s256::hash(PRF_MSG_TAG, &data).0)
    }

    /// `H_msg` to `m` bytes, the first `m` of the buffer. Starts with one BLAKE2s-256 call under [`H_MSG_TAG`] over
    /// `R || PK.seed || PK.root || M`, then:
    ///
    /// - `m <= 32` (128s, m = 30): that digest, truncated.
    /// - `m > 32` (128f, m = 34): the FIPS 205 SHA-2 shape (Section 11.2.1) with BLAKE2s for
    ///   SHA-256. MGF1 (RFC 2437 Section 10.2.1), under [`H_MSG_MGF1_TAG`], stretches the seed
    ///   `R || PK.seed || digest` to `m` with a 4-byte big-endian counter per 32-byte block (two
    ///   blocks for m = 34, counters 0 and 1).
    ///
    /// This follows FIPS 205's own construction — compress once, then MGF1 the short seed — rather
    /// than stretching `M` directly, for consistency with an analysed standard, not to save work:
    /// the extra hash it costs is immaterial for the short messages signed here.
    ///
    /// The inputs are public (R, the seeds, the message), so they are not zeroized. Neither the base
    /// instantiation nor the stretch is a NIST construction; both are this repository's own.
    fn h_msg(
        randomizer: &Node,
        pk_seed: &Node,
        pk_root: &Node,
        message: &[u8],
        m: usize,
    ) -> [u8; MAX_MESSAGE_DIGEST_BYTES] {
        let input = [randomizer.as_slice(), pk_seed, pk_root, message].concat();
        let digest = Blake2s256::hash(H_MSG_TAG, &input).0;
        let mut out = [0; MAX_MESSAGE_DIGEST_BYTES];
        if m <= DIGEST_BYTES {
            out[..m].copy_from_slice(&digest[..m]);
            return out;
        }
        let seed = [randomizer.as_slice(), pk_seed, &digest].concat();
        for (counter, block) in (0u32..).zip(out[..m].chunks_mut(DIGEST_BYTES)) {
            let stretched = Blake2s256::hash(
                H_MSG_MGF1_TAG,
                &[seed.as_slice(), &counter.to_be_bytes()].concat(),
            )
            .0;
            block.copy_from_slice(&stretched[..block.len()]);
        }
        out
    }

    fn f(pk_seed: &Node, adrs: &Adrs, value: &Node) -> Node {
        hash_n_fixed(F_TAG, pk_seed, adrs, [value])
    }

    fn h(pk_seed: &Node, adrs: &Adrs, left: &Node, right: &Node) -> Node {
        hash_n_fixed(H_TAG, pk_seed, adrs, [left, right])
    }

    fn t(pk_seed: &Node, adrs: &Adrs, values: &[Node]) -> Node {
        let adrs_bytes = adrs_bytes(adrs);
        let mut parts: Vec<&[u8]> = Vec::with_capacity(2 + values.len());
        parts.push(pk_seed);
        parts.push(&adrs_bytes);
        parts.extend(values.iter().map(|value| value.as_slice()));
        hash_n(T_TAG, &parts)
    }
}

/// The address's 20 bytes: its words, little-endian.
fn adrs_bytes(adrs: &Adrs) -> [u8; 4 * ADRS_WORDS] {
    let mut bytes = [0; 4 * ADRS_WORDS];
    for (chunk, word) in bytes
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(adrs_words(adrs))
    {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// The first n bytes of the ledger hash of `parts`, concatenated, under `tag`.
fn hash_n(tag: DomainTag, parts: &[&[u8]]) -> Node {
    truncate(Blake2s256::hash(tag, &parts.concat()).0)
}

/// The first n bytes of the ledger hash under `tag` of the public seed, the address and the
/// `M` values, assembled on the stack, which is zeroized after: `F`, `PRF` and `H`, millions of
/// calls per signature.
fn hash_n_fixed<const VALUES: usize>(
    tag: DomainTag,
    pk_seed: &Node,
    adrs: &Adrs,
    values: [&Node; VALUES],
) -> Node {
    const HEADER: usize = N + 4 * ADRS_WORDS;
    let mut data = [0u8; HEADER + 2 * N];
    data[..N].copy_from_slice(pk_seed);
    data[N..HEADER].copy_from_slice(&adrs_bytes(adrs));
    for (chunk, value) in data[HEADER..].as_chunks_mut::<N>().0.iter_mut().zip(values) {
        chunk.copy_from_slice(value);
    }
    let node = truncate(Blake2s256::hash(tag, &data[..HEADER + VALUES * N]).0);
    data.zeroize();
    node
}

fn truncate(digest: [u8; 32]) -> Node {
    digest[..N]
        .try_into()
        .expect("a 32-byte digest has n bytes")
}

#[cfg(test)]
#[path = "slh_blake2s_test.rs"]
mod slh_blake2s_test;
