use ledger_core::transaction_kinds::ACTION_HASH_TAG;
use ledger_core::{
    AccountConfig, AccountDefinition, AlertLevel, ConfigInForce, ConfigRowError, DefinitionChange,
    GasAmount, GasPrice, KeyHash, METADATA_BYTES, Metadata, NetworkId, SignerSet,
    TransactionVersion,
};
use ledger_core::{BySignerSet, SignatureScheme};
use ledger_core::{Decode, decode_exact};
use proptest::prelude::*;
use serde_json::{Value, json};
use starknet_pq_net::service::MissingReleaseList;
use starknet_pq_p2p::block::{BLOCK_HASH_TAG, BlockHeader};
use starknet_pq_p2p::hash::{BlockHash, Digest, ledger_hash};
use starknet_pq_p2p::node::{ConfigAtTip, TxInclusion};
use starknet_pq_p2p::release_outcome::{ReleaseEffect, ReleaseListEntry};
use starknet_pq_p2p::storage::{BlockStatus, StoredHeader};
use starknet_pq_p2p::transaction::{Action, ActionBody, Amount, Nonce, Transfer, Transfers};
use starknet_pq_p2p::transfer_status::{DelayedStatusError, TransferEffect};
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::bitcoin_job::BitcoinJob;
use starknet_pq_pow::compact_target::CompactTarget;
use starknet_pq_pow::work::Work;

use super::*;
use crate::hex_param::from_hex;
use crate::network_info::DelayParamsInfo;

fn hex_of(byte: u8) -> String {
    format!("0x{}", format!("{byte:02x}").repeat(32))
}

/// A network's delay parameters with alert steps of 5, 10 and 20 minutes.
fn delay_params() -> DelayParamsInfo {
    DelayParamsInfo {
        min_transfer_delay_seconds: 180,
        max_transfer_delay_seconds: 172_800,
        max_owner_delay_seconds: 31_536_000,
        max_recovery_delay_seconds: 31_536_000,
        alert_delays_seconds: vec![300, 600, 1_200],
        watchtowers: vec![hex_of(9)],
        max_config_change_tip: "1000".to_owned(),
        max_alert_tip: "1000".to_owned(),
        block_release_gas_limit: 30_000_000,
    }
}

fn tip(height: u64) -> ChainTip {
    ChainTip {
        hash: BlockHash(Digest([0xaa; 32])),
        height: Height(height),
        total_work: Work::from(1),
    }
}

/// The chain an AuxPoW of these tests is checked as.
const CHAIN_ID: ChainId = ChainId(0x5350);

fn header() -> BlockHeader {
    BlockHeader {
        parent_hash: BlockHash(Digest([1; 32])),
        height: Height(7),
        tx_list_commitment: Digest([2; 32]),
        release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
        gas_used: GasAmount(52_048),
        base_price: GasPrice(u128::MAX),
        reward_address: Address(Digest([3; 32])),
        timestamp: 1_764_750_000,
        difficulty_target: CompactTarget::EASIEST,
    }
}

#[test]
fn amounts_and_prices_are_decimal_strings_up_to_the_largest() {
    let account = AccountAtTip {
        tip: tip(7),
        record: AccountRecord {
            balance: Amount(u128::MAX),
            nonce: Nonce(u64::MAX),
            ..AccountRecord::default()
        },
        config: Ok(ConfigAtTip::initial(
            Address(Digest([4; 32])),
            1_764_750_000,
        )),
    };
    assert_eq!(
        serde_json::to_value(
            AccountResult::new(Address(Digest([4; 32])), &account, &delay_params()).unwrap()
        )
        .unwrap(),
        json!({
            "tip": {"hash": hex_of(0xaa), "height": 7},
            "address": hex_of(4),
            "exists": true,
            "balance": "340282366920938463463374607431768211455",
            "nonce": u64::MAX,
            "config": ConfigResult::from(&ConfigAtTip::initial(Address(Digest([4; 32])), 1_764_750_000)),
            "alert": null,
        })
    );
    let tip_result = TipResult::from(TipWithHeader {
        tip: tip(7),
        header: header(),
        next_base_price: GasPrice(u128::MAX),
    });
    assert_eq!(
        serde_json::to_value(tip_result).unwrap(),
        json!({
            "hash": hex_of(0xaa),
            "height": 7,
            "timestamp": 1_764_750_000u64,
            "next_base_price": "340282366920938463463374607431768211455",
        })
    );
}

#[test]
fn an_address_without_a_record_does_not_exist() {
    let account = AccountAtTip {
        tip: tip(0),
        record: AccountRecord::default(),
        config: Ok(ConfigAtTip::initial(Address::default(), 1_764_750_000)),
    };
    let result = serde_json::to_value(
        AccountResult::new(Address::default(), &account, &delay_params()).unwrap(),
    )
    .unwrap();
    assert_eq!(result["exists"], json!(false));
    assert_eq!(result["balance"], json!("0"));
    assert_eq!(result["nonce"], json!(0));
    assert_eq!(result.get("pool_tx"), None);
    // A record with a nonce and no balance exists: the account spent all it had.
    let spent = AccountAtTip {
        record: AccountRecord {
            nonce: Nonce(1),
            ..AccountRecord::default()
        },
        ..account
    };
    assert!(
        AccountResult::new(Address::default(), &spent, &delay_params())
            .unwrap()
            .exists
    );
}

