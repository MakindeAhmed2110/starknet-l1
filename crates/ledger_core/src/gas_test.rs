//! Gas and the required balance, with the expected values worked out by hand from the
//! documented costs.

use proptest::prelude::*;

use crate::account_definition::{
    AccountDefinition, DefinitionChange, MAX_ACCOUNT_DEFINITION_BYTES,
};
use crate::account_delays::{AccountDelays, RecoveryDelay};
use crate::delay_bounds::MAX_DELAY_BOUND_SECONDS;
use crate::delayed_transfer::DelayedTransfer;
use crate::encoding::{BoundedVec, Encode};
use crate::gas::{
    BALANCE_CHANGE_GAS, BLOCK_GAS_LIMIT, BODY_BYTE_GAS, DEFINITION_BYTE_GAS, DELAYED_ROW_GAS,
    Effect, GasEffect, KIND_GAS_MAX, MAX_DELAYED_TRANSFER_WEIGHT, NumRequiredSignatures,
    RECORD_CREATE_GAS, SIGNATURE_VERIFICATION_GAS, action_gas, action_least_gas, action_max_cost,
    action_max_gas, delayed_transfer_weight, num_new_recipients, num_required_signatures,
};
use crate::metadata::{METADATA_BYTES, Metadata};
use crate::signer_set::SignerSet;
use crate::transaction::{KeyHash, MAX_RECIPIENTS, TxHash};
use crate::transaction_kinds::{
    Action, ActionBody, AlertLevel, MAX_ACTION_BODY_BYTES, NetworkId, TransactionVersion,
};
use crate::{Address, Amount, Digest, GasAmount, GasPrice, Nonce, Transfer, Transfers};

#[test]
fn test_costs_are_the_documented_placeholders() {
    assert_eq!(SIGNATURE_VERIFICATION_GAS, 50_000);
    assert_eq!(BALANCE_CHANGE_GAS, 500);
    assert_eq!(BODY_BYTE_GAS, 16);
    assert_eq!(RECORD_CREATE_GAS, 20_000);
    assert_eq!(DEFINITION_BYTE_GAS, 64);
    assert_eq!(BLOCK_GAS_LIMIT, GasAmount(30_000_000));
}

fn transfer(index: u8, amount: u128) -> Transfer {
    Transfer {
        recipient: Address(Digest([index; 32])),
        amount: Amount(amount),
    }
}

// The gas of the transactions of the account design: the gas table of the P2P design's
// item 30, each case with its value worked out by hand.

/// A definition with `num_keys` key hashes, of which `threshold` sign, and no watchtowers or
/// guardian: 59 bytes with one key.
fn definition(num_keys: u8, threshold: u8) -> AccountDefinition {
    let key_hashes = (1..=num_keys)
        .map(|index| KeyHash(Digest([index; 32])))
        .collect();
    AccountDefinition::new(
        key_hashes,
        threshold,
        AccountDelays::without_recovery(0).unwrap(),
        vec![],
        None,
    )
    .expect("sorted key hashes and a threshold within them")
}

/// The body of an action at any nonce, with no metadata: 83 bytes, the action's payload and
/// the one byte that says the body has no metadata.
fn action_body(action: Action) -> ActionBody {
    ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(9),
        sender: Address(Digest([0x11; 32])),
        nonce: Nonce(7),
        price: GasPrice(5),
        priority: GasPrice(3),
        signer_set: SignerSet::Owner,
        action,
        metadata: None,
    }
}

/// What the state asks of an account whose threshold is one, for a transaction not signed with
/// the custodian.
const ONE_SIGNATURE: NumRequiredSignatures = NumRequiredSignatures(1);

/// `num_transfers` transfers of 1, 2, … to distinct recipients.
fn transfers(num_transfers: usize) -> Transfers {
    Transfers::new(
        (1..=num_transfers)
            .map(|index| {
                let index = u8::try_from(index).unwrap();
                transfer(index, u128::from(index))
            })
            .collect(),
    )
    .expect("within the cap")
}

#[test]
fn test_a_waiting_row_costs_what_a_new_record_costs() {
    assert_eq!(DELAYED_ROW_GAS, 20_000);
}

