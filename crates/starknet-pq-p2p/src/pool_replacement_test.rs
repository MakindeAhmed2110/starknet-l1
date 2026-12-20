use starknet_pq_ledger_core::{Delay, GasPrice, TipCaps};

use crate::pool_replacement::{PoolAction, ReplacementBid, ReplacementRefusal};

const CAPS: TipCaps = TipCaps {
    max_policy_change_tip: GasPrice(110),
    max_alert_tip: GasPrice(11),
};

#[test]
fn test_higher_action_rank_or_shorter_base_delay_wins_without_a_fee_increase() {
    let ordered = [
        PoolAction::ChangePolicy(Delay::SixHours),
        PoolAction::ChangePolicy(Delay::OneDay),
        PoolAction::Alert,
        PoolAction::Transfer(Delay::Zero),
        PoolAction::Transfer(Delay::TwoHours),
    ];
    for (index, &higher) in ordered.iter().enumerate() {
        let cheaper = bid(higher, 10, 1);
        for &lower in &ordered[index + 1..] {
            let dearer = bid(lower, 100, 10);
            assert_eq!(cheaper.replaces(dearer, 10, CAPS), Ok(()));
            assert_eq!(
                dearer.replaces(cheaper, 10, CAPS),
                Err(ReplacementRefusal::NotAllowed)
            );
        }
    }
}

#[test]
fn test_ties_need_both_bumps_and_the_priority_floor_must_be_attainable() {
    for action in [
        PoolAction::ChangePolicy(Delay::OneDay),
        PoolAction::Alert,
        PoolAction::Transfer(Delay::OneDay),
    ] {
        let pooled = bid(action, 101, 10);
        for (price, tip) in [(111, 11), (112, 10)] {
            assert_eq!(
                bid(action, price, tip).replaces(pooled, 10, CAPS),
                Err(ReplacementRefusal::Underpriced)
            );
        }
        assert_eq!(bid(action, 112, 11).replaces(pooled, 10, CAPS), Ok(()));
        let maximum = bid(action, u128::MAX, 11);
        assert_eq!(
            maximum.replaces(maximum, 10, CAPS),
            Err(ReplacementRefusal::NotAllowed)
        );
    }
    let change = PoolAction::ChangePolicy(Delay::OneWeek);
    assert_eq!(
        bid(change, 220, 110).replaces(bid(change, 200, 100), 10, CAPS),
        Ok(())
    );
    for (action, tip) in [(change, 101), (PoolAction::Alert, 11)] {
        assert_eq!(
            bid(action, 220, tip).replaces(bid(action, 200, tip), 10, CAPS),
            Err(ReplacementRefusal::NotAllowed)
        );
    }
}

fn bid(action: PoolAction, price: u128, priority: u128) -> ReplacementBid {
    ReplacementBid {
        action,
        price: GasPrice(price),
        priority: GasPrice(priority),
    }
}