#[test]
fn test_an_account_shows_its_last_alert_and_when_it_expires() {
    let watchtower = |alert_level, alert_raised_at| AccountAtTip {
        tip: tip(4),
        record: AccountRecord {
            balance: Amount(1),
            alert_level,
            alert_raised_at,
            ..AccountRecord::default()
        },
        config: Ok(ConfigAtTip::initial(
            Address(Digest([9; 32])),
            1_764_750_000,
        )),
    };
    let alert_of = |account: &AccountAtTip| {
        AccountResult::new(Address(Digest([9; 32])), account, &delay_params())
            .map(|result| serde_json::to_value(result).unwrap()["alert"].clone())
    };
    // Never raised: no alert.
    assert_eq!(alert_of(&watchtower(AlertLevel::None, 0)), Ok(json!(null)));
    // Level 2 is the second step, 600 s; raised at 1_000_030, it ends at 1_000_630.
    assert_eq!(
        alert_of(&watchtower(AlertLevel::Medium, 1_000_030)),
        Ok(json!({"level": 2, "raised_at": 1_000_030, "expires_at": 1_000_630}))
    );
    assert_eq!(
        alert_of(&watchtower(AlertLevel::Low, 1_000_020)),
        Ok(json!({"level": 1, "raised_at": 1_000_020, "expires_at": 1_000_320}))
    );
    assert_eq!(
        alert_of(&watchtower(AlertLevel::High, 1_000_020)),
        Ok(json!({"level": 3, "raised_at": 1_000_020, "expires_at": 1_001_220}))
    );
    // A level with no step on the network: the state breaks a rule the node holds it to.
    let two_steps = DelayParamsInfo {
        alert_delays_seconds: vec![300, 600],
        ..delay_params()
    };
    assert_eq!(
        AccountResult::new(
            Address(Digest([9; 32])),
            &watchtower(AlertLevel::High, 1_000_020),
            &two_steps
        ),
        Err(ApiError::Internal {
            reason: "an alert at level 3, which names no step".to_owned(),
        })
    );
}

#[test]
fn test_an_account_shows_its_config_and_fails_on_a_row_that_gives_none() {
    let definition = AccountDefinition::single_key(KeyHash(Digest([0xc1; 32])));
    let row = AccountConfig::new(definition.clone());
    let config = ConfigAtTip {
        row: row.clone(),
        timestamp: 1_764_750_000,
        in_force: ConfigInForce {
            definition,
            cancel_count: 0,
            pending_change: None,
        },
        pending_change_timing: None,
    };
    let account = AccountAtTip {
        tip: tip(3),
        record: AccountRecord {
            nonce: Nonce(1),
            ..AccountRecord::default()
        },
        config: Ok(config.clone()),
    };
    let result = AccountResult::new(Address(Digest([4; 32])), &account, &delay_params()).unwrap();
    assert_eq!(result.config, ConfigResult::from(&config));
    assert_eq!(
        serde_json::to_value(&result).unwrap()["config"]["stored"]["key_hashes"],
        json!([hex_of(0xc1)])
    );
    let broken = AccountAtTip {
        config: Err(ConfigRowError::GuardianChangeWithoutRecoveryDelay),
        ..account
    };
    assert_eq!(
        AccountResult::new(Address(Digest([4; 32])), &broken, &delay_params()),
        Err(ApiError::Internal {
            reason: format!(
                "the config row of {}: a pending change of the guardian on a config that has \
                 no recovery delay",
                hex_of(4)
            ),
        })
    );
}

#[test]
fn invalid_block_depth_is_an_internal_error() {
    let hash = BlockHash(Digest([6; 32]));
    for (height, head) in [(11, 10), (0, u64::MAX)] {
        assert_eq!(
            ConfirmedBlock::new(hash, Height(height), tip(head)),
            Err(ApiError::Internal {
                reason: format!("invalid depth for block at height {height} with tip at {head}"),
            })
        );
    }
}

#[test]
fn status_reports_only_canonical_inclusion_at_the_observed_tip() {
    let status = |inclusion| {
        let status = TxStatus {
            tip: tip(10),
            inclusion,
            delayed: Ok(None),
        };
        serde_json::to_value(TxStatusResult::new(TxHash(Digest([5; 32])), status).unwrap()).unwrap()
    };
    let tip_ref = json!({"hash": hex_of(0xaa), "height": 10});
    assert_eq!(status(None), json!({"tip": tip_ref, "inclusion": null}));
    for (height, depth) in [(10, 1), (7, 4)] {
        assert_eq!(
            status(Some(TxInclusion {
                block_hash: BlockHash(Digest([6; 32])),
                height: Height(height),
                position: 2,
            })),
            json!({
                "tip": tip_ref,
                "inclusion": {"hash": hex_of(6), "height": height, "position": 2, "depth": depth},
                "delayed": null,
            })
        );
    }
}

