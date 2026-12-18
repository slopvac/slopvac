use std::collections::{BTreeMap, HashSet};

use serde_json::Value as Json;
use slopvac_config::Resolved;
use slopvac_model::{Notice, NoticeLevel, NoticeMessage};

use crate::{Style, StyleError, StyleSource, messages};

/// A declared conflict between two active styles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The earlier style, which loses.
    pub loser: String,
    /// The later style, which wins.
    pub winner: String,
    /// The canonical identities of the loser and the winner, so one pair under different
    /// spellings compares equal.
    pub ids: (String, String),
    /// Keys where both set different values, as dotted paths such as `rules.core:list`.
    pub keys: Vec<String>,
}

impl Conflict {
    /// A one-line warning that names the winner.
    #[must_use]
    pub fn message(&self) -> String {
        messages::conflict_warning(&self.loser, &self.winner, &self.keys).to_string()
    }

    /// The `style-conflict` warning notice. It names both styles in its text; the plugin
    /// contract asks for the names only.
    #[must_use]
    pub fn notice(&self) -> Notice {
        #[expect(
            clippy::expect_used,
            reason = "the code is a registered kebab-case literal and a rendered template is never empty"
        )]
        let message =
            NoticeMessage::try_from_catalog(&messages::conflict(&self.loser, &self.winner))
                .expect("the registered notice is a valid notice message");
        Notice::from_catalog(NoticeLevel::Warning, message)
    }
}

/// The outcome of resolving a `styles` list.
#[derive(Debug, Clone, Default)]
pub struct Resolution {
    /// Styles in application order, `extends` first, each once.
    pub order: Vec<String>,
    /// The style layers merged by the config stack: the effective value of each key and the
    /// history of values, each with the preset and line that set it.
    pub resolved: Resolved,
    /// Declared conflicts between active styles.
    pub conflicts: Vec<Conflict>,
}

/// Resolve `names` against `source`. A declared conflict is never an error: both styles stay
/// active, the later one wins on differing keys, and the conflict is in
/// [`Resolution::conflicts`] for the caller to report.
///
/// # Errors
/// Missing or malformed styles and `extends` cycles.
pub fn resolve(names: &[String], source: &dyn StyleSource) -> Result<Resolution, StyleError> {
    let loaded = apply_order(names, source)?;
    Ok(Resolution {
        order: loaded.iter().map(|(n, _)| n.clone()).collect(),
        resolved: Resolved::from_layers(loaded.iter().map(|(_, s)| s.layer().to_vec())),
        conflicts: conflicts(&loaded, source),
    })
}

/// The declared conflicts among `applied`, styles in application order. A name in `conflicts`
/// and a listed name match when [`StyleSource::canonical`] gives them one identity, so `ste`
/// and `core:ste` are one style. A style listed twice takes precedence from its last listing.
#[must_use]
pub fn conflicts(applied: &[(String, Style)], source: &dyn StyleSource) -> Vec<Conflict> {
    let canon: Vec<String> = applied.iter().map(|(n, _)| source.canonical(n)).collect();
    let names = |style: &Style| -> Vec<String> {
        style
            .conflicts
            .iter()
            .map(|n| source.canonical(n))
            .collect()
    };
    let last = |i: usize| !canon[i + 1..].contains(&canon[i]);
    let mut found = Vec::new();
    for (i, (later, style)) in applied.iter().enumerate().filter(|&(i, _)| last(i)) {
        for (j, (earlier, other)) in applied[..i].iter().enumerate().filter(|&(j, _)| last(j)) {
            if names(style).contains(&canon[j]) || names(other).contains(&canon[i]) {
                found.push(Conflict {
                    loser: earlier.clone(),
                    winner: later.clone(),
                    ids: (canon[j].clone(), canon[i].clone()),
                    keys: differing_keys(other, style),
                });
            }
        }
    }
    found
}

/// The styles that `names` activate, in application order: each style after its `extends`,
/// each once.
///
/// # Errors
/// Missing or malformed styles and `extends` cycles.
pub fn apply_order(
    names: &[String],
    source: &dyn StyleSource,
) -> Result<Vec<(String, Style)>, StyleError> {
    // The one uncounted comparison; nothing else may call it.
    fn listing_matches(entry: &(StyleName, Style), name: &str) -> bool {
        entry.0.listing_text() == name
    }
    let mut state = Expansion::default();
    for name in names {
        if let Err(stop) = expand(name, source, &mut state) {
            return Err(state.into_error(stop, name));
        }
        // A style listed explicitly takes the position of its listing even if
        // an earlier style already pulled it in as an ancestor.
        let loaded = &mut state.out;
        if let Some(pos) = loaded.iter().position(|e| listing_matches(e, name))
            && pos + 1 != loaded.len()
        {
            let entry = loaded.remove(pos);
            loaded.push(entry);
        }
    }
    Ok(state
        .out
        .into_iter()
        .map(|(name, style)| (name.into_string(), style))
        .collect())
}

