use ledger_core::{
    AccountConfig, AccountDefinition, AlertLevel, ConfigInForce, ConfigRowError, DefinitionChange,
    KeyHash, METADATA_BYTES, Metadata, NetworkId, SignerSet, TransactionVersion,
};
use serde_json::json;
use starknet_pq_net::service::MissingReleaseList;
use starknet_pq_p2p::block::BlockHeader;
use starknet_pq_p2p::hash::{BlockHash, Digest};
use starknet_pq_p2p::node::ConfigAtTip;
use starknet_pq_p2p::release_outcome::ReleaseOutcome;
use starknet_pq_p2p::storage::{BlockStatus, StoredHeader};
use starknet_pq_p2p::transaction::{ActionBody, Amount, Nonce, Transfer, Transfers};
use starknet_pq_p2p::transfer_status::{DelayedStatusError, TransferEffect};
use starknet_pq_p2p::tx_list_entry::EntryKeys;
use starknet_pq_p2p::units::Height;
use starknet_pq_pow::compact_target::CompactTarget;
use starknet_pq_pow::work::Work;

use super::*;
use crate::network_info::DelayParamsInfo;

fn hex_of(byte: u8) -> String {
    format!("0x{}", format!("{byte:02x}").repeat(32))
}

/// A network's delay parameters with alert steps of 5, 10 and 20 minutes on a grid of a
/// minute.
fn delay_params() -> DelayParamsInfo {
    DelayParamsInfo {
        min_transfer_delay_seconds: 180,
        max_transfer_delay_seconds: 172_800,
        max_owner_delay_seconds: 31_536_000,
        max_recovery_delay_seconds: 31_536_000,
        time_grid_seconds: 60,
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

fn header() -> BlockHeader {
    BlockHeader {
        parent_hash: BlockHash(Digest([1; 32])),
        tx_list_commitment: Digest([2; 32]),
        release_commitment: starknet_pq_p2p::release_outcome::release_commitment(&[]),
        gas: 52_048,
        base_price: u64::MAX,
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
        pool_tx: Some(TxHash(Digest([5; 32]))),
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
            "pool_tx": hex_of(5),
            "alert": null,
        })
    );
    let tip_result = TipResult::from(TipWithHeader {
        tip: tip(7),
        header: header(),
        next_base_price: u128::MAX,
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
        pool_tx: None,
    };
    let result = serde_json::to_value(
        AccountResult::new(Address::default(), &account, &delay_params()).unwrap(),
    )
    .unwrap();
    assert_eq!(result["exists"], json!(false));
    assert_eq!(result["balance"], json!("0"));
    assert_eq!(result["nonce"], json!(0));
    assert_eq!(result["pool_tx"], json!(null));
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
fn test_an_account_shows_its_last_alert_and_when_it_expires_on_the_grid() {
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
        pool_tx: None,
    };
    let alert_of = |account: &AccountAtTip| {
        AccountResult::new(Address(Digest([9; 32])), account, &delay_params())
            .map(|result| serde_json::to_value(result).unwrap()["alert"].clone())
    };
    // Never raised: no alert.
    assert_eq!(alert_of(&watchtower(AlertLevel::None, 0)), Ok(json!(null)));
    // Level 2 is the second step, 600 s; raised at 1_000_030, it ends at 1_000_630 rounded up
    // to the minute.
    assert_eq!(
        alert_of(&watchtower(AlertLevel::Medium, 1_000_030)),
        Ok(json!({"level": 2, "raised_at": 1_000_030, "expires_at": 1_000_680}))
    );
    // On the grid already, the expiry is the step's end itself.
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
        Err(ApiError::BrokenState {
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
        pool_tx: None,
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
        Err(ApiError::BrokenState {
            reason: format!(
                "the config row of {}: a pending change of the guardian on a config that has \
                 no recovery delay",
                hex_of(4)
            ),
        })
    );
}

#[test]
fn a_status_carries_only_the_fields_of_its_placement() {
    let status = |placement| {
        let status = TxStatus {
            tip: tip(10),
            placement,
            delayed: Ok(None),
        };
        serde_json::to_value(TxStatusResult::new(TxHash(Digest([5; 32])), status).unwrap()).unwrap()
    };
    let tip_ref = json!({"hash": hex_of(0xaa), "height": 10});
    assert_eq!(
        status(TxPlacement::Unknown),
        json!({"tip": tip_ref, "status": "unknown"})
    );
    assert_eq!(
        status(TxPlacement::Waiting),
        json!({"tip": tip_ref, "status": "waiting"})
    );
    assert_eq!(
        status(TxPlacement::Pool {
            price_below_base: true
        }),
        json!({"tip": tip_ref, "status": "pool", "price_below_base": true})
    );
    // In the tip itself the depth is 1; three blocks below it, 4.
    for (height, depth) in [(10, 1), (7, 4), (0, 11)] {
        assert_eq!(
            status(TxPlacement::Included {
                block_hash: BlockHash(Digest([6; 32])),
                height: Height(height),
                position: 2,
            }),
            json!({
                "tip": tip_ref,
                "status": "included",
                "block_hash": hex_of(6),
                "height": height,
                "position": 2,
                "depth": depth,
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
            placement: TxPlacement::Included {
                block_hash: BlockHash(Digest([6; 32])),
                height: Height(7),
                position: 0,
            },
            delayed: Ok(Some(DelayedStatus {
                state,
                release_time: 1_764_750_120,
            })),
        };
        let result = TxStatusResult::new(TxHash(Digest([5; 32])), status).unwrap();
        serde_json::to_value(result).unwrap()["delayed"].clone()
    };
    let shown = [
        (
            DelayedState::Waiting,
            json!({"state": "waiting", "reason": null, "release_time": 1_764_750_120_u64,
                "block_hash": null}),
        ),
        (
            DelayedState::Released {
                block_hash: BlockHash(Digest([9; 32])),
            },
            json!({"state": "released", "reason": null, "release_time": 1_764_750_120_u64,
                "block_hash": hex_of(9)}),
        ),
        (
            DelayedState::Dropped {
                reason: DropReason::InsufficientFunds,
                block_hash: Some(BlockHash(Digest([9; 32]))),
            },
            json!({"state": "dropped", "reason": "insufficient_funds",
                "release_time": 1_764_750_120_u64, "block_hash": hex_of(9)}),
        ),
        (
            DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash: None,
            },
            json!({"state": "dropped", "reason": "canceled", "release_time": 1_764_750_120_u64,
                "block_hash": null}),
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
        placement: TxPlacement::Included {
            block_hash: BlockHash(Digest([6; 32])),
            height: Height(7),
            position: 0,
        },
        delayed: Err(DelayedStatusError::SecondRequest {
            block_hash: BlockHash(Digest([9; 32])),
        }),
    };
    assert_eq!(
        TxStatusResult::new(TxHash(Digest([5; 32])), status),
        Err(ApiError::BrokenState {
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
        price: Amount(30),
        priority: Amount(2),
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
fn test_a_body_names_its_action_and_sender() {
    let TransactionBody::Action(transfers) = body();
    let first = TransactionBody::Action(Box::new(ActionBody {
        sender: Address(Digest([4; 32])),
        nonce: Nonce(0),
        ..*transfers
    }));
    let result = BodyResult::new(&first, None);
    assert_eq!(result.action, ActionName::Transfers);
    assert_eq!(result.sender, Address(Digest([4; 32])));
    // An alert moves nothing: no transfers, and its own name.
    let alert = body_with(Action::Alert(AlertLevel::Low));
    let result = BodyResult::new(&alert, None);
    assert_eq!(result.transfers, vec![]);
    assert_eq!(serde_json::to_value(result.action).unwrap(), json!("alert"));
    assert_eq!(
        serde_json::to_value(ActionName::ChangeDefinition).unwrap(),
        json!("change_definition")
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
    assert_eq!(none.metadata, None);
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
            result.action
        );
    }
}

#[test]
fn test_a_transactions_key_hashes_name_the_keys_of_its_signer_set() {
    let owner_alone = TxListEntry {
        tx_id: TxHash::from([1; 32]),
        keys: EntryKeys::Owner(KeyHash::from([0xc1; 32])),
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&owner_alone)).unwrap(),
        json!({"owner": hex_of(0xc1), "guardian": null})
    );
    let co_signed = TxListEntry {
        keys: EntryKeys::Both {
            owner: KeyHash::from([0xc1; 32]),
            custodian: KeyHash::from([0xc2; 32]),
        },
        ..owner_alone
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&co_signed)).unwrap(),
        json!({"owner": hex_of(0xc1), "guardian": hex_of(0xc2)})
    );
    let recovery = TxListEntry {
        keys: EntryKeys::Guardian(KeyHash::from([0xc2; 32])),
        ..owner_alone
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&recovery)).unwrap(),
        json!({"owner": null, "guardian": hex_of(0xc2)})
    );
}

#[test]
fn a_block_lists_its_hashes_and_its_bodies_only_when_asked() {
    let body = body();
    let contents = |bodies| BlockContents {
        bodies,
        ..block_contents(vec![TxListEntry {
            tx_id: body.tx_hash(),
            keys: EntryKeys::Both {
                owner: KeyHash::from([0xc1; 32]),
                custodian: KeyHash::from([0xc2; 32]),
            },
        }])
    };
    let tx_hash = to_hex(body.tx_hash().as_bytes());
    let without = json!({
        "hash": hex_of(0xbb),
        "height": 12,
        "parent_hash": hex_of(1),
        "timestamp": 1_764_750_000u64,
        "gas": 52_048,
        "base_price": u64::MAX.to_string(),
        "reward_address": hex_of(3),
        "tx_list_commitment": hex_of(2),
        "release_commitment": hex_of(4),
        "tx_hashes": [tx_hash],
        "tx_key_hashes": [{"owner": hex_of(0xc1), "guardian": hex_of(0xc2)}],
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
        "action": "transfers",
        "transfers": [
            {"recipient": hex_of(8), "amount": "340282366920938463463374607431768211455"},
            {"recipient": hex_of(9), "amount": "1"},
        ],
        // No effects read: a block off the current chain.
        "effect": null,
        "release_time": null,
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
            Some(TransferEffect::Delayed {
                release_time: 1_764_750_120,
            }),
            None,
        ]),
        bodies: Some(bodies.clone()),
        ..block_contents(
            bodies
                .iter()
                .map(|body| TxListEntry {
                    tx_id: body.tx_hash(),
                    keys: EntryKeys::Owner(KeyHash::from([0xc1; 32])),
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
                transaction["action"].clone(),
                transaction["effect"].clone(),
                transaction["release_time"].clone(),
            )
        })
        .collect();
    assert_eq!(
        effects,
        vec![
            (json!("transfers"), json!("paid"), json!(null)),
            (
                json!("transfers"),
                json!("delayed"),
                json!(1_764_750_120_u64)
            ),
            (json!("alert"), json!(null), json!(null)),
        ]
    );
}

#[test]
fn a_block_lists_its_releases_only_when_asked_each_with_its_sender_and_outcome() {
    let release = |sender: u8, tx_id: u8, effect| ReleaseListEntry {
        sender: Address(Digest([sender; 32])),
        outcome: ReleaseOutcome {
            tx_id: TxHash(Digest([tx_id; 32])),
            effect,
        },
    };
    let releases = vec![
        release(0xa1, 0xd1, ReleaseEffect::Released),
        release(
            0xa2,
            0xd2,
            ReleaseEffect::Rescheduled {
                release_time: u64::MAX,
            },
        ),
        release(0xa1, 0xd3, ReleaseEffect::DroppedCanceled),
        release(0xa3, 0xd4, ReleaseEffect::DroppedInsufficientFunds),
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
        {"hash": hex_of(0xd1), "sender": hex_of(0xa1), "outcome": "released",
            "reason": null, "release_time": null},
        {"hash": hex_of(0xd2), "sender": hex_of(0xa2), "outcome": "rescheduled",
            "reason": null, "release_time": u64::MAX},
        {"hash": hex_of(0xd3), "sender": hex_of(0xa1), "outcome": "dropped",
            "reason": "canceled", "release_time": null},
        {"hash": hex_of(0xd4), "sender": hex_of(0xa3), "outcome": "dropped",
            "reason": "insufficient_funds", "release_time": null},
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
        Err(ApiError::BrokenState {
            reason: format!(
                "block {} of the current chain has no stored list of releases",
                hex_of(0xbb)
            ),
        })
    );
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