#[test]
fn test_an_included_transfer_that_waits_shows_where_it_stands() {
    let delayed = |state| {
        let status = TxStatus {
            tip: tip(10),
            inclusion: Some(TxInclusion {
                block_hash: BlockHash(Digest([6; 32])),
                height: Height(7),
                position: 0,
            }),
            delayed: Ok(Some(DelayedStatus {
                state,
                release_time: 1_764_750_120,
            })),
        };
        let result = TxStatusResult::new(TxHash(Digest([5; 32])), status).unwrap();
        assert_eq!(result.inclusion.as_ref().unwrap().block.depth, 4);
        serde_json::to_value(result).unwrap()["delayed"].clone()
    };
    let shown = [
        (
            DelayedState::Waiting,
            json!({"outcome": null, "reason": null, "release_time": 1_764_750_120_u64,
                "release_block": null}),
        ),
        (
            DelayedState::Released {
                block_hash: BlockHash(Digest([9; 32])),
                height: Height(9),
            },
            json!({"outcome": "accepted", "reason": null, "release_time": 1_764_750_120_u64,
                "release_block": {"hash": hex_of(9), "height": 9, "depth": 2}}),
        ),
        (
            DelayedState::Dropped {
                reason: DropReason::InsufficientFunds,
                block_hash: BlockHash(Digest([9; 32])),
                height: Height(9),
            },
            json!({"outcome": "rejected", "reason": "insufficient_funds",
                "release_time": 1_764_750_120_u64, "release_block": {"hash": hex_of(9), "height": 9, "depth": 2}}),
        ),
        (
            DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash: BlockHash(Digest([9; 32])),
                height: Height(9),
            },
            json!({"outcome": "rejected", "reason": "canceled", "release_time": 1_764_750_120_u64,
                "release_block": {"hash": hex_of(9), "height": 9, "depth": 2}}),
        ),
    ];
    for (state, expected) in shown {
        assert_eq!(delayed(state), expected, "{state:?}");
    }
}

#[test]
fn test_a_status_index_that_breaks_its_rules_is_a_broken_state() {
    let status = TxStatus {
        tip: tip(10),
        inclusion: Some(TxInclusion {
            block_hash: BlockHash(Digest([6; 32])),
            height: Height(7),
            position: 0,
        }),
        delayed: Err(DelayedStatusError::SecondRequest {
            block_hash: BlockHash(Digest([9; 32])),
        }),
    };
    assert_eq!(
        TxStatusResult::new(TxHash(Digest([5; 32])), status),
        Err(ApiError::Internal {
            reason: format!(
                "the delayed transfer of {}: block {} has a second request of the transfer in \
                 the status index",
                hex_of(5),
                hex_of(9)
            ),
        })
    );
}

#[test]
fn a_submission_names_the_hash_and_the_place() {
    assert_eq!(
        serde_json::to_value(SubmitResult::new(
            TxHash(Digest([8; 32])),
            StatusName::Waiting
        ))
        .unwrap(),
        json!({"hash": hex_of(8), "status": "waiting"})
    );
}

/// A body of account 7 at nonce 3 that does `action`.
fn body_with(action: Action) -> TransactionBody {
    TransactionBody::Action(Box::new(ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(1),
        sender: Address(Digest([7; 32])),
        nonce: Nonce(3),
        price: GasPrice(30),
        priority: GasPrice(2),
        signer_set: SignerSet::Owner,
        action,
        metadata: None,
    }))
}

fn body() -> TransactionBody {
    body_with(Action::Transfers(
        Transfers::new(vec![
            Transfer {
                recipient: Address(Digest([8; 32])),
                amount: Amount(u128::MAX),
            },
            Transfer {
                recipient: Address(Digest([9; 32])),
                amount: Amount(1),
            },
        ])
        .unwrap(),
    ))
}

#[test]
fn test_a_body_that_is_not_a_transfer_shows_what_its_action_carries() {
    // A recovery: the guardian alone signs, so the change names the owner's keys or threshold
    // and nothing else.
    let change = DefinitionChange {
        threshold: Some(2),
        ..DefinitionChange::default()
    };
    let TransactionBody::Action(change_body) = body_with(Action::ChangeDefinition(change));
    let recovery_body = ActionBody {
        signer_set: SignerSet::Guardian,
        ..*change_body
    };
    assert_eq!(recovery_body.check(), Ok(()));
    let recovery = TransactionBody::Action(Box::new(recovery_body));
    // The change's own fields, and no list of transfers.
    assert_eq!(
        serde_json::to_value(BodyResult::new(&recovery, None)).unwrap(),
        json!({
            "hash": to_hex(recovery.tx_hash().as_bytes()),
            "version": 1,
            "sender": hex_of(7),
            "nonce": 3,
            "price": "30",
            "priority": "2",
            "signer_set": "guardian",
            "action": {"change_definition": {"threshold": 2}},
            "metadata": null,
            "effect": null,
        })
    );
    // An alert's level.
    let alert = body_with(Action::Alert(AlertLevel::Medium));
    assert_eq!(alert.action_body().check(), Ok(()));
    assert_eq!(
        serde_json::to_value(BodyResult::new(&alert, None)).unwrap(),
        json!({
            "hash": to_hex(alert.tx_hash().as_bytes()),
            "version": 1,
            "sender": hex_of(7),
            "nonce": 3,
            "price": "30",
            "priority": "2",
            "signer_set": "owner",
            "action": {"alert": 2},
            "metadata": null,
            "effect": null,
        })
    );
}

