use std::collections::BTreeSet;
use std::net::SocketAddr;

use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::units::Height;

use super::{PeerChanges, Status, refresh_peers};

#[test]
fn the_status_line_shows_every_figure_and_where_the_proven_chain_ends() {
    let status = Status {
        height: Height(30),
        head: BlockHash::from([0xab; 32]),
        num_peers: 3,
        pool_size: 4,
        own_in_chain: 10,
        num_reorgs: 2,
        max_reorg_depth: 5,
        blocks_with_txs: 21,
        txs_pooled: 59,
        proven_height: Height(24),
    };
    assert_eq!(
        status.to_string(),
        "h=30 head=abababababab peers=3 pool=4 in-chain=10 reorgs=2 (max depth 5) \
         blocks-with-txs=21 txs-pooled=59 proven=24"
    );
}

#[test]
fn a_changed_name_keeps_addresses_still_configured_elsewhere() {
    let fixed_peer = SocketAddr::from(([127, 0, 0, 1], 1000));
    let shared_peer = SocketAddr::from(([127, 0, 0, 1], 1001));
    let replacement = SocketAddr::from(([127, 0, 0, 1], 1002));
    let mut resolved = [BTreeSet::new(), BTreeSet::new()];
    let mut refresh = |answers| refresh_peers(&[fixed_peer], &mut resolved, answers);

    assert_eq!(
        refresh(vec![
            Some(BTreeSet::from([fixed_peer, shared_peer])),
            Some(BTreeSet::from([shared_peer])),
        ]),
        PeerChanges {
            added: vec![shared_peer],
            removed: vec![]
        }
    );
    // The first name moves. A failed second lookup must keep its last address.
    assert_eq!(
        refresh(vec![Some(BTreeSet::from([replacement])), None]),
        PeerChanges {
            added: vec![replacement],
            removed: vec![]
        }
    );
    assert_eq!(
        refresh(vec![None, Some(BTreeSet::from([replacement]))]),
        PeerChanges {
            added: vec![],
            removed: vec![shared_peer]
        }
    );
}
