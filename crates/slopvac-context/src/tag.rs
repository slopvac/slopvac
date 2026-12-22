//! Tags, the tagger trait, the registry and the context gate.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{DocumentView, Error, work};

/// A context tag over a byte span.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// Context tag kind, such as `change-note`.
    pub kind: String,
    /// Byte span in the file.
    pub span: Range<usize>,
    /// Confidence in 0..=1.
    pub confidence: f32,
    /// Why the tagger fired. Pieces that a tag is split into share one allocation.
    pub evidence: Arc<str>,
}

/// A deterministic tagger.
pub trait Tagger: Send + Sync {
    /// Stable tagger id.
    fn id(&self) -> &str;
    /// The tag kinds this tagger can emit. A tagger id and a tag kind are separate names: a
    /// tagger may emit a kind that is not its id. The default is none, for a tagger that is not
    /// part of a registry whose tags are reserved.
    fn emitted_tags(&self) -> Vec<&str> {
        Vec::new()
    }
    /// Tags for one document.
    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error>;
    /// Tags for one document, pushed into `sink`, which charges its ceiling before each tag
    /// is built. A tagger that can produce many tags overrides this, so that it stops at the
    /// ceiling without holding the tags past it. The default runs [`Self::tag`], which holds
    /// its whole result before the sink sees it.
    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        for tag in self.tag(doc)? {
            sink.push_with(|| tag)?;
        }
        Ok(())
    }
}

/// A bounded collection of tags. It charges one tag against its ceiling before the tag is
/// built, so a producer that stops at the first error never holds more tags than the ceiling.
#[derive(Debug)]
pub struct TagSink {
    tags: Vec<Tag>,
    limit: usize,
    /// Emissions charged against the ceiling whose tag the caller keeps elsewhere.
    charged: usize,
    /// Address of the evidence of the last tag pushed, so that the work counter can tell a
    /// piece that shares it from a tag that holds text of its own.
    #[cfg(feature = "work-counters")]
    last_evidence: usize,
}

impl TagSink {
    /// A sink that takes at most `limit` tags.
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            tags: Vec::new(),
            limit,
            charged: 0,
            #[cfg(feature = "work-counters")]
            last_evidence: 0,
        }
    }

    /// A sink with no ceiling.
    #[must_use]
    pub fn unbounded() -> Self {
        Self::new(usize::MAX)
    }

    /// Charge one tag, then build it with `make` and keep it. Fails with [`Error::TagLimit`],
    /// without calling `make`, when the sink already holds or has charged `limit` tags.
    pub fn push_with(&mut self, make: impl FnOnce() -> Tag) -> Result<(), Error> {
        if self.room() == 0 {
            return Err(Error::TagLimit { limit: self.limit });
        }
        work::materialised(1);
        let tag = make();
        #[cfg(feature = "work-counters")]
        {
            let address = tag.evidence.as_ptr().addr();
            if address != self.last_evidence {
                work::evidence(tag.evidence.len());
                self.last_evidence = address;
            }
        }
        self.tags.push(tag);
        Ok(())
    }

    /// The tags it can still take.
    #[must_use]
    pub fn room(&self) -> usize {
        self.limit
            .saturating_sub(self.tags.len().saturating_add(self.charged))
    }

    /// Charge one emission whose tag the caller keeps outside the sink, such as the context
    /// of an extracted segment. Fails with [`Error::TagLimit`] when the sink is full.
    pub fn charge(&mut self) -> Result<(), Error> {
        if self.room() == 0 {
            return Err(Error::TagLimit { limit: self.limit });
        }
        self.charged += 1;
        Ok(())
    }

    /// The most tags it takes.
    #[must_use]
    pub const fn limit(&self) -> usize {
        self.limit
    }

    /// The tags kept so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tags.len()
    }

    /// Whether the sink holds no tag.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// The tags, in the order they were pushed.
    #[must_use]
    pub fn into_tags(self) -> Vec<Tag> {
        self.tags
    }
}

/// Ordered set of taggers.
#[derive(Default)]
pub struct TagRegistry {
    taggers: Vec<Box<dyn Tagger>>,
}