#[test]
fn test_a_body_shows_its_metadata_as_hex_and_none_as_null() {
    let metadata_bytes: [u8; METADATA_BYTES] =
        core::array::from_fn(|index| 0x40 + u8::try_from(index).unwrap());
    let with = |action: Action, metadata: Option<Metadata>| {
        let TransactionBody::Action(body) = body_with(action);
        TransactionBody::Action(Box::new(ActionBody { metadata, ..*body }))
    };
    let transfers = || {
        Action::Transfers(
            Transfers::new(vec![Transfer {
                recipient: Address(Digest([8; 32])),
                amount: Amount(1),
            }])
            .unwrap(),
        )
    };
    // None is `null`.
    let none = BodyResult::new(&with(transfers(), None), None);
    assert_eq!(none.body.metadata, None);
    assert_eq!(
        serde_json::to_value(&none).unwrap()["metadata"],
        json!(null)
    );
    // Some is its 32 bytes in order, as `0x` and 64 lowercase hex digits.
    let some = with(transfers(), Some(Metadata(metadata_bytes)));
    let result = BodyResult::new(&some, None);
    assert_eq!(
        serde_json::to_value(&result).unwrap()["metadata"],
        json!("0x404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f")
    );
    // The hash shown is the body's own, which the metadata is part of.
    assert_eq!(result.hash, some.tx_hash());
    // 32 zero bytes are metadata, not none.
    let zeros = BodyResult::new(
        &with(transfers(), Some(Metadata([0; METADATA_BYTES]))),
        None,
    );
    assert_eq!(
        serde_json::to_value(&zeros).unwrap()["metadata"],
        json!(format!("0x{}", "00".repeat(32)))
    );
    // Every action shows it the same way.
    for action in [
        Action::Alert(AlertLevel::Low),
        Action::ChangeDefinition(DefinitionChange::default()),
    ] {
        let result = BodyResult::new(&with(action, Some(Metadata(metadata_bytes))), None);
        assert_eq!(
            serde_json::to_value(&result).unwrap()["metadata"],
            json!(to_hex(&metadata_bytes)),
            "{:?}",
            result.body.action
        );
    }
}

#[test]
fn test_a_transactions_key_hashes_name_the_keys_of_its_signer_set() {
    let owner_alone = TxListEntry {
        tx_hash: TxHash::from([1; 32]),
        keys: BySignerSet::Owner(block_key(0xc1)).into(),
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&owner_alone)).unwrap(),
        json!({"owner": to_hex(block_key(0xc1).key_hash().as_bytes()), "guardian": null})
    );
    let co_signed = TxListEntry {
        keys: BySignerSet::Both {
            owner: block_key(0xc1),
            custodian: block_key(0xc2),
        }
        .into(),
        ..owner_alone
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&co_signed)).unwrap(),
        json!({"owner": to_hex(block_key(0xc1).key_hash().as_bytes()), "guardian": to_hex(block_key(0xc2).key_hash().as_bytes())})
    );
    let recovery = TxListEntry {
        keys: BySignerSet::Guardian(block_key(0xc2)).into(),
        ..owner_alone
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&recovery)).unwrap(),
        json!({"owner": null, "guardian": to_hex(block_key(0xc2).key_hash().as_bytes())})
    );
}

#[test]
fn a_block_gives_its_difficulty_target_as_eight_hex_digits_of_the_compact_form() {
    // The hardest target's first byte is `0x09`: its leading zero is kept.
    for (difficulty_target, expected) in [
        (CompactTarget::EASIEST, "0x207fffff"),
        (CompactTarget::HARDEST, "0x09010000"),
    ] {
        let mut contents = block_contents(Vec::new());
        contents.stored.header.difficulty_target = difficulty_target;
        let result = BlockResult::new(&contents, BlockParts::default()).unwrap();
        assert_eq!(result.difficulty_target, expected);
    }
}

