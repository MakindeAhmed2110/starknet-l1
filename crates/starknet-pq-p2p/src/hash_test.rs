use super::*;

#[test]
fn newtypes_display_as_hex_and_debug_with_name() {
    let hash = BlockHash::from([0xab; DIGEST_BYTES]);
    assert_eq!(hash.to_string(), "ab".repeat(32));
    assert_eq!(
        format!("{hash:?}"),
        format!("BlockHash({})", "ab".repeat(32))
    );
    assert_eq!(hash.as_bytes(), &[0xab; DIGEST_BYTES]);
    let tx_hash = TxHash::from([0xcd; DIGEST_BYTES]);
    assert_eq!(tx_hash.to_string(), "cd".repeat(32));
}