impl TagRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a tagger. Ids are unique.
    pub fn register(&mut self, tagger: Box<dyn Tagger>) -> Result<(), Error> {
        if self.taggers.iter().any(|t| t.id() == tagger.id()) {
            return Err(Error::DuplicateTagger(tagger.id().to_string()));
        }
        self.taggers.push(tagger);
        Ok(())
    }

    /// Registered tagger ids in order.
    #[must_use]
    pub fn ids(&self) -> Vec<&str> {
        self.taggers.iter().map(|t| t.id()).collect()
    }

    /// The tag kinds that the registered taggers can emit, in tagger order, with repeats.
    #[must_use]
    pub fn emitted_tags(&self) -> Vec<&str> {
        self.taggers.iter().flat_map(|t| t.emitted_tags()).collect()
    }

    /// Run every tagger and index the result. The first tagger error stops the run.
    pub fn tag_document(&self, doc: &dyn DocumentView) -> Result<TagIndex, Error> {
        Ok(TagIndex::from_tags(self.collect_tags(doc, usize::MAX)?))
    }

    /// Run every tagger and return their tags in span order, with duplicates removed, before
    /// anything is indexed. The first tagger error stops the run. The run stops with
    /// [`Error::TagLimit`] once the taggers so far hold more than `max_tags` tags, so a
    /// document cannot make the caller build an index of unbounded size.
    pub fn collect_tags(&self, doc: &dyn DocumentView, max_tags: usize) -> Result<Vec<Tag>, Error> {
        self.collect_tags_with(doc, max_tags, &[])
    }

    /// Like [`Self::collect_tags`], with `extra` taggers run after the registered ones. Their
    /// emissions count against `max_tags` the same way, before duplicates go.
    pub fn collect_tags_with(
        &self,
        doc: &dyn DocumentView,
        max_tags: usize,
        extra: &[&dyn Tagger],
    ) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::new(max_tags);
        for t in &self.taggers {
            t.tag_into(doc, &mut sink)?;
        }
        for t in extra {
            t.tag_into(doc, &mut sink)?;
        }
        let mut tags = sink.into_tags();
        normalize_tags(&mut tags);
        Ok(tags)
    }
}

/// Sort `tags` by span and kind, and drop duplicates: equal tags are one tag, whoever
/// produced them.
pub fn normalize_tags(tags: &mut Vec<Tag>) {
    tags.sort_by(|a, b| {
        (a.span.start, a.span.end, &a.kind).cmp(&(b.span.start, b.span.end, &b.kind))
    });
    tags.dedup_by(|a, b| a.kind == b.kind && a.span == b.span);
}

/// Tags of one document, sorted by span.
#[derive(Debug, Default, Clone)]
pub struct TagIndex {
    tags: Vec<Tag>,
    /// The group of each tag. Tags of one group are the pieces of one tag.
    groups: Vec<usize>,
    /// For a group of several pieces, its pieces.
    members: HashMap<usize, Pieces>,
    /// The groups that repeat an earlier group of the same kind and pieces, left out of the
    /// stabbing structures because the earlier group answers for them.
    repeated: HashSet<usize>,
    /// Per kind, over every tag: answers [`Self::kinds_at`].
    all: Spatial,
    /// Per kind, over the tags of a single piece: answers the single-piece part of
    /// [`Self::kinds_covering`]. None when every tag is a single piece, which `all` then
    /// answers, so the index is built once.
    single: Option<Spatial>,
    /// The tags of several pieces, for the part of [`Self::kinds_covering`] that needs them.
    /// A group whose pieces have one kind and sit where an earlier such group's pieces sit is
    /// left out: the earlier group answers for it, with the kinds in `shared`.
    multi: Stab,
    /// For a group in `multi`, the kinds, as ranks among the kinds of `all`, of the groups left
    /// out of `multi` because they have the same pieces with another kind. A lookup that finds
    /// the group covers its ranges adds those kinds too, so tags of many kinds on one cell cost
    /// a lookup one visit.
    shared: HashMap<usize, Vec<usize>>,
    /// The kind of each tag, as its rank among the kinds of `all`.
    ranks: Vec<usize>,
    /// For a group left out of `multi` because it has the same pieces as another group of one
    /// kind, that group, whose visit answers for it: a lookup charges them one look.
    folded_into: HashMap<usize, usize>,
    /// The same structures kept apart per kind, built on the first lookup that names kinds.
    by_kind: OnceLock<HashMap<String, PerKind>>,
    /// Caps the looks of covering lookups: one for each group of pieces a lookup visits.
    budget: Budget,
}

/// The structures of the tags of one kind, so that asking whether that kind holds costs
/// `O(log n)` however many other kinds the document has.
#[derive(Debug, Default, Clone)]
struct PerKind {
    all: Spatial,
    /// The tags of a single piece, when some tags of this kind have several.
    single: Option<Spatial>,
    /// The tags of several pieces.
    multi: Stab,
}

/// A cap on the looks that covering lookups make, shared by all of them.
///
/// A lookup in a table whose cell wraps visits every group of pieces on the cell that holds
/// its first range, one look each, and many groups can sit on one cell, so the looks of many
/// lookups can add up to more than the document is worth. Once the looks pass the cap,
/// every lookup stops at once and answers nothing, and [`TagIndex::lookup_budget_exceeded`]
/// tells the caller to discard the run.
#[derive(Debug)]
struct Budget {
    limit: usize,
    spent: AtomicUsize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            limit: usize::MAX,
            spent: AtomicUsize::new(0),
        }
    }
}

