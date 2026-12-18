//! SLH-BLAKE2s-128s, SLH-BLAKE2s-128f and SLH-DSA-SHA2-128s verification.
//! The three circuits share FIPS 205 Algorithm 20 (`slh_verify_internal`).
//!
//! The traversal mirrors `ledger_core::slh_dsa` step by step, with one change a circuit needs: a circuit has
//! a fixed shape, but a WOTS+ chain runs a number of steps its digit chooses. Each chain therefore
//! runs all w − 1 steps from its signature value, hash addresses `digit` to `digit + 14`, and a
//! one-hot selector picks the value after `w − 1 − digit` of them; the steps past it are unused.
//! The builder chooses the hash suite before constructing the tree constraints.
//!
//! At BLAKE2s-128s, about four thousand BLAKE2s compressions per signature: 3,689 F calls, 231 H calls of two
//! blocks, and the WOTS+ and FORS compressions.

use circuits::blake::blake2s_u32s;
use circuits::context::{Context, Var};
use circuits::ivalue::{IValue, qm31_from_u32s};
use circuits::ops::{add, cond_flip, eq, guess, mul, sub};
use circuits::wrappers::U32Wrapper;
use ledger_core::hash::domain_prefix;
use ledger_core::slh_blake2s::{ADRS_WORDS, F_TAG, H_MSG_MGF1_TAG, H_MSG_TAG, H_TAG, T_TAG};
use ledger_core::slh_dsa::{AdrsType, FAST_128, LEN, LEN1, N, Params, SMALL_128, W};
use ledger_core::{DIGEST_BYTES, DomainTag};

use crate::byte_wires::{
    Byte, Message, WORD_BYTES, Word, assert_bit, assert_equal_words, bits, constant_bytes,
    constant_word, from_bits, pack_limbs, small_word, word_bits, word_from_bits, word_limbs, words,
};
use crate::slh_sha2::{self, Sha2Hashes};

/// Words of an n-byte node.
pub const NODE_WORDS: usize = N / WORD_BYTES;

/// An n-byte node as words.
pub type NodeWords = [Word; NODE_WORDS];

/// A public key in the circuit: PK.seed and PK.root.
pub struct KeyWords {
    pub pk_seed: NodeWords,
    pub pk_root: NodeWords,
}

/// The tweakable hash functions F, H and T_l in the circuit, with their constant prefixes.
struct Blake2sHashes {
    pk_seed: NodeWords,
    f_prefix: Vec<Word>,
    h_prefix: Vec<Word>,
    t_prefix: Vec<Word>,
}

impl Blake2sHashes {
    fn new<Value: IValue>(context: &mut Context<Value>, pk_seed: NodeWords) -> Self {
        Self {
            pk_seed,
            f_prefix: tag_words(context, F_TAG),
            h_prefix: tag_words(context, H_TAG),
            t_prefix: tag_words(context, T_TAG),
        }
    }

    /// `prefix || PK.seed || ADRS || values`, hashed and cut to n bytes.
    fn hash<Value: IValue>(
        &self,
        context: &mut Context<Value>,
        prefix: &[Word],
        adrs: &[Word; ADRS_WORDS],
        values: &[NodeWords],
    ) -> NodeWords {
        let mut message: Vec<Word> = prefix.to_vec();
        message.extend_from_slice(&self.pk_seed);
        message.extend_from_slice(adrs);
        for value in values {
            message.extend_from_slice(value);
        }
        let num_bytes = message.len() * WORD_BYTES;
        let digest = blake2s_u32s(context, message, num_bytes);
        std::array::from_fn(|index| digest.0[index])
    }
}

enum Hashes {
    Blake2s(Blake2sHashes),
    Sha2(Sha2Hashes),
}

impl Hashes {
    fn f<Value: IValue>(
        &self,
        context: &mut Context<Value>,
        adrs: &[Word; ADRS_WORDS],
        value: &NodeWords,
    ) -> NodeWords {
        match self {
            Self::Blake2s(hashes) => {
                hashes.hash(context, &hashes.f_prefix, adrs, std::slice::from_ref(value))
            }
            Self::Sha2(hashes) => hashes.hash(context, adrs, std::slice::from_ref(value)),
        }
    }