/// The state threaded through [`expand`].
#[derive(Default)]
struct Expansion {
    /// The styles expanded so far, in application order.
    out: Vec<(StyleName, Style)>,
    /// The names in `out`, for constant-time membership.
    done: HashSet<StyleName>,
    /// The chain of styles being expanded, for cycle detection.
    stack: Vec<StyleName>,
    /// The names in `stack`, for constant-time cycle checks.
    on_stack: HashSet<StyleName>,
    /// The styles whose expansion failed with a missing name; one entry per failed style.
    failed: HashSet<StyleName>,
    /// The first `NotFound`, the only copy of the missing name.
    first_missing: Option<StyleError>,
}

/// Why an expansion stopped.
enum Stop {
    /// A name is missing; the error is in [`Expansion::first_missing`].
    Missing,
    /// Any other error.
    Hard(StyleError),
}

impl Expansion {
    /// The error to return for `stop`. An ambiguity wins over a missing name; any other hard
    /// error loses to a missing name recorded before it.
    fn into_error(mut self, stop: Stop, name: &str) -> StyleError {
        match stop {
            Stop::Hard(err @ StyleError::Ambiguous { .. }) => err,
            Stop::Hard(err) => self.first_missing.take().unwrap_or(err),
            Stop::Missing => self
                .first_missing
                .take()
                .unwrap_or_else(|| StyleError::NotFound(name.to_owned())),
        }
    }
}

/// Expand `name` into `state.out`: its `extends` first, then itself, each name once.
///
/// - A parent that fails with `NotFound` is remembered (the first one only) and the loop goes on
///   over the remaining parents.
/// - A parent that fails with `Ambiguous` returns at once, so an ambiguity wins over an earlier
///   missing parent.
/// - A parent that fails with any other error (cycle, parse, invalid, too large, invalid name)
///   stops at once. If a `NotFound` was already recorded, the caller returns that instead;
///   otherwise it returns this error.
/// - Each name is expanded at most once: loaded styles are in `out`, and a style that failed with
///   a missing name is in `failed`, so a shared ancestor costs one visit and the work stays
///   linear in the number of styles. The missing name is stored once, not per failed style.
fn expand(name: &str, source: &dyn StyleSource, state: &mut Expansion) -> Result<(), Stop> {
    let key = StyleName::new(name);
    if state.on_stack.contains(&key) {
        let mut cycle: Vec<String> = state.stack.iter().map(|n| n.as_str().to_owned()).collect();
        cycle.push(key.into_string());
        return Err(Stop::Hard(StyleError::Cycle(cycle)));
    }
    if state.done.contains(&key) {
        return Ok(());
    }
    if state.failed.contains(&key) {
        return Err(Stop::Missing);
    }
    let result = expand_parents(key.clone(), source, state);
    if matches!(result, Err(Stop::Missing)) {
        state.failed.insert(key);
    }
    result
}

use name::StyleName;

/// The expansion's style-name type. The string is private to this module, so a name is compared
/// and read only through the counting methods below.
mod name {
    use std::hash::{Hash, Hasher};

    /// A style name as the expansion compares and hashes it. In a test build every comparison,
    /// hash and read of the string adds one to `MEMBERSHIP_WORK`, so a linear scan over `stack`
    /// or `out` shows up in the total the same way a set lookup does; a release build counts
    /// nothing. There is one meter. The one uncounted read is [`StyleName::listing_text`], which
    /// only the position scan in `apply_order` may call.
    #[derive(Clone, Debug)]
    pub(super) struct StyleName(String);

    impl StyleName {
        pub(super) fn new(name: &str) -> Self {
            Self(name.to_owned())
        }

        /// The name's text. Counts as one unit of membership work.
        pub(super) fn as_str(&self) -> &str {
            count(&MEMBERSHIP_WORK);
            &self.0
        }

        /// The name's text, consumed. Counts as one unit of membership work.
        pub(super) fn into_string(self) -> String {
            count(&MEMBERSHIP_WORK);
            self.0
        }

        /// The name's text, uncounted. Only `apply_order`'s `listing_matches` may call this:
        /// that scan is O(listed x styles) by design and is outside the membership bound.
        pub(super) fn listing_text(&self) -> &str {
            &self.0
        }
    }