#[test]
fn a_block_lists_its_hashes_and_its_bodies_only_when_asked() {
    let body = body();
    let contents = |bodies| BlockContents {
        bodies,
        ..block_contents(vec![TxListEntry {
            tx_hash: body.tx_hash(),
            keys: BySignerSet::Both {
                owner: block_key(0xc1),
                custodian: block_key(0xc2),
            }
            .into(),
        }])
    };
    let tx_hash = to_hex(body.tx_hash().as_bytes());
    let without = json!({
        "hash": hex_of(0xbb),
        "height": 12,
        "parent_hash": hex_of(1),
        "timestamp": 1_764_750_000u64,
        "gas_used": 52_048,
        "base_price": u128::MAX.to_string(),
        "reward_address": hex_of(3),
        "tx_list_commitment": hex_of(2),
        "release_commitment": hex_of(4),
        "difficulty_target": "0x207fffff",
        "tx_hashes": [tx_hash],
        "tx_key_hashes": [{"owner": to_hex(block_key(0xc1).key_hash().as_bytes()), "guardian": to_hex(block_key(0xc2).key_hash().as_bytes())}],
    });
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(None), BlockParts::default()).unwrap())
            .unwrap(),
        without
    );
    // Asked for, and held.
    let mut with = without.clone();
    with["transactions"] = json!([{
        "hash": tx_hash,
        "version": 1,
        "sender": hex_of(7),
        "nonce": 3,
        "price": "30",
        "priority": "2",
        "signer_set": "owner",
        "action": {"transfers": [
            {"recipient": hex_of(8), "amount": "340282366920938463463374607431768211455"},
            {"recipient": hex_of(9), "amount": "1"},
        ]},
        // No effects read: a block off the current chain.
        "effect": null,
        "metadata": null,
    }]);
    assert_eq!(
        serde_json::to_value(
            BlockResult::new(&contents(Some(vec![body.clone()])), BODIES).unwrap()
        )
        .unwrap(),
        with
    );
    // Asked for, and not all held: the field is there, and null.
    let mut not_held = without;
    not_held["transactions"] = json!(null);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(None), BODIES).unwrap()).unwrap(),
        not_held
    );
}

#[test]
fn test_each_transfer_of_a_block_on_the_chain_shows_whether_it_was_paid_or_queued() {
    let paid = body();
    let TransactionBody::Action(transfers) = body();
    let delayed = TransactionBody::Action(Box::new(ActionBody {
        nonce: Nonce(4),
        ..*transfers
    }));
    let alert = body_with(Action::Alert(AlertLevel::Low));
    let bodies = vec![paid, delayed, alert];
    let contents = BlockContents {
        transfer_effects: Some(vec![
            Some(TransferEffect::Paid),
            Some(TransferEffect::Delayed),
            None,
        ]),
        bodies: Some(bodies.clone()),
        ..block_contents(
            bodies
                .iter()
                .map(|body| TxListEntry {
                    tx_hash: body.tx_hash(),
                    keys: BySignerSet::Owner(block_key(0xc1)).into(),
                })
                .collect(),
        )
    };
    let result = serde_json::to_value(BlockResult::new(&contents, BODIES).unwrap()).unwrap();
    let effects: Vec<_> = result["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|transaction| {
            (
                // The action's name: the one field of `action`.
                json!(
                    transaction["action"]
                        .as_object()
                        .unwrap()
                        .keys()
                        .collect::<Vec<_>>()
                ),
                transaction["effect"].clone(),
            )
        })
        .collect();
    assert_eq!(
        effects,
        vec![
            (json!(["transfers"]), json!("paid")),
            (json!(["transfers"]), json!("delayed")),
            (json!(["alert"]), json!(null)),
        ]
    );
}

#[test]
fn test_a_block_lists_only_final_releases_in_commitment_order_when_asked() {
    let release = |tx_hash: u8, effect| ReleaseListEntry {
        tx_hash: TxHash(Digest([tx_hash; 32])),
        effect,
    };
    let releases = vec![
        release(0xd1, ReleaseEffect::Released),
        release(
            0xd2,
            ReleaseEffect::Rescheduled {
                release_time: u64::MAX,
            },
        ),
        release(0xd3, ReleaseEffect::DroppedCanceled),
        release(0xd4, ReleaseEffect::DroppedInsufficientFunds),
    ];
    let contents = |releases| BlockContents {
        releases,
        ..block_contents(Vec::new())
    };
    let without = serde_json::to_value(
        BlockResult::new(&contents(Ok(Some(releases.clone()))), BlockParts::default()).unwrap(),
    )
    .unwrap();
    assert_eq!(without.get("releases"), None);
    // Asked for, and held: each in order, with what became of it.
    let mut with = without.clone();
    with["releases"] = json!([
        {"tx_hash": hex_of(0xd1), "outcome": "accepted"},
        {"tx_hash": hex_of(0xd3), "outcome": "rejected"},
        {"tx_hash": hex_of(0xd4), "outcome": "rejected"},
    ]);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(Ok(Some(releases))), RELEASES).unwrap())
            .unwrap(),
        with
    );
    // A block that examined no row has an empty list.
    let mut empty = without.clone();
    empty["releases"] = json!([]);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(Ok(Some(Vec::new()))), RELEASES).unwrap())
            .unwrap(),
        empty
    );
    // Asked for, and not held: the field is there, and null.
    let mut not_held = without.clone();
    not_held["releases"] = json!(null);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(Ok(None)), RELEASES).unwrap()).unwrap(),
        not_held
    );
    // Both parts asked for: each has its field.
    let mut both = without;
    both["transactions"] = json!([]);
    both["releases"] = json!([]);
    assert_eq!(
        serde_json::to_value(
            BlockResult::new(
                &BlockContents {
                    bodies: Some(Vec::new()),
                    ..contents(Ok(Some(Vec::new())))
                },
                BlockParts {
                    bodies: true,
                    releases: true,
                },
            )
            .unwrap()
        )
        .unwrap(),
        both
    );
}

