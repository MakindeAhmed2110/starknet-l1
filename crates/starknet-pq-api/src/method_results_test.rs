use ledger_core::{
    AccountConfig, AccountDeclaration, AccountDefinition, AlertLevel, ConfigInForce,
    ConfigRowError, Encode, KeyHash, NetworkId, Salt, SignerSet, TransactionVersion,
};
use serde_json::json;
use starknet_pq_p2p::block::BlockHeader;
use starknet_pq_p2p::compact_target::CompactTarget;
use starknet_pq_p2p::hash::{BlockHash, Digest};
use starknet_pq_p2p::node::ConfigAtTip;
use starknet_pq_p2p::storage::{BlockStatus, StoredHeader};
use starknet_pq_p2p::transaction::{ActionBody, Amount, Nonce, Transfer, Transfers};
use starknet_pq_p2p::units::{Height, Work};

use super::*;

fn hex_of(byte: u8) -> String {
    format!("0x{}", format!("{byte:02x}").repeat(32))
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
        config: Ok(None),
        pool_tx: Some(TxHash(Digest([5; 32]))),
    };
    assert_eq!(
        serde_json::to_value(AccountResult::new(Address(Digest([4; 32])), &account).unwrap())
            .unwrap(),
        json!({
            "tip": {"hash": hex_of(0xaa), "height": 7},
            "address": hex_of(4),
            "exists": true,
            "balance": "340282366920938463463374607431768211455",
            "nonce": u64::MAX,
            "config": null,
            "pool_tx": hex_of(5),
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
        config: Ok(None),
        pool_tx: None,
    };
    let result =
        serde_json::to_value(AccountResult::new(Address::default(), &account).unwrap()).unwrap();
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
        AccountResult::new(Address::default(), &spent)
            .unwrap()
            .exists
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
        config: Ok(Some(config.clone())),
        pool_tx: None,
    };
    let result = AccountResult::new(Address(Digest([4; 32])), &account).unwrap();
    assert_eq!(result.config, Some(ConfigResult::from(&config)));
    assert_eq!(
        serde_json::to_value(&result).unwrap()["config"]["stored"]["key_hashes"],
        json!([hex_of(0xc1)])
    );
    let broken = AccountAtTip {
        config: Err(ConfigRowError::GuardianChangeWithoutRecoveryDelay),
        ..account
    };
    assert_eq!(
        AccountResult::new(Address(Digest([4; 32])), &broken),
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
        serde_json::to_value(TxStatusResult::from(TxStatus {
            tip: tip(10),
            placement,
        }))
        .unwrap()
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
            })
        );
    }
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

/// A body of account 7 at nonce 3 that does `action`, with no declaration.
fn body_with(action: Action) -> TransactionBody {
    TransactionBody::Action(Box::new(ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(1),
        sender: Address(Digest([7; 32])),
        nonce: Nonce(3),
        price: Amount(30),
        priority: Amount(2),
        signer_set: SignerSet::Owner,
        declaration: None,
        action,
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
fn test_a_body_names_its_action_and_the_definition_it_declares() {
    // An account's first transaction: its declaration's definition, as hex.
    let declaration = AccountDeclaration {
        definition: AccountDefinition::single_key(KeyHash(Digest([4; 32]))),
        salt: Salt([5; 32]),
    };
    let TransactionBody::Action(transfers) = body();
    let first = TransactionBody::Action(Box::new(ActionBody {
        sender: declaration.address(),
        nonce: Nonce(0),
        declaration: Some(declaration.clone()),
        ..*transfers
    }));
    let result = BodyResult::from(&first);
    assert_eq!(result.action, ActionName::Transfers);
    assert_eq!(result.sender, to_hex(declaration.address().as_bytes()));
    assert_eq!(
        result.definition,
        Some(to_hex(&declaration.definition.encode()))
    );
    // An alert moves nothing: no transfers, and its own name.
    let alert = body_with(Action::Alert(AlertLevel::Low));
    let result = BodyResult::from(&alert);
    assert_eq!(result.transfers, vec![]);
    assert_eq!(serde_json::to_value(result.action).unwrap(), json!("alert"));
    assert_eq!(
        serde_json::to_value(ActionName::ChangeDefinition).unwrap(),
        json!("change_definition")
    );
}

#[test]
fn test_a_transactions_key_hashes_name_a_guardian_only_when_one_signed() {
    let owner_alone = TxListEntry {
        tx_id: TxHash::from([1; 32]),
        owner: KeyHash::from([0xc1; 32]),
        custodian: None,
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&owner_alone)).unwrap(),
        json!({"owner": hex_of(0xc1), "guardian": null})
    );
    let co_signed = TxListEntry {
        custodian: Some(KeyHash::from([0xc2; 32])),
        ..owner_alone
    };
    assert_eq!(
        serde_json::to_value(TxKeyHashesResult::from(&co_signed)).unwrap(),
        json!({"owner": hex_of(0xc1), "guardian": hex_of(0xc2)})
    );
}

#[test]
fn a_block_lists_its_hashes_and_its_bodies_only_when_asked() {
    let body = body();
    let contents = |bodies| BlockContents {
        hash: BlockHash(Digest([0xbb; 32])),
        stored: StoredHeader {
            header: header(),
            height: Height(12),
            total_work: Work::from(13),
            status: BlockStatus::Stored,
        },
        tx_list: vec![TxListEntry {
            tx_id: body.tx_hash(),
            owner: KeyHash::from([0xc1; 32]),
            custodian: Some(KeyHash::from([0xc2; 32])),
        }],
        bodies,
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
        "tx_hashes": [tx_hash],
        "tx_key_hashes": [{"owner": hex_of(0xc1), "guardian": hex_of(0xc2)}],
    });
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(None), false)).unwrap(),
        without
    );
    // Asked for, and held.
    let mut with = without.clone();
    with["transactions"] = json!([{
        "hash": tx_hash,
        "sender": hex_of(7),
        "nonce": 3,
        "price": "30",
        "priority": "2",
        "action": "transfers",
        "transfers": [
            {"recipient": hex_of(8), "amount": "340282366920938463463374607431768211455"},
            {"recipient": hex_of(9), "amount": "1"},
        ],
        "definition": null,
    }]);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(Some(vec![body.clone()])), true)).unwrap(),
        with
    );
    // Asked for, and not all held: the field is there, and null.
    let mut not_held = without;
    not_held["transactions"] = json!(null);
    assert_eq!(
        serde_json::to_value(BlockResult::new(&contents(None), true)).unwrap(),
        not_held
    );
}
