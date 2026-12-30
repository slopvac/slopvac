//! The tag index answers context lookups as the plain scan over every tag did, and does work
//! that grows with the number of lookups, not with lookups times tags.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use proptest::prelude::*;
use rstest::rstest;

use slopvac_context::{
    Tag, TagIndex, WantedKinds, take_group_checks, take_group_visits, take_lookup_steps,
};

fn tag(kind: &str, span: Range<usize>) -> Tag {
    Tag {
        kind: kind.to_string(),
        span,
        confidence: 1.0,
        evidence: "".into(),
    }
}

/// The index as it was before lookups were indexed: every lookup scans every tag. The bodies
/// are the old ones, kept as the oracle.
struct Scan {
    tags: Vec<Tag>,
    groups: Vec<usize>,
    members: HashMap<usize, Vec<usize>>,
}

impl Scan {
    fn from_pieces(mut pieces: Vec<(Tag, usize)>) -> Self {
        pieces.sort_by(|(a, ga), (b, gb)| {
            (a.span.start, a.span.end, &a.kind, ga).cmp(&(b.span.start, b.span.end, &b.kind, gb))
        });
        pieces.dedup_by(|(a, ga), (b, gb)| a.kind == b.kind && a.span == b.span && ga == gb);
        let (tags, groups): (Vec<Tag>, Vec<usize>) = pieces.into_iter().unzip();
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, &g) in groups.iter().enumerate() {
            members.entry(g).or_default().push(i);
        }
        members.retain(|_, m| m.len() > 1);
        Self {
            tags,
            groups,
            members,
        }
    }

    fn kinds_covering(&self, ranges: &[Range<usize>]) -> Vec<&str> {
        let Some(first) = ranges.first() else {
            return Vec::new();
        };
        let covers = |t: &Tag, r: &Range<usize>| t.span.start <= r.start && r.end <= t.span.end;
        let mut set = BTreeSet::new();
        for (i, tag) in self.tags.iter().enumerate() {
            if !covers(tag, first) {
                continue;
            }
            let own = [i];
            let pieces = self
                .members
                .get(&self.groups[i])
                .map_or(&own[..], Vec::as_slice);
            if ranges
                .iter()
                .all(|r| pieces.iter().any(|&m| covers(&self.tags[m], r)))
            {
                set.insert(tag.kind.as_str());
            }
        }
        set.into_iter().collect()
    }

    fn kinds_at(&self, span: &Range<usize>) -> Vec<&str> {
        let set: BTreeSet<&str> = self
            .tags
            .iter()
            .filter(|t| t.span.start <= span.start && span.end <= t.span.end)
            .map(|t| t.kind.as_str())
            .collect();
        set.into_iter().collect()
    }

    fn kinds_seen(&self) -> Vec<&str> {
        let set: BTreeSet<&str> = self.tags.iter().map(|t| t.kind.as_str()).collect();
        set.into_iter().collect()
    }
}

fn span() -> impl Strategy<Value = Range<usize>> {
    // Includes empty and reversed ranges: lookups take whatever a finding carries.
    (0usize..30, 0usize..30).prop_map(|(a, b)| a..b)
}

fn piece() -> impl Strategy<Value = (Tag, usize)> {
    (
        prop::sample::select(vec!["a", "b", "c", "d"]),
        span(),
        0usize..6,
    )
        .prop_map(|(kind, s, group)| (tag(kind, s), group))
}

