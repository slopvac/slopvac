//! Turn a validated tree into the leaf settings a layer contributes.

use slopvac_model::ConfigLayer;

use slopvac_model::renamed_rule;

use crate::source::{Renamed, Setting, located_source};
use crate::tree::{LineIndex, Node, Value};

/// Where the settings of one document live.
#[derive(Debug, Clone, Copy)]
pub struct Origin<'a> {
    /// The layer the settings belong to.
    pub layer: ConfigLayer,
    /// Path shown in provenance, relative to the project root.
    pub file: &'a str,
    /// The full text the tree's spans index into.
    pub text: &'a str,
}

/// Flatten the table `node`, leaving out the top-level keys named in `skip`.
///
/// Scalars and lists are leaves; a list replaces the lower list as a whole. A bare
/// `profile` and a bare category level expand to the table form, so both forms merge
/// field by field.
#[must_use]
pub fn flatten(node: &Node, origin: Origin<'_>, skip: &[&str]) -> Vec<Setting> {
    flatten_with(node, origin, skip, &LineIndex::new(origin.text))
}

/// [`flatten`] with a line index of `origin.text` that the caller built, so many trees of one
/// document share one index.
#[must_use]
pub fn flatten_with(
    node: &Node,
    origin: Origin<'_>,
    skip: &[&str],
    lines: &LineIndex<'_>,
) -> Vec<Setting> {
    let mut out = Vec::new();
    walk(node, &mut Vec::new(), skip, origin, lines, &mut out);
    rename_rules(&mut out, origin.layer);
    out
}

/// Move each `rules` key that is a renamed id (`slopvac_model::RENAMED_RULES`) to the id it
/// became, and note the old key on the setting. When the same table also sets the new id, in
/// either spelling, the new id wins and the old entry keeps its key, so no rule reads it.
///
/// A bare key in a style or genre layer is left alone: there it names a rule of the plugin that
/// supplies the layer.
fn rename_rules(settings: &mut [Setting], layer: ConfigLayer) {
    let set_new: Vec<(String, Vec<String>)> = settings
        .iter()
        .filter_map(|s| match s.path.as_slice() {
            [head, key, rest @ ..] if head == "rules" => Some((key.clone(), rest.to_vec())),
            _ => None,
        })
        .collect();
    for setting in settings {
        let found = match setting.path.as_slice() {
            [head, key, rest @ ..] if head == "rules" => {
                let bare_in_plugin =
                    !key.contains(':') && matches!(layer, ConfigLayer::Style | ConfigLayer::Genre);
                renamed_rule(key)
                    .filter(|_| !bare_in_plugin)
                    .map(|new| (key.clone(), new, rest.to_vec()))
            }
            _ => None,
        };
        let Some((from, new, tail)) = found else {
            continue;
        };
        let bare_new = new.strip_prefix("core:").unwrap_or(new);
        let shadowed = set_new
            .iter()
            .any(|(other, rest)| (other == new || other == bare_new) && *rest == tail);
        if !shadowed {
            new.clone_into(&mut setting.path[1]);
        }
        setting.renamed = Some(Renamed {
            from,
            applied: !shadowed,
        });
    }
}

