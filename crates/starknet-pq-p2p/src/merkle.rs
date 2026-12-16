//! The transaction-list commitment: a simple Merkle root over a block's ordered transaction
//! list, pairing each transaction hash with a digest of its two signer lists (design §6.1).
//!
//! The tree is RFC 6962-shaped: leaves and inner nodes hash under different tags, and an
//! unpaired node is carried up unchanged instead of being duplicated, so no two lists share a
//! root. An empty list has its own constant root.

use crate::hash::{Digest, DomainTag, ledger_hash};
use crate::tx_list_entry::TxListEntry;

/// Domain tag of a leaf: `H(tag, tx_hash || signer_keys_hash)`.
pub const LEAF_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/LEAF/v0");
/// Domain tag of an inner node: `H(tag, left || right)`.
pub const NODE_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/NODE/v0");
/// Domain tag of the root of an empty list: `H(tag)`.
pub const EMPTY_TAG: DomainTag = DomainTag::new("SNPQ/TX-LIST/EMPTY/v0");

/// The three domain tags of one list's tree. Two lists under different tags never share a
/// root.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ListTags {
    /// Of a leaf: `H(tag, leaf bytes)`.
    pub(crate) leaf: DomainTag,
    /// Of an inner node: `H(tag, left || right)`.
    pub(crate) node: DomainTag,
    /// Of the root of an empty list: `H(tag)`.
    pub(crate) empty: DomainTag,
}

/// The tags of the transaction list's tree.
const TX_LIST_TAGS: ListTags = ListTags {
    leaf: LEAF_TAG,
    node: NODE_TAG,
    empty: EMPTY_TAG,
};

/// On which side of a node a path's sibling stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SiblingSide {
    Left,
    Right,
}

/// What a path holds for one node on the way from a leaf to the root: the node's other child,
/// and the side it stands on. A node carried up unpaired adds nothing to a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PathSibling {
    pub side: SiblingSide,
    pub digest: Digest,
}

/// The root of the tree over `leaves`, the encoded leaves of a list in its order, under `tags`.
pub(crate) fn list_root<'a>(leaves: impl IntoIterator<Item = &'a [u8]>, tags: ListTags) -> Digest {
    let hashes = leaves
        .into_iter()
        .map(|leaf| ledger_hash(tags.leaf, &[leaf]))
        .collect();
    root_from_hashes(hashes, tags)
}

fn root_from_hashes(mut level: Vec<Digest>, tags: ListTags) -> Digest {
    if level.is_empty() {
        return ledger_hash(tags.empty, &[]);
    }
    while level.len() > 1 {
        level = next_level(&level, tags.node);
    }
    level[0]
}

/// The level above `level`: each pair of nodes hashed under `node_tag`, and an unpaired last
/// node carried up unchanged.
fn next_level(level: &[Digest], node_tag: DomainTag) -> Vec<Digest> {
    level
        .chunks(2)
        .map(|pair| match pair {
            [left, right] => ledger_hash(node_tag, &[left.as_bytes(), right.as_bytes()]),
            [alone] => *alone,
            _ => unreachable!("chunks(2) yields one or two items"),
        })
        .collect()
}

/// The path from the leaf at `leaf_index` of `leaves` to the root of their tree under `tags`:
/// the sibling of each node on the way up, lowest first. `None` when the list has no leaf at
/// `leaf_index`.
pub(crate) fn list_path<'a>(
    leaves: impl IntoIterator<Item = &'a [u8]>,
    leaf_index: usize,
    tags: ListTags,
) -> Option<Vec<PathSibling>> {
    let mut level: Vec<Digest> = leaves
        .into_iter()
        .map(|leaf| ledger_hash(tags.leaf, &[leaf]))
        .collect();
    if leaf_index >= level.len() {
        return None;
    }
    let mut index = leaf_index;
    let mut path = Vec::new();
    while level.len() > 1 {
        // The node's sibling is the other node of its pair; the last node of a level of odd
        // length has none.
        let sibling_index = index ^ 1;
        if let Some(sibling) = level.get(sibling_index) {
            path.push(PathSibling {
                side: if sibling_index < index {
                    SiblingSide::Left
                } else {
                    SiblingSide::Right
                },
                digest: *sibling,
            });
        }
        level = next_level(&level, tags.node);
        index /= 2;
    }
    Some(path)
}

