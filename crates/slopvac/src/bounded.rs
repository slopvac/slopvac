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
            let coldest = self.coldest();
            if let Some(coldest) = coldest {
                self.map
                    .retain(|_, entry| entry.used.load(Ordering::Relaxed) != coldest);
            }
        }
        let used = AtomicU64::new(self.tick());
        self.map.insert(key, Entry { value, used });
    }

    /// The stamp of the entry used least recently.
    fn coldest(&self) -> Option<u64> {
        self.map
            .values()
            .map(|entry| entry.used.load(Ordering::Relaxed))
            .min()
    }

    /// Keep only the entries for which `keep` holds.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        self.map.retain(|key, entry| keep(key, &entry.value));
    }

    /// The entries, in no order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.map.iter().map(|(key, entry)| (key, &entry.value))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

impl<K: Eq + Hash + Clone, V> Bounded<K, V> {
    /// As [`Bounded::insert`], and the key of the entry that a full map evicted for it, so a
    /// caller can drop what it derived from that entry.
    pub(crate) fn insert_evicting(&mut self, key: K, value: V) -> Option<K> {
        let mut evicted = None;
        if self.map.len() >= self.cap && !self.map.contains_key(&key) {
            let coldest = self.coldest();
            self.map.retain(|key, entry| {
                let cold = Some(entry.used.load(Ordering::Relaxed)) == coldest;
                if cold {
                    evicted = Some(key.clone());
                }
                !cold
            });
        }
        let used = AtomicU64::new(self.tick());
        self.map.insert(key, Entry { value, used });
        evicted
    }
}