proptest! {
    #[test]
    fn lookups_equal_the_scan_for_pieces(
        pieces in prop::collection::vec(piece(), 0..24),
        queries in prop::collection::vec(prop::collection::vec(span(), 0..4), 0..12),
    ) {
        let oracle = Scan::from_pieces(pieces.clone());
        let index = TagIndex::from_pieces(pieces);
        prop_assert_eq!(index.tags(), oracle.tags.as_slice());
        prop_assert_eq!(index.kinds_seen(), oracle.kinds_seen());
        for ranges in &queries {
            prop_assert_eq!(index.kinds_covering(ranges), oracle.kinds_covering(ranges));
            let wanted = ["d", "b", "absent"];
            let among = |all: Vec<&str>| -> Vec<&str> {
                wanted.iter().copied().filter(|k| all.contains(k)).collect::<BTreeSet<_>>().into_iter().collect()
            };
            let gate = index.wanted(wanted);
            prop_assert_eq!(
                index.kinds_covering_in(ranges, &gate),
                among(oracle.kinds_covering(ranges))
            );
            for r in ranges {
                prop_assert_eq!(index.kinds_at(r), oracle.kinds_at(r));
                prop_assert_eq!(index.kinds_at_in(r, &gate), among(oracle.kinds_at(r)));
            }
        }
    }

    #[test]
    fn lookups_equal_the_scan_for_whole_tags(
        tags in prop::collection::vec(piece(), 0..24),
        queries in prop::collection::vec(prop::collection::vec(span(), 1..4), 0..12),
    ) {
        let tags: Vec<Tag> = tags.into_iter().map(|(t, _)| t).collect();
        let mut sorted = tags.clone();
        sorted.sort_by(|a, b| {
            (a.span.start, a.span.end, &a.kind).cmp(&(b.span.start, b.span.end, &b.kind))
        });
        sorted.dedup_by(|a, b| a.kind == b.kind && a.span == b.span);
        let oracle = Scan::from_pieces(
            sorted.into_iter().enumerate().map(|(i, t)| (t, i)).collect(),
        );
        let index = TagIndex::from_tags(tags);
        for ranges in &queries {
            prop_assert_eq!(index.kinds_covering(ranges), oracle.kinds_covering(ranges));
            prop_assert_eq!(index.kinds_at(&ranges[0]), oracle.kinds_at(&ranges[0]));
        }
    }
}

/// `n.ilog2() + 1`: the probes of one binary search over `n` entries.
fn probes(n: usize) -> usize {
    n.ilog2() as usize + 1
}

/// `n` sentence tags in a document-wide section: one lookup for each sentence, as a document
/// with a finding in each sentence makes. A lookup is one binary search over the starts, at
/// most `probes(n)` comparisons, and one walk from a leaf to the root of the tree, at most
/// `probes(n)` nodes, and it reads about one entry at each node on the way. That is under
/// `2 * probes(n)` steps for two kinds and a few more entries, so a bound of `4 * probes(n)` a
/// lookup holds with room: the counts are about half of it. An index that scanned every tag
/// would cost `n` steps a lookup and fail the bound at the larger sizes.
#[test]
fn one_lookup_for_each_sentence_takes_n_log_n_steps() {
    for n in [1_000, 2_000, 4_000, 8_000] {
        let mut tags = vec![tag("section", 0..n * 10)];
        tags.extend((0..n).map(|i| tag("sentence", i * 10..i * 10 + 9)));
        let index = TagIndex::from_tags(tags);
        let _ = take_lookup_steps();
        for i in 0..n {
            assert_eq!(
                index.kinds_at(&(i * 10 + 2..i * 10 + 5)),
                ["section", "sentence"]
            );
        }
        let used = take_lookup_steps();
        let bound = 4 * probes(n + 1) * n;
        assert!(used > 0, "no work counted at size {n}");
        assert!(used <= bound, "{used} steps for {n} lookups, bound {bound}");
    }
}

/// `n` tags split over two pieces each, with a lookup for each tag's two ranges. Only the
/// tag the ranges lie in covers them, so a lookup visits the path to one tag.
#[test]
fn one_covering_lookup_for_each_split_tag_takes_n_log_n_steps() {
    for n in [1_000, 2_000, 4_000, 8_000] {
        let pieces: Vec<(Tag, usize)> = (0..n)
            .flat_map(|i| {
                let at = i * 20;
                [
                    (tag("cell", at..at + 5), i),
                    (tag("cell", at + 10..at + 15), i),
                ]
            })
            .collect();
        let index = TagIndex::from_pieces(pieces);
        let _ = take_lookup_steps();
        for i in 0..n {
            let at = i * 20;
            assert_eq!(
                index.kinds_covering(&[at + 1..at + 2, at + 11..at + 12]),
                ["cell"]
            );
        }
        let used = take_lookup_steps();
        // Per lookup: the single-piece probe, the multi-piece search, and one root-to-leaf
        // path of at most `probes(2n) + 1` nodes.
        let bound = 4 * probes(2 * n) * n;
        assert!(used > 0, "no work counted at size {n}");
        assert!(used <= bound, "{used} steps for {n} lookups, bound {bound}");
    }
}