impl Clone for Budget {
    fn clone(&self) -> Self {
        Self {
            limit: self.limit,
            spent: AtomicUsize::new(self.spent.load(Ordering::Relaxed)),
        }
    }
}

impl Budget {
    fn exceeded(&self) -> bool {
        self.spent.load(Ordering::Relaxed) > self.limit
    }

    /// Count one visit. False once the cap is passed.
    fn charge(&self) -> bool {
        self.spent.fetch_add(1, Ordering::Relaxed) < self.limit
    }
}

/// Every tag of a document, indexed so that a lookup costs `O(log n + k)` for the `k` kinds
/// it answers, however many kinds and tags the document has.
///
/// A tag is dropped when an earlier tag of its kind starts no later and ends no earlier, since
/// anything it holds, that tag holds too. The tags kept for a kind then end in the order they
/// start, so for a span the last of them that starts at or before it is the one to ask: if
/// any tag of the kind holds the span, that one does. Each kept tag therefore answers the
/// spans whose last start falls between its own start and the start of the next tag of its
/// kind. A segment tree over start order stores each tag at the nodes that cover that range,
/// longest first. A lookup reads the nodes from one leaf to the root and stops each at the
/// first tag that ends too soon, and every tag it reads before that is a kind in the answer,
/// once.
#[derive(Debug, Default, Clone)]
struct Spatial {
    /// Starts of the kept tags, in order.
    starts: Vec<usize>,
    /// The kind names, sorted.
    kinds: Vec<String>,
    /// A bottom-up segment tree over the kept tags: the `(end, kind)` of the tags stored at
    /// each node, with the greatest end first.
    nodes: Vec<Vec<(usize, usize)>>,
}

impl Spatial {
    /// Index `tags`, which are in start order.
    fn build<'t>(tags: impl Iterator<Item = &'t Tag>) -> Self {
        let tags: Vec<&Tag> = tags.collect();
        let kinds: Vec<String> = tags
            .iter()
            .map(|t| t.kind.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(str::to_string)
            .collect();
        Self::build_in(tags, kinds)
    }

    /// Index `tags`, which are in start order, with their kinds numbered as in `kinds`: sorted,
    /// and holding every kind of `tags`.
    fn build_in(tags: Vec<&Tag>, kinds: Vec<String>) -> Self {
        work::build(tags.len());
        let rank: HashMap<&str, usize> = kinds
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();
        // The kept tags as `(start, end, kind)`, and for each the index of the next of its kind.
        let mut kept: Vec<(usize, usize, usize)> = Vec::new();
        let mut next: Vec<usize> = Vec::new();
        let mut last: Vec<Option<usize>> = vec![None; kinds.len()];
        for t in tags {
            let k = rank[t.kind.as_str()];
            if last[k].is_some_and(|l| kept[l].1 >= t.span.end) {
                continue;
            }
            if let Some(l) = last[k] {
                next[l] = kept.len();
            }
            last[k] = Some(kept.len());
            kept.push((t.span.start, t.span.end, k));
            next.push(usize::MAX);
        }
        let n = kept.len();
        let mut nodes: Vec<Vec<(usize, usize)>> = vec![Vec::new(); 2 * n];
        for (j, &(_, end, k)) in kept.iter().enumerate() {
            let (mut l, mut r) = (j + n, next[j].min(n) + n);
            while l < r {
                if l & 1 == 1 {
                    nodes[l].push((end, k));
                    l += 1;
                }
                if r & 1 == 1 {
                    r -= 1;
                    nodes[r].push((end, k));
                }
                l >>= 1;
                r >>= 1;
            }
        }
        for node in &mut nodes {
            node.sort_by_key(|&(end, _)| std::cmp::Reverse(end));
        }
        Self {
            starts: kept.iter().map(|t| t.0).collect(),
            kinds,
            nodes,
        }
    }

    /// Kinds with a tag that contains `start..end`, sorted and unique.
    fn kinds_containing(&self, start: usize, end: usize) -> Vec<&str> {
        self.ranks_containing(start, end)
            .into_iter()
            .map(|k| self.kinds[k].as_str())
            .collect()
    }

    /// The ranks in `kinds` of the kinds with a tag that contains `start..end`, ascending.
    fn ranks_containing(&self, start: usize, end: usize) -> Vec<usize> {
        let upto = starts_up_to(&self.starts, start);
        if upto == 0 {
            return Vec::new();
        }
        let n = self.starts.len();
        let mut hits = Vec::new();
        let mut node = upto - 1 + n;
        while node >= 1 {
            work::lookup(1);
            for &(tag_end, kind) in &self.nodes[node] {
                work::lookup(1);
                if tag_end < end {
                    break;
                }
                hits.push(kind);
            }
            node >>= 1;
        }
        hits.sort_unstable();
        hits
    }
}

