//! A genre as a layer of the config stack.

use std::collections::BTreeMap;

use serde_json::Value;
use slopvac_config::tree::{LineIndex, Node};
use slopvac_config::{
    BUDGET_NONE, ConfigLayer, Setting, foreign_path_key, located_source, qualify_path,
};
use slopvac_context::{Budget, CategorySettings, GenreSpec, RuleLevel};
use slopvac_model::PackId;

/// The file name shown in provenance for a pack file: `plugin:<id>/<path>`.
pub(crate) fn display_path(pack: &PackId, file: &str) -> String {
    format!("plugin:{pack}/{file}")
}

fn key(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

/// A genre file's parsed form, its syntax tree and its text, which the key locations come from.
#[derive(Debug, Clone)]
pub(crate) struct GenreFile {
    pub(crate) spec: GenreSpec,
    text: String,
    root: Node,
}

impl GenreFile {
    pub(crate) const fn new(spec: GenreSpec, text: String, root: Node) -> Self {
        Self { spec, text, root }
    }

    /// The line and column of the deepest key on `path` that the file has: a path the file
    /// lacks (a short form such as `prose: error`) resolves to its longest prefix.
    pub(crate) fn locate(&self, path: &[&str]) -> (Option<usize>, Option<usize>) {
        let mut node = &self.root;
        let mut found = None;
        for part in path {
            let Some(entry) = node.entry(part) else {
                break;
            };
            found = Some(entry.key_span.start);
            node = &entry.node;
        }
        found.map_or((None, None), |offset| {
            let (line, column) = LineIndex::new(&self.text).line_col(offset);
            (Some(line), Some(column))
        })
    }
}

/// The settings a genre sets itself: its profile, category dials and rule levels, each with the
/// line and column of its key. A bare category or rule key takes the pack id as a prefix. A key
/// that names another pack is left out, and so is the profile of a plugin's genre, a global
/// setting that sets the core gates and budgets: a pack's genre sets only its own pack's keys
/// (threat-model.md, X6). [`foreign_keys`] lists the ones left out.
pub(crate) fn settings(pack: &PackId, file: &str, genre: &GenreFile) -> Vec<Setting> {
    let mut out = qualified_settings(pack, file, genre);
    out.retain(|s| ignored_key(pack, &s.path).is_none());
    // Keys are qualified here, so a bare old id is the pack's own key and stays one; the
    // qualified old id resolves like a config key does.
    slopvac_config::rename_rules(&mut out, true);
    out
}

/// The keys of the genre that [`settings`] leaves out, in file order: a key that names a pack
/// other than `pack`, and `profile` in a plugin's genre.
pub(crate) fn foreign_keys(pack: &PackId, genre: &GenreFile) -> Vec<String> {
    qualified_settings(pack, "", genre)
        .iter()
        .filter_map(|s| ignored_key(pack, &s.path))
        .collect()
}

/// A copy of `spec` that carries only the rule levels its plugin may set. The engine reads a
/// genre's rule levels from the compiled genre, so the levels it gives a document of the genre
/// are the ones the genre may set (threat-model.md, X6).
pub(crate) fn owned_spec(pack: &PackId, spec: &GenreSpec) -> GenreSpec {
    let mut owned = spec.clone();
    owned.rules = owned_rules(pack, &spec.rules);
    owned
}

/// The rule levels of a genre that `pack` supplies, each key qualified to its pack, without the
/// keys that [`settings`] leaves out.
fn owned_rules(pack: &PackId, rules: &BTreeMap<String, RuleLevel>) -> BTreeMap<String, RuleLevel> {
    rules
        .iter()
        .filter_map(|(rule, level)| {
            let mut path = key(&["rules", rule]);
            qualify_path(&mut path, pack.as_str());
            if ignored_key(pack, &path).is_some() {
                return None;
            }
            path.pop().map(|key| (key, *level))
        })
        .collect()
}

/// The key at `path`, of a genre that `pack` supplies, when the genre may not set it.
fn ignored_key(pack: &PackId, path: &[String]) -> Option<String> {
    if let Some(key) = foreign_path_key(path, pack.as_str()) {
        return Some(key.to_owned());
    }
    (pack.as_str() != slopvac_model::RESERVED_ID && path.first().is_some_and(|h| h == "profile"))
        .then(|| "profile".to_owned())
}

/// Every setting of the genre, its bare keys qualified to `pack`.
fn qualified_settings(pack: &PackId, file: &str, genre: &GenreFile) -> Vec<Setting> {
    let spec = &genre.spec;
    let mut out = Vec::new();
    let mut push = |path: Vec<String>, value: Value, written: &[&str]| {
        let (line, column) = genre.locate(written);
        out.push(Setting {
            path,
            value,
            source: located_source(
                ConfigLayer::Genre,
                Some(display_path(pack, file)),
                line.unwrap_or(0),
                column.unwrap_or(0),
            ),
            renamed: None,
        });
    };
    if let Some(profile) = spec.profile {
        push(
            key(&["profile", "name"]),
            Value::from(profile.as_str()),
            &["profile"],
        );
    }
    for (category, dials) in &spec.categories {
        let at = |dial: &str| key(&["categories", category, dial]);
        let written = |dial: &'static str| ["categories", category.as_str(), dial];
        match dials {
            CategorySettings::Level(l) => {
                push(
                    at("severity"),
                    Value::from(l.as_str()),
                    &written("severity"),
                );
            }
            CategorySettings::Table(t) => {
                if let Some(l) = t.severity {
                    push(
                        at("severity"),
                        Value::from(l.as_str()),
                        &written("severity"),
                    );
                }
                if let Some(l) = t.minimum_severity {
                    push(
                        at("minimum_severity"),
                        Value::from(l.as_str()),
                        &written("minimum_severity"),
                    );
                }
                match t.max_per_100_words {
                    Some(Budget::Limit(n)) => push(
                        at("max_per_100_words"),
                        Value::from(n),
                        &written("max_per_100_words"),
                    ),
                    Some(Budget::None(_)) => push(
                        at("max_per_100_words"),
                        Value::from(BUDGET_NONE),
                        &written("max_per_100_words"),
                    ),
                    None => {}
                }
                if let Some(w) = t.weight {
                    push(at("weight"), Value::from(w), &written("weight"));
                }
            }
        }
    }
    for (rule, l) in &spec.rules {
        push(
            key(&["rules", rule]),
            Value::from(l.as_str()),
            &["rules", rule.as_str()],
        );
    }
    // A bare category or rule key names the one of the pack that supplies the genre.
    for setting in &mut out {
        setting.qualify_to(pack.as_str());
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::*;
    use slopvac_config::tree::parse_yaml;
    use slopvac_context::parse_genres;

    /// The `none` budget leaves the layer as the value the genre reader accepts back.
    #[test]
    fn a_none_budget_resolves_to_the_value_the_genre_reader_accepts() {
        let text = "- {schema_version: 3, id: g, categories: {c: {max_per_100_words: none}}}\n";
        let spec = parse_genres(text).unwrap().remove(0);
        let file = GenreFile::new(spec, text.to_owned(), parse_yaml(text).unwrap());
        let pack = PackId::new("acme").unwrap();
        let settings = qualified_settings(&pack, "genres/g.yaml", &file);
        let budget = settings
            .iter()
            .find(|s| s.path.last().is_some_and(|k| k == "max_per_100_words"))
            .unwrap();
        assert_eq!(budget.value, Value::from(BUDGET_NONE));
        assert!(matches!(
            serde_json::from_value::<Budget>(budget.value.clone()),
            Ok(Budget::None(_))
        ));
    }

    /// A genre of the core pack that names the old spelling rule id reads as the new id.
    #[test]
    fn a_core_genre_with_the_qualified_old_rule_id_resolves_to_the_new_id() {
        let text = "- {schema_version: 3, id: g, rules: {\"core:ste-words.spelling\": off}}\n";
        let spec = parse_genres(text).unwrap().remove(0);
        let file = GenreFile::new(spec, text.to_owned(), parse_yaml(text).unwrap());
        let found = settings(&PackId::new("core").unwrap(), "genres/g.yaml", &file);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, ["rules", "core:spelling.locale-variant"]);
        assert_eq!(
            found[0].renamed.as_ref().map(|r| r.from.as_str()),
            Some("core:ste-words.spelling")
        );
    }

    /// A plugin's bare key stays that plugin's own key, whatever its spelling.
    #[test]
    fn a_plugin_genre_keeps_its_own_bare_key_with_the_old_spelling() {
        let text = "- {schema_version: 3, id: g, rules: {\"ste-words.spelling\": off}}\n";
        let spec = parse_genres(text).unwrap().remove(0);
        let file = GenreFile::new(spec, text.to_owned(), parse_yaml(text).unwrap());
        let found = settings(&PackId::new("acme").unwrap(), "genres/g.yaml", &file);
        assert_eq!(found[0].path, ["rules", "acme:ste-words.spelling"]);
        assert!(found[0].renamed.is_none());
    }
}