/// A transfer that waits in the queue, of `num_transfers` transfers, whose request paid to
/// create `num_records_paid_for` records.
fn queued_transfer(num_transfers: usize, num_records_paid_for: u8) -> DelayedTransfer {
    DelayedTransfer::new(
        TxHash(Digest([7; 32])),
        Address(Digest([0xa1; 32])),
        1_000,
        0,
        num_records_paid_for,
        transfers(num_transfers),
    )
    .expect("no more records than transfers")
}

#[test]
fn test_the_weight_of_a_delayed_transfer_is_its_row_its_credits_and_its_new_records() {
    // One recipient that has a record, and one that has none.
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(1, 0)),
        GasAmount(20_500)
    );
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(1, 1)),
        GasAmount(40_500)
    );
    // Each transfer adds a balance change, and each record paid for a record.
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(3, 0)),
        GasAmount(21_500)
    );
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(3, 2)),
        GasAmount(61_500)
    );
    // A row with no transfer weighs its row.
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(0, 0)),
        GasAmount(20_000)
    );
}

#[test]
fn test_the_heaviest_delayed_transfer_creates_a_record_for_each_of_the_most_recipients() {
    assert_eq!(MAX_DELAYED_TRANSFER_WEIGHT, GasAmount(348_000));
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(MAX_RECIPIENTS, 16)),
        MAX_DELAYED_TRANSFER_WEIGHT
    );
    // One record fewer is lighter by a record.
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(MAX_RECIPIENTS, 15)),
        GasAmount(328_000)
    );
}

#[test]
fn test_every_transaction_pays_for_its_signatures_its_body_and_one_balance_change() {
    // An alert's body is 85 bytes. A raise does nothing more.
    let alert = action_body(Action::Alert(AlertLevel::High));
    assert_eq!(alert.encoded_len(), 85);
    assert_eq!(
        action_gas(&alert, ONE_SIGNATURE, GasEffect::NOTHING),
        GasAmount(50_000 + 85 * 16 + 500)
    );
    assert_eq!(
        action_gas(&alert, ONE_SIGNATURE, GasEffect::NOTHING),
        GasAmount(51_860)
    );
}

#[test]
fn test_metadata_costs_the_gas_of_its_bytes_in_the_body_and_nothing_else() {
    // An alert with metadata: the 85 bytes of its body and the 32 of the metadata, at the
    // price of any byte of a body.
    let alert = action_body(Action::Alert(AlertLevel::High));
    let alert_with_metadata = ActionBody {
        metadata: Some(Metadata([0x5a; METADATA_BYTES])),
        ..alert.clone()
    };
    assert_eq!(alert_with_metadata.encoded_len(), 117);
    assert_eq!(
        action_gas(&alert_with_metadata, ONE_SIGNATURE, GasEffect::NOTHING),
        GasAmount(50_000 + 117 * 16 + 500)
    );
    assert_eq!(
        action_gas(&alert_with_metadata, ONE_SIGNATURE, GasEffect::NOTHING),
        GasAmount(52_372)
    );
    // 512 more than the same alert with none.
    assert_eq!(
        action_gas(&alert, ONE_SIGNATURE, GasEffect::NOTHING).checked_add(GasAmount(32 * 16)),
        Some(GasAmount(52_372))
    );
    // Which bytes they are changes nothing: zeros cost what any others do.
    let alert_with_zeros = ActionBody {
        metadata: Some(Metadata([0; METADATA_BYTES])),
        ..alert
    };
    assert_eq!(
        action_gas(&alert_with_zeros, ONE_SIGNATURE, GasEffect::NOTHING),
        GasAmount(52_372)
    );

    // One transfer with metadata, in a body of 133 + 32 bytes: its least gas and its most
    // are those of the transfer with none and the 512 of the metadata.
    let transfer_with_metadata = ActionBody {
        metadata: Some(Metadata([0x5a; METADATA_BYTES])),
        ..action_body(Action::Transfers(transfers(1)))
    };
    assert_eq!(transfer_with_metadata.encoded_len(), 165);
    assert_eq!(
        action_least_gas(&transfer_with_metadata),
        GasAmount(50_000 + 165 * 16 + 500 + 500)
    );
    assert_eq!(action_least_gas(&transfer_with_metadata), GasAmount(53_640));
    assert_eq!(
        action_max_gas(&transfer_with_metadata, ONE_SIGNATURE),
        GasAmount(50_000 + 165 * 16 + 500 + 20_000 + 500 + 20_000)
    );
    assert_eq!(
        action_max_gas(&transfer_with_metadata, ONE_SIGNATURE),
        GasAmount(93_640)
    );
    // The effect is counted as with none: a transfer that waits is no heavier for the
    // metadata of the transaction that asked for it, which its row does not hold.
    assert_eq!(
        action_gas(
            &transfer_with_metadata,
            ONE_SIGNATURE,
            GasEffect::delays(&queued_transfer(1, 1))
        ),
        GasAmount(53_140 + 40_500)
    );
    assert_eq!(
        delayed_transfer_weight(&queued_transfer(1, 1)),
        GasAmount(40_500)
    );
}