/// The pieces of one tag in start order, with the greatest end among the pieces up to each.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pieces {
    starts: Vec<usize>,
    max_end: Vec<usize>,
}

impl Pieces {
    /// The pieces at `ids` in `tags`. `ids` are in start order.
    fn build(tags: &[Tag], ids: &[usize]) -> Self {
        let mut max_end = Vec::with_capacity(ids.len());
        let mut top = 0;
        for &i in ids {
            top = top.max(tags[i].span.end);
            max_end.push(top);
        }
        Self {
            starts: ids.iter().map(|&i| tags[i].span.start).collect(),
            max_end,
        }
    }

    /// Whether one piece contains `range`.
    fn covers(&self, range: &Range<usize>) -> bool {
        let upto = starts_up_to(&self.starts, range.start);
        upto > 0 && self.max_end[upto - 1] >= range.end
    }
}

/// Whether each folded group in `folded_into` has the same pieces as the group that answers
/// for it.
fn folds_share_pieces(
    members: &HashMap<usize, Pieces>,
    folded_into: &HashMap<usize, usize>,
) -> bool {
    folded_into
        .iter()
        .all(|(g, rep)| members.get(g) == members.get(rep))
}

/// How many of `starts`, which are sorted, are at most `start`. Each comparison made counts
/// as one step of work.
fn starts_up_to(starts: &[usize], start: usize) -> usize {
    let mut compared = 0;
    let upto = starts.partition_point(|&s| {
        compared += 1;
        s <= start
    });
    work::lookup(compared);
    upto
}

/// A segment tree over tags in start order that holds the greatest end of each node, so a
/// query visits only the tags that contain a span, plus the path to each.
#[derive(Debug, Default, Clone)]
struct Stab {
    /// Indexes into the tags, in start order.
    ids: Vec<usize>,
    starts: Vec<usize>,
    /// Leaves from `leaves`, then the nodes above, as in a heap.
    tree: Vec<usize>,
    leaves: usize,
}

impl Stab {
    fn build(tags: &[Tag], ids: Vec<usize>) -> Self {
        work::build(ids.len());
        let leaves = ids.len().next_power_of_two();
        let mut tree = vec![0; 2 * leaves];
        for (j, &i) in ids.iter().enumerate() {
            tree[leaves + j] = tags[i].span.end;
        }
        for n in (1..leaves).rev() {
            tree[n] = tree[2 * n].max(tree[2 * n + 1]);
        }
        let starts = ids.iter().map(|&i| tags[i].span.start).collect();
        Self {
            ids,
            starts,
            tree,
            leaves,
        }
    }

    /// Call `f` with the index of each tag that contains `start..end`, until `f` says false.
    fn containing(&self, start: usize, end: usize, f: &mut impl FnMut(usize) -> bool) {
        let upto = starts_up_to(&self.starts, start);
        if upto > 0 {
            self.visit(1, 0, self.leaves, upto, end, f);
        }
    }

    fn visit(
        &self,
        node: usize,
        lo: usize,
        hi: usize,
        upto: usize,
        end: usize,
        f: &mut impl FnMut(usize) -> bool,
    ) -> bool {
        if lo >= upto || self.tree[node] < end {
            return true;
        }
        work::lookup(1);
        if hi - lo == 1 {
            work::group_visit(1);
            return f(self.ids[lo]);
        }
        let mid = lo + (hi - lo) / 2;
        self.visit(2 * node, lo, mid, upto, end, f)
            && self.visit(2 * node + 1, mid, hi, upto, end, f)
    }
}

impl TagIndex {
    /// Index `tags`: sorted by span, with duplicates removed. Equal tags are not told apart.
    #[must_use]
    pub fn from_tags(mut tags: Vec<Tag>) -> Self {
        normalize_tags(&mut tags);
        Self::from_pieces(tags.into_iter().enumerate().map(|(i, t)| (t, i)).collect())
    }