fn walk(
    node: &Node,
    path: &mut Vec<String>,
    skip: &[&str],
    origin: Origin<'_>,
    lines: &LineIndex<'_>,
    out: &mut Vec<Setting>,
) {
    let Value::Table(entries) = &node.value else {
        return;
    };
    let data_keys = matches!(path.as_slice(), [only] if only == "rules" || only == "categories");
    for e in entries {
        if path.is_empty() && skip.contains(&e.key.as_str()) {
            continue;
        }
        if !data_keys && e.key.starts_with("x-") {
            continue;
        }
        path.push(e.key.clone());
        let (line, column) = lines.line_col(e.key_span.start);
        let source = located_source(origin.layer, Some(origin.file.to_owned()), line, column);
        let bare_profile = path.as_slice() == ["profile"];
        let bare_category = matches!(path.as_slice(), [c, _] if c == "categories");
        match &e.node.value {
            Value::Table(_) => walk(&e.node, path, skip, origin, lines, out),
            _ if bare_profile || bare_category => {
                let mut full = path.clone();
                full.push(if bare_profile { "name" } else { "severity" }.to_owned());
                out.push(Setting {
                    path: full,
                    value: e.node.to_json(),
                    source,
                    renamed: None,
                });
            }
            _ => out.push(Setting {
                path: path.clone(),
                value: e.node.to_json(),
                source,
                renamed: None,
            }),
        }
        path.pop();
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use super::*;
    use crate::tree::parse_toml;
    use serde_json::json;

    fn settings(text: &str) -> Vec<Setting> {
        let root = parse_toml(text).unwrap();
        flatten(
            &root,
            Origin {
                layer: ConfigLayer::Project,
                file: "slopvac.toml",
                text,
            },
            &["schema_version", "overrides", "genres", "extends"],
        )
    }

    /// Many keys on one line cost one lookup each, and a lookup reads at most one byte of the
    /// text: the provenance of a key never rescans the line before it. 2 000 keys on one line
    /// make 2 001 lookups (the keys and `t`). A lookup that rescanned the line prefix would
    /// read about 2 000 x 15 000 bytes.
    #[test]
    fn many_keys_on_one_line_read_the_text_once_per_key() {
        const KEYS: usize = 2_000;
        let pairs: Vec<String> = (0..KEYS).map(|i| format!("k{i} = {i}")).collect();
        let text = format!("t = {{ {} }}\n", pairs.join(", "));
        crate::tree::TEXT_BYTES_READ.with(|n| n.set(0));
        let s = settings(&text);
        let read = crate::tree::TEXT_BYTES_READ.with(std::cell::Cell::get);
        assert_eq!(s.len(), KEYS);
        assert!(
            read <= KEYS + 1,
            "{read} bytes read for {} lookups",
            KEYS + 1
        );
        // The last key sits at its byte offset on line 1: the text is ASCII.
        let last = format!("k{}", KEYS - 1);
        let column = text.find(&format!("{last} =")).unwrap() + 1;
        assert_eq!(
            find(&s, &["t", &last]).source.column,
            NonZeroUsize::new(column)
        );
    }

    fn find<'a>(s: &'a [Setting], path: &[&str]) -> &'a Setting {
        s.iter()
            .find(|x| x.path == path)
            .unwrap_or_else(|| panic!("no setting at {path:?}"))
    }

    #[test]
    fn bare_forms_expand_to_the_table_form() {
        let s = settings(
            "profile = \"strict\"\n[categories]\nprose = \"warning\"\n[categories.ste]\nweight = 0.5\n",
        );
        assert_eq!(find(&s, &["profile", "name"]).value, json!("strict"));
        assert_eq!(
            find(&s, &["categories", "prose", "severity"]).value,
            json!("warning")
        );
        assert_eq!(find(&s, &["categories", "ste", "weight"]).value, json!(0.5));
    }

    #[test]
    fn lists_are_leaves_and_skipped_keys_vanish() {
        let s = settings("schema_version = 3\nextends = [\"a.toml\"]\nexclude = [\"a\", \"b\"]\n");
        assert_eq!(s.len(), 1);
        assert_eq!(find(&s, &["exclude"]).value, json!(["a", "b"]));
    }

    #[test]
    fn x_keys_are_ignored_except_as_rule_names() {
        let s =
            settings("x-owner = \"me\"\n[rules]\n\"x-rule\" = \"off\"\n[thresholds]\nx-note = 1\n");
        assert_eq!(s.len(), 1);
        assert_eq!(find(&s, &["rules", "x-rule"]).value, json!("off"));
    }

    #[test]
    fn source_points_at_the_key() {
        let s = settings("locale = \"en-GB\"\n\n[thresholds]\nmax_errors = 2\n");
        let src = &find(&s, &["thresholds", "max_errors"]).source;
        assert_eq!(
            (src.line, src.column),
            (NonZeroUsize::new(4), NonZeroUsize::new(1))
        );
        assert_eq!(src.file.as_deref(), Some("slopvac.toml"));
    }
}
