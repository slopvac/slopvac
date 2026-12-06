use std::collections::BTreeMap;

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
    let mut loaded: Vec<(String, Style)> = Vec::new();
    let mut missing = BTreeMap::new();
    for name in names {
        expand(name, source, &mut Vec::new(), &mut loaded, &mut missing)?;
        // A style listed explicitly takes the position of its listing even if
        // an earlier style already pulled it in as an ancestor.
        if let Some(pos) = loaded.iter().position(|(n, _)| n == name)
            && pos + 1 != loaded.len()
        {
            let entry = loaded.remove(pos);
            loaded.push(entry);
        }
    }
    Ok(loaded)
}

/// Expand `name` into `out`: its `extends` first, then itself, each name once.
///
/// Only a `NotFound` parent lets the loop go on to the next parent. Any other error returns at
/// once, so an earlier cycle or load error is never replaced by a later one. An `Ambiguous`
/// parent beats a missing one, so a missing name listed first cannot hide it. `missing` maps
/// each name whose expansion failed with `NotFound` to the missing name, so a shared ancestor is
/// expanded once and the work stays linear in the number of styles.
fn expand(
    name: &str,
    source: &dyn StyleSource,
    stack: &mut Vec<String>,
    out: &mut Vec<(String, Style)>,
    missing: &mut BTreeMap<String, String>,
) -> Result<(), StyleError> {
    if stack.iter().any(|s| s == name) {
        let mut cycle = stack.clone();
        cycle.push(name.to_owned());
        return Err(StyleError::Cycle(cycle));
    }
    if out.iter().any(|(n, _)| n == name) {
        return Ok(());
    }
    if let Some(gone) = missing.get(name) {
        return Err(StyleError::NotFound(gone.clone()));
    }
    let result = expand_parents(name, source, stack, out, missing);
    if let Err(StyleError::NotFound(gone)) = &result {
        missing.insert(name.to_owned(), gone.clone());
    }
    result
}

fn expand_parents(
    name: &str,
    source: &dyn StyleSource,
    stack: &mut Vec<String>,
    out: &mut Vec<(String, Style)>,
    missing: &mut BTreeMap<String, String>,
) -> Result<(), StyleError> {
    let style = source.load(name)?;
    stack.push(name.to_owned());
    let mut first_missing = None;
    for parent in &style.extends {
        match expand(parent, source, stack, out, missing) {
            Ok(()) => {}
            Err(err @ StyleError::NotFound(_)) => {
                first_missing.get_or_insert(err);
            }
            Err(err) => {
                stack.pop();
                return Err(err);
            }
        }
    }
    stack.pop();
    if let Some(err) = first_missing {
        return Err(err);
    }
    out.push((name.to_owned(), style));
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