    /// Index tags that may be pieces of one tag: pieces with the same group number belong
    /// together. A tag on text that reads in another order than the source, such as a wrapped
    /// table cell, is split into the ranges of its own text, and a match that spans several
    /// of them is covered by the tag as a whole ([`Self::kinds_covering`]).
    #[must_use]
    pub fn from_pieces(mut pieces: Vec<(Tag, usize)>) -> Self {
        pieces.sort_by(|(a, ga), (b, gb)| {
            (a.span.start, a.span.end, &a.kind, ga).cmp(&(b.span.start, b.span.end, &b.kind, gb))
        });
        // Equal pieces of one group are one piece. Pieces of different groups stay, so every
        // group keeps all its members.
        pieces.dedup_by(|(a, ga), (b, gb)| a.kind == b.kind && a.span == b.span && ga == gb);
        let (tags, groups): (Vec<Tag>, Vec<usize>) = pieces.into_iter().unzip();
        let mut by_group: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, &g) in groups.iter().enumerate() {
            by_group.entry(g).or_default().push(i);
        }
        // A group with the same pieces, kinds included, as an earlier group answers every
        // lookup the same way, so only the first of them goes into the stabbing structures.
        // Many taggers or matches that tag one cell then cost a lookup one visit, not one each.
        let mut seen: HashSet<Vec<(&str, usize, usize)>> = HashSet::new();
        let mut repeated: HashSet<usize> = HashSet::new();
        let mut multi_groups: Vec<(usize, Vec<usize>)> =
            by_group.into_iter().filter(|(_, m)| m.len() > 1).collect();
        multi_groups.sort_unstable_by_key(|(g, _)| *g);
        for (g, m) in &multi_groups {
            // Every piece counts with its own kind, since a query can start in any piece.
            let key = m
                .iter()
                .filter_map(|&i| tags.get(i))
                .map(|t| (t.kind.as_str(), t.span.start, t.span.end))
                .collect();
            if !seen.insert(key) {
                repeated.insert(*g);
            }
        }
        let all = Spatial::build(tags.iter());
        let rank_of: HashMap<&str, usize> = all
            .kinds
            .iter()
            .enumerate()
            .map(|(r, k)| (k.as_str(), r))
            .collect();
        let ranks: Vec<usize> = tags.iter().map(|t| rank_of[t.kind.as_str()]).collect();
        // Groups of one kind with the same pieces cover the same ranges, so the first of them
        // answers for the rest in the merged structure, whatever their kinds.
        let mut layouts: HashMap<Vec<(usize, usize)>, usize> = HashMap::new();
        let mut shared: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut folded_into: HashMap<usize, usize> = HashMap::new();
        for (g, m) in &multi_groups {
            let Some(&first) = m.first() else {
                continue;
            };
            let one_kind = m.iter().all(|&i| tags[i].kind == tags[first].kind);
            if repeated.contains(g) || !one_kind {
                continue;
            }
            let layout = m
                .iter()
                .map(|&i| (tags[i].span.start, tags[i].span.end))
                .collect();
            match layouts.entry(layout) {
                std::collections::hash_map::Entry::Occupied(rep) => {
                    shared.entry(*rep.get()).or_default().push(ranks[first]);
                    folded_into.insert(*g, *rep.get());
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(*g);
                }
            }
        }
        let members: HashMap<usize, Pieces> = multi_groups
            .into_iter()
            .map(|(g, m)| (g, Pieces::build(&tags, &m)))
            .collect();
        // A lookup takes the answer of the group that answers for a folded group as its own.
        debug_assert!(folds_share_pieces(&members, &folded_into));
        // Numbered as in `all`, so a lookup can take a kind's rank from either.
        let single = (!members.is_empty()).then(|| {
            Spatial::build_in(
                tags.iter()
                    .enumerate()
                    .filter(|(i, _)| !members.contains_key(&groups[*i]))
                    .map(|(_, t)| t)
                    .collect(),
                all.kinds.clone(),
            )
        });
        let multi_ids: Vec<usize> = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                members.contains_key(g) && !repeated.contains(g) && !folded_into.contains_key(g)
            })
            .map(|(i, _)| i)
            .collect();
        let multi = if multi_ids.is_empty() {
            Stab::default()
        } else {
            Stab::build(&tags, multi_ids)
        };
        Self {
            tags,
            groups,
            members,
            repeated,
            all,
            single,
            multi,
            shared,
            ranks,
            folded_into,
            by_kind: OnceLock::new(),
            budget: Budget::default(),
        }
    }

    /// The per-kind structures, built once for all lookups that name kinds.
    fn per_kind(&self) -> &HashMap<String, PerKind> {
        self.by_kind.get_or_init(|| {
            // Each tag with its index and group, kept by kind in span order.
            let mut by_kind: HashMap<&str, Vec<(usize, &Tag, usize)>> = HashMap::new();
            for (i, (t, &g)) in self.tags.iter().zip(&self.groups).enumerate() {
                by_kind.entry(t.kind.as_str()).or_default().push((i, t, g));
            }
            by_kind
                .into_iter()
                .map(|(kind, items)| {
                    let all = Spatial::build(items.iter().map(|&(_, t, _)| t));
                    let multi_ids: Vec<usize> = items
                        .iter()
                        .filter(|(_, _, g)| {
                            self.members.contains_key(g) && !self.repeated.contains(g)
                        })
                        .map(|&(i, _, _)| i)
                        .collect();
                    let (single, multi) = if multi_ids.is_empty() {
                        (None, Stab::default())
                    } else {
                        let single = Spatial::build(
                            items
                                .iter()
                                .filter(|(_, _, g)| !self.members.contains_key(g))
                                .map(|&(_, t, _)| t),
                        );
                        (Some(single), Stab::build(&self.tags, multi_ids))
                    };
                    (kind.to_string(), PerKind { all, single, multi })
                })
                .collect()
        })
    }

    /// Prepare the kinds a context gate names for lookups on this index. The work is done
    /// once, so that each lookup with the result costs the same however many kinds the gate
    /// names. Use the result only with this index.
    #[must_use]
    pub fn wanted<S: AsRef<str>>(&self, kinds: impl IntoIterator<Item = S>) -> WantedKinds {
        let mut names: Vec<String> = kinds.into_iter().map(|k| k.as_ref().to_owned()).collect();
        names.sort_unstable();
        names.dedup();
        work::lookup(names.len());
        // Both lists are sorted, so ranks and positions rise together.
        let present: Vec<(usize, usize)> = names
            .iter()
            .enumerate()
            .filter_map(|(p, n)| self.all.kinds.binary_search(n).ok().map(|r| (r, p)))
            .collect();
        let plan = if present.len() <= PER_KIND_LOOKUPS {
            Plan::PerKind(present.into_iter().map(|(_, p)| p).collect())
        } else {
            Plan::Merged(present.into_iter().collect())
        };
        let positions = names
            .iter()
            .enumerate()
            .map(|(p, n)| (n.clone(), p))
            .collect();
        WantedKinds {
            names,
            positions,
            plan,
            shared: RefCell::default(),
        }
    }

    /// The kinds of `wanted` that hold for `span`: [`Self::kinds_at`] restricted to them,
    /// sorted and unique. A gate of up to eight kinds in the document asks each of them, and
    /// then costs the same whatever other kinds the document has. A wider gate costs one
    /// [`Self::kinds_at`] and one probe of the gate for each kind found.
    #[must_use]
    pub fn kinds_at_in<'w>(&self, span: &Range<usize>, wanted: &'w WantedKinds) -> Vec<&'w str> {
        let found = match &wanted.plan {
            Plan::PerKind(present) => {
                let per = self.per_kind();
                present
                    .iter()
                    .copied()
                    .filter(|&p| {
                        work::lookup(1);
                        per.get(wanted.names[p].as_str()).is_some_and(|k| {
                            !k.all.ranks_containing(span.start, span.end).is_empty()
                        })
                    })
                    .collect()
            }
            Plan::Merged(by_rank) => self
                .all
                .ranks_containing(span.start, span.end)
                .into_iter()
                .filter_map(|r| {
                    work::lookup(1);
                    by_rank.get(&r).copied()
                })
                .collect(),
        };
        wanted.answer(found)
    }

    /// The kinds of `wanted` that [`Self::kinds_covering`] would answer, sorted and unique. A
    /// gate of up to eight kinds in the document asks each of them, and then costs the same
    /// whatever other kinds the document has. A wider gate walks the merged structures once
    /// and probes the gate for each kind found and each several-piece tag met. Against the
    /// cap of [`Self::with_lookup_budget`], each lookup charges one look for each group of
    /// several pieces it visits, and groups of one kind on the same pieces are one look.
    #[must_use]
    pub fn kinds_covering_in<'w>(
        &self,
        ranges: &[Range<usize>],
        wanted: &'w WantedKinds,
    ) -> Vec<&'w str> {
        if ranges.is_empty() || self.budget.exceeded() {
            return Vec::new();
        }
        let found = match &wanted.plan {
            Plan::PerKind(present) => self.covering_per_kind(ranges, present, wanted),
            Plan::Merged(by_rank) => self.covering_merged(ranges, by_rank, wanted),
        };
        if self.budget.exceeded() {
            return Vec::new();
        }
        wanted.answer(found)
    }

    /// The positions in `wanted` of the kinds at `present` that cover `ranges`, asking each
    /// kind's own structures.
    fn covering_per_kind(
        &self,
        ranges: &[Range<usize>],
        present: &[usize],
        wanted: &WantedKinds,
    ) -> Vec<usize> {
        let (first, from, to) = bounds(ranges);
        let per = self.per_kind();
        let mut out = Vec::new();
        // The lookup checks and charges a group once, for every kind that visits it or a group
        // it answers for: a folded group has the pieces of the group that answers for it, so
        // that group's answer is its answer too.
        let mut answers: HashMap<usize, bool> = HashMap::new();
        for &position in present {
            work::lookup(1);
            let Some(p) = per.get(wanted.names[position].as_str()) else {
                continue;
            };
            let single = p.single.as_ref().unwrap_or(&p.all);
            let mut hit = !single.ranks_containing(from, to).is_empty();
            if !hit && !p.multi.ids.is_empty() {
                p.multi.containing(first.start, first.end, &mut |i| {
                    let group = self.groups[i];
                    let answering = self.folded_into.get(&group).copied().unwrap_or(group);
                    hit = if let Some(&answer) = answers.get(&answering) {
                        answer
                    } else {
                        if !self.budget.charge() {
                            return false;
                        }
                        let answer = self.group_covers(answering, ranges);
                        answers.insert(answering, answer);
                        answer
                    };
                    !hit
                });
            }
            if hit {
                out.push(position);
            }
        }
        out
    }

    /// The positions in `wanted` of the kinds that cover `ranges`, from one walk of the merged
    /// structures. `by_rank` gives the position of each wanted kind by its rank.
    fn covering_merged(
        &self,
        ranges: &[Range<usize>],
        by_rank: &HashMap<usize, usize>,
        wanted: &WantedKinds,
    ) -> Vec<usize> {
        let (first, from, to) = bounds(ranges);
        let probe = |r: &usize| {
            work::lookup(1);
            by_rank.get(r).copied()
        };
        let single = self.single.as_ref().unwrap_or(&self.all);
        let mut out: Vec<usize> = single
            .ranks_containing(from, to)
            .iter()
            .filter_map(probe)
            .collect();
        if self.multi.ids.is_empty() {
            return out;
        }
        let mut memo = wanted.shared.borrow_mut();
        let mut charged = HashSet::new();
        self.multi.containing(first.start, first.end, &mut |i| {
            let group = self.groups[i];
            // Every group visited is one look, whatever its kinds.
            if !self.charge_group(group, &mut charged) {
                return false;
            }
            let own = probe(&self.ranks[i]);
            // The wanted kinds that this group answers for, worked out once for each gate.
            let others: &[usize] = match self.shared.get(&group) {
                None => &[],
                Some(kinds) => memo
                    .entry(group)
                    .or_insert_with(|| kinds.iter().filter_map(probe).collect()),
            };
            if own.is_none() && others.is_empty() {
                return true;
            }
            if self.group_covers(group, ranges) {
                out.extend(own);
                out.extend_from_slice(others);
            }
            true
        });
        out
    }

    /// Cap the looks that covering lookups ([`Self::kinds_covering`],
    /// [`Self::kinds_covering_in`]) make, over all their lookups on this index. A look is a
    /// visit to the pieces of a tag split over several ranges, and a lookup charges each
    /// group of pieces it visits once. Groups of one kind each that have the same pieces are
    /// one visit, whatever their kinds, so they are one look. Once the cap is
    /// passed, lookups answer nothing and [`Self::lookup_budget_exceeded`] is true, so a
    /// caller must discard what it built from them. A lookup that finds its answer among the
    /// tags of a single piece looks at no tag and costs nothing against the cap.
    #[must_use]
    pub fn with_lookup_budget(mut self, limit: usize) -> Self {
        self.budget = Budget {
            limit,
            spent: AtomicUsize::new(0),
        };
        self
    }

    /// Whether the cap from [`Self::with_lookup_budget`] was passed.
    #[must_use]
    pub fn lookup_budget_exceeded(&self) -> bool {
        self.budget.exceeded()
    }

    /// Charge one look for `group`, unless this lookup already charged it or the group whose
    /// visit answers for it: `charged` holds the groups it did. False once the cap is passed.
    fn charge_group(&self, group: usize, charged: &mut HashSet<usize>) -> bool {
        let answering = self.folded_into.get(&group).copied().unwrap_or(group);
        !charged.insert(answering) || self.budget.charge()
    }

    /// Whether one of the pieces of `group` contains each of `ranges`.
    fn group_covers(&self, group: usize, ranges: &[Range<usize>]) -> bool {
        work::group_check(1);
        self.members
            .get(&group)
            .is_some_and(|p| ranges.iter().all(|r| p.covers(r)))
    }

    /// Kinds of the tags that cover every one of `ranges`, sorted and unique. A tag covers a
    /// range when one of its pieces contains it, so ranges on different lines of one tag
    /// are covered by it. For one range this is [`Self::kinds_at`].
    #[must_use]
    pub fn kinds_covering(&self, ranges: &[Range<usize>]) -> Vec<&str> {
        let Some(first) = ranges.first() else {
            return Vec::new();
        };
        if self.budget.exceeded() {
            return Vec::new();
        }
        // A tag of one piece covers every range when it covers the least start to the
        // greatest end.
        let from = ranges.iter().map(|r| r.start).min().unwrap_or(first.start);
        let to = ranges.iter().map(|r| r.end).max().unwrap_or(first.end);
        let single = self.single.as_ref().unwrap_or(&self.all);
        let mut set: BTreeSet<&str> = single.kinds_containing(from, to).into_iter().collect();
        if !self.multi.ids.is_empty() {
            let mut charged = HashSet::new();
            self.multi.containing(first.start, first.end, &mut |i| {
                let group = self.groups[i];
                if !self.charge_group(group, &mut charged) {
                    return false;
                }
                let kind = self.tags[i].kind.as_str();
                let shared = self.shared.get(&group);
                if set.contains(kind) && shared.is_none() {
                    return true;
                }
                if self.group_covers(group, ranges) {
                    set.insert(kind);
                    set.extend(
                        shared
                            .into_iter()
                            .flatten()
                            .map(|&r| self.all.kinds[r].as_str()),
                    );
                }
                true
            });
        }
        if self.budget.exceeded() {
            return Vec::new();
        }
        set.into_iter().collect()
    }

    /// All tags in span order.
    #[must_use]
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    /// Kinds of the tags whose span contains `span`, sorted and unique.
    #[must_use]
    pub fn kinds_at(&self, span: &Range<usize>) -> Vec<&str> {
        self.all.kinds_containing(span.start, span.end)
    }

    /// Kinds present anywhere in the document, sorted and unique.
    #[must_use]
    pub fn kinds_seen(&self) -> Vec<&str> {
        let set: BTreeSet<&str> = self.tags.iter().map(|t| t.kind.as_str()).collect();
        set.into_iter().collect()
    }
}

