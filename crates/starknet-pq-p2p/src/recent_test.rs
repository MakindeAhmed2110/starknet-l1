use super::*;

#[test]
fn keeps_only_the_newest_values() {
    let mut recent = RecentSet::new(2);
    assert!(recent.insert(1));
    assert!(recent.insert(2));
    assert!(!recent.insert(2));
    assert!(recent.insert(3));
    assert!(!recent.contains(&1));
    assert!(recent.contains(&2));
    assert!(recent.contains(&3));
    assert_eq!(recent.len(), 2);
}

#[test]
fn zero_capacity_keeps_nothing() {
    let mut recent = RecentSet::new(0);
    assert!(!recent.insert(1));
    assert!(!recent.contains(&1));
    assert!(recent.is_empty());
}
