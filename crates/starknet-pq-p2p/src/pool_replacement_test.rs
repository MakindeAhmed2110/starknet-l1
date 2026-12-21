use starknet_pq_ledger_core::{Delay, GasPrice};

use crate::pool_replacement::{PoolAction, ReplacementBid, ReplacementRefusal};

const MAX_PRICE: GasPrice = GasPrice(112);

#[test]
fn test_higher_action_rank_or_shorter_base_delay_wins_without_a_price_increase() {
    let ordered = [
        PoolAction::ChangePolicy(Delay::SixHours),
        PoolAction::ChangePolicy(Delay::OneDay),
        PoolAction::Alert,
        PoolAction::Transfer(Delay::Zero),
        PoolAction::Transfer(Delay::TwoHours),
    ];
    for (index, &higher) in ordered.iter().enumerate() {
        let cheaper = bid(higher, 10);
        for &lower in &ordered[index + 1..] {
            let dearer = bid(lower, 100);
            assert_eq!(cheaper.replaces(dearer, 10, MAX_PRICE), Ok(()));
            assert_eq!(
                dearer.replaces(cheaper, 10, MAX_PRICE),
                Err(ReplacementRefusal::NotAllowed)
            );
        }
    }
}

#[test]
fn equal_rank_requires_a_reachable_price_bump_rounded_up() {
    for action in [
        PoolAction::ChangePolicy(Delay::OneDay),
        PoolAction::Transfer(Delay::OneDay),
        PoolAction::Alert,
    ] {
        let pooled = bid(action, 101);
        assert_eq!(
            bid(action, 111).replaces(pooled, 10, MAX_PRICE),
            Err(ReplacementRefusal::Underpriced)
        );
        let maximum = bid(action, 112);
        assert_eq!(maximum.replaces(pooled, 10, MAX_PRICE), Ok(()));
        if action == PoolAction::Alert {
            assert_eq!(bid(action, 124).replaces(maximum, 10, MAX_PRICE), Ok(()));
            let top = bid(action, u128::MAX);
            assert_eq!(
                top.replaces(top, 10, MAX_PRICE),
                Err(ReplacementRefusal::NotAllowed)
            );
        } else {
            assert_eq!(
                maximum.replaces(maximum, 10, MAX_PRICE),
                Err(ReplacementRefusal::NotAllowed)
            );
        }
    }
}

fn bid(action: PoolAction, price: u128) -> ReplacementBid {
    ReplacementBid {
        action,
        price: GasPrice(price),
    }
}