#[test]
fn test_a_block_of_the_current_chain_without_its_list_of_releases_is_a_broken_state() {
    let block_hash = BlockHash(Digest([0xbb; 32]));
    assert_eq!(
        BlockResult::new(
            &BlockContents {
                releases: Err(MissingReleaseList { block_hash }),
                ..block_contents(Vec::new())
            },
            RELEASES,
        ),
        Err(ApiError::Internal {
            reason: format!(
                "block {} of the current chain has no stored list of releases",
                hex_of(0xbb)
            ),
        })
    );
}

#[test]
fn a_block_without_its_raw_form_serializes_to_the_bytes_it_did_before_there_was_one() {
    let contents = BlockContents {
        releases: Ok(Some(Vec::new())),
        ..block_contents(vec![TxListEntry {
            tx_hash: TxHash(Digest([0xd1; 32])),
            keys: BySignerSet::Owner(block_key(0xc1)).into(),
        }])
    };
    let parts = BlockParts {
        bodies: true,
        releases: true,
    };
    // The whole result as text, every field in its order, with nothing of the raw form.
    assert_eq!(
        serde_json::to_string(&BlockResult::new(&contents, parts).unwrap()).unwrap(),
        format!(
            concat!(
                r#"{{"hash":"{}","height":12,"parent_hash":"{}","timestamp":1764750000,"#,
                r#""gas_used":52048,"base_price":"340282366920938463463374607431768211455","reward_address":"{}","#,
                r#""tx_list_commitment":"{}","release_commitment":"{}","difficulty_target":"0x207fffff","tx_hashes":["{}"],"#,
                r#""tx_key_hashes":[{{"owner":"{}","guardian":null}}],"transactions":null,"#,
                r#""releases":[]}}"#,
            ),
            hex_of(0xbb),
            hex_of(1),
            hex_of(3),
            hex_of(2),
            hex_of(4),
            hex_of(0xd1),
            to_hex(block_key(0xc1).key_hash().as_bytes()),
        )
    );
}

#[test]
fn the_raw_form_is_the_header_and_every_body_encoded_beside_the_decoded_fields() {
    let TransactionBody::Action(transfer) = body();
    let bodies = vec![
        TransactionBody::Action(Box::new(ActionBody {
            metadata: Some(Metadata([0x4d; METADATA_BYTES])),
            ..*transfer
        })),
        body_with(Action::Alert(AlertLevel::Low)),
        body_with(Action::ChangeDefinition(DefinitionChange::default())),
    ];
    let contents = block_of(header(), bodies.clone());
    let decoded = BlockResult::new(&contents, BODIES).unwrap();
    let mut with_raw = serde_json::to_value(
        decoded
            .clone()
            .with_raw(&contents, Some(&aux_pow_of(&contents)))
            .unwrap(),
    )
    .unwrap();

    assert_eq!(header_of_raw(&with_raw), header());
    assert_eq!(bodies_of_raw(&with_raw), bodies);
    assert_raw_form_hashes_to_the_decoded_one(&with_raw);
    // The raw form adds its three fields and changes no other.
    let fields = with_raw.as_object_mut().unwrap();
    assert!(fields.remove("raw_header").is_some());
    assert!(fields.remove("raw_bodies").is_some());
    assert!(fields.remove("raw_aux_pow").is_some());
    assert_eq!(with_raw, serde_json::to_value(decoded).unwrap());
}

