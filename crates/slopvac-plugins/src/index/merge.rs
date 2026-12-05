//! Merging the results of several indexes (`docs/contract/plugin-index.md`, section 7).
//!
//! A listing is an entry keyed by namespace, id, source and publisher key fingerprint. Entries
//! of several indexes with the same key are one listing, shown once with every index that
//! lists it, and with the fields of the first of them in search order. Listings that share a
//! namespace and id and differ in source or key are all marked conflicting, and none is
//! dropped. Ranking is score, namespace and id as in a single-index search, then the position
//! of the listing's first index, then the source.

use std::collections::BTreeMap;

use crate::sign::FIRST_PARTY_NAMESPACE;

use super::model::{Index, IndexEntry};
use super::search::{score, tokens};
use super::signed::DEFAULT_INDEX_NAME;

/// One listing that matched, with the indexes that list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedHit<'a> {
    /// The entry of the first index, in search order, that lists it.
    pub entry: &'a IndexEntry,
    /// The ranking score of that entry; higher is better.
    pub score: u32,
    /// The names of every index that lists it, in search order.
    pub listed_by: Vec<&'a str>,
    /// Another listing has the same namespace and id with another source or key.
    pub conflicting: bool,
    /// A listing in the first-party namespace that the default index does not list.
    pub not_in_default: bool,
    first: usize,
}

type ListingKey<'a> = (&'a str, &'a str, &'a str, &'a str);

fn listing_key(e: &IndexEntry) -> ListingKey<'_> {
    (&e.namespace, &e.id, &e.source, &e.publisher_key.fingerprint)
}

/// Search `indexes`, each a name and a document in search order, and return up to `limit`
/// merged listings, best first. The default index is the one named
/// [`DEFAULT_INDEX_NAME`], a name that no extra index can take.
#[must_use]
pub fn merge_search<'a>(
    indexes: &[(&'a str, &'a Index)],
    query: &str,
    limit: usize,
) -> Vec<MergedHit<'a>> {
    let tokens = tokens(query);
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<MergedHit<'a>> = listings(indexes)
        .into_iter()
        .filter_map(|mut hit| {
            hit.score = score(hit.entry, &tokens)?;
            Some(hit)
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.entry.namespace.cmp(&b.entry.namespace))
            .then_with(|| a.entry.id.cmp(&b.entry.id))
            .then_with(|| tie(a, b))
    });
    hits.truncate(limit);
    hits
}

/// The listings of plugin `id` in `indexes`, each a name and a document in search order. The
/// id matches whole, never as a part. The listings are merged and marked as [`merge_search`]
/// merges and marks them, with a score of 0, and ordered by namespace, then as its ties.
#[must_use]
pub fn listings_for_id<'a>(indexes: &[(&'a str, &'a Index)], id: &str) -> Vec<MergedHit<'a>> {
    let mut hits: Vec<MergedHit<'a>> = listings(indexes)
        .into_iter()
        .filter(|hit| hit.entry.id == id)
        .collect();
    hits.sort_by(|a, b| {
        a.entry
            .namespace
            .cmp(&b.entry.namespace)
            .then_with(|| tie(a, b))
    });
    hits
}

/// Every listing of `indexes`, merged, with its conflict and first-party marks and no score.
fn listings<'a>(indexes: &[(&'a str, &'a Index)]) -> Vec<MergedHit<'a>> {
    let mut listings: BTreeMap<ListingKey<'a>, MergedHit<'a>> = BTreeMap::new();
    for (position, (name, index)) in indexes.iter().enumerate() {
        for entry in index.entries() {
            listings
                .entry(listing_key(entry))
                .and_modify(|hit| {
                    if !hit.listed_by.contains(name) {
                        hit.listed_by.push(name);
                    }
                })
                .or_insert_with(|| MergedHit {
                    entry,
                    score: 0,
                    listed_by: vec![name],
                    conflicting: false,
                    not_in_default: false,
                    first: position,
                });
        }
    }
    let mut per_pair: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for (ns, id, _, _) in listings.keys() {
        *per_pair.entry((ns, id)).or_default() += 1;
    }
    listings
        .into_values()
        .map(|mut hit| {
            let pair = (hit.entry.namespace.as_str(), hit.entry.id.as_str());
            hit.conflicting = per_pair.get(&pair).is_some_and(|n| *n > 1);
            hit.not_in_default = hit.entry.namespace == FIRST_PARTY_NAMESPACE
                && !hit.listed_by.contains(&DEFAULT_INDEX_NAME);
            hit
        })
        .collect()
}

/// The order of two listings that tie on what ranks them: the position of the first index
/// that lists each, then the source, then the key fingerprint.
fn tie(a: &MergedHit<'_>, b: &MergedHit<'_>) -> std::cmp::Ordering {
    a.first
        .cmp(&b.first)
        .then_with(|| a.entry.source.cmp(&b.entry.source))
        .then_with(|| {
            a.entry
                .publisher_key
                .fingerprint
                .cmp(&b.entry.publisher_key.fingerprint)
        })
}