/// One tag of `n` pieces, as a long wrapped sentence makes, and a lookup for each piece whose
/// ranges lie in that piece and in the last one. Deciding whether the tag covers the ranges
/// must not read all the pieces for each range.
#[test]
fn lookups_in_one_tag_of_many_pieces_take_n_log_n_steps() {
    for n in [1_000, 2_000, 4_000, 8_000] {
        let pieces: Vec<(Tag, usize)> = (0..n)
            .map(|i| (tag("cell", i * 10..i * 10 + 5), 0))
            .collect();
        let index = TagIndex::from_pieces(pieces);
        let last = (n - 1) * 10 + 1;
        let _ = take_lookup_steps();
        for i in 0..n {
            let at = i * 10 + 1;
            assert_eq!(
                index.kinds_covering(&[at..at + 1, last..last + 1]),
                ["cell"]
            );
        }
        let used = take_lookup_steps();
        // Per lookup: the multi-piece search, the path to one piece, and a search of the
        // pieces for each of two ranges.
        let bound = 6 * probes(n) * n;
        assert!(used > 0, "no work counted at size {n}");
        assert!(used <= bound, "{used} steps for {n} lookups, bound {bound}");
    }
}

/// `n` sentence tags that each have a kind of their own, and a lookup for each sentence. The
/// number of kinds has no upper limit, so a lookup may not cost a step for each kind.
#[test]
fn lookups_do_not_cost_a_step_for_each_kind() {
    for n in [1_000, 2_000, 4_000, 8_000] {
        let tags: Vec<Tag> = (0..n)
            .map(|i| tag(&format!("k{i:05}"), i * 10..i * 10 + 9))
            .collect();
        let index = TagIndex::from_tags(tags);
        let _ = take_lookup_steps();
        for i in 0..n {
            let kinds = index.kinds_at(&(i * 10 + 2..i * 10 + 5));
            assert_eq!(kinds, [format!("k{i:05}")]);
        }
        let used = take_lookup_steps();
        let bound = 6 * probes(n) * n;
        assert!(used > 0, "no work counted at size {n}");
        assert!(used <= bound, "{used} steps for {n} lookups, bound {bound}");
    }
}

/// `n` tags of one kind whose spans overlap and slide: `i..n + i`. Every tag holds the middle
/// of the document, and the answer is the one kind. A lookup may not cost a step for each tag
/// that holds the span.
#[test]
fn lookups_do_not_cost_a_step_for_each_tag_of_a_kind() {
    for n in [1_000, 2_000, 4_000, 8_000] {
        let tags: Vec<Tag> = (0..n).map(|i| tag("slide", i..n + i)).collect();
        let index = TagIndex::from_tags(tags);
        let _ = take_lookup_steps();
        for _ in 0..n {
            assert_eq!(index.kinds_at(&(n / 2..n / 2 + 1)), ["slide"]);
        }
        let used = take_lookup_steps();
        let bound = 6 * probes(n) * n;
        assert!(used > 0, "no work counted at size {n}");
        assert!(used <= bound, "{used} steps for {n} lookups, bound {bound}");
    }
}

/// `kinds` tags of distinct kinds, each in two pieces that sit on the same two cells.
fn wrapped_kinds(kinds: usize) -> Vec<(Tag, usize)> {
    (0..kinds)
        .flat_map(|i| {
            let kind = format!("k{i:05}");
            [(tag(&kind, 0..10), i), (tag(&kind, 20..30), i)]
        })
        .collect()
}

/// `kinds` tags of distinct kinds, each in two pieces: all share the first piece, and each
/// has a second piece of its own, so no two have the same pieces.
fn wrapped_kinds_apart(kinds: usize) -> Vec<(Tag, usize)> {
    (0..kinds)
        .flat_map(|i| {
            let kind = format!("k{i:05}");
            [(tag(&kind, 0..10), i), (tag(&kind, 100 + i..110 + i), i)]
        })
        .collect()
}

/// Ranges in the first cell and past the second: every tag holds the first range, and none
/// covers both, so a lookup finds nothing, whatever it costs.
const MISSES: [Range<usize>; 2] = [2..5, 40..45];