    fn h<Value: IValue>(
        &self,
        context: &mut Context<Value>,
        adrs: &[Word; ADRS_WORDS],
        left: &NodeWords,
        right: &NodeWords,
    ) -> NodeWords {
        match self {
            Self::Blake2s(hashes) => hashes.hash(context, &hashes.h_prefix, adrs, &[*left, *right]),
            Self::Sha2(hashes) => hashes.hash(context, adrs, &[*left, *right]),
        }
    }

    fn t<Value: IValue>(
        &self,
        context: &mut Context<Value>,
        adrs: &[Word; ADRS_WORDS],
        values: &[NodeWords],
    ) -> NodeWords {
        match self {
            Self::Blake2s(hashes) => hashes.hash(context, &hashes.t_prefix, adrs, values),
            Self::Sha2(hashes) => hashes.hash(context, adrs, values),
        }
    }
}

/// The ledger hash's framing of `tag` as constant words: 8-byte tags make it three.
fn tag_words<Value: IValue>(context: &mut Context<Value>, tag: DomainTag) -> Vec<Word> {
    let prefix = domain_prefix(tag);
    assert_eq!(
        prefix.len() % WORD_BYTES,
        0,
        "8-byte tags frame to whole words"
    );
    prefix
        .chunks_exact(WORD_BYTES)
        .map(|chunk| {
            constant_word(
                context,
                u32::from_le_bytes(chunk.try_into().expect("four bytes")),
            )
        })
        .collect()
}

/// The address words that do not change along a tree: the first word, layer | type << 16, and
/// the tree's two words.
struct TreeAddress {
    first: Word,
    tree_low: Word,
    tree_high: Word,
}

impl TreeAddress {
    fn new<Value: IValue>(
        context: &mut Context<Value>,
        layer: usize,
        kind: AdrsType,
        tree: &(Word, Word),
    ) -> Self {
        let first = constant_word(
            context,
            u32::try_from(layer).expect("the layer index fits the address word")
                | ((kind as u32) << 16),
        );
        Self {
            first,
            tree_low: tree.0,
            tree_high: tree.1,
        }
    }

    /// The full address with key pair | (chain or height) << 16 as `pair` and the hash address or
    /// tree index as `last`.
    fn with(&self, pair: Word, last: Word) -> [Word; ADRS_WORDS] {
        [self.first, self.tree_low, self.tree_high, pair, last]
    }
}

/// The tree address of a value given by its bits, least significant first, as two words.
fn tree_words<Value: IValue>(context: &mut Context<Value>, tree_bits: &[Var]) -> (Word, Word) {
    let split = tree_bits.len().min(32);
    (
        word_from_bits(context, &tree_bits[..split]),
        word_from_bits(context, &tree_bits[split..]),
    )
}

/// The node at word offset `offset` of the signature.
fn node(signature: &[Word], offset: usize) -> NodeWords {
    std::array::from_fn(|index| signature[offset + index])
}

/// The constant field element `value`.
fn constant<Value: IValue>(context: &mut Context<Value>, value: usize) -> Var {
    let value = u32::try_from(value).expect("SLH parameters and tree indices fit one word");
    context.constant(qm31_from_u32s(value, 0, 0, 0))
}

/// Constrain a BLAKE2s signature under the parameter set fixed when the circuit is built.
/// The witness cannot choose the parameter set.
///
/// # Panics
///
/// The circuit builder must supply [`SMALL_128`] or [`FAST_128`] and a whole signature.
pub fn verify_blake2s_signature<Value: IValue>(
    context: &mut Context<Value>,
    params: &Params,
    key: &KeyWords,
    signature: &[Word],
    message: &[Byte],
) {
    assert!(
        matches!(*params, SMALL_128 | FAST_128),
        "unsupported SLH parameters"
    );
    assert_eq!(
        signature.len(),
        params.signature_bytes() / WORD_BYTES,
        "a whole signature"
    );
    let hashes = Hashes::Blake2s(Blake2sHashes::new(context, key.pk_seed));
    let digest = message_digest(context, params, &node(signature, 0), key, message);
    verify_tree(context, params, key, signature, &hashes, &digest);
}

