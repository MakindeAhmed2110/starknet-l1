//! The shape of an authorization proof tree, which the prover and the verifier must agree on, and
//! the output at its root, which the verifier recomputes from the list alone.
//!
//! The list is cut, in order, into leaves of `leaf_signatures` entries; the last leaf is filled by
//! repeating the list's last entry, so every leaf is the same circuit. The tree has three
//! circuits: the leaf, the leaf fold, which verifies two leaf proofs, and the fold, which verifies
//! two proofs of either fold. The leaf may have a larger layout than the two folds, which share
//! one (`AuthorizationProofConfig`).
//!
//! Adjacent leaves are first folded two by two by the leaf fold, left to right; a last leaf
//! without a partner is folded with itself. Over those leaf folds the fold builds the proving
//! repo's recursive tree (`stwo_run_and_prove_recursive_tree`): each layer folds adjacent nodes
//! two by two, left to right, and a last node without a partner moves up to the next layer
//! unchanged. A single leaf fold is folded with itself. So the root is always a proof of the
//! fold, whatever the list's length, and a tree of `l` leaves has ⌈l / 2⌉ leaf folds and
//! max(1, ⌈l / 2⌉ - 1) folds.
//!
//! [`reduce`] builds that tree as the leaves arrive, not layer by layer: a leaf waits for its
//! partner, and a leaf fold is folded with the complete subtrees of its size to its left as soon
//! as it exists; the subtrees left at the end are folded from the right. It holds at most one leaf
//! and one node per level, so a prover keeps ⌊log2(⌈l / 2⌉)⌋ + 2 proofs, not one per leaf.
//!
//! A leaf's output is the authorization list hash of its entries. A fold's output, of either
//! fold, is the proving repo's multiverifier output: BLAKE2s of `circuit_hash_left ||
//! output_left || circuit_hash_right || output_right`, where a child's circuit hash identifies
//! the circuit that proved it and is computed inside the fold from the child's preprocessed root.
//! A verifier that recomputes the root's output with the known circuit hashes therefore accepts
//! only a tree whose every node was proven by the expected circuit over the expected children.
//!
//! The root fixes the entries it covers up to repeats that fill a leaf or a fold: a proof of
//! `[a, b, c]` with two entries per leaf, whose last leaf is `[c, c]`, is also a proof of
//! `[a, b, c, c]`. Every entry of either list is true, which is all the proof claims.

#![expect(
    clippy::disallowed_types,
    reason = "a fold's output is the proof system's BLAKE2s, fixed by the proof format, not the ledger hash"
)]

use std::convert::Infallible;

use blake2::{Blake2s256, Digest as _};
use starknet_pq_authorization_proof::{AuthorizationEntry, authorization_list_hash};
use starknet_pq_ledger_core::{DIGEST_BYTES, Digest};

/// `items` cut, in order, into leaves of `leaf_size`, the last one filled by repeating the last
/// item. Lazy, so a caller builds one leaf at a time; none if `items` is empty.
pub fn leaves<Item>(items: &[Item], leaf_size: usize) -> impl Iterator<Item = Vec<&Item>> {
    assert!(leaf_size > 0, "the config check refuses empty leaves");
    items.chunks(leaf_size).map(move |chunk| {
        let last = chunk.last().expect("chunks are never empty");
        let mut leaf: Vec<&Item> = chunk.iter().collect();
        leaf.resize(leaf_size, last);
        leaf
    })
}

/// Folds `leaves` into the root of the tree the module describes: two leaves with `fold_leaves`,
/// two leaf folds or folds with `fold`. Each leaf is pulled, then the folds it completes run at
/// once, before the next leaf is pulled. Stops at the first error, from a leaf or from a fold,
/// without pulling another leaf.
///
/// # Panics
///
/// If `leaves` yields nothing: callers refuse an empty list first.
pub fn reduce<Node, Error>(
    leaves: impl IntoIterator<Item = Result<Node, Error>>,
    mut fold_leaves: impl FnMut(&Node, &Node) -> Result<Node, Error>,
    mut fold: impl FnMut(&Node, &Node) -> Result<Node, Error>,
) -> Result<Node, Error> {
    let mut tree = TreeBuilder::new();
    for leaf in leaves {
        tree.push_leaf(leaf?, &mut fold_leaves, &mut fold)?;
    }
    tree.finish(&mut fold_leaves, &mut fold)
}

/// The tree the module describes, built as its leaves are pushed one at a time: [`reduce`] for a
/// caller that does not have every leaf yet.
pub struct TreeBuilder<Node> {
    /// The last leaf pushed, while it waits for its partner.
    unpaired_leaf: Option<Node>,
    /// Complete subtrees of 2^height leaf folds, left to right, each lower than the one before.
    subtrees: Vec<(u32, Node)>,
    num_leaf_folds: usize,
}

impl<Node> Default for TreeBuilder<Node> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Node> TreeBuilder<Node> {
    pub const fn new() -> Self {
        Self {
            unpaired_leaf: None,
            subtrees: Vec::new(),
            num_leaf_folds: 0,
        }
    }