/// Many tags with pieces of their own on one wrapped cell and many lookups that cross its
/// boundary cost kinds times lookups when each lookup looks at each tag. The budget caps the
/// looks over all lookups, so the work stops soon after the cap, and the index says so.
#[test]
fn the_lookup_budget_stops_the_work_when_lookups_look_at_too_many_tags() {
    let (kinds, lookups, limit) = (1_000, 1_000, 10_000);
    let index = TagIndex::from_pieces(wrapped_kinds_apart(kinds)).with_lookup_budget(limit);
    let _ = take_lookup_steps();
    for _ in 0..lookups {
        assert_eq!(index.kinds_covering(&MISSES), Vec::<&str>::new());
    }
    let used = take_lookup_steps();
    assert!(index.lookup_budget_exceeded());
    // Each look at a tag is one step of the tree walk, and the walk to it costs a few more.
    // Without a cap the steps are over a million.
    assert!(used <= 8 * limit, "{used} steps with a cap of {limit}");
}

/// Within the cap, the budget changes nothing: the answers equal the index without one.
#[test]
fn lookups_within_the_budget_answer_as_without_one() {
    let pieces = wrapped_kinds(50);
    let free = TagIndex::from_pieces(pieces.clone());
    let capped = TagIndex::from_pieces(pieces).with_lookup_budget(10_000);
    let one = 2..5;
    for ranges in [&MISSES[..], &[2..5, 22..25], std::slice::from_ref(&one)] {
        assert_eq!(capped.kinds_covering(ranges), free.kinds_covering(ranges));
    }
    assert!(!capped.lookup_budget_exceeded());
}

/// `groups` tags of one kind, each in the same two pieces. A lookup that the first cell holds
/// and the second range misses meets every group, unless identical groups count as one: then
/// it costs the same however many groups there are.
#[rstest]
#[case::thousand(1_000)]
#[case::two_thousand(2_000)]
#[case::four_thousand(4_000)]
#[case::eight_thousand(8_000)]
fn identical_split_groups_cost_a_lookup_one_visit(#[case] groups: usize) {
    let pieces: Vec<(Tag, usize)> = (0..groups)
        .flat_map(|g| [(tag("cell", 0..10), g), (tag("cell", 20..30), g)])
        .collect();
    let index = TagIndex::from_pieces(pieces);
    let _ = take_lookup_steps();
    for _ in 0..groups {
        assert_eq!(index.kinds_covering(&MISSES), Vec::<&str>::new());
        assert_eq!(
            index.kinds_covering_in(&MISSES, &index.wanted(["cell"])),
            Vec::<&str>::new()
        );
    }
    let used = take_lookup_steps();
    let bound = 12 * probes(groups) * groups;
    assert!(used > 0, "no work counted at {groups} groups");
    assert!(
        used <= bound,
        "{used} steps for {groups} lookups, bound {bound}"
    );
}

/// Two groups with the same extents and the same first kind, whose second pieces differ in
/// kind. A query that starts in the second piece answers with the kinds of both groups.
#[test]
fn groups_that_differ_in_a_later_piece_kind_are_not_merged() {
    let pieces = vec![
        (tag("a", 0..10), 0),
        (tag("b", 20..30), 0),
        (tag("a", 0..10), 1),
        (tag("c", 20..30), 1),
    ];
    let oracle = Scan::from_pieces(pieces.clone());
    let index = TagIndex::from_pieces(pieces);
    let query = [22..25, 2..5];
    assert_eq!(oracle.kinds_covering(&query), ["b", "c"]);
    assert_eq!(index.kinds_covering(&query), ["b", "c"]);
    assert_eq!(
        index.kinds_covering_in(&query, &index.wanted(["c", "b", "z"])),
        ["b", "c"]
    );
}

