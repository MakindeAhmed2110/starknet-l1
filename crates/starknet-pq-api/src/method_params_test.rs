use serde_json::json;
use starknet_pq_ledger_core::to_prefixed_hex;
use starknet_pq_p2p::hash::{BlockHash, Digest};

use super::*;

fn hex_of(byte: u8) -> String {
    to_prefixed_hex(&[byte; 32])
}

#[test]
fn a_block_id_is_a_hash_a_height_in_decimal_or_the_word_latest() {
    let parse = |value| serde_json::from_value::<BlockId>(value).map(|block_id| block_id.0);
    assert_eq!(
        parse(json!("0")).unwrap(),
        BlockSelector::Height(Height::GENESIS)
    );
    assert_eq!(
        parse(json!("18446744073709551615")).unwrap(),
        BlockSelector::Height(Height(u64::MAX))
    );
    assert_eq!(parse(json!("latest")).unwrap(), BlockSelector::Head);
    assert_eq!(
        parse(json!(hex_of(9))).unwrap(),
        BlockSelector::Hash(BlockHash(Digest([9; 32])))
    );
    for not_a_block_id in [
        // A height is a string, as the API writes one, never a JSON number.
        json!(12),
        json!(-1),
        json!(1.5),
        json!("Latest"),
        // Not the canonical decimal, and the first number past the largest height.
        json!("012"),
        json!("+12"),
        json!("18446744073709551616"),
        json!("0x12"),
        json!(null),
        json!([1]),
        json!({"height": 1}),
    ] {
        assert!(parse(not_a_block_id.clone()).is_err(), "{not_a_block_id}");
    }
}

#[test]
fn test_a_refused_block_id_says_what_form_it_must_have() {
    let refusal = |value| {
        serde_json::from_value::<BlockId>(value)
            .unwrap_err()
            .to_string()
    };
    let every_form = "block_id must be a string: a block hash as 0x and 64 lowercase hex digits; \
                      a height in decimal digits alone, with no sign and no leading zero, at \
                      most 18446744073709551615; or \"latest\"";
    // A hash without its prefix is no decimal either: the answer names the prefix.
    assert_eq!(refusal(json!("09".repeat(32))), every_form);
    assert_eq!(refusal(json!("012")), every_form);
    assert_eq!(refusal(json!("+12")), every_form);
    // An uppercase hash without its prefix: the answer names the prefix and the case.
    assert_eq!(refusal(json!("AB".repeat(32))), every_form);
    // The first height past the largest: the answer names the bound.
    assert_eq!(refusal(json!("18446744073709551616")), every_form);
    assert_eq!(refusal(json!(12)), every_form);
    // With the prefix, the answer says what is wrong with the hex.
    assert_eq!(
        refusal(json!("0x12")),
        "block_id: expected 32 bytes of hex, got 1"
    );
}

#[test]
fn parameters_are_read_by_name_and_unknown_names_are_refused() {
    let account: AccountParams =
        serde_json::from_value(json!({"address": hex_of(1), "at": hex_of(2)})).unwrap();
    assert_eq!(account.address.0, Digest([1; 32]));
    assert_eq!(account.at.map(|at| at.0), Some(Digest([2; 32])));
    let unpinned: AccountParams = serde_json::from_value(json!({"address": hex_of(1)})).unwrap();
    assert_eq!(unpinned.at, None);
    // A misspelled `at` must not read the head unpinned.
    assert!(
        serde_json::from_value::<AccountParams>(json!({"address": hex_of(1), "At": hex_of(2)}))
            .is_err()
    );
    assert!(serde_json::from_value::<AccountParams>(json!({})).is_err());

    let block: BlockParams = serde_json::from_value(json!({"block_id": "3"})).unwrap();
    assert_eq!(block.block_id.0, BlockSelector::Height(Height(3)));
    assert_eq!((block.bodies, block.releases), (false, false));
    let with_bodies: BlockParams =
        serde_json::from_value(json!({"block_id": "latest", "bodies": true})).unwrap();
    assert_eq!((with_bodies.bodies, with_bodies.releases), (true, false));
    let with_releases: BlockParams =
        serde_json::from_value(json!({"block_id": "latest", "releases": true})).unwrap();
    assert_eq!(
        (with_releases.bodies, with_releases.releases),
        (false, true)
    );
    assert!(!with_releases.raw);
    let with_raw: BlockParams =
        serde_json::from_value(json!({"block_id": "latest", "raw": true})).unwrap();
    assert_eq!(
        (with_raw.bodies, with_raw.releases, with_raw.raw),
        (false, false, true)
    );
    assert!(
        serde_json::from_value::<BlockParams>(json!({"block_id": "3", "releases": "yes"})).is_err()
    );
    assert!(serde_json::from_value::<BlockParams>(json!({"block_id": "3", "raw": 1})).is_err());
    assert!(serde_json::from_value::<BlockParams>(json!({"block_id": "3", "Raw": true})).is_err());
    assert!(serde_json::from_value::<BlockParams>(json!({"bodies": true})).is_err());

    let status: StatusParams = serde_json::from_value(json!({"hash": hex_of(4)})).unwrap();
    assert_eq!(status.hash.0, Digest([4; 32]));
    assert!(serde_json::from_value::<StatusParams>(json!({"tx": hex_of(4)})).is_err());

    let submit: SubmitParams = serde_json::from_value(json!({"transaction": "0x00"})).unwrap();
    assert_eq!(submit.transaction, "0x00");
    assert!(serde_json::from_value::<SubmitParams>(json!({"transaction": 0})).is_err());
}

#[test]
fn parameters_by_position_are_read_in_the_order_of_the_names() {
    let account: AccountParams = serde_json::from_value(json!([hex_of(1), hex_of(2)])).unwrap();
    assert_eq!(account.address.0, Digest([1; 32]));
    assert_eq!(account.at.map(|at| at.0), Some(Digest([2; 32])));
}