    /// Adds the next leaf. A leaf that completes a pair is folded with its partner by
    /// `fold_leaves`, and the folds that leaf fold completes with the subtrees to its left run at
    /// once, by `fold`. After an error from either the builder has lost a node: drop it.
    pub fn push_leaf<Error>(
        &mut self,
        leaf: Node,
        fold_leaves: &mut impl FnMut(&Node, &Node) -> Result<Node, Error>,
        fold: &mut impl FnMut(&Node, &Node) -> Result<Node, Error>,
    ) -> Result<(), Error> {
        match self.unpaired_leaf.take() {
            None => {
                self.unpaired_leaf = Some(leaf);
                Ok(())
            }
            Some(left) => {
                let leaf_fold = fold_leaves(&left, &leaf)?;
                self.push_leaf_fold(leaf_fold, fold)
            }
        }
    }

    /// The root over the leaves pushed: a last leaf without a partner folded with itself, then a
    /// single leaf fold folded with itself, or the trailing subtrees folded from the right.
    ///
    /// # Panics
    ///
    /// If no leaf was pushed: callers refuse an empty list first.
    pub fn finish<Error>(
        mut self,
        fold_leaves: &mut impl FnMut(&Node, &Node) -> Result<Node, Error>,
        fold: &mut impl FnMut(&Node, &Node) -> Result<Node, Error>,
    ) -> Result<Node, Error> {
        if let Some(last) = self.unpaired_leaf.take() {
            let leaf_fold = fold_leaves(&last, &last)?;
            self.push_leaf_fold(leaf_fold, fold)?;
        }
        let (_, mut root) = self
            .subtrees
            .pop()
            .expect("callers refuse an empty list first");
        if self.num_leaf_folds == 1 {
            return fold(&root, &root);
        }
        // A last node without a partner moves up a layer: the trailing subtrees fold from the
        // right.
        while let Some((_, left)) = self.subtrees.pop() {
            root = fold(&left, &root)?;
        }
        Ok(root)
    }

    /// Adds the next leaf fold, and runs at once the folds it completes with the subtrees to
    /// its left.
    fn push_leaf_fold<Error>(
        &mut self,
        leaf_fold: Node,
        fold: &mut impl FnMut(&Node, &Node) -> Result<Node, Error>,
    ) -> Result<(), Error> {
        self.num_leaf_folds += 1;
        let mut node = leaf_fold;
        let mut height = 0;
        while self
            .subtrees
            .last()
            .is_some_and(|(top_height, _)| *top_height == height)
        {
            let (_, left) = self.subtrees.pop().expect("checked just above");
            node = fold(&left, &node)?;
            height += 1;
        }
        self.subtrees.push((height, node));
        Ok(())
    }
}

/// What the root's output depends on besides the list: the leaf size and the circuit hash of
/// each of the tree's three circuits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeHashes {
    pub leaf_signatures: usize,
    pub leaf_circuit_hash: [u8; DIGEST_BYTES],
    pub leaf_fold_circuit_hash: [u8; DIGEST_BYTES],
    pub fold_circuit_hash: [u8; DIGEST_BYTES],
}

/// A node as the verifier sees it: the hash of the circuit that proves it, and its output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeOutput {
    pub circuit_hash: [u8; DIGEST_BYTES],
    pub output: [u8; DIGEST_BYTES],
}

/// The output of the fold of `left` and `right`: BLAKE2s of `left.circuit_hash || left.output ||
/// right.circuit_hash || right.output`.
pub fn fold_output(left: &NodeOutput, right: &NodeOutput) -> [u8; DIGEST_BYTES] {
    let mut hasher = Blake2s256::new();
    for node in [left, right] {
        hasher.update(node.circuit_hash);
        hasher.update(node.output);
    }
    hasher.finalize().into()
}

/// The output of the root of the tree over `entries`.
///
/// # Panics
///
/// If `entries` is empty, or `hashes.leaf_signatures` is zero: a caller refuses both first, as
/// [`crate::AuthorizationVerifier`] does.
pub fn root_output(entries: &[AuthorizationEntry], hashes: &TreeHashes) -> Digest {
    let leaf_outputs = leaves(entries, hashes.leaf_signatures).map(|leaf| {
        let leaf_entries: Vec<AuthorizationEntry> = leaf.into_iter().copied().collect();
        Ok(NodeOutput {
            circuit_hash: hashes.leaf_circuit_hash,
            output: authorization_list_hash(&leaf_entries).0,
        })
    });
    let root = reduce(
        leaf_outputs,
        |left, right| {
            Ok::<_, Infallible>(NodeOutput {
                circuit_hash: hashes.leaf_fold_circuit_hash,
                output: fold_output(left, right),
            })
        },
        |left, right| {
            Ok(NodeOutput {
                circuit_hash: hashes.fold_circuit_hash,
                output: fold_output(left, right),
            })
        },
    );
    match root {
        Ok(root) => Digest(root.output),
        Err(never) => match never {},
    }
}

/// The output of the proof that combines two proofs of the tree's fold circuit, each a root
/// proof or itself a combined proof, with outputs `left` and `right`: the fold of the two, which
/// verifies them as it verifies any two of its own proofs.
pub fn combined_output(left: &Digest, right: &Digest, hashes: &TreeHashes) -> Digest {
    let node = |output: &Digest| NodeOutput {
        circuit_hash: hashes.fold_circuit_hash,
        output: output.0,
    };
    Digest(fold_output(&node(left), &node(right)))
}

#[cfg(test)]
#[path = "authorization_tree_test.rs"]
mod authorization_tree_test;