/// A document of `elsewhere` two-piece tags of kinds `e0`, `e1` and so on, each on a cell of
/// its own after byte 1000, and `on_cell` two-piece tags of kinds `c0`, `c1` and so on, all on
/// the cell at `0..10` and `20..30`.
fn cell_and_elsewhere(on_cell: usize, elsewhere: usize) -> TagIndex {
    let mut pieces: Vec<(Tag, usize)> = (0..on_cell)
        .flat_map(|j| {
            let kind = format!("c{j}");
            [(tag(&kind, 0..10), j), (tag(&kind, 20..30), j)]
        })
        .collect();
    pieces.extend((0..elsewhere).flat_map(|i| {
        let kind = format!("e{i}");
        let at = 1_000 + i * 40;
        let group = on_cell + i;
        [
            (tag(&kind, at..at + 5), group),
            (tag(&kind, at + 10..at + 15), group),
        ]
    }));
    TagIndex::from_pieces(pieces)
}

/// A gate on `c0` and the first `width` kinds found elsewhere, prepared for `index`.
fn gate(index: &TagIndex, width: usize) -> WantedKinds {
    index.wanted(std::iter::once("c0".to_string()).chain((0..width).map(|i| format!("e{i}"))))
}

/// The steps of one gate lookup for a match across the cell's two pieces, and of one for a
/// match inside its first piece, with [`gate`] prepared beforehand. The steps include the
/// probes of the gate, so they count the work of telling the gate's kinds from the others.
fn gate_lookup_steps(index: &TagIndex, width: usize) -> (usize, usize) {
    let wanted = gate(index, width);
    let _ = take_lookup_steps();
    assert_eq!(index.kinds_covering_in(&[2..5, 22..25], &wanted), ["c0"]);
    let covering = take_lookup_steps();
    assert_eq!(index.kinds_at_in(&(2..5), &wanted), ["c0"]);
    (covering, take_lookup_steps())
}

/// A gate that names every kind of a plugin costs a lookup as much as a gate of a few kinds: the
/// steps of one lookup stop growing once the gate names more kinds than a lookup asks one by
/// one, here at 9 kinds, however many more it names.
#[test]
fn a_gate_lookup_costs_the_same_however_many_kinds_the_gate_names() {
    let index = cell_and_elsewhere(4, 512);
    let (narrow_covering, narrow_at) = gate_lookup_steps(&index, 8);
    let (covering, at) = gate_lookup_steps(&index, 16);
    for width in [64, 256, 512] {
        assert_eq!(
            gate_lookup_steps(&index, width),
            (covering, at),
            "width {width}"
        );
    }
    // The widest per-kind gate bounds every gate: no width costs more than nine per-kind
    // lookups or one merged lookup, whichever the gate takes.
    for width in [0, 1, 4, 8, 16, 512] {
        let (c, a) = gate_lookup_steps(&index, width);
        assert!(
            c <= narrow_covering.max(covering),
            "width {width}: {c} steps"
        );
        assert!(a <= narrow_at.max(at), "width {width}: {a} steps");
    }
    // A look for each of 512 kinds takes a few steps each, over a thousand; the merged
    // lookup takes a few dozen.
    assert!(covering < 100 && at < 100, "{covering} and {at} steps");
}

/// A gate of one kind costs the same however many kinds sit on the text it looks at.
#[test]
fn a_narrow_gate_lookup_costs_the_same_however_many_kinds_sit_on_the_cell() {
    let steps = gate_lookup_steps(&cell_and_elsewhere(1, 64), 0);
    for on_cell in [8, 64, 512] {
        assert_eq!(
            gate_lookup_steps(&cell_and_elsewhere(on_cell, 64), 0),
            steps,
            "{on_cell} kinds on the cell"
        );
    }
}

/// Tags of many kinds with the same pieces cost a covering lookup one visit, not one for each
/// kind, and the lookup still answers every kind: the steps of many lookups do not grow with
/// the kinds on the cell.
#[test]
fn kinds_with_the_same_pieces_cost_a_covering_lookup_one_visit() {
    let lookups = 1_000;
    let mut used = Vec::new();
    for kinds in [10, 100, 1_000] {
        let index = TagIndex::from_pieces(wrapped_kinds(kinds));
        let _ = take_lookup_steps();
        for _ in 0..lookups {
            assert_eq!(index.kinds_covering(&[2..5, 22..25]).len(), kinds);
            assert_eq!(index.kinds_covering(&MISSES), Vec::<&str>::new());
        }
        used.push(take_lookup_steps());
    }
    assert_eq!(
        used[0], used[2],
        "steps for 10, 100 and 1,000 kinds: {used:?}"
    );
}

