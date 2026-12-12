//! Pairing original segments with revised ones, without scoring every pair.
//!
//! The pairing is the greedy one over all pairs: take pairs by similarity descending, then
//! original index, then revised index, and skip a pair whose side is already taken. Identical
//! segments score above any cosine, so they pair first, the k-th original with the k-th
//! revised of the same text and kind. A pair with no token in common has cosine 0, below
//! [`MIN_ALIGN`], so only the pairs that share a token are scored, found through an index
//! from token to revised segments. The result equals the all-pairs one.

use std::collections::{HashMap, VecDeque};

use super::{Kind, MIN_ALIGN, Segment, Vector, cosine};
use crate::error::AgentsError;

/// Pairs the comparison may score before a text that is not identical is refused, beyond
/// [`PAIRS_PER_SEGMENT`] for each segment of the two texts. A document of a thousand sentences
/// in which every sentence shares a word with every other scores a million pairs, so
/// the floor leaves room for dense real documents. The pairs are kept for sorting at 24 bytes
/// each, so the largest comparison of 1 MB inputs holds about 250 MB.
const PAIR_FLOOR: usize = 4_000_000;
/// See [`PAIR_FLOOR`]: the allowance grows with the segments, so a larger document may score
/// more pairs, but never in proportion to the square of its size.
const PAIRS_PER_SEGMENT: usize = 16;

/// The most pairs that a comparison of `segments` segments may score.
pub(super) fn pair_limit(segments: usize) -> usize {
    PAIR_FLOOR.saturating_add(PAIRS_PER_SEGMENT.saturating_mul(segments))
}

#[cfg(feature = "test-counters")]
thread_local! {
    static PAIRS_SCORED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Pairs of segments scored on this thread so far. Read the difference around a call.
#[cfg(feature = "test-counters")]
#[doc(hidden)]
#[must_use]
pub fn pairs_scored() -> usize {
    PAIRS_SCORED.with(std::cell::Cell::get)
}

#[cfg(feature = "test-counters")]
fn count_pair() {
    PAIRS_SCORED.with(|c| c.set(c.get() + 1));
}

#[cfg(not(feature = "test-counters"))]
fn count_pair() {}

/// The aligned pairs, both ways. The similarity of an original segment is at most 1.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Matching {
    pub(super) old_to_new: HashMap<usize, (usize, f64)>,
    pub(super) new_to_old: HashMap<usize, usize>,
}

impl Matching {
    fn take(&mut self, i: usize, j: usize, sim: f64) {
        if !self.old_to_new.contains_key(&i) && !self.new_to_old.contains_key(&j) {
            self.old_to_new.insert(i, (j, sim.min(1.0)));
            self.new_to_old.insert(j, i);
        }
    }
}

fn by_rank(a: &(f64, usize, usize), b: &(f64, usize, usize)) -> std::cmp::Ordering {
    b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
}

