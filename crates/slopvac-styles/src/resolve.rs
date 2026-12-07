use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value as Json;
use slopvac_config::Resolved;

use crate::{Style, StyleError, StyleSource, messages};

/// A declared conflict between two active styles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The earlier style, which loses.
    pub loser: String,
    /// The later style, which wins.
    pub winner: String,
    /// Keys where both set different values, as dotted paths such as `rules.core:list`.
    pub keys: Vec<String>,
}

impl Conflict {
    /// A one-line warning that names the winner.
    #[must_use]
    pub fn message(&self) -> String {
        messages::conflict_warning(&self.loser, &self.winner, &self.keys).to_string()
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

/// Resolve `names` against `source`. With `strict`, a declared conflict is an
/// error instead of a warning.
///
/// # Errors
/// Missing or malformed styles, `extends` cycles, and in strict mode conflicts.
pub fn resolve(
    names: &[String],
    source: &dyn StyleSource,
    strict: bool,
) -> Result<Resolution, StyleError> {
    let loaded = apply_order(names, source)?;

    let mut res = Resolution {
        order: loaded.iter().map(|(n, _)| n.clone()).collect(),
        resolved: Resolved::from_layers(loaded.iter().map(|(_, s)| s.layer().to_vec())),
        conflicts: Vec::new(),
    };
    for (i, (later, style)) in loaded.iter().enumerate() {
        for (earlier, other) in &loaded[..i] {
            if style.conflicts.contains(earlier) || other.conflicts.contains(later) {
                res.conflicts.push(Conflict {
                    loser: earlier.clone(),
                    winner: later.clone(),
                    keys: differing_keys(other, style),
                });
            }
        }
    }
    if strict && let Some(c) = res.conflicts.first() {
        return Err(StyleError::Conflict {
            loser: c.loser.clone(),
            winner: c.winner.clone(),
        });
    }
    Ok(res)
}

/// The styles that `names` activate, in application order: each style after its `extends`,
/// each once.
pub(crate) fn apply_order(
    names: &[String],
    source: &dyn StyleSource,
) -> Result<Vec<(String, Style)>, StyleError> {
    let mut state = Expansion::default();
    for name in names {
        if let Err(stop) = expand(name, source, &mut state) {
            return Err(state.into_error(stop, name));
        }
        // A style listed explicitly takes the position of its listing even if
        // an earlier style already pulled it in as an ancestor.
        let loaded = &mut state.out;
        if let Some(pos) = loaded.iter().position(|(n, _)| n == name)
            && pos + 1 != loaded.len()
        {
            let entry = loaded.remove(pos);
            loaded.push(entry);
        }
    }
    Ok(state.out)
}

/// The state threaded through [`expand`].
#[derive(Default)]
struct Expansion {
    /// The styles expanded so far, in application order.
    out: Vec<(String, Style)>,
    /// The chain of styles being expanded, for cycle detection.
    stack: Vec<String>,
    /// The styles whose expansion failed with a missing name; one entry per failed style.
    failed: BTreeSet<String>,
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
    if state.stack.iter().any(|s| s == name) {
        let mut cycle = state.stack.clone();
        cycle.push(name.to_owned());
        return Err(Stop::Hard(StyleError::Cycle(cycle)));
    }
    if state.out.iter().any(|(n, _)| n == name) {
        return Ok(());
    }
    if state.failed.contains(name) {
        return Err(Stop::Missing);
    }
    let result = expand_parents(name, source, state);
    if matches!(result, Err(Stop::Missing)) {
        state.failed.insert(name.to_owned());
    }
    result
}

fn expand_parents(name: &str, source: &dyn StyleSource, state: &mut Expansion) -> Result<(), Stop> {
    let style = match source.load(name) {
        Ok(style) => style,
        Err(err @ StyleError::NotFound(_)) => {
            state.first_missing.get_or_insert(err);
            return Err(Stop::Missing);
        }
        Err(err) => return Err(Stop::Hard(err)),
    };
    state.stack.push(name.to_owned());
    let mut missing = false;
    for parent in &style.extends {
        match expand(parent, source, state) {
            Ok(()) => {}
            Err(Stop::Missing) => missing = true,
            Err(hard) => {
                state.stack.pop();
                return Err(hard);
            }
        }
    }
    state.stack.pop();
    if missing {
        return Err(Stop::Missing);
    }
    state.out.push((name.to_owned(), style));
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
