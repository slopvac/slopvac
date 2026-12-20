//! A map with a hard cap on its size, for caches that a long-running server fills with keys
//! that the project's files choose.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};

/// A map that holds at most `cap` entries: a new key that finds it full evicts the entry
/// that was used least recently, so keys in steady use survive an occasional cold one.
#[derive(Debug)]
pub(crate) struct Bounded<K, V> {
    map: HashMap<K, Entry<V>>,
    cap: usize,
    /// The tick that the next use takes. It only grows, so a larger stamp is a later use.
    clock: AtomicU64,
}

#[derive(Debug)]
struct Entry<V> {
    value: V,
    used: AtomicU64,
}

impl<K: Eq + Hash, V> Bounded<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            cap,
            clock: AtomicU64::new(0),
        }
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let entry = self.map.get(key)?;
        entry.used.store(self.tick(), Ordering::Relaxed);
        Some(&entry.value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        if self.map.len() >= self.cap && !self.map.contains_key(&key) {
            // Every stamp is unique, so exactly one entry has the least one.
            let coldest = self
                .map
                .values()
                .map(|entry| entry.used.load(Ordering::Relaxed))
                .min();
            if let Some(coldest) = coldest {
                self.map
                    .retain(|_, entry| entry.used.load(Ordering::Relaxed) != coldest);
            }
        }
        let used = AtomicU64::new(self.tick());
        self.map.insert(key, Entry { value, used });
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}