/// How many wanted kinds a lookup asks one by one before it walks the merged structures
/// instead. Gates name a few kinds; a gate that names more costs at most this many per-kind
/// lookups or one merged walk, whatever its width.
const PER_KIND_LOOKUPS: usize = 8;

/// The first of `ranges`, which is not empty, and the least start and greatest end of them.
fn bounds(ranges: &[Range<usize>]) -> (&Range<usize>, usize, usize) {
    let first = &ranges[0];
    let from = ranges.iter().map(|r| r.start).min().unwrap_or(first.start);
    let to = ranges.iter().map(|r| r.end).max().unwrap_or(first.end);
    (first, from, to)
}

/// The context kinds a gate names, prepared once against one [`TagIndex`] by
/// [`TagIndex::wanted`], for [`TagIndex::kinds_at_in`] and [`TagIndex::kinds_covering_in`].
/// It remembers what it learns about the tags of the index it was prepared for, so use it
/// only with that index, on one thread.
#[derive(Debug)]
pub struct WantedKinds {
    /// The kinds, sorted and unique.
    names: Vec<String>,
    /// The position of each kind in `names`.
    positions: HashMap<String, usize>,
    plan: Plan,
    /// For a several-piece group that answers for groups of other kinds on the same pieces,
    /// the positions in `names` of those kinds, worked out the first time a lookup meets it.
    shared: RefCell<HashMap<usize, Vec<usize>>>,
}

