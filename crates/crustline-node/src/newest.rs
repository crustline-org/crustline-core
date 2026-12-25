//! A map of limited size. A new entry displaces the oldest one.
//!
//! Strangers can make the node remember something. If it refused new entries
//! when it is full, they could keep everybody else out.

use std::collections::BTreeMap;

pub struct Newest<K, V> {
    limit: usize,
    entries: BTreeMap<K, (u64, V)>,
    /// The keys in the order of their arrival.
    order: BTreeMap<u64, K>,
    next: u64,
}

impl<K: Ord + Clone, V> Newest<K, V> {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: BTreeMap::new(),
            order: BTreeMap::new(),
            next: 0,
        }
    }

    /// Returns the entry that had to go, if there is one.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let replaced = self.remove(&key);
        self.order.insert(self.next, key.clone());
        self.entries.insert(key, (self.next, value));
        self.next += 1;
        if self.entries.len() <= self.limit {
            return replaced;
        }
        let (_, oldest) = self.order.pop_first()?;
        self.entries.remove(&oldest).map(|(_, value)| value)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (place, value) = self.entries.remove(key)?;
        self.order.remove(&place);
        Some(value)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.entries.get_mut(key).map(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_entry_makes_room() {
        let mut newest = Newest::new(2);
        assert_eq!(newest.insert('a', 1), None);
        assert_eq!(newest.insert('b', 2), None);
        assert_eq!(newest.insert('a', 3), Some(1));
        assert_eq!(newest.insert('c', 4), Some(2));
        assert_eq!(newest.remove(&'a'), Some(3));
        assert_eq!(newest.insert('d', 5), None);
        assert_eq!((newest.entries.len(), newest.order.len()), (2, 2));
        assert_eq!(newest.get_mut(&'b'), None);
        assert_eq!(newest.get_mut(&'c'), Some(&mut 4));
    }
}