/// Constrain an SLH-DSA-SHA2-128s signature over the complete FIPS 205 message.
///
/// # Panics
///
/// The circuit builder must supply exactly one 128s signature.
pub fn verify_sha2_128s_signature<Value: IValue>(
    context: &mut Context<Value>,
    key: &KeyWords,
    signature: &[Word],
    message: &[Byte],
) {
    assert_eq!(
        signature.len(),
        SMALL_128.signature_bytes() / WORD_BYTES,
        "a whole signature"
    );
    let hashes = Hashes::Sha2(Sha2Hashes::new(context, &key.pk_seed));
    let digest = slh_sha2::message_digest(context, &SMALL_128, &node(signature, 0), key, message);
    verify_tree(context, &SMALL_128, key, signature, &hashes, &digest);
}

fn verify_tree<Value: IValue>(
    context: &mut Context<Value>,
    params: &Params,
    key: &KeyWords,
    signature: &[Word],
    hashes: &Hashes,
    digest: &[Word],
) {
    // Read H_msg(R, PK.seed, PK.root, M) as one big-endian bit stream.
    let digest_bits: Vec<Vec<Var>> = digest
        .iter()
        .map(|word| word_bits(context, *word))
        .collect();
    // Bit `position` of the stream: byte position / 8, from its most significant bit.
    let stream_bit = |position: usize| -> Var {
        let byte = position / 8;
        let bit_in_word = 8 * (byte % WORD_BYTES) + 7 - position % 8;
        digest_bits[byte / WORD_BYTES][bit_in_word]
    };
    // FIPS 205 Algorithm 20, lines 6 to 9. Take the low bits of each big-endian
    // byte run. The leaf occupies two bytes for 128s but only one for 128f.
    let tree_height = params.tree_height();
    let tree_end = 8 * (params.md_bytes() + params.tree_index_bytes());
    let tree_bits: Vec<Var> = (0..params.full_height - tree_height)
        .map(|position| stream_bit(tree_end - 1 - position))
        .collect();
    let leaf_end = tree_end + 8 * params.leaf_index_bytes();
    let leaf_bits: Vec<Var> = (0..tree_height)
        .map(|position| stream_bit(leaf_end - 1 - position))
        .collect();

    // FORS (Algorithm 17).
    let bottom_tree = tree_words(context, &tree_bits);
    let bottom_leaf = from_bits(context, &leaf_bits);
    let fors_tree = TreeAddress::new(context, 0, AdrsType::ForsTree, &bottom_tree);
    let mut roots = Vec::with_capacity(params.fors_trees);
    for tree_index in 0..params.fors_trees {
        // Read each FORS index from the big-endian stream, least significant bit first.
        let index_bits: Vec<Var> = (0..params.fors_height)
            .map(|position| {
                stream_bit(params.fors_height * tree_index + params.fors_height - 1 - position)
            })
            .collect();
        let tree_signature_offset = NODE_WORDS * (1 + tree_index * (1 + params.fors_height));
        let base = constant(context, tree_index << params.fors_height);
        let index = from_bits(context, &index_bits);
        let leaf_position = add(context, base, index);
        let height_zero = constant(context, 0);
        let pair = pack_limbs(context, bottom_leaf, height_zero);
        let adrs = fors_tree.with(pair, small_word(leaf_position));
        let secret = node(signature, tree_signature_offset);
        let mut current = hashes.f(context, &adrs, &secret);
        for height in 0..params.fors_height {
            let sibling = node(signature, tree_signature_offset + NODE_WORDS * (1 + height));
            let (left, right) = ordered(context, index_bits[height], &current, &sibling);
            // The parent's index: tree_index · 2^(a − height − 1) + (index >> (height + 1)).
            let parent_base = constant(context, tree_index << (params.fors_height - height - 1));
            let parent_offset = from_bits(context, &index_bits[height + 1..]);
            let parent_index = add(context, parent_base, parent_offset);
            let parent_height = constant(context, height + 1);
            let pair = pack_limbs(context, bottom_leaf, parent_height);
            let adrs = fors_tree.with(pair, small_word(parent_index));
            current = hashes.h(context, &adrs, &left, &right);
        }
        roots.push(current);
    }
    let roots_address = TreeAddress::new(context, 0, AdrsType::ForsRoots, &bottom_tree);
    let zero = constant(context, 0);
    let pair = pack_limbs(context, bottom_leaf, zero);
    let adrs = roots_address.with(pair, small_word(zero));
    let mut current = hashes.t(context, &adrs, &roots);

    // The hypertree (Algorithms 13 and 11).
    let hypertree_offset = NODE_WORDS * (1 + params.fors_trees * (1 + params.fors_height));
    for layer in 0..params.layers {
        let (layer_tree_bits, layer_leaf_bits) = if layer == 0 {
            (&tree_bits[..], &leaf_bits[..])
        } else {
            (
                &tree_bits[tree_height * layer..],
                &tree_bits[tree_height * (layer - 1)..tree_height * layer],
            )
        };
        let layer_tree = tree_words(context, layer_tree_bits);
        let layer_leaf = from_bits(context, layer_leaf_bits);
        let xmss_offset = hypertree_offset + layer * NODE_WORDS * (LEN + tree_height);

        // WOTS+ (Algorithm 8): every chain to its end, then T_len.
        let digits = wots_digits(context, &current);
        let chain_address = TreeAddress::new(context, layer, AdrsType::WotsHash, &layer_tree);
        let mut ends = Vec::with_capacity(LEN);
        for (chain_index, digit) in digits.iter().enumerate() {
            let chain_constant = constant(context, chain_index);
            let pair = pack_limbs(context, layer_leaf, chain_constant);
            let mut values = vec![node(signature, xmss_offset + NODE_WORDS * chain_index)];
            for step in 0..W - 1 {
                let step_constant = constant(context, step);
                let hash_address = add(context, *digit, step_constant);
                let adrs = chain_address.with(pair, small_word(hash_address));
                let next = hashes.f(context, &adrs, &values[step]);
                values.push(next);
            }
            ends.push(select_chain_end(context, *digit, &values));
        }
        let pk_address = TreeAddress::new(context, layer, AdrsType::WotsPk, &layer_tree);
        let pair = pack_limbs(context, layer_leaf, zero);
        let adrs = pk_address.with(pair, small_word(zero));
        current = hashes.t(context, &adrs, &ends);

        // The authentication path to the tree's root.
        let tree_address = TreeAddress::new(context, layer, AdrsType::Tree, &layer_tree);
        for height in 0..tree_height {
            let sibling = node(signature, xmss_offset + NODE_WORDS * (LEN + height));
            let (left, right) = ordered(context, layer_leaf_bits[height], &current, &sibling);
            let parent_index = from_bits(context, &layer_leaf_bits[height + 1..]);
            let parent_height = constant(context, height + 1);
            let pair = pack_limbs(context, zero, parent_height);
            let adrs = tree_address.with(pair, small_word(parent_index));
            current = hashes.h(context, &adrs, &left, &right);
        }
    }
    assert_equal_words(context, &current, &key.pk_root);
}

