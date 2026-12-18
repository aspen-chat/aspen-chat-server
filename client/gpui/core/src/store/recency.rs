//! A map that remembers the order its entries were put in, and moves an entry to the end or
//! takes one out from anywhere in constant time: what the store keeps of people, touches,
//! tombstones, loose messages, threads, and unread tags, each of which lets go of what was put
//! longest ago once it holds too many. `IndexMap` keeps the same order but takes time in its
//! length to take an entry out of the middle, which those take out on every write.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// Entries in the order they were put last. Each holds the sequence number it was put at, and
/// `order` lists every put: one whose number is no longer its entry's is stale and passed over.
#[derive(Debug, Clone)]
pub(crate) struct Recency<K, V> {
    entries: HashMap<K, (V, u64)>,
    order: VecDeque<(K, u64)>,
    next: u64,
}

impl<K, V> Default for Recency<K, V> {
    fn default() -> Self {
        Recency {
            entries: HashMap::new(),
            order: VecDeque::new(),
            next: 0,
        }
    }
}

impl<K: Hash + Eq + Clone, V> Recency<K, V> {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(value, _)| value)
    }

    /// The value of `key`, to change where it stands.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.entries.get_mut(key).map(|(value, _)| value)
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Puts `key` last, as the newest, whether or not it was held.
    pub(crate) fn put_last(&mut self, key: K, value: V) {
        let at = self.next;
        self.next += 1;
        self.entries.insert(key.clone(), (value, at));
        self.order.push_back((key, at));
        self.compact();
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        let (value, _) = self.entries.remove(key)?;
        self.compact();
        Some(value)
    }

    /// The entry put longest ago.
    pub(crate) fn oldest(&mut self) -> Option<(&K, &V)> {
        while let Some((key, at)) = self.order.front() {
            if self.entries.get(key).is_some_and(|(_, held)| held == at) {
                break;
            }
            self.order.pop_front();
        }
        let (key, _) = self.order.front()?;
        let (value, _) = self.entries.get(key)?;
        Some((key, value))
    }

    /// Takes out the entry put longest ago.
    pub(crate) fn pop_oldest(&mut self) -> Option<(K, V)> {
        let key = self.oldest()?.0.clone();
        let value = self.remove(&key)?;
        Some((key, value))
    }

    /// Every entry, the one put longest ago first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.order.iter().filter_map(|(key, at)| {
            let (value, held) = self.entries.get(key)?;
            (held == at).then_some((key, value))
        })
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    /// Drops the stale puts once they outnumber the entries, so `order` stays within twice the
    /// entries held however often each is put again or taken out. Each pass drops at least half
    /// of `order`, so its cost is spread over the puts and removals that made it stale.
    fn compact(&mut self) {
        if self.order.len() > 2 * self.entries.len() + 16 {
            let entries = &self.entries;
            self.order
                .retain(|(key, at)| entries.get(key).is_some_and(|(_, held)| held == at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Recency;

    fn keys(recency: &Recency<u32, &str>) -> Vec<u32> {
        recency.keys().copied().collect()
    }

    #[test]
    fn keeps_the_order_entries_were_put_last_in() {
        let mut recency = Recency::default();
        recency.put_last(1, "a");
        recency.put_last(2, "b");
        recency.put_last(3, "c");
        recency.put_last(1, "a again");
        assert_eq!(keys(&recency), [2, 3, 1]);
        assert_eq!(recency.get(&1), Some(&"a again"));
        recency.put_last(4, "d");
        assert_eq!(keys(&recency), [2, 3, 1, 4]);
        assert_eq!(recency.remove(&3), Some("c"));
        assert_eq!(keys(&recency), [2, 1, 4]);
        assert_eq!(recency.pop_oldest(), Some((2, "b")));
        assert_eq!(recency.oldest(), Some((&1, &"a again")));
        assert_eq!(recency.len(), 2);
    }

    #[test]
    fn holds_a_bounded_order_however_often_entries_are_put_again_or_taken_out() {
        let mut recency = Recency::default();
        for round in 0..10_000 {
            recency.put_last(round % 3, "x");
        }
        assert_eq!(recency.len(), 3);
        assert!(recency.order.len() <= 2 * 3 + 16 + 1);
        assert_eq!(keys(&recency), [1, 2, 0]);
        for round in 100..10_100 {
            recency.put_last(round, "y");
            recency.remove(&round);
        }
        assert!(recency.order.len() <= 2 * 3 + 16 + 1);
        assert_eq!(keys(&recency), [1, 2, 0]);
    }
}