/// The root that `path` gives the encoded `leaf` under `tags`. A path proves that the leaf is
/// in the list whose root this is, and nothing about its position.
pub(crate) fn root_of_path(leaf: &[u8], path: &[PathSibling], tags: ListTags) -> Digest {
    path.iter()
        .fold(ledger_hash(tags.leaf, &[leaf]), |node, sibling| {
            let (left, right) = match sibling.side {
                SiblingSide::Left => (sibling.digest, node),
                SiblingSide::Right => (node, sibling.digest),
            };
            ledger_hash(tags.node, &[left.as_bytes(), right.as_bytes()])
        })
}

/// Commit each transaction hash with the digest of its ordered signer lists.
pub fn tx_list_root(tx_list: &[TxListEntry]) -> Digest {
    let hashes = tx_list
        .iter()
        .map(|entry| {
            ledger_hash(
                TX_LIST_TAGS.leaf,
                &[
                    entry.tx_hash.as_bytes(),
                    entry.signer_keys_hash().as_bytes(),
                ],
            )
        })
        .collect();
    root_from_hashes(hashes, TX_LIST_TAGS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::TxHash;
    use crate::tx_list_entry::test_support::{entry_of_hash, keys};

    fn entry(byte: u8) -> TxListEntry {
        entry_of_hash(TxHash::from([byte; 32]))
    }

    #[test]
    fn empty_list_has_a_constant_root_distinct_from_any_leaf() {
        assert_eq!(tx_list_root(&[]), ledger_hash(EMPTY_TAG, &[]));
        assert_ne!(tx_list_root(&[]), tx_list_root(&[entry(0)]));
    }

    #[test]
    fn test_signer_hash_binds_the_boundary_between_roles() {
        // Same five scheme-2 keys in the same order. Only the role counts differ.
        let first = TxListEntry {
            keys: keys(&[1, 2], &[3, 4, 5]),
            ..entry(1)
        };
        let second = TxListEntry {
            keys: keys(&[1, 2, 3], &[4, 5]),
            ..entry(1)
        };
        assert_ne!(first.signer_keys_hash(), second.signer_keys_hash());
        let root = tx_list_root(&[first]);
        assert_ne!(root, tx_list_root(&[second]));
        assert_eq!(
            root.to_string(),
            "1ca06ed0f968dc3d4a055cb7db464e453f2b196615edd955ad3c2e63e40c9e8e"
        );
    }

    #[test]
    fn three_leaves_carry_the_odd_leaf_up() {
        let leaf = |byte| {
            ledger_hash(
                LEAF_TAG,
                &[&[byte; 32], entry(byte).signer_keys_hash().as_bytes()],
            )
        };
        let node = |left: Digest, right: Digest| {
            ledger_hash(NODE_TAG, &[left.as_bytes(), right.as_bytes()])
        };
        let expected = node(node(leaf(1), leaf(2)), leaf(3));
        assert_eq!(tx_list_root(&[entry(1), entry(2), entry(3)]), expected);
    }

    #[test]
    fn order_matters_and_duplicating_the_last_leaf_changes_the_root() {
        assert_ne!(
            tx_list_root(&[entry(1), entry(2)]),
            tx_list_root(&[entry(2), entry(1)])
        );
        assert_ne!(
            tx_list_root(&[entry(1), entry(2), entry(3)]),
            tx_list_root(&[entry(1), entry(2), entry(3), entry(3)])
        );
    }

    #[test]
    fn leaf_and_node_tags_separate_domains() {
        // A node over two leaves must not equal a leaf whose hash is the leaves' concatenation
        // prefix; checked by construction of distinct tags.
        assert_ne!(LEAF_TAG, NODE_TAG);
        assert_ne!(
            ledger_hash(LEAF_TAG, &[&[0; 32]]),
            ledger_hash(NODE_TAG, &[&[0; 32]])
        );
    }
}
