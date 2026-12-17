use super::*;
use crate::transaction::test_support::address;

fn tx_hash(byte: u8) -> TxHash {
    TxHash::from([byte; 32])
}

/// An entry with `priority` and a price 3 above it: its whole priority is paid at any base
/// price up to 3.
fn entry(sender: u8, priority: u128, size_bytes: usize, first_seen: u64) -> PoolEntry {
    PoolEntry {
        sender: address(sender),
        nonce: Nonce(0),
        gas: GasAmount(15),
        price: GasPrice(3 + priority),
        priority: GasPrice(priority),
        size_bytes,
        first_seen,
        announced_by: BTreeSet::new(),
        checked_bid: None,
    }
}

fn pool(max_txs: usize, max_bytes: usize) -> TxPool {
    TxPool::new(PoolLimits { max_txs, max_bytes })
}

#[test]
fn insert_and_remove_keep_the_indexes() {
    let mut pool = pool(8, 1_000);
    assert!(pool.is_empty());
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    pool.insert(tx_hash(2), entry(2, 7, 100, 0));
    assert_eq!(pool.len(), 2);
    assert!(pool.contains(tx_hash(1)));
    assert_eq!(pool.of_sender(address(1)), Some(tx_hash(1)));
    assert_eq!(pool.of_sender(address(3)), None);
    assert_eq!(pool.get(tx_hash(2)).unwrap().priority, GasPrice(7));
    // The same transaction again is a no-op.
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    assert_eq!(pool.len(), 2);
    assert_eq!(pool.remove(tx_hash(1)).unwrap().priority, GasPrice(5));
    assert_eq!(pool.of_sender(address(1)), None);
    assert_eq!(pool.remove(tx_hash(1)), None);
    assert_eq!(pool.iter().count(), 1);
}

#[test]
#[should_panic(expected = "one transaction per sender")]
fn a_second_transaction_of_a_sender_is_refused() {
    let mut pool = pool(8, 1_000);
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    pool.insert(tx_hash(2), entry(1, 9, 100, 0));
}

#[test]
fn test_replacement_checks_the_byte_and_slot_limits_without_eviction() {
    let mut pool = pool(2, 300);
    pool.insert(tx_hash(1), entry(1, 1, 100, 0));
    assert!(pool.fits_replacement(None, 200));
    assert!(!pool.fits_replacement(None, 201));
    pool.insert(tx_hash(2), entry(2, 2, 100, 0));
    assert!(!pool.fits_replacement(None, 1));
    assert!(pool.fits_replacement(Some(tx_hash(1)), 200));
    assert!(!pool.fits_replacement(Some(tx_hash(1)), 201));
    assert!(!pool.fits_replacement(Some(tx_hash(1)), usize::MAX));
}

#[test]
fn room_is_made_by_evicting_strictly_lower_priority_fees_only() {
    let mut pool = pool(2, 1_000);
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    assert_eq!(pool.room_for(100, GasPrice(1)), Some(vec![]));
    pool.insert(tx_hash(2), entry(2, 7, 100, 0));
    // Full by count: a higher fee evicts the lowest; an equal or lower one is refused.
    assert_eq!(pool.room_for(100, GasPrice(6)), Some(vec![tx_hash(1)]));
    assert_eq!(pool.room_for(100, GasPrice(5)), None);
    assert_eq!(pool.room_for(100, GasPrice(4)), None);
    assert_eq!(pool.evict(tx_hash(1)).unwrap().priority, GasPrice(5));
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(5)));
    pool.insert(tx_hash(3), entry(3, 6, 100, 0));
    // Below the last evicted fee: refused even though it beats nothing else.
    assert_eq!(pool.room_for(100, GasPrice(4)), None);
    // The eviction fee is forgotten once there is room again.
    pool.release_eviction_fee_if_room();
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(5)));
    pool.remove(tx_hash(3));
    pool.release_eviction_fee_if_room();
    assert_eq!(pool.last_evicted_priority_fee(), None);
}

#[test]
fn the_priority_fee_is_capped_by_what_the_price_leaves_above_the_base_price() {
    // price 10, priority 4.
    assert_eq!(
        priority_fee(GasPrice(10), GasPrice(4), GasPrice(0)),
        Some(GasPrice(4))
    );
    assert_eq!(
        priority_fee(GasPrice(10), GasPrice(4), GasPrice(6)),
        Some(GasPrice(4))
    );
    assert_eq!(
        priority_fee(GasPrice(10), GasPrice(4), GasPrice(7)),
        Some(GasPrice(3))
    );
    assert_eq!(
        priority_fee(GasPrice(10), GasPrice(4), GasPrice(10)),
        Some(GasPrice(0))
    );
    assert_eq!(priority_fee(GasPrice(10), GasPrice(4), GasPrice(11)), None);
}