/// Align `old` to `new`, given their vectors.
///
/// # Errors
///
/// [`AgentsError::PairBudget`] when the segments that are not identical would take more
/// than [`pair_limit`] scored pairs.
pub(super) fn align_segments(
    old: &[Segment],
    new: &[Segment],
    old_v: &[Vector],
    new_v: &[Vector],
) -> Result<Matching, AgentsError> {
    let mut matching = Matching::default();

    // Identical segments first, in order.
    let mut same: HashMap<(Kind, &str), VecDeque<usize>> = HashMap::new();
    for (j, s) in new.iter().enumerate() {
        same.entry((s.kind, s.text.as_str()))
            .or_default()
            .push_back(j);
    }
    for (i, o) in old.iter().enumerate() {
        if let Some(j) = same
            .get_mut(&(o.kind, o.text.as_str()))
            .and_then(VecDeque::pop_front)
        {
            matching.take(i, j, 2.0);
        }
    }

    // The rest by similarity, over the pairs that share a token.
    let mut index: HashMap<(Kind, &str), Vec<usize>> = HashMap::new();
    for (j, s) in new.iter().enumerate() {
        if !matching.new_to_old.contains_key(&j) {
            for token in new_v[j].keys() {
                index.entry((s.kind, token.as_str())).or_default().push(j);
            }
        }
    }
    let limit = pair_limit(old.len() + new.len());
    let mut scored = 0_usize;
    let mut last_seen = vec![usize::MAX; new.len()];
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (i, o) in old.iter().enumerate() {
        if matching.old_to_new.contains_key(&i) {
            continue;
        }
        for token in old_v[i].keys() {
            let Some(candidates) = index.get(&(o.kind, token.as_str())) else {
                continue;
            };
            for &j in candidates {
                if last_seen[j] == i {
                    continue;
                }
                last_seen[j] = i;
                scored += 1;
                if scored > limit {
                    return Err(AgentsError::PairBudget { limit, shown: None });
                }
                count_pair();
                let sim = cosine(&old_v[i], &new_v[j]);
                if sim >= MIN_ALIGN {
                    pairs.push((sim, i, j));
                }
            }
        }
    }
    pairs.sort_by(by_rank);
    for (sim, i, j) in pairs {
        matching.take(i, j, sim);
    }
    Ok(matching)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claims::{TokenCache, idf_table, segments, vectorize};

    /// The pairing as it was written first: score every pair of the same kind, identical
    /// segments at 2.0, and take the pairs greedily.
    fn all_pairs(old: &[Segment], new: &[Segment], old_v: &[Vector], new_v: &[Vector]) -> Matching {
        let mut pairs = Vec::new();
        for (i, o) in old.iter().enumerate() {
            for (j, r) in new.iter().enumerate() {
                let sim = if o.text == r.text && o.kind == r.kind {
                    2.0
                } else {
                    cosine(&old_v[i], &new_v[j])
                };
                if sim >= MIN_ALIGN && o.kind == r.kind {
                    pairs.push((sim, i, j));
                }
            }
        }
        pairs.sort_by(by_rank);
        let mut matching = Matching::default();
        for (sim, i, j) in pairs {
            matching.take(i, j, sim);
        }
        matching
    }

    fn both(original: &str, revised: &str) -> (Matching, Matching) {
        let old = segments(original).expect("segments");
        let new = segments(revised).expect("segments");
        let cache = TokenCache::new(&old, &new).expect("tokens");
        let idf = idf_table(&old, &new, &cache);
        let vec_of = |segs: &[Segment]| -> Vec<Vector> {
            segs.iter()
                .map(|s| vectorize(cache.of(&s.text), &idf))
                .collect()
        };
        let (old_v, new_v) = (vec_of(&old), vec_of(&new));
        (
            align_segments(&old, &new, &old_v, &new_v).expect("within budget"),
            all_pairs(&old, &new, &old_v, &new_v),
        )
    }

    /// A small deterministic generator, so the cases are the same on every run.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).expect("fits") % n
        }
    }

    /// A text of a few paragraphs, lists and fenced blocks, drawn from a small vocabulary so
    /// that segments repeat, overlap and tie.
    fn text(rng: &mut Lcg) -> String {
        const WORDS: [&str; 12] = [
            "alpha", "beta", "gamma", "pack", "signed", "the", "not", "`code`", "42", "--flag",
            "Rule", "file",
        ];
        let mut out = String::new();
        for _ in 0..=rng.below(8) {
            match rng.below(6) {
                0 => out.push_str("- "),
                1 => out.push_str("```\nx\n```\n\n"),
                _ => {}
            }
            for _ in 0..=rng.below(3) {
                for _ in 0..=rng.below(5) {
                    out.push_str(WORDS[rng.below(WORDS.len())]);
                    out.push(' ');
                }
                out.push_str(". ");
            }
            out.push_str(if rng.below(2) == 0 { "\n" } else { "\n\n" });
        }
        out
    }

    #[test]
    fn the_index_pairs_the_segments_the_all_pairs_pass_pairs() {
        let mut rng = Lcg(7);
        for case in 0..300 {
            let (a, b) = (text(&mut rng), text(&mut rng));
            let (fast, slow) = both(&a, &b);
            assert_eq!(fast, slow, "case {case}: {a:?} vs {b:?}");
            let (fast, slow) = both(&a, &a);
            assert_eq!(fast, slow, "case {case}: {a:?} vs itself");
        }
    }

    #[test]
    fn repeats_pair_in_order() {
        let (fast, slow) = both("One. One. Two. One.\n", "One. Two. One.\n");
        assert_eq!(fast, slow);
        assert_eq!(fast.old_to_new[&0].0, 0);
    }
}