/// Tags of 50 kinds on the same pieces of one cell, and a wide gate that names one of them
/// that is not the first: the tag that answers for the others costs one look, and the lookup
/// finds the kind. A gate that names none of them costs the same one look and finds none.
#[test]
fn a_wide_gate_finds_a_kind_that_shares_the_pieces_of_another_for_one_look() {
    let mut pieces = wrapped_kinds(50);
    for i in 0..16 {
        let (kind, at, group) = (format!("e{i}"), 1_000 + i * 40, 10_000 + i);
        pieces.extend([
            (tag(&kind, at..at + 5), group),
            (tag(&kind, at + 10..at + 15), group),
        ]);
    }
    let index = TagIndex::from_pieces(pieces).with_lookup_budget(2);
    let elsewhere: Vec<String> = (0..16).map(|i| format!("e{i}")).collect();
    let others = index.wanted(&elsewhere);
    assert_eq!(
        index.kinds_covering_in(&[2..5, 22..25], &others),
        Vec::<&str>::new()
    );
    assert!(!index.lookup_budget_exceeded());
    let one = index.wanted(elsewhere.iter().map(String::as_str).chain(["k00049"]));
    assert_eq!(index.kinds_covering_in(&[2..5, 22..25], &one), ["k00049"]);
    assert!(!index.lookup_budget_exceeded());
}

/// Preparing a gate costs a step for each kind it names, once: the lookups with it then cost
/// the same for a gate of 16 kinds and one of 512. The first lookup that meets the tag that
/// answers for the other kinds on the cell probes the gate for those kinds; later ones reuse
/// what it found.
#[test]
fn a_gate_is_prepared_once_for_all_its_lookups() {
    let index = cell_and_elsewhere(4, 512);
    let mut costs = Vec::new();
    for width in [16, 512] {
        let _ = take_lookup_steps();
        let wanted = gate(&index, width);
        assert_eq!(
            take_lookup_steps(),
            width + 1,
            "preparing a gate of {width} kinds"
        );
        let mut steps = Vec::new();
        for _ in 0..100 {
            assert_eq!(index.kinds_covering_in(&[2..5, 22..25], &wanted), ["c0"]);
            steps.push(take_lookup_steps());
        }
        // The three other kinds on the cell are probed once.
        assert_eq!(steps[0], steps[1] + 3, "width {width}: {steps:?}");
        assert!(
            steps[1..].iter().all(|&s| s == steps[1]),
            "width {width}: {steps:?}"
        );
        costs.push(steps);
    }
    assert_eq!(costs[0], costs[1]);
}

/// The kinds of the shared-layout documents.
const KINDS: [&str; 12] = [
    "k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9", "k10", "k11",
];

/// The pieces a group may take: groups on one layout have the same pieces.
const LAYOUTS: [&[Range<usize>]; 3] =
    [&[0..10, 20..30], &[0..10, 20..30, 40..50], &[5..15, 25..35]];

/// A group on one of [`LAYOUTS`], of one kind, or of two when its last piece has another.
fn layout_group() -> impl Strategy<Value = (usize, usize, Option<usize>)> {
    (
        0..LAYOUTS.len(),
        0..KINDS.len(),
        prop::option::of(0..KINDS.len()),
    )
}

/// The kinds of `all` that `names` holds, in the order of `all`.
fn named<'a>(all: Vec<&'a str>, names: &[&str]) -> Vec<&'a str> {
    all.into_iter().filter(|k| names.contains(k)).collect()
}

/// A tag of one piece, of one of [`KINDS`].
fn single_piece() -> impl Strategy<Value = Tag> {
    (prop::sample::select(KINDS.to_vec()), 0usize..60, 0usize..60)
        .prop_map(|(kind, a, b)| tag(kind, a..b))
}