#[test]
fn the_order_follows_the_priority_fee_at_the_next_blocks_base_price() {
    let mut pool = pool(2, 1_000);
    // Prices 8 and 6, priorities 5 and 3.
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    pool.insert(tx_hash(2), entry(2, 3, 100, 0));
    assert_eq!(pool.base_price(), GasPrice(0));
    assert_eq!(pool.eligible_priority_fee(tx_hash(1)), Some(GasPrice(5)));
    assert_eq!(pool.eligible_priority_fee(tx_hash(2)), Some(GasPrice(3)));
    // The lowest-paying one is evicted first.
    assert_eq!(pool.room_for(100, GasPrice(4)), Some(vec![tx_hash(2)]));

    // At a base price of 5 the fees are 3 and 1.
    pool.set_base_price(GasPrice(5));
    assert_eq!(pool.eligible_priority_fee(tx_hash(1)), Some(GasPrice(3)));
    assert_eq!(pool.eligible_priority_fee(tx_hash(2)), Some(GasPrice(1)));
    assert_eq!(pool.priority_fee(GasPrice(8), GasPrice(5)), GasPrice(3));
    assert_eq!(pool.room_for(100, GasPrice(2)), Some(vec![tx_hash(2)]));
    assert_eq!(pool.room_for(100, GasPrice(1)), None);

    // At a base price of 7 the second is not eligible and pays nothing; the first pays 1.
    pool.set_base_price(GasPrice(7));
    assert_eq!(pool.eligible_priority_fee(tx_hash(1)), Some(GasPrice(1)));
    assert_eq!(pool.eligible_priority_fee(tx_hash(2)), None);
    assert_eq!(pool.priority_fee(GasPrice(6), GasPrice(3)), GasPrice(0));
    assert_eq!(pool.room_for(100, GasPrice(1)), Some(vec![tx_hash(2)]));
    // Removal finds the entry under its fee at the current base price.
    assert_eq!(pool.evict(tx_hash(2)).unwrap().priority, GasPrice(3));
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(0)));
    assert_eq!(pool.remove(tx_hash(1)).unwrap().priority, GasPrice(5));
    assert!(pool.is_empty());
    assert_eq!(pool.room_for(1_000, GasPrice(0)), Some(vec![]));
}

#[test]
fn the_last_evicted_fee_moves_with_the_base_price() {
    let mut pool = pool(2, 1_000);
    // Prices 8 and 12, priorities 5 and 9.
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    pool.insert(tx_hash(2), entry(2, 9, 100, 0));
    pool.evict(tx_hash(1));
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(5)));
    // Price 9, priority 6: the pool is full again.
    pool.insert(tx_hash(3), entry(3, 6, 100, 0));

    // At a base price of 6 the members would pay 6 and 3, and the evicted one 2.
    pool.set_base_price(GasPrice(6));
    assert_eq!(pool.eligible_priority_fee(tx_hash(2)), Some(GasPrice(6)));
    assert_eq!(pool.eligible_priority_fee(tx_hash(3)), Some(GasPrice(3)));
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(2)));
    // A newcomer paying 4 is above a member and above what the evicted one would pay now: it
    // enters, although 4 is below the 5 the evicted one paid at the old base price.
    assert_eq!(pool.room_for(100, GasPrice(4)), Some(vec![tx_hash(3)]));
    // One paying less than the evicted one would is still refused.
    assert_eq!(pool.room_for(100, GasPrice(1)), None);

    // At a base price above its price the evicted one would pay nothing.
    pool.set_base_price(GasPrice(9));
    assert_eq!(pool.last_evicted_priority_fee(), Some(GasPrice(0)));
}

#[test]
fn senders_are_listed_and_the_gas_is_updated() {
    let mut pool = pool(8, 1_000);
    pool.insert(tx_hash(1), entry(1, 5, 100, 0));
    pool.insert(tx_hash(2), entry(2, 5, 100, 0));
    let mut senders: Vec<Address> = pool.senders().collect();
    senders.sort();
    let mut expected = vec![address(1), address(2)];
    expected.sort();
    assert_eq!(senders, expected);
    pool.set_gas(tx_hash(1), GasAmount(99));
    assert_eq!(pool.get(tx_hash(1)).unwrap().gas, GasAmount(99));
    assert_eq!(pool.get(tx_hash(2)).unwrap().gas, GasAmount(15));
    pool.set_gas(tx_hash(9), GasAmount(1));
    assert!(!pool.contains(tx_hash(9)));
}

#[test]
fn room_by_bytes_may_take_several_evictions() {
    let mut pool = pool(8, 300);
    pool.insert(tx_hash(1), entry(1, 1, 100, 0));
    pool.insert(tx_hash(2), entry(2, 2, 100, 0));
    pool.insert(tx_hash(3), entry(3, 9, 100, 0));
    assert_eq!(
        pool.room_for(200, GasPrice(5)),
        Some(vec![tx_hash(1), tx_hash(2)])
    );
    // Too large to fit without evicting a transaction that pays more.
    assert_eq!(pool.room_for(300, GasPrice(5)), None);
    // Larger than the pool itself.
    assert_eq!(pool.room_for(301, GasPrice(100)), None);
}

#[test]
fn old_transactions_are_listed_and_announcers_editable() {
    let mut pool = pool(8, 1_000);
    pool.insert(tx_hash(1), entry(1, 5, 100, 10));
    pool.insert(tx_hash(2), entry(2, 5, 100, 20));
    assert_eq!(pool.first_seen_before(20), vec![tx_hash(1)]);
    assert_eq!(pool.first_seen_before(21), vec![tx_hash(1), tx_hash(2)]);
    pool.announced_by_mut(tx_hash(1)).unwrap().insert(PeerId(4));
    assert!(
        pool.get(tx_hash(1))
            .unwrap()
            .announced_by
            .contains(&PeerId(4))
    );
    assert!(pool.announced_by_mut(tx_hash(9)).is_none());
}