#[test]
fn test_a_transfer_that_pays_now_pays_for_each_credit_and_each_new_record() {
    // One transfer: a body of 83 + 1 + 48 + 1 bytes.
    let body = action_body(Action::Transfers(transfers(1)));
    assert_eq!(body.encoded_len(), 133);
    let base = 50_000 + 133 * 16 + 500;
    assert_eq!(base, 52_628);
    let Action::Transfers(one_transfer) = &body.action else {
        unreachable!("the body was built with transfers");
    };
    // To a recipient with a record, and to one without.
    assert_eq!(
        action_gas(
            &body,
            ONE_SIGNATURE,
            GasEffect::pays(one_transfer, |_| true)
        ),
        GasAmount(base + 500)
    );
    assert_eq!(
        action_gas(
            &body,
            ONE_SIGNATURE,
            GasEffect::pays(one_transfer, |_| false)
        ),
        GasAmount(base + 500 + 20_000)
    );
    // Three transfers, two of them to one new address, which is created once.
    let repeated = Transfers::new(vec![transfer(1, 5), transfer(1, 7), transfer(2, 1)])
        .expect("three transfers");
    assert_eq!(
        GasEffect::pays(&repeated, |_| false),
        GasEffect(Effect::PaysTransfers {
            num_transfers: 3,
            num_created_records: 2
        })
    );
    let existing = transfer(2, 0).recipient;
    assert_eq!(
        GasEffect::pays(&repeated, |address| *address == existing),
        GasEffect(Effect::PaysTransfers {
            num_transfers: 3,
            num_created_records: 1
        })
    );
    // With no record there yet: 3 credits and 2 records.
    assert_eq!(
        GasEffect::pays(&repeated, |_| false).gas(),
        3 * 500 + 2 * 20_000
    );
    // No transfers: nothing to pay for.
    assert_eq!(
        GasEffect::pays(&transfers(0), |_| false),
        GasEffect(Effect::PaysTransfers {
            num_transfers: 0,
            num_created_records: 0
        })
    );
    assert_eq!(GasEffect::pays(&transfers(0), |_| false).gas(), 0);
}

#[test]
fn test_a_transfer_that_waits_pays_for_its_weight() {
    // One transfer to a recipient that has a record: the row and the credit its release makes.
    let transfer = action_body(Action::Transfers(transfers(1)));
    let to_a_record = GasEffect::delays(&queued_transfer(1, 0));
    assert_eq!(
        to_a_record,
        GasEffect(Effect::DelaysTransfers {
            num_transfers: 1,
            num_records_paid_for: 0
        })
    );
    assert_eq!(
        action_gas(&transfer, ONE_SIGNATURE, to_a_record),
        GasAmount(52_628 + 20_000 + 500)
    );
    // To a recipient that has none: the record its release creates, paid for now.
    assert_eq!(
        action_gas(
            &transfer,
            ONE_SIGNATURE,
            GasEffect::delays(&queued_transfer(1, 1))
        ),
        GasAmount(52_628 + 20_000 + 500 + 20_000)
    );
    // What the request pays beside the gas of being included is the weight of its row.
    let sixteen = action_body(Action::Transfers(transfers(16)));
    let heaviest = queued_transfer(16, 16);
    assert_eq!(
        action_gas(&sixteen, ONE_SIGNATURE, GasEffect::delays(&heaviest)).checked_sub(action_gas(
            &sixteen,
            ONE_SIGNATURE,
            GasEffect::NOTHING
        )),
        Some(delayed_transfer_weight(&heaviest))
    );
    assert_eq!(delayed_transfer_weight(&heaviest), GasAmount(348_000));
    // A transfer that waits costs the row more than the same transfer paid in its block.
    let Action::Transfers(sixteen_transfers) = &sixteen.action else {
        unreachable!("the body was built with transfers");
    };
    assert_eq!(
        action_gas(&sixteen, ONE_SIGNATURE, GasEffect::delays(&heaviest)).checked_sub(action_gas(
            &sixteen,
            ONE_SIGNATURE,
            GasEffect::pays(sixteen_transfers, |_| false)
        )),
        Some(GasAmount(20_000))
    );
}

