use proptest::prelude::*;
use starknet_pq_ledger_core::{BoundedVec, PublicKey, RoleLists, SignatureScheme, TxHash};

use crate::tx_list_entry::TxListEntry;

pub(crate) fn keys(sender: &[u8], guardian: &[u8]) -> RoleLists<PublicKey> {
    fn list<const MAX: u16>(bytes: &[u8]) -> BoundedVec<PublicKey, MAX> {
        let keys = bytes
            .iter()
            .map(|&b| PublicKey::new(SignatureScheme::SlhBlake2s128s, &[b; 32]).unwrap())
            .collect();
        BoundedVec::new(keys).unwrap()
    }
    RoleLists::new(list(sender), list(guardian)).unwrap()
}

pub(crate) fn arb_entry_keys() -> impl Strategy<Value = RoleLists<PublicKey>> {
    let list = || {
        prop::collection::btree_set(any::<u8>(), 0..=3)
            .prop_map(|set| set.into_iter().collect::<Vec<_>>())
    };
    (list(), list()).prop_map(|(sender, guardian)| keys(&sender, &guardian))
}

pub(crate) fn entry_of_hash(tx_hash: TxHash) -> TxListEntry {
    TxListEntry {
        tx_hash,
        keys: keys(&[0xaa], &[]),
    }
}