/// The words containing H_msg, with any unused high bytes of the last word ignored.
/// Matches `Blake2sSlh::h_msg`. For 128f, both blocks come from MGF1, including
/// the first 32 bytes. Its seed contains the initial digest, not the full message.
fn message_digest<Value: IValue>(
    context: &mut Context<Value>,
    params: &Params,
    randomizer: &NodeWords,
    key: &KeyWords,
    message: &[Byte],
) -> Vec<Word> {
    let mut input = Message::new();
    input.push_bytes(context, &constant_bytes(&domain_prefix(H_MSG_TAG)));
    input.push_words(randomizer);
    input.push_words(&key.pk_seed);
    input.push_words(&key.pk_root);
    input.push_bytes(context, message);
    let digest = input.hash(context);
    if params.digest_bytes <= DIGEST_BYTES {
        return digest.0.to_vec();
    }

    let prefix = constant_bytes(&domain_prefix(H_MSG_MGF1_TAG));
    let mut output = Vec::new();
    for counter in (0_u32..).take(params.digest_bytes.div_ceil(DIGEST_BYTES)) {
        let mut block = Message::new();
        block.push_bytes(context, &prefix);
        block.push_words(randomizer);
        block.push_words(&key.pk_seed);
        block.push_words(&digest.0);
        block.push_bytes(context, &constant_bytes(&counter.to_be_bytes()));
        output.extend(block.hash(context).0);
    }
    output.truncate(params.digest_bytes.div_ceil(WORD_BYTES));
    output
}