#[test]
fn test_a_definition_that_is_written_pays_for_its_bytes() {
    // A definition of one key and no watchtowers or guardian is 59 bytes.
    let one_key = definition(1, 1);
    assert_eq!(one_key.encoded_len(), 59);
    assert_eq!(
        GasEffect::writes(&one_key),
        GasEffect(Effect::WritesDefinition {
            num_definition_bytes: 59
        })
    );
    // A change at once: the body of 107 bytes and the 59 bytes of the definition it gives.
    let change = action_body(Action::ChangeDefinition(DefinitionChange {
        transfer_delay_seconds: Some(3_600),
        owner_delay_seconds: Some(3_600),
        ..DefinitionChange::default()
    }));
    assert_eq!(
        action_gas(&change, ONE_SIGNATURE, GasEffect::writes(&one_key)),
        GasAmount(50_000 + 107 * 16 + 500 + 59 * 64)
    );
    assert_eq!(
        action_gas(&change, ONE_SIGNATURE, GasEffect::writes(&one_key)),
        GasAmount(55_988)
    );
    // Three keys: 64 bytes more.
    assert_eq!(GasEffect::writes(&one_key).gas(), 59 * 64);
    assert_eq!(GasEffect::writes(&definition(3, 2)).gas(), 123 * 64);
}

#[test]
fn test_the_signatures_paid_for_are_the_ones_the_state_asks_for() {
    let one_of_one = definition(1, 1);
    let two_of_three = definition(3, 2);
    let eight_of_eight = definition(8, 8);
    assert_eq!(
        num_required_signatures(Some(&one_of_one), None),
        NumRequiredSignatures(1)
    );
    assert_eq!(
        num_required_signatures(Some(&two_of_three), None),
        NumRequiredSignatures(2)
    );
    // Signed with the custodian: the custodian's own threshold beside the account's.
    assert_eq!(
        num_required_signatures(Some(&one_of_one), Some(&two_of_three)),
        NumRequiredSignatures(3)
    );
    assert_eq!(
        num_required_signatures(Some(&eight_of_eight), Some(&eight_of_eight)),
        NumRequiredSignatures(16)
    );
    // A recovery, the guardian's alone: the custodian's threshold and no other.
    assert_eq!(
        num_required_signatures(None, Some(&two_of_three)),
        NumRequiredSignatures(2)
    );
    // Each costs one verification.
    let alert = action_body(Action::Alert(AlertLevel::Low));
    for num_signatures in [1, 2, 3, 16] {
        assert_eq!(
            action_gas(
                &alert,
                NumRequiredSignatures(num_signatures),
                GasEffect::NOTHING
            ),
            GasAmount(u64::from(num_signatures) * 50_000 + 85 * 16 + 500)
        );
    }
}

fn largest_action_body() -> ActionBody {
    ActionBody {
        nonce: Nonce(0),
        signer_set: SignerSet::Both,
        metadata: Some(Metadata([0xa5; METADATA_BYTES])),
        ..action_body(Action::Transfers(transfers(MAX_RECIPIENTS)))
    }
}

#[test]
fn test_the_gas_max_of_the_kinds_is_the_gas_of_the_largest_action() {
    // Eight signatures of the account and eight of its guardian, a body of 885 bytes (16
    // transfers and metadata), the payer's balance change, and a transfer that waits: its
    // row, and 16 credits that each create a record.
    let body = largest_action_body();
    assert_eq!(body.encoded_len(), MAX_ACTION_BODY_BYTES);
    assert_eq!(MAX_ACTION_BODY_BYTES, 885);
    let gas = action_gas(
        &body,
        NumRequiredSignatures(16),
        GasEffect::delays(&queued_transfer(16, 16)),
    );
    assert_eq!(
        gas,
        GasAmount(16 * 50_000 + 885 * 16 + 500 + 20_000 + 16 * (500 + 20_000))
    );
    assert_eq!(gas, GasAmount(1_162_660));
    assert_eq!(KIND_GAS_MAX, GasAmount(1_162_660));
}

