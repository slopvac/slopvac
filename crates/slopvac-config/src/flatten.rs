//! Turn a validated tree into the leaf settings a layer contributes.

use slopvac_model::ConfigLayer;

use slopvac_model::{RENAMED_RULES, renamed_rule};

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
    rename_rules(
        &mut out,
        !matches!(origin.layer, ConfigLayer::Style | ConfigLayer::Genre),
    );
    out
}

/// Read the old rule ids (`slopvac_model::RENAMED_RULES`) in the rule keys of `settings`: the
/// `rules` and `rule_thresholds` keys, each map on its own.
///
/// One table can spell a rule several ways. The winner is the new id (qualified, then bare);
/// with no new id, the qualified old id beats the bare one. The winner, when it is an old id,
/// moves to the new id. Every other old spelling keeps its key, records the key that won in
/// [`Renamed::lost_to`], and sets nothing: the resolver skips it. `bare_old` is false where a
/// bare key names a rule of the plugin that ships the file, so a bare old id stays that key.
pub fn rename_rules(settings: &mut [Setting], bare_old: bool) {
    // Each rule key with the rule it spells, its rank (lower wins) and the map and the keys
    // after it.
    let mut spelled: Vec<(usize, &'static str, u8, Vec<String>)> = Vec::new();
    for (index, setting) in settings.iter().enumerate() {
        let [head, key, rest @ ..] = setting.path.as_slice() else {
            continue;
        };
        if !is_rule_map(head) {
            continue;
        }
        let new_id = RENAMED_RULES
            .iter()
            .map(|(_, new)| *new)
            .find(|new| key == new || *new == format!("core:{key}"));
        let found = match (new_id, renamed_rule(key)) {
            (Some(new), _) => Some((new, u8::from(!key.contains(':')))),
            (None, Some(new)) if key.contains(':') => Some((new, 2)),
            (None, Some(new)) if bare_old => Some((new, 3)),
            _ => None,
        };
        if let Some((new, rank)) = found {
            let mut tail = vec![head.clone()];
            tail.extend_from_slice(rest);
            spelled.push((index, new, rank, tail));
        }
    }
    // The keys as written: a winner that moves must still be named as the user spelled it.
    let written: Vec<String> = settings
        .iter()
        .map(|s| s.path.get(1).cloned().unwrap_or_default())
        .collect();
    for (index, new, rank, rest) in &spelled {
        if *rank < 2 {
            continue;
        }
        let winner = spelled
            .iter()
            .filter(|(_, other, _, tail)| other == new && tail == rest)
            .min_by_key(|(_, _, rank, _)| *rank);
        let Some((won, _, _, _)) = winner else {
            continue;
        };
        let from = written[*index].clone();
        let lost_to = (won != index).then(|| written[*won].clone());
        if lost_to.is_none() {
            (*new).clone_into(&mut settings[*index].path[1]);
        }
        settings[*index].renamed = Some(Renamed { from, lost_to });
    }
}

/// Whether `head` names a map keyed by rule id.
#[must_use]
pub fn is_rule_map(head: &str) -> bool {
    head == "rules" || head == "rule_thresholds"
}

/// Whether `path` is an option object below `hooks.options."<plugin>:<hook>"`.
fn is_option_object(path: &[String]) -> bool {
    matches!(path, [hooks, options, _, _, ..] if hooks == "hooks" && options == "options")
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
    let data_keys = matches!(path.as_slice(), [only] if is_rule_map(only) || only == "categories");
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
            Value::Table(inner) if inner.is_empty() && is_option_object(path) => {
                // A plugin sees an empty option object as `{}`, which differs from an absent one.
                out.push(Setting {
                    path: path.clone(),
                    value: e.node.to_json(),
                    source,
                    renamed: None,
                });
            }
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
    fn an_empty_option_object_is_a_setting_and_another_empty_table_is_not() {
        let s = settings(
            "[hooks.options.\"acme:html\"]\ntheme = {}\nname = \"x\"\n\n[thresholds]\nempty = {}\n",
        );
        assert_eq!(
            find(&s, &["hooks", "options", "acme:html", "theme"]).value,
            json!({})
        );
        assert_eq!(s.len(), 2, "{s:?}");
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

    /// A renamed id moves to the new id in `rule_thresholds` as in `rules`, and a key in one
    /// map does not compete with the same key in the other.
    #[test]
    fn a_renamed_id_moves_in_each_rule_map() {
        const OLD: &str = "core:ste-verbs.nominalized-action";
        let new = renamed_rule(OLD).expect("a renamed id");
        let s = settings(&format!(
            "[rules]\n\"{OLD}\" = \"off\"\n[rule_thresholds]\n\"{OLD}\" = 2\n"
        ));
        assert_eq!(find(&s, &["rules", new]).value, json!("off"));
        assert_eq!(find(&s, &["rule_thresholds", new]).value, json!(2));
        assert!(
            s.iter()
                .all(|x| x.renamed.as_ref().is_some_and(|r| r.lost_to.is_none()))
        );
    }
}
