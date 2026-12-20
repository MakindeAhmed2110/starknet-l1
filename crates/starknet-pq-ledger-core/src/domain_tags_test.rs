use std::collections::HashSet;

use super::{PROTOCOL_TAGS, same_text};

#[test]
fn test_same_text_is_true_only_for_equal_bytes() {
    assert!(same_text("SNPQ/BLOCK/v0", "SNPQ/BLOCK/v0"));
    assert!(same_text("", ""));
    // Equal lengths, one byte apart: the first, a middle one and the last.
    assert!(!same_text("SNPQ/BLOCK/v0", "TNPQ/BLOCK/v0"));
    assert!(!same_text("SNPQ/BLOCK/v0", "SNPQ/BLOCJ/v0"));
    assert!(!same_text("SNPQ/BLOCK/v0", "SNPQ/BLOCK/v1"));
    // One a prefix of the other, in either order.
    assert!(!same_text("SNPQ/BLOCK", "SNPQ/BLOCK/v0"));
    assert!(!same_text("SNPQ/BLOCK/v0", "SNPQ/BLOCK"));
    assert!(!same_text("", "S"));
}

#[test]
fn test_protocol_tags_are_distinct_as_the_const_check_finds() {
    let distinct: HashSet<&str> = PROTOCOL_TAGS.iter().map(|tag| tag.as_str()).collect();
    assert_eq!(distinct.len(), PROTOCOL_TAGS.len());
}