// The bounds a body puts on its gas, whatever the state: the least gas, and the most, which a
// sender's balance must cover.

#[test]
fn test_the_least_gas_of_a_transfer_is_its_gas_where_every_recipient_has_a_record() {
    // A later transfer of one: one signature, its body of 133 bytes, the payer's balance
    // change and one credit.
    let later = action_body(Action::Transfers(transfers(1)));
    assert_eq!(
        action_least_gas(&later),
        GasAmount(50_000 + 133 * 16 + 500 + 500)
    );
    assert_eq!(action_least_gas(&later), GasAmount(53_128));
    let Action::Transfers(one_transfer) = &later.action else {
        unreachable!("the body was built with transfers");
    };
    assert_eq!(
        action_gas(
            &later,
            ONE_SIGNATURE,
            GasEffect::pays(one_transfer, |_| true)
        ),
        GasAmount(53_128)
    );
    // Paying a new record, or waiting, costs more.
    assert_eq!(
        action_gas(
            &later,
            ONE_SIGNATURE,
            GasEffect::pays(one_transfer, |_| false)
        ),
        GasAmount(73_128)
    );
    assert_eq!(
        action_gas(
            &later,
            ONE_SIGNATURE,
            GasEffect::delays(&queued_transfer(1, 0))
        ),
        GasAmount(73_128)
    );

    // Signed with the custodian: one signature more, the fewest its guardian's
    // definition can ask for.
    let co_signed = ActionBody {
        signer_set: SignerSet::Both,
        ..later
    };
    assert_eq!(
        action_least_gas(&co_signed),
        GasAmount(2 * 50_000 + 133 * 16 + 500 + 500)
    );
    assert_eq!(action_least_gas(&co_signed), GasAmount(103_128));
    // Sixteen credits cost 8,000, less than a waiting row of 20,000: the cheapest effect
    // pays them, in a body of 853 bytes.
    let sixteen = action_body(Action::Transfers(transfers(16)));
    assert_eq!(sixteen.encoded_len(), 853);
    assert_eq!(
        action_least_gas(&sixteen),
        GasAmount(50_000 + 853 * 16 + 500 + 16 * 500)
    );
    assert_eq!(action_least_gas(&sixteen), GasAmount(72_148));
    // No transfers, in a body of 85 bytes: nothing beyond what every transaction pays for.
    let none = action_body(Action::Transfers(transfers(0)));
    assert_eq!(none.encoded_len(), 85);
    assert_eq!(action_least_gas(&none), GasAmount(50_000 + 85 * 16 + 500));
    assert_eq!(action_least_gas(&none), GasAmount(51_860));
}

#[test]
fn test_the_least_gas_of_a_change_and_an_alert() {
    // A definition change is counted with no effect: below the 59 bytes or more of the
    // definition it writes when it takes effect, and below the row it adds when it waits.
    let change = action_body(Action::ChangeDefinition(DefinitionChange {
        transfer_delay_seconds: Some(3_600),
        owner_delay_seconds: Some(3_600),
        ..DefinitionChange::default()
    }));
    assert_eq!(
        action_least_gas(&change),
        GasAmount(50_000 + 107 * 16 + 500)
    );
    assert_eq!(action_least_gas(&change), GasAmount(52_212));
    assert_eq!(
        action_gas(&change, ONE_SIGNATURE, GasEffect::writes(&definition(1, 1))),
        GasAmount(55_988)
    );
    // An alert, which does nothing more.
    let alert = action_body(Action::Alert(AlertLevel::High));
    assert_eq!(action_least_gas(&alert), GasAmount(50_000 + 85 * 16 + 500));
    assert_eq!(action_least_gas(&alert), GasAmount(51_860));
}

