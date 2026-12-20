use super::*;
use crate::hash::TxHash;
use crate::tx_list_entry::test_support::{entry_of_hash, keys};

fn entry(byte: u8) -> TxListEntry {
    entry_of_hash(TxHash::from([byte; 32]))
}

#[test]
fn empty_list_has_a_constant_root_distinct_from_any_leaf() {
    assert_eq!(
        tx_list_root(&[]),
        LedgerHasher::hash(TX_LIST_EMPTY_TAG, &[])
    );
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
        hash_pair(
            TX_LIST_LEAF_TAG,
            &Digest([byte; 32]),
            &entry(byte).signer_keys_hash(),
        )
    };
    let node = |left: Digest, right: Digest| hash_pair(TX_LIST_NODE_TAG, &left, &right);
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
    assert_ne!(TX_LIST_LEAF_TAG, TX_LIST_NODE_TAG);
    assert_ne!(
        LedgerHasher::hash(TX_LIST_LEAF_TAG, &[0; 32]),
        LedgerHasher::hash(TX_LIST_NODE_TAG, &[0; 32])
    );
}
