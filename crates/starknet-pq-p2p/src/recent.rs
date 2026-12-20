//! A bounded set that forgets its oldest entries: the pure caches of design §5.2
//! (`valid_signatures`, `invalid_signatures`, `invalid_blocks`, `known_inventory`).

use std::collections::{HashSet, VecDeque};
use std::hash::Hash;

/// Keeps the `capacity` most recently inserted values.
#[derive(Debug)]
pub struct RecentSet<T> {
    order: VecDeque<T>,
    members: HashSet<T>,
    capacity: usize,
}

impl<T: Copy + Eq + Hash> RecentSet<T> {
    /// A set that holds at most `capacity` values; zero means it keeps nothing.
    pub fn new(capacity: usize) -> Self {
        Self {
            order: VecDeque::new(),
            members: HashSet::new(),
            capacity,
        }
    }

    /// Inserts `value`, dropping the oldest value if the set is full. Returns `false` if it was
    /// already present (its age is then unchanged).
    pub fn insert(&mut self, value: T) -> bool {
        if self.capacity == 0 || !self.members.insert(value) {
            return false;
        }
        self.order.push_back(value);
        if self.order.len() > self.capacity {
            let oldest = self.order.pop_front().expect("len > capacity >= 1");
            self.members.remove(&oldest);
        }
        true
    }

    pub fn contains(&self, value: &T) -> bool {
        self.members.contains(value)
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
}

#[cfg(test)]
#[path = "recent_test.rs"]
mod recent_test;