#[test]
fn test_the_max_gas_of_an_action_counts_its_dearest_effect() {
    // One transfer that waits and pays for a new record: the row, the credit and the record.
    let later = action_body(Action::Transfers(transfers(1)));
    assert_eq!(
        action_max_gas(&later, ONE_SIGNATURE),
        GasAmount(52_628 + 20_000 + 500 + 20_000)
    );
    assert_eq!(action_max_gas(&later, ONE_SIGNATURE), GasAmount(93_128));
    // The signatures are the ones the state asks for: two of them.
    assert_eq!(
        action_max_gas(&later, NumRequiredSignatures(2)),
        GasAmount(93_128 + 50_000)
    );
    // No transfers, in a body of 85 bytes: the row alone.
    let none = action_body(Action::Transfers(transfers(0)));
    assert_eq!(
        action_max_gas(&none, ONE_SIGNATURE),
        GasAmount(50_000 + 85 * 16 + 500 + 20_000)
    );
    assert_eq!(action_max_gas(&none, ONE_SIGNATURE), GasAmount(71_860));
    // Three transfers in a body of 229 bytes, two of them to one new address: the row, three
    // credits and two records at most.
    let repeated = action_body(Action::Transfers(
        Transfers::new(vec![transfer(1, 5), transfer(1, 7), transfer(2, 1)])
            .expect("three transfers"),
    ));
    assert_eq!(repeated.encoded_len(), 229);
    assert_eq!(
        action_max_gas(&repeated, ONE_SIGNATURE),
        GasAmount(50_000 + 229 * 16 + 500 + 20_000 + 3 * 500 + 2 * 20_000)
    );
    assert_eq!(action_max_gas(&repeated, ONE_SIGNATURE), GasAmount(115_664));
    // A change: writing the longest definition, of 579 bytes.
    let change = action_body(Action::ChangeDefinition(DefinitionChange {
        transfer_delay_seconds: Some(3_600),
        owner_delay_seconds: Some(3_600),
        ..DefinitionChange::default()
    }));
    assert_eq!(
        action_max_gas(&change, ONE_SIGNATURE),
        GasAmount(50_000 + 107 * 16 + 500 + 579 * 64)
    );
    assert_eq!(action_max_gas(&change, ONE_SIGNATURE), GasAmount(89_268));
    // An alert has one gas: its most is its least.
    let alert = action_body(Action::Alert(AlertLevel::High));
    assert_eq!(
        action_max_gas(&alert, ONE_SIGNATURE),
        GasAmount(50_000 + 85 * 16 + 500)
    );
    assert_eq!(action_max_gas(&alert, ONE_SIGNATURE), GasAmount(51_860));
    // The largest action, with every signature the state can ask for, is the gas max of the
    // kinds.
    assert_eq!(
        action_max_gas(&largest_action_body(), NumRequiredSignatures(16)),
        KIND_GAS_MAX
    );
}

#[test]
fn test_the_max_cost_of_an_action_is_its_transfers_and_its_gas_at_its_price() {
    // Transfers of 1 and 2, at a price of 5.
    let two = action_body(Action::Transfers(transfers(2)));
    assert_eq!(
        action_max_cost(&two, GasAmount(1_000)),
        Some(Amount(3 + 1_000 * 5))
    );
    // At its most gas: a body of 181 bytes, a row, two credits and two new records.
    let gas = action_max_gas(&two, ONE_SIGNATURE);
    assert_eq!(
        gas,
        GasAmount(50_000 + 181 * 16 + 500 + 20_000 + 2 * 500 + 2 * 20_000)
    );
    assert_eq!(gas, GasAmount(114_396));
    assert_eq!(action_max_cost(&two, gas), Some(Amount(3 + 114_396 * 5)));
    assert_eq!(action_max_cost(&two, gas), Some(Amount(571_983)));
    // A change and an alert move nothing: the gas at the price.
    let change = action_body(Action::ChangeDefinition(DefinitionChange {
        transfer_delay_seconds: Some(3_600),
        owner_delay_seconds: Some(3_600),
        ..DefinitionChange::default()
    }));
    assert_eq!(
        action_max_cost(&change, GasAmount(1_000)),
        Some(Amount(5_000))
    );
    let alert = action_body(Action::Alert(AlertLevel::Low));
    assert_eq!(
        action_max_cost(&alert, GasAmount(1_000)),
        Some(Amount(5_000))
    );
    // At a price of 0: the transfers alone.
    let free = ActionBody {
        price: GasPrice(0),
        priority: GasPrice(0),
        ..two
    };
    assert_eq!(action_max_cost(&free, GasAmount(1_000)), Some(Amount(3)));
}