/// `(node, sibling)` if `node_is_right` is 0, `(sibling, node)` if it is 1: the children in order.
fn ordered<Value: IValue>(
    context: &mut Context<Value>,
    node_is_right: Var,
    node: &NodeWords,
    sibling: &NodeWords,
) -> (NodeWords, NodeWords) {
    let mut left = *node;
    let mut right = *sibling;
    for index in 0..NODE_WORDS {
        let (first, second) = cond_flip(
            context,
            node_is_right,
            *node[index].raw(),
            *sibling[index].raw(),
        );
        left[index] = U32Wrapper::new_unsafe(first);
        right[index] = U32Wrapper::new_unsafe(second);
    }
    (left, right)
}

/// The len WOTS+ digits of `message`: its 32 nibbles, high nibble of each byte first, then the
/// three nibbles of its checksum (FIPS 205 Algorithm 8, lines 1 to 9).
fn wots_digits<Value: IValue>(context: &mut Context<Value>, message: &NodeWords) -> Vec<Var> {
    let mut digits = Vec::with_capacity(LEN);
    for word in message {
        for limb in word_limbs(context, *word) {
            let limb_bits = bits(context, limb, 16);
            // A limb is two little-endian bytes; each byte is its high nibble, then its low one.
            for byte in limb_bits.chunks_exact(8) {
                digits.push(from_bits(context, &byte[4..]));
                digits.push(from_bits(context, &byte[..4]));
            }
        }
    }
    debug_assert_eq!(digits.len(), LEN1);
    // checksum = Σ (w − 1 − digit) = len1 · (w − 1) − Σ digit, at most 480: its 12 bits, as three
    // big-endian nibbles, are the checksum digits (the shift by 4 drops a zero nibble).
    let total = constant(context, LEN1 * (W - 1));
    let mut checksum = total;
    for digit in &digits {
        checksum = sub(context, checksum, *digit);
    }
    let checksum_bits = bits(context, checksum, 12);
    for nibble in (0..3).rev() {
        digits.push(from_bits(
            context,
            &checksum_bits[4 * nibble..4 * nibble + 4],
        ));
    }
    digits
}

/// The chain end among `values`, the chain after 0 to w − 1 steps: the one after w − 1 − `digit`
/// steps. The prover guesses a one-hot selector; the constraints fix it to that position.
fn select_chain_end<Value: IValue>(
    context: &mut Context<Value>,
    digit: Var,
    values: &[NodeWords],
) -> NodeWords {
    let digit_value = usize::try_from(Value::unpack_u32(&context.get(digit)))
        .expect("the prover supports at least 32-bit indices");
    let end_position = (W - 1).wrapping_sub(digit_value);
    let mut num_selected = context.zero();
    let mut selected_position = context.zero();
    let zero_word = constant(context, 0);
    let mut end: [Var; NODE_WORDS] = [zero_word; NODE_WORDS];
    for (position, value) in values.iter().enumerate() {
        let selector = guess(
            context,
            Value::from_qm31(qm31_from_u32s(u32::from(position == end_position), 0, 0, 0)),
        );
        assert_bit(context, selector);
        num_selected = add(context, num_selected, selector);
        let position_constant = constant(context, position);
        let weighted = mul(context, selector, position_constant);
        selected_position = add(context, selected_position, weighted);
        for (end_word, word) in end.iter_mut().zip(value) {
            let term = mul(context, selector, *word.raw());
            *end_word = add(context, *end_word, term);
        }
    }
    let one = context.one();
    eq(context, num_selected, one);
    let last = constant(context, W - 1);
    let expected_position = sub(context, last, digit);
    eq(context, selected_position, expected_position);
    end.map(U32Wrapper::new_unsafe)
}

/// The words of a 32-byte SLH public key's two halves, PK.seed and PK.root, from its bytes.
pub fn key_words<Value: IValue>(context: &mut Context<Value>, public_key: &[Byte]) -> KeyWords {
    assert_eq!(public_key.len(), 2 * N, "PK.seed || PK.root");
    let all = words(context, public_key);
    KeyWords {
        pk_seed: std::array::from_fn(|index| all[index]),
        pk_root: std::array::from_fn(|index| all[NODE_WORDS + index]),
    }
}

#[cfg(test)]
#[path = "slh_circuit_test.rs"]
mod slh_circuit_test;