/// How lookups for a [`WantedKinds`] read the index.
#[derive(Debug)]
enum Plan {
    /// Ask each kind's own structures: the positions in `names` of the kinds the document has.
    PerKind(Vec<usize>),
    /// Walk the merged structures once: the position in `names` of each wanted kind the
    /// document has, by its rank among the document's kinds.
    Merged(HashMap<usize, usize>),
}

impl WantedKinds {
    /// The position of `kind` among the kinds, sorted and unique, that the gate names, or
    /// `None` when it names no such kind. One step of work, whatever the gate's width.
    #[must_use]
    pub fn position(&self, kind: &str) -> Option<usize> {
        work::lookup(1);
        self.positions.get(kind).copied()
    }

    /// How many kinds the gate names.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the gate names no kind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The names at `positions`, sorted and unique.
    fn answer(&self, mut positions: Vec<usize>) -> Vec<&str> {
        positions.sort_unstable();
        positions.dedup();
        positions
            .into_iter()
            .map(|p| self.names[p].as_str())
            .collect()
    }
}

/// A rule's `contexts` field.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ContextGate {
    /// The rule runs only where one of these tags is present. `None` (absent) puts no
    /// restriction on the rule; `Some` of an empty list allows no text at all.
    pub only: Option<Vec<String>>,
    /// The rule is silent where any of these tags is present.
    pub skip: Vec<String>,
}

impl ContextGate {
    /// Whether a rule with this gate may report on text that carries `kinds`.
    #[must_use]
    pub fn allows(&self, kinds: &[&str]) -> bool {
        if self.skip.iter().any(|s| kinds.contains(&s.as_str())) {
            return false;
        }
        self.only
            .as_ref()
            .is_none_or(|only| only.iter().any(|o| kinds.contains(&o.as_str())))
    }
}