#[test]
fn test_the_max_cost_of_an_action_that_overflows_is_none() {
    // The fees alone overflow.
    let huge_price = ActionBody {
        price: GasPrice(u128::MAX / 2),
        ..action_body(Action::Alert(AlertLevel::Low))
    };
    assert_eq!(action_max_cost(&huge_price, GasAmount(3)), None);
    // The transfers alone overflow.
    let huge_transfers = action_body(Action::Transfers(
        Transfers::new(vec![transfer(1, u128::MAX), transfer(2, 1)]).expect("two transfers"),
    ));
    assert_eq!(action_max_cost(&huge_transfers, GasAmount(0)), None);
    // Each fits, and their sum does not: u128::MAX transferred and a fee of 5.
    let at_the_limit = action_body(Action::Transfers(
        Transfers::new(vec![transfer(1, u128::MAX)]).expect("one transfer"),
    ));
    assert_eq!(
        action_max_cost(&at_the_limit, GasAmount(0)),
        Some(Amount(u128::MAX))
    );
    assert_eq!(action_max_cost(&at_the_limit, GasAmount(1)), None);
}

/// An effect an action can have in some state: a transfer pays in its block or waits, a
/// change writes a definition, an alert does nothing more.
fn arb_effect_of(action: &Action) -> BoxedStrategy<GasEffect> {
    match action {
        Action::Transfers(transfers) => {
            let num_transfers =
                u8::try_from(transfers.len()).expect("at most MAX_RECIPIENTS transfers");
            prop_oneof![
                (0..=num_transfers).prop_map(move |num_records_paid_for| {
                    GasEffect(Effect::DelaysTransfers {
                        num_transfers,
                        num_records_paid_for,
                    })
                }),
                (0..=num_transfers).prop_map(move |num_created_records| {
                    GasEffect(Effect::PaysTransfers {
                        num_transfers,
                        num_created_records,
                    })
                }),
            ]
            .boxed()
        }
        Action::ChangeDefinition(_) => {
            let max_definition_bytes = u16::try_from(MAX_ACCOUNT_DEFINITION_BYTES)
                .expect("the longest definition fits a u16");
            (50..=max_definition_bytes)
                .prop_map(|num_definition_bytes| {
                    GasEffect(Effect::WritesDefinition {
                        num_definition_bytes,
                    })
                })
                .boxed()
        }
        Action::Alert(_) => Just(GasEffect::NOTHING).boxed(),
    }
}

/// An action of every kind and size, signed
/// with the custodian or not, with metadata or without, and an effect it can have.
fn arb_action_and_effect() -> impl Strategy<Value = (ActionBody, GasEffect)> {
    let action = prop_oneof![
        (0..=MAX_RECIPIENTS).prop_map(|num_transfers| Action::Transfers(transfers(num_transfers))),
        (
            prop::option::of(1..=8u8),
            prop::option::of(0..=8u8),
            prop::option::of(1..=8u8),
            any::<bool>()
        )
            .prop_map(|(num_keys, num_watchtowers, threshold, sets_custodian)| {
                let digests = |count: u8| (1..=count).map(|index| Digest([index; 32]));
                Action::ChangeDefinition(DefinitionChange {
                    key_hashes: num_keys.map(|count| {
                        BoundedVec::new(digests(count).map(KeyHash).collect())
                            .expect("at most eight")
                    }),
                    threshold,
                    transfer_delay_seconds: Some(MAX_DELAY_BOUND_SECONDS),
                    owner_delay_seconds: Some(MAX_DELAY_BOUND_SECONDS),
                    recovery_delay: Some(RecoveryDelay::After(MAX_DELAY_BOUND_SECONDS)),
                    watchtowers: num_watchtowers.map(|count| {
                        BoundedVec::new(digests(count).map(Address).collect())
                            .expect("at most eight")
                    }),
                    guardian: sets_custodian.then_some(Some(Address(Digest([0xc5; 32])))),
                })
            }),
        prop::sample::select(AlertLevel::ALL.to_vec()).prop_map(Action::Alert),
    ];
    (
        action,
        prop::sample::select(vec![SignerSet::Owner, SignerSet::Both]),
        prop::option::of(any::<[u8; METADATA_BYTES]>().prop_map(Metadata)),
    )
        .prop_flat_map(|(action, signer_set, metadata)| {
            let effect = arb_effect_of(&action);
            effect.prop_map(move |effect| {
                let body = ActionBody {
                    signer_set,
                    metadata,
                    ..action_body(action.clone())
                };
                (body, effect)
            })
        })
}