#[test]
fn the_raw_form_alone_has_the_bodies_bytes_and_no_decoded_transactions() {
    let contents = block_of(header(), vec![body()]);
    let raw_alone = serde_json::to_value(
        BlockResult::new(&contents, BlockParts::default())
            .unwrap()
            .with_raw(&contents, Some(&aux_pow_of(&contents)))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(raw_alone.get("transactions"), None);
    assert_eq!(raw_alone["raw_bodies"], json!([to_hex(&body().encode())]));
    // A block of no transaction has an empty list, not `null`.
    let empty = block_of(header(), Vec::new());
    assert_eq!(
        serde_json::to_value(
            BlockResult::new(&empty, BlockParts::default())
                .unwrap()
                .with_raw(&empty, Some(&aux_pow_of(&empty)))
                .unwrap()
        )
        .unwrap()["raw_bodies"],
        json!([])
    );
}

#[test]
fn the_raw_bodies_are_null_and_the_raw_header_is_there_when_the_node_holds_no_bodies() {
    let held = block_of(header(), vec![body()]);
    let not_held = BlockContents {
        bodies: None,
        ..held
    };
    let result = serde_json::to_value(
        BlockResult::new(&not_held, BODIES)
            .unwrap()
            .with_raw(&not_held, Some(&aux_pow_of(&not_held)))
            .unwrap(),
    )
    .unwrap();
    // As the decoded bodies are.
    assert_eq!(result.get("transactions"), Some(&json!(null)));
    assert_eq!(result.get("raw_bodies"), Some(&json!(null)));
    assert_eq!(header_of_raw(&result), header());
    assert_eq!(
        result["tx_hashes"],
        json!([to_hex(body().tx_hash().as_bytes())])
    );
}

#[test]
fn the_raw_aux_pow_is_the_stored_one_and_null_for_genesis() {
    let contents = block_of(header(), vec![body()]);
    let aux_pow = aux_pow_of(&contents);
    let result = serde_json::to_value(
        BlockResult::new(&contents, BlockParts::default())
            .unwrap()
            .with_raw(&contents, Some(&aux_pow))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["raw_aux_pow"], json!(to_hex(&aux_pow.encode())));

    let genesis = genesis_of(contents);
    let of_genesis = serde_json::to_value(
        BlockResult::new(&genesis, BlockParts::default())
            .unwrap()
            .with_raw(&genesis, None)
            .unwrap(),
    )
    .unwrap();
    // Present and `null`, not left out.
    assert_eq!(of_genesis.get("raw_aux_pow"), Some(&json!(null)));
}

#[test]
fn a_block_past_genesis_stored_without_an_aux_pow_is_a_broken_state() {
    let contents = block_of(header(), vec![body()]);
    let result = BlockResult::new(&contents, BlockParts::default()).unwrap();
    assert_eq!(
        result.with_raw(&contents, None),
        Err(ApiError::Internal {
            reason: format!(
                "block {} at height 12 is stored without an AuxPoW",
                to_hex(contents.hash.as_bytes())
            ),
        })
    );
}

#[test]
fn a_genesis_block_stored_with_an_aux_pow_is_a_broken_state() {
    let genesis = genesis_of(block_of(header(), vec![body()]));
    let result = BlockResult::new(&genesis, BlockParts::default()).unwrap();
    assert_eq!(
        result.with_raw(&genesis, Some(&aux_pow_of(&genesis))),
        Err(ApiError::Internal {
            reason: format!(
                "block {} at height 0 is stored with an AuxPoW",
                to_hex(genesis.hash.as_bytes())
            ),
        })
    );
}

proptest! {
    #[test]
    fn any_raw_body_hashes_to_its_tx_hash_and_any_raw_header_to_the_block_hash(
        header in any_header(),
        bodies in prop::collection::vec(any_body(), 0..5),
    ) {
        let contents = block_of(header, bodies.clone());
        let result = serde_json::to_value(
            BlockResult::new(&contents, BlockParts::default())
                .unwrap()
                .with_raw(&contents, Some(&aux_pow_of(&contents)))
.unwrap(),
        )
        .unwrap();
        prop_assert_eq!(header_of_raw(&result), header);
        prop_assert_eq!(bodies_of_raw(&result), bodies);
        assert_raw_form_hashes_to_the_decoded_one(&result);
    }
}

/// `contents` as the genesis block: the same block at height 0.
fn genesis_of(contents: BlockContents) -> BlockContents {
    BlockContents {
        stored: StoredHeader {
            height: Height::GENESIS,
            ..contents.stored
        },
        ..contents
    }
}

/// An AuxPoW that commits to the hash of `contents` and meets the easiest target.
fn aux_pow_of(contents: &BlockContents) -> AuxPow {
    BitcoinJob::new(&contents.hash, 0)
        .unwrap()
        .grind(CompactTarget::EASIEST, 0, u32::MAX)
        .aux_pow
        .unwrap()
}

/// A stored block with `header` under its own hash and `bodies`, each listed under its own hash,
/// read with its bodies.
fn block_of(header: BlockHeader, bodies: Vec<TransactionBody>) -> BlockContents {
    let tx_list = bodies
        .iter()
        .map(|body| TxListEntry {
            tx_hash: body.tx_hash(),
            keys: BySignerSet::Owner(block_key(0xc1)).into(),
        })
        .collect();
    let mut contents = block_contents(tx_list);
    contents.hash = header.hash();
    contents.stored.header = header;
    contents.bodies = Some(bodies);
    contents
}

/// The bytes of a result's hex string `field`, at most those of the longest body, which is
/// longer than a header.
fn bytes_of_hex(field: &Value) -> Vec<u8> {
    from_hex(field.as_str().unwrap(), TransactionBody::MAX_ENCODED_BYTES).unwrap()
}

/// What a result's hex string `field` decodes to, from all of its bytes.
fn decoded_hex<T: Decode>(field: &Value) -> T {
    decode_exact(&bytes_of_hex(field)).unwrap()
}

/// The header a client decodes from a result's `raw_header`.
fn header_of_raw(result: &Value) -> BlockHeader {
    decoded_hex(&result["raw_header"])
}

/// The bodies a client decodes from a result's `raw_bodies`, in order.
fn bodies_of_raw(result: &Value) -> Vec<TransactionBody> {
    result["raw_bodies"]
        .as_array()
        .unwrap()
        .iter()
        .map(decoded_hex)
        .collect()
}

/// Asserts what lets a client check a block from the bytes alone, with no decoder: the hash of
/// `raw_header` under the block hash's tag is the result's `hash`, and the hash of each entry
/// of `raw_bodies` under the tag of an action's hash is the entry of `tx_hashes` at the same
/// position. And `raw_aux_pow` commits to that block hash; its work is not checked here, since
/// a header of these tests may name a target its AuxPoW was not ground for.
fn assert_raw_form_hashes_to_the_decoded_one(result: &Value) {
    let block_hash = ledger_hash(BLOCK_HASH_TAG, &[&bytes_of_hex(&result["raw_header"])]);
    assert_eq!(json!(to_hex(block_hash.as_bytes())), result["hash"]);
    let aux_pow: AuxPow = decoded_hex(&result["raw_aux_pow"]);
    assert_eq!(
        aux_pow.check_commitment(&BlockHash(block_hash), CHAIN_ID),
        Ok(())
    );
    let hashes_of_raw_bodies: Vec<Value> = result["raw_bodies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|raw_body| {
            json!(to_hex(
                ledger_hash(ACTION_HASH_TAG, &[&bytes_of_hex(raw_body)]).as_bytes()
            ))
        })
        .collect();
    assert_eq!(json!(hashes_of_raw_bodies), result["tx_hashes"]);
}

