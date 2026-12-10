//! O(1) bounded LRU slab cache for lyrics, Canvas URIs, Spotify artists, and video IDs.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

struct Slot<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded LRU map with amortized O(1) lookup, insertion, touch, and eviction.
pub struct BoundedLruCache<K, V> {
    capacity: usize,
    index: HashMap<K, usize>,
    slots: Vec<Option<Slot<K, V>>>,
    free_slots: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + Hash + Clone, V> BoundedLruCache<K, V> {
    /// Creates a bounded LRU cache holding at most `capacity` entries (`capacity >= 1`).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            index: HashMap::with_capacity(cap),
            slots: Vec::with_capacity(cap),
            free_slots: Vec::new(),
            head: None,
            tail: None,
        }
    }

    /// Number of live cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Returns `true` when empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Looks up `key` and moves it to the most-recently-used position.
    pub fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let idx = *self.index.get(key)?;
        self.move_to_front(idx);
        self.slots[idx].as_ref().map(|s| &s.value)
    }

    /// Inserts or updates `(key, value)`, evicting the least-recently-used entry if at capacity.
    pub fn insert(&mut self, key: K, value: V) {
        if let Some(&idx) = self.index.get(&key) {
            if let Some(slot) = &mut self.slots[idx] {
                slot.value = value;
            }
            self.move_to_front(idx);
            return;
        }

        if self.index.len() >= self.capacity {
            self.evict_tail();
        }

        let idx = if let Some(free) = self.free_slots.pop() {
            free
        } else {
            self.slots.push(None);
            self.slots.len() - 1
        };

        let old_head = self.head;
        self.slots[idx] = Some(Slot {
            key: key.clone(),
            value,
            prev: None,
            next: old_head,
        });
        if let Some(h) = old_head
            && let Some(head_slot) = &mut self.slots[h]
        {
            head_slot.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
        self.index.insert(key, idx);
    }

    /// Removes `key` if present, returning its value.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let idx = self.index.remove(key)?;
        self.detach(idx);
        let slot = self.slots[idx].take()?;
        self.free_slots.push(idx);
        Some(slot.value)
    }

    /// Clears all entries while preserving allocated capacity.
    pub fn clear(&mut self) {
        self.index.clear();
        self.slots.clear();
        self.free_slots.clear();
        self.head = None;
        self.tail = None;
    }

    /// Iterates live `(key, value)` pairs from most-recent to least-recent without allocating.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        let mut cursor = self.head;
        std::iter::from_fn(move || {
            let idx = cursor?;
            let slot = self.slots.get(idx)?.as_ref()?;
            cursor = slot.next;
            Some((&slot.key, &slot.value))
        })
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.detach(idx);
        let old_head = self.head;
        if let Some(slot) = &mut self.slots[idx] {
            slot.prev = None;
            slot.next = old_head;
        }
        if let Some(h) = old_head
            && let Some(head_slot) = &mut self.slots[h]
        {
            head_slot.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn detach(&mut self, idx: usize) {
        let (prev, next) = match &self.slots[idx] {
            Some(slot) => (slot.prev, slot.next),
            None => return,
        };
        match prev {
            Some(p) => {
                if let Some(ps) = &mut self.slots[p] {
                    ps.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(n) => {
                if let Some(ns) = &mut self.slots[n] {
                    ns.prev = prev;
                }
            }
            None => self.tail = prev,
        }
        if let Some(slot) = &mut self.slots[idx] {
            slot.prev = None;
            slot.next = None;
        }
    }

    fn evict_tail(&mut self) {
        let Some(tail_idx) = self.tail else {
            return;
        };
        self.detach(tail_idx);
        if let Some(slot) = self.slots[tail_idx].take() {
            self.index.remove(&slot.key);
            self.free_slots.push(tail_idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_least_recently_used_in_o1() {
        let mut cache = BoundedLruCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        assert_eq!(cache.get(&"a"), Some(&1));
        cache.insert("c", 3);
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"a"), Some(&1));
        assert_eq!(cache.get(&"c"), Some(&3));
    }
}
