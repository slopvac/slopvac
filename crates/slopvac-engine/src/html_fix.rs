//! Fixes in a standalone HTML file.
//!
//! A fix may edit only the source characters of prose text (see [`HtmlView`]), outside the
//! addresses in the decoded text. The engine writes its replacement with `&`, `<` and `>` as
//! character references, so a replacement that holds one is refused in text that HTML shows
//! as written. Then the text the fix makes is parsed again, and the fix stands only when
//! [`HtmlView::keeps_markup`] holds: only the content of text nodes changed.
//!
//! One policy decides for the lint run and for `--fix`. [`HtmlFixes::each_alone`] keeps the
//! fixes that are safe one at a time, so every report format and the language server offer
//! only those, and [`HtmlFixes::together`] keeps the fixes that are safe as one change, for
//! the fix run.
//!
//! # Cost
//!
//! A check parses the whole file, so checking each fix alone costs a parse per fix.
//! [`HtmlFixes::each_alone`] checks fixes in groups instead and splits a group that fails. Two
//! edits change each other's result only where the text between them is short enough to
//! form one tag, comment or character reference, or where together they leave a text node
//! with no text but white space, which moves it in a table. So a group holds no two edits
//! closer than [`NEAR`] bytes, and a fix that leaves its text run with only white space is
//! checked alone. A group that keeps the markup then keeps it for each of its fixes alone.
//! A group that fails is split in halves, and each half is checked on its own, never with
//! fixes another check accepted. Only [`HtmlFixes::together`], for the fix run, checks fixes
//! on top of the ones it accepted.
//!
//! The checks of one file parse at most [`REPARSES`] times its size, with a floor of
//! [`MIN_BUDGET`] bytes. A fix that is not verified when the budget runs out is withheld.

use std::cell::Cell;
use std::ops::Range;

use slopvac_model::Fix;
use slopvac_parse::{HtmlView, ParseError, TextPiece};

use crate::protect::{addresses, runs};

/// Edits closer than this, in bytes, are checked in different groups. The longest character
/// reference name is 32 bytes, and a tag or comment opener is at most 4.
const NEAR: usize = 64;

/// How many times over the checks of one file may parse its text.
const REPARSES: usize = 16;

/// The parse budget of a small file, in bytes.
const MIN_BUDGET: usize = 1024 * 1024;

/// What a fix may change in one standalone HTML file.
pub(crate) struct HtmlFixes<'a> {
    source: &'a str,
    view: HtmlView,
    /// The addresses in the decoded text, as source ranges, sorted and merged.
    addresses: Vec<Range<usize>>,
    /// Bytes the checks may still parse.
    budget: Cell<usize>,
}

impl<'a> HtmlFixes<'a> {
    /// The fix policy of the standalone HTML file `source`.
    ///
    /// # Errors
    /// As [`HtmlView::new`]: the file is too large or needs more work than the parse allows.
    pub(crate) fn new(source: &'a str) -> Result<Self, ParseError> {
        let view = HtmlView::new(source)?;
        let addresses = address_ranges(source, view.pieces());
        Ok(Self {
            source,
            view,
            addresses,
            budget: Cell::new(REPARSES.saturating_mul(source.len()).max(MIN_BUDGET)),
        })
    }

    /// Whether each edit of `fix` lies in prose text outside an address, and writes no
    /// character reference where HTML would show it as written.
    pub(crate) fn allows(&self, fix: &Fix) -> bool {
        fix.edits().iter().all(|edit| {
            let range = edit.span.start()..edit.span.end();
            self.view.allows(&range)
                && !overlaps(&self.addresses, &range)
                && !(edit.text.contains(['&', '<', '>']) && self.view.shows_as_written(&range))
        })
    }

    /// Which of `fixes` are safe one at a time: each passes [`HtmlFixes::allows`] and keeps
    /// the markup alone. The fixes may overlap. See the module documentation for the groups.
    pub(crate) fn each_alone(&self, fixes: &[&Fix]) -> Vec<bool> {
        let mut kept: Vec<bool> = fixes.iter().map(|fix| self.allows(fix)).collect();
        let mut order: Vec<usize> = (0..fixes.len()).filter(|&i| kept[i]).collect();
        order.sort_by_key(|&i| bounds(fixes[i]));
        let mut alone: Vec<Vec<usize>> = Vec::new();
        // Each group with the end of its last edit.
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for i in order {
            if self.drains(fixes[i]) {
                alone.push(vec![i]);
                continue;
            }
            let (start, end) = bounds(fixes[i]);
            match groups
                .iter_mut()
                .find(|(last, _)| start >= last.saturating_add(NEAR))
            {
                Some((last, members)) => {
                    *last = end;
                    members.push(i);
                }
                None => groups.push((end, vec![i])),
            }
        }
        for members in groups.into_iter().map(|(_, m)| m).chain(alone) {
            let group: Vec<&Fix> = members.iter().map(|&i| fixes[i]).collect();
            for (&i, keep) in members.iter().zip(self.each_in(&group)) {
                kept[i] = keep;
            }
        }
        kept
    }

    /// Which of `fixes`, one check group, are safe alone. The group is checked as one, and a
    /// group that fails is split in halves that are each checked on their own.
    fn each_in(&self, fixes: &[&Fix]) -> Vec<bool> {
        let mut kept = vec![false; fixes.len()];
        let mut pending = Vec::new();
        pending.push(0..fixes.len());
        while let Some(run) = pending.pop() {
            if run.is_empty() {
                continue;
            }
            match self.keeps(&fixes[run.clone()]) {
                Some(true) => kept[run].fill(true),
                Some(false) if run.len() > 1 => {
                    let mid = run.start + run.len() / 2;
                    pending.push(mid..run.end);
                    pending.push(run.start..mid);
                }
                // A single fix that fails, or a check past the budget, is withheld.
                Some(false) | None => {}
            }
        }
        kept
    }