fn any_header() -> impl Strategy<Value = BlockHeader> {
    (
        any::<[[u8; 32]; 4]>(),
        any::<[u64; 3]>(),
        any::<u128>(),
        prop_oneof![Just(CompactTarget::EASIEST), Just(CompactTarget::HARDEST)],
    )
        .prop_map(
            |(
                [
                    parent_hash,
                    tx_list_commitment,
                    release_commitment,
                    reward_address,
                ],
                [height, gas, timestamp],
                base_price,
                difficulty_target,
            )| BlockHeader {
                parent_hash: BlockHash(Digest(parent_hash)),
                height: Height(height),
                tx_list_commitment: Digest(tx_list_commitment),
                release_commitment: Digest(release_commitment),
                gas_used: GasAmount(gas),
                base_price: GasPrice(base_price),
                reward_address: Address(Digest(reward_address)),
                timestamp,
                difficulty_target,
            },
        )
}

/// A body of any sender, nonce, prices and metadata, that pays one recipient or raises an
/// alert.
fn any_body() -> impl Strategy<Value = TransactionBody> {
    let action = prop_oneof![
        (any::<[u8; 32]>(), 1..=u128::MAX).prop_map(|(recipient, amount)| {
            Action::Transfers(
                Transfers::new(vec![Transfer {
                    recipient: Address(Digest(recipient)),
                    amount: Amount(amount),
                }])
                .unwrap(),
            )
        }),
        Just(Action::Alert(AlertLevel::Low)),
    ];
    (
        any::<[u8; 32]>(),
        any::<u64>(),
        any::<[u128; 2]>(),
        any::<Option<[u8; METADATA_BYTES]>>(),
        action,
    )
        .prop_map(|(sender, nonce, [price, priority], metadata, action)| {
            let TransactionBody::Action(body) = body_with(action);
            TransactionBody::Action(Box::new(ActionBody {
                sender: Address(Digest(sender)),
                nonce: Nonce(nonce),
                price: GasPrice(price),
                priority: GasPrice(priority),
                metadata: metadata.map(Metadata),
                ..*body
            }))
        })
}

/// What `spq_getBlock` asks for with `bodies` alone.
const BODIES: BlockParts = BlockParts {
    bodies: true,
    releases: false,
};

/// What `spq_getBlock` asks for with `releases` alone.
const RELEASES: BlockParts = BlockParts {
    bodies: false,
    releases: true,
};

/// A stored block at height 12 whose header commits to the release list `[4; 32]`, with
/// `tx_list` and neither part read.
fn block_contents(tx_list: Vec<TxListEntry>) -> BlockContents {
    BlockContents {
        hash: BlockHash(Digest([0xbb; 32])),
        stored: StoredHeader {
            header: BlockHeader {
                release_commitment: Digest([4; 32]),
                ..header()
            },
            height: Height(12),
            total_work: Work::from(13),
            status: BlockStatus::Stored,
        },
        tx_list,
        bodies: None,
        transfer_effects: None,
        releases: Ok(None),
    }
}

fn block_key(byte: u8) -> PublicKey {
    PublicKey::new(SignatureScheme::SlhBlake2s128s, &[byte; 32]).unwrap()
}