proptest! {
    /// Documents whose several-piece tags repeat layouts, with one kind or mixed kinds, and
    /// single-piece tags that may already answer a kind. Every kind is in the document, far
    /// from the queries, so a gate of more than eight kinds walks the merged structures and a
    /// gate of eight or fewer asks each kind: both answer as the scan does.
    #[test]
    fn gate_lookups_equal_the_scan_for_shared_layouts(
        groups in prop::collection::vec(layout_group(), 0..16),
        singles in prop::collection::vec(single_piece(), 0..12),
        gates in prop::collection::vec(prop::sample::subsequence(KINDS.to_vec(), 0..=KINDS.len()), 1..4),
        queries in prop::collection::vec(
            prop::collection::vec((0usize..60, 0usize..60).prop_map(|(a, b)| a..b), 1..4),
            1..8,
        ),
    ) {
        let mut pieces: Vec<(Tag, usize)> = Vec::new();
        for (g, &(layout, kind, last)) in groups.iter().enumerate() {
            let spans = LAYOUTS[layout];
            for (j, span) in spans.iter().enumerate() {
                let k = if j + 1 == spans.len() { last.unwrap_or(kind) } else { kind };
                pieces.push((tag(KINDS[k], span.clone()), g));
            }
        }
        let base = groups.len();
        pieces.extend(singles.into_iter().enumerate().map(|(i, t)| (t, base + i)));
        pieces.extend(KINDS.iter().enumerate().map(|(i, k)| (tag(k, 1_000 + i..1_001 + i), 10_000 + i)));
        let oracle = Scan::from_pieces(pieces.clone());
        let index = TagIndex::from_pieces(pieces);
        let mut gates = gates;
        gates.push(KINDS.to_vec());
        for names in &gates {
            let wanted = index.wanted(names.iter().copied().chain(["absent"]));
            for ranges in &queries {
                prop_assert_eq!(index.kinds_covering(ranges), oracle.kinds_covering(ranges));
                prop_assert_eq!(
                    index.kinds_covering_in(ranges, &wanted),
                    named(oracle.kinds_covering(ranges), names)
                );
                prop_assert_eq!(index.kinds_at_in(&ranges[0], &wanted), named(oracle.kinds_at(&ranges[0]), names));
            }
        }
    }
}