    impl PartialEq for StyleName {
        fn eq(&self, other: &Self) -> bool {
            count(&MEMBERSHIP_WORK);
            self.0 == other.0
        }
    }

    impl Eq for StyleName {}

    impl Hash for StyleName {
        fn hash<H: Hasher>(&self, state: &mut H) {
            count(&MEMBERSHIP_WORK);
            self.0.hash(state);
        }
    }

    #[cfg(test)]
    thread_local! {
        pub(super) static MEMBERSHIP_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(test)]
    fn count(counter: &'static std::thread::LocalKey<std::cell::Cell<usize>>) {
        counter.with(|c| c.set(c.get() + 1));
    }

    #[cfg(not(test))]
    const MEMBERSHIP_WORK: () = ();
    #[cfg(not(test))]
    fn count<T>(_: &T) {}
}

#[cfg(test)]
use name::MEMBERSHIP_WORK;

fn expand_parents(
    key: StyleName,
    source: &dyn StyleSource,
    state: &mut Expansion,
) -> Result<(), Stop> {
    let style = match source.load(key.as_str()) {
        Ok(style) => style,
        Err(err @ StyleError::NotFound(_)) => {
            state.first_missing.get_or_insert(err);
            return Err(Stop::Missing);
        }
        Err(err) => return Err(Stop::Hard(err)),
    };
    state.stack.push(key.clone());
    state.on_stack.insert(key.clone());
    let mut missing = false;
    for parent in &style.extends {
        match expand(parent, source, state) {
            Ok(()) => {}
            Err(Stop::Missing) => missing = true,
            Err(hard) => {
                state.stack.pop();
                state.on_stack.remove(&key);
                return Err(hard);
            }
        }
    }
    state.stack.pop();
    state.on_stack.remove(&key);
    if missing {
        return Err(Stop::Missing);
    }
    state.done.insert(key.clone());
    state.out.push((key, style));
    Ok(())
}

fn differing_keys(a: &Style, b: &Style) -> Vec<String> {
    let last = |s: &Style| -> BTreeMap<Vec<String>, Json> {
        s.layer()
            .iter()
            .map(|x| (x.path.clone(), x.value.clone()))
            .collect()
    };
    let (va, vb) = (last(a), last(b));
    va.iter()
        .filter(|(path, value)| vb.get(*path).is_some_and(|other| !same(value, other)))
        .map(|(path, _)| path.join("."))
        .collect()
}

/// Equal values. Numbers compare by value, so `1` and `1.0` match; lists compare item by item.
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapSource;

    #[test]
    fn membership_work_is_linear_in_styles_plus_references() {
        const STYLES: usize = 200;
        const LISTED: usize = 31_000;
        // Each style extends every deeper one. Listing `s0` first walks a 200-deep chain; each
        // later parent is a reference to a style that is already expanded, checked while the
        // stack holds the styles above it and `out` the styles below. The listing then names
        // every style again, with `out` full.
        let mut source = MapSource::new();
        let mut references = LISTED + 1;
        for level in 0..STYLES {
            let parents: Vec<String> = (level + 1..STYLES).map(|n| format!("\"s{n}\"")).collect();
            references += parents.len();
            source = source.with(
                &format!("s{level}"),
                &format!("schema_version = 3\nextends = [{}]\n", parents.join(", ")),
            );
        }
        assert!(references >= 50_000, "{references}");
        let mut listed = vec!["s0".to_owned()];
        listed.extend((0..STYLES).cycle().take(LISTED).map(|n| format!("s{n}")));
        MEMBERSHIP_WORK.with(|c| c.set(0));
        let resolution = crate::resolve(&listed, &source).expect("resolves");
        assert_eq!(resolution.order.len(), STYLES);
        let work = MEMBERSHIP_WORK.with(std::cell::Cell::get);
        // `StyleName` counts every comparison, hash and read of its string, so a linear scan over `stack` or `out`
        // adds one per element and fails this bound (about 2.7 million for the scans).
        let bound = 4 * (STYLES + references);
        assert!(work <= bound, "membership work {work} exceeds {bound}");
    }

    #[test]
    fn only_the_listing_scan_reads_names_uncounted() {
        // One definition and one call, in `apply_order`'s `listing_matches`.
        let needle = concat!("listing_", "text(");
        let calls = include_str!("resolve.rs").matches(needle).count();
        assert_eq!(calls, 2, "an uncounted read was added outside apply_order");
    }
}