proptest! {
    /// The Gas rule can hold every transaction to `KIND_GAS_MAX`: no body, no state and no
    /// number of signatures the state can ask for gives more.
    #[test]
    fn test_no_transaction_of_the_kinds_is_above_their_gas_max(
        (body, effect) in arb_action_and_effect(),
        num_signatures in 1u16..=16,
    ) {
        let gas = action_gas(&body, NumRequiredSignatures(num_signatures), effect);
        prop_assert!(gas <= KIND_GAS_MAX, "{gas} for {effect:?}");
        let of_the_effect = match effect.0 {
            Effect::Nothing => 0,
            Effect::DelaysTransfers { num_transfers, num_records_paid_for } => {
                20_000 + u64::from(num_transfers) * 500 + u64::from(num_records_paid_for) * 20_000
            }
            Effect::PaysTransfers { num_transfers, num_created_records } => {
                u64::from(num_transfers) * 500 + u64::from(num_created_records) * 20_000
            }
            Effect::WritesDefinition { num_definition_bytes } => {
                u64::from(num_definition_bytes) * 64
            }
        };
        prop_assert_eq!(
            gas,
            GasAmount(
                u64::from(num_signatures) * 50_000
                    + u64::try_from(body.encode().len()).unwrap() * 16
                    + 500
                    + of_the_effect
            )
        );
    }

    /// The least gas and the most gas bound the gas of an action in every state: whatever
    /// effect it has, and however many signatures the state asks for, which are at least the
    /// fewest its body allows.
    #[test]
    fn test_the_gas_of_an_action_is_within_its_bounds_in_every_state(
        (body, effect) in arb_action_and_effect(),
        num_more_signatures in 0u16..=15,
    ) {
        let fewest = NumRequiredSignatures(1 + u16::from(body.signed_with_custodian()));
        // From the fewest up to the cap of 16.
        let num_signatures =
            NumRequiredSignatures(fewest.0 + num_more_signatures % (17 - fewest.0));
        let gas = action_gas(&body, num_signatures, effect);
        let least = action_least_gas(&body);
        let most = action_max_gas(&body, num_signatures);
        prop_assert!(least <= gas, "{least} above {gas} for {effect:?}");
        prop_assert!(gas <= most, "{gas} above {most} for {effect:?}");
        prop_assert!(most <= KIND_GAS_MAX, "{most}");
        // The least gas of a transfer, written out: the fewest signatures, the body, the
        // payer's balance change, and its credits to existing
        // records. Some state gives it exactly this.
        if let Action::Transfers(transfers) = &body.action {
            let fewest_signatures = 1
                + u64::from(body.signed_with_custodian());
            let credits = u64::try_from(transfers.len()).unwrap() * 500;
            prop_assert_eq!(
                least,
                GasAmount(
                    fewest_signatures * 50_000
                        + u64::try_from(body.encode().len()).unwrap() * 16
                        + 500
                        + credits
                )
            );
        }
    }

    /// The weight of every row is its formula, within the heaviest, and a record more is
    /// heavier by a record.
    #[test]
    fn test_no_delayed_transfer_is_heavier_than_the_heaviest(
        num_transfers in 0..=MAX_RECIPIENTS,
        num_records in any::<prop::sample::Index>(),
    ) {
        let num_records_paid_for =
            u8::try_from(num_records.index(num_transfers + 1)).expect("at most the recipients");
        let weight = delayed_transfer_weight(&queued_transfer(num_transfers, num_records_paid_for));
        prop_assert_eq!(
            weight,
            GasAmount(
                20_000 + 500 * u64::try_from(num_transfers).unwrap() + 20_000 * u64::from(num_records_paid_for)
            )
        );
        prop_assert!(weight <= MAX_DELAYED_TRANSFER_WEIGHT);
    }

    /// The records a list of transfers creates, against a count over the set of its
    /// recipients.
    #[test]
    fn test_new_recipients_are_counted_once_each(
        recipients in prop::collection::vec(0u8..6, 0..=MAX_RECIPIENTS),
        existing in prop::collection::hash_set(0u8..6, 0..6),
    ) {
        let list: Vec<Transfer> =
            recipients.iter().map(|recipient| transfer(*recipient, 1)).collect();
        let distinct_new: std::collections::HashSet<u8> = recipients
            .iter()
            .copied()
            .filter(|recipient| !existing.contains(recipient))
            .collect();
        let exists = |address: &Address| existing.contains(&address.as_bytes()[0]);
        prop_assert_eq!(num_new_recipients(&list, exists), distinct_new.len());
    }
}