/// The looks `lookups` runs of `ask` charge against the cap of an index from `pieces`: the
/// least cap that the runs stay within. Under a smaller cap the lookups answer nothing, so
/// `ask` checks no answer.
fn looks_charged(pieces: &[(Tag, usize)], lookups: usize, ask: impl Fn(&TagIndex)) -> usize {
    let within = |limit: usize| {
        let index = TagIndex::from_pieces(pieces.to_vec()).with_lookup_budget(limit);
        for _ in 0..lookups {
            ask(&index);
        }
        !index.lookup_budget_exceeded()
    };
    let (mut lo, mut hi) = (0, 1);
    while !within(hi) {
        hi *= 2;
    }
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if within(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// Five groups on one layout whose pieces mix kinds: each starts with a kind of its own,
/// `m0` to `m4`, and ends with `x`. No group answers for another, so a lookup visits each of
/// them and charges each a look.
fn mixed_on_one_layout() -> Vec<(Tag, usize)> {
    (0..5)
        .flat_map(|g| [(tag(&format!("m{g}"), 0..10), g), (tag("x", 20..30), g)])
        .collect()
}

#[test]
fn mixed_kind_groups_on_one_layout_charge_a_look_each() {
    let pieces = mixed_on_one_layout();
    let hit = [2..5, 22..25];
    // Uncapped, a lookup that crosses the layout finds the five kinds, as the scan does.
    let free = TagIndex::from_pieces(pieces.clone());
    let oracle = Scan::from_pieces(pieces.clone());
    assert_eq!(free.kinds_covering(&hit), oracle.kinds_covering(&hit));
    assert_eq!(free.kinds_covering(&hit), ["m0", "m1", "m2", "m3", "m4"]);
    for ranges in [&hit, &MISSES] {
        let looks = looks_charged(&pieces, 1, |index| {
            let _ = index.kinds_covering(ranges);
        });
        assert_eq!(looks, 5, "{ranges:?}");
    }
    // A cap of five looks keeps the answer. A smaller cap refuses the lookup, whose
    // uncapped answer is not empty, and the walk stops at the first group over the cap.
    let capped = TagIndex::from_pieces(pieces.clone()).with_lookup_budget(5);
    let _ = take_group_visits();
    let answer = capped.kinds_covering(&hit);
    assert_eq!(take_group_visits(), 5);
    assert_eq!(answer, free.kinds_covering(&hit));
    assert!(!capped.lookup_budget_exceeded());
    for limit in 0..5 {
        let stopped = TagIndex::from_pieces(pieces.clone()).with_lookup_budget(limit);
        let _ = take_group_visits();
        assert_eq!(
            stopped.kinds_covering(&hit),
            Vec::<&str>::new(),
            "cap {limit}"
        );
        assert_eq!(take_group_visits(), limit + 1, "cap {limit}");
        assert!(stopped.lookup_budget_exceeded(), "cap {limit}");
    }
}

/// A cell that tags of `c0` and of 50 other kinds wrap over, each of the 50 with pieces of its
/// own, and `elsewhere` two-piece kinds `e0`, `e1` and so
/// on away from it: 51 layouts cross the cell, one of `c0` and one for each other kind.
fn crossed_cell(elsewhere: usize) -> Vec<(Tag, usize)> {
    let mut pieces = wrapped_kinds_apart(50);
    pieces.extend([(tag("c0", 0..10), 9_000), (tag("c0", 20..30), 9_000)]);
    for i in 0..elsewhere {
        let (kind, at, group) = (format!("e{i}"), 1_000 + i * 40, 10_000 + i);
        pieces.extend([
            (tag(&kind, at..at + 5), group),
            (tag(&kind, at + 10..at + 15), group),
        ]);
    }
    pieces
}

/// A wide gate that crosses the cell, which 51 layouts of other kinds wrap over, charges one
/// look for each layout it visits, whatever their kinds: a miss that 10 lookups repeat costs
/// 51 looks each, for a gate of `c0` and 16 other kinds and for one of `c0` and 64. Both
/// are wide, above the threshold of eight.
#[test]
fn nightly_repeated_wide_gate_misses_charge_each_layout_once_whatever_the_gate_width() {
    let pieces = crossed_cell(64);
    for width in [16, 64] {
        let free = TagIndex::from_pieces(pieces.clone());
        assert_eq!(
            free.kinds_covering_in(&MISSES, &gate(&free, width)),
            Vec::<&str>::new()
        );
        let looks = looks_charged(&pieces, 10, |index| {
            let _ = index.kinds_covering_in(&MISSES, &gate(index, width));
        });
        assert_eq!(looks, 10 * 51, "width {width}");
    }
}

/// A narrow gate that names two kinds whose tags sit on the same pieces visits those pieces
/// for each kind, and charges them one look.
#[test]
fn a_narrow_gate_charges_one_look_for_pieces_that_its_kinds_share() {
    let pieces = wrapped_kinds(2);
    let both = ["k00000", "k00001"];
    let free = TagIndex::from_pieces(pieces.clone());
    assert_eq!(
        free.kinds_covering_in(&MISSES, &free.wanted(both)),
        Vec::<&str>::new()
    );
    assert_eq!(
        free.kinds_covering_in(&[2..5, 22..25], &free.wanted(both)),
        both
    );
    let misses = looks_charged(&pieces, 10, |index| {
        let _ = index.kinds_covering_in(&MISSES, &index.wanted(both));
    });
    assert_eq!(misses, 10);
    let hits = looks_charged(&pieces, 10, |index| {
        let _ = index.kinds_covering_in(&[2..5, 22..25], &index.wanted(both));
    });
    assert_eq!(hits, 10);
}

/// A narrow gate that names four kinds whose tags sit on the same pieces visits those pieces
/// for each kind, and checks them against the ranges once: the first check answers the rest.
#[test]
fn a_narrow_gate_checks_pieces_that_its_kinds_share_once() {
    let pieces = wrapped_kinds(4);
    let index = TagIndex::from_pieces(pieces);
    let kinds = ["k00000", "k00001", "k00002", "k00003"];
    let wanted = index.wanted(kinds);
    for (ranges, answer) in [(&MISSES[..], &[][..]), (&[2..5, 22..25][..], &kinds[..])] {
        let _ = take_group_checks();
        let _ = take_group_visits();
        assert_eq!(index.kinds_covering_in(ranges, &wanted), answer);
        assert_eq!(take_group_visits(), 4, "{ranges:?}");
        assert_eq!(take_group_checks(), 1, "{ranges:?}");
    }
}