    /// Which of `fixes`, which do not overlap, are safe as one change. The fixes are taken in
    /// order: a run of them joins the accepted ones when all of them still keep the markup,
    /// and a run that fails is split in half until a single fix fails.
    pub(crate) fn together(&self, fixes: &[&Fix]) -> Vec<bool> {
        let mut kept = vec![false; fixes.len()];
        let mut taken: Vec<&Fix> = Vec::new();
        let mut pending = Vec::new();
        pending.push(0..fixes.len());
        while let Some(run) = pending.pop() {
            if run.is_empty() {
                continue;
            }
            let mut trial = taken.clone();
            trial.extend_from_slice(&fixes[run.clone()]);
            match self.keeps(&trial) {
                Some(true) => {
                    taken = trial;
                    kept[run].fill(true);
                }
                Some(false) if run.len() > 1 => {
                    let mid = run.start + run.len() / 2;
                    pending.push(mid..run.end);
                    pending.push(run.start..mid);
                }
                Some(false) | None => {}
            }
        }
        kept
    }

    /// Whether the text that `fixes` make together keeps the markup of the file, or `None`
    /// when parsing it would pass the budget.
    fn keeps(&self, fixes: &[&Fix]) -> Option<bool> {
        let mut edits: Vec<(Range<usize>, &str)> = fixes
            .iter()
            .flat_map(|fix| fix.edits())
            .map(|e| (e.span.start()..e.span.end(), e.text.as_str()))
            .collect();
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        if edits.windows(2).any(|w| w[1].0.start < w[0].0.end) {
            return Some(false);
        }
        let mut made = String::with_capacity(self.source.len());
        let mut at = 0;
        for (range, text) in &edits {
            made.push_str(&self.source[at..range.start]);
            made.push_str(text);
            at = range.end;
        }
        made.push_str(&self.source[at..]);
        let left = self.budget.get().checked_sub(made.len())?;
        self.budget.set(left);
        Some(HtmlView::new(&made).is_ok_and(|after| self.view.keeps_markup(&after, &edits)))
    }

    /// Whether an edit of `fix` leaves the text run it is in with nothing but white space.
    fn drains(&self, fix: &Fix) -> bool {
        let editable = self.view.editable();
        fix.edits().iter().any(|edit| {
            let (start, end) = (edit.span.start(), edit.span.end());
            let at = editable.partition_point(|r| r.start <= start);
            let Some(run) = at.checked_sub(1).and_then(|i| editable.get(i)) else {
                return false;
            };
            let blank = |s: &str| s.chars().all(char::is_whitespace);
            blank(&edit.text)
                && blank(&self.source[run.start..start])
                && blank(&self.source[end.min(run.end)..run.end])
        })
    }
}

/// The first byte and the end of the edits of `fix`.
fn bounds(fix: &Fix) -> (usize, usize) {
    let start = fix.edits().iter().map(|e| e.span.start()).min();
    let end = fix.edits().iter().map(|e| e.span.end()).max();
    (start.unwrap_or(0), end.unwrap_or(0))
}

/// Whether `range` overlaps one of `sorted`, ranges in order that do not overlap. An empty
/// range inside one counts.
fn overlaps(sorted: &[Range<usize>], range: &Range<usize>) -> bool {
    let after = sorted.partition_point(|r| r.start < range.end.max(range.start + 1));
    after
        .checked_sub(1)
        .and_then(|i| sorted.get(i))
        .is_some_and(|r| range.start < r.end)
}

/// The addresses in the decoded text of `pieces`, as source ranges, sorted and merged.
///
/// Pieces that run on from each other are read as one text, with no separator between them,
/// so a URL whose last part sits in inline markup is one address. A character reference
/// counts as the character it stands for, and an address that starts or ends in one covers
/// all of it.
fn address_ranges(source: &str, pieces: &[TextPiece]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut chain: Vec<&TextPiece> = Vec::new();
    for piece in pieces {
        if !piece.joined {
            scan_chain(source, &chain, &mut found);
            chain.clear();
        }
        chain.push(piece);
    }
    scan_chain(source, &chain, &mut found);
    found.sort_unstable_by_key(|r: &Range<usize>| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(found.len());
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Add the addresses of one run of pieces to `found`.
fn scan_chain(source: &str, chain: &[&TextPiece], found: &mut Vec<Range<usize>>) {
    let mut text = String::new();
    // Where each piece starts in `text`.
    let mut starts = Vec::with_capacity(chain.len());
    for piece in chain {
        starts.push(text.len());
        text.push_str(
            piece
                .decoded
                .as_deref()
                .unwrap_or(&source[piece.src.clone()]),
        );
    }
    // The source position of `offset` in `text`, at the start or the end of a range.
    let place = |offset: usize, end: bool| -> usize {
        let at = if end {
            starts.partition_point(|&s| s < offset)
        } else {
            starts.partition_point(|&s| s <= offset)
        };
        let Some(i) = at.checked_sub(1) else {
            return chain.first().map_or(0, |p| p.src.start);
        };
        let piece = chain[i];
        match piece.decoded {
            Some(_) if end => piece.src.end,
            Some(_) => piece.src.start,
            None => (piece.src.start + offset - starts[i]).min(piece.src.end),
        }
    };
    for run in runs(&text) {
        for (from, to) in addresses(&text[run.clone()]) {
            let (start, end) = (place(run.start + from, false), place(run.start + to, true));
            if start < end {
                found.push(start..end);
            }
        }
    }
}
