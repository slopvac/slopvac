//! Rule ids that 3.0 renamed, as a config layer wrote them.
//!
//! A layer that names a renamed id is read as the new id, and the run goes on. The source layer
//! moves the key ([`crate::flatten`]). The info notice says what to change, so an old config
//! keeps working.

use slopvac_messages::{Catalog, render};
use slopvac_model::ConfigSource;

use crate::messages::{ConfigPhrase, ConfigText};
use crate::source::Setting;
use crate::unknown_rule::{place, shown_file};

/// A rule key that a layer wrote as a renamed id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamedRule {
    rule: String,
    renamed_to: String,
    lost_to: Option<String>,
    source: ConfigSource,
}

impl RenamedRule {
    /// A renamed key written at `source`. `lost_to` names the key that won when the same table
    /// spells the rule another way, so this entry sets nothing.
    #[must_use]
    pub fn new(
        rule: &str,
        renamed_to: &str,
        lost_to: Option<String>,
        source: ConfigSource,
    ) -> Self {
        Self {
            rule: rule.to_owned(),
            renamed_to: renamed_to.to_owned(),
            lost_to,
            source,
        }
    }

    /// The old id as the layer wrote it, qualified or bare.
    #[must_use]
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// The qualified id the old id became.
    #[must_use]
    pub fn renamed_to(&self) -> &str {
        &self.renamed_to
    }

    /// The layer, file, line and column of the key.
    #[must_use]
    pub fn source(&self) -> &ConfigSource {
        &self.source
    }

    /// The config file of the key as a report may show it; see
    /// [`crate::UnknownRule::shown_file`].
    #[must_use]
    pub fn shown_file(&self) -> Option<String> {
        shown_file(&self.source)
    }

    /// The stable notice code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.text().code()
    }

    /// The notice message. It says whether the new id is used.
    #[must_use]
    pub fn message(&self) -> String {
        render(&self.text())
    }

    fn text(&self) -> ConfigText {
        let outcome = match &self.lost_to {
            None => ConfigPhrase::RenamedApplied.text(),
            Some(winner) => render(&ConfigText::RenamedLost {
                winner: format!("{winner:?}"),
            }),
        };
        ConfigText::RenamedRule {
            place: place(&self.source),
            rule: format!("{:?}", self.rule),
            renamed_to: self.renamed_to.clone(),
            outcome,
        }
    }
}

/// The settings in `settings` whose `rules` key a layer wrote as a renamed id, in the order the
/// settings list them.
#[must_use]
pub fn renamed_rules(settings: &[Setting]) -> Vec<RenamedRule> {
    settings
        .iter()
        .filter_map(|setting| {
            let renamed = setting.renamed.as_ref()?;
            let new = slopvac_model::renamed_rule(&renamed.from)?;
            Some(RenamedRule::new(
                &renamed.from,
                new,
                renamed.lost_to.clone(),
                setting.source.clone(),
            ))
        })
        .collect()
}

/// The renamed ids in the `rules` lists of `fixers`, each at the place of the setting. Pass the
/// `hooks.fixers` setting that won ([`crate::LoadedConfig::project_setting`]): the fixer routes
/// only that list, with the new id ([`hook_rule`]), so a list that a later layer replaced
/// reports nothing.
#[must_use]
pub fn renamed_fixer_rules(fixers: &Setting) -> Vec<RenamedRule> {
    let entries = fixers.value.as_array().into_iter().flatten();
    let rules = entries.filter_map(|entry| entry.get("rules")?.as_array());
    rules
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter_map(|old| {
            let new = slopvac_model::renamed_rule(old)?;
            Some(RenamedRule::new(old, new, None, fixers.source.clone()))
        })
        .collect()
}

/// The rule pattern that a hook `rules` entry routes: the new id for an id that 3.0 renamed,
/// read through the same table as a `[rules]` key, and `pattern` itself otherwise.
#[must_use]
pub fn hook_rule(pattern: &str) -> &str {
    slopvac_model::renamed_rule(pattern).unwrap_or(pattern)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use slopvac_model::ConfigLayer;

    use crate::flatten::{Origin, flatten};
    use crate::tree::parse_toml;

    fn read(text: &str, layer: ConfigLayer) -> Vec<Setting> {
        let root = parse_toml(text).unwrap();
        flatten(
            &root,
            Origin {
                layer,
                file: "slopvac.toml",
                text,
            },
            &[],
        )
    }

    const NEW: &str = "core:prose-inflation.nominalized-verb";

    #[test]
    fn a_renamed_key_moves_to_the_new_id_and_is_reported_with_its_place() {
        let settings = read(
            "[rules]\n\"core:ste-verbs.nominalized-action\" = \"off\"\n",
            ConfigLayer::Project,
        );
        assert_eq!(settings[0].path, ["rules", NEW]);
        assert_eq!(settings[0].value, json!("off"));
        let found = renamed_rules(&settings);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rule(), "core:ste-verbs.nominalized-action");
        assert_eq!(found[0].renamed_to(), NEW);
        assert_eq!(found[0].code(), "config-renamed-rule");
        assert_eq!(
            found[0].message(),
            format!(
                "project slopvac.toml:2:1: rule \"core:ste-verbs.nominalized-action\" was renamed to {NEW}; the new id is used"
            )
        );
    }

    #[test]
    fn a_fixer_rules_entry_with_a_renamed_id_is_reported_and_routes_the_new_id() {
        let settings = read(
            "[[hooks.fixers]]\nhook = \"acme:fix\"\nrules = [\"core:ste-verbs.nominalized-action\", \"acme:*\"]\n",
            ConfigLayer::Project,
        );
        let found = renamed_fixer_rules(&settings[0]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rule(), "core:ste-verbs.nominalized-action");
        assert_eq!(found[0].renamed_to(), NEW);
        assert_eq!(found[0].code(), "config-renamed-rule");
        assert_eq!(hook_rule("ste-verbs.nominalized-action"), NEW);
        assert_eq!(hook_rule("acme:*"), "acme:*");
    }

    #[test]
    fn the_bare_key_moves_too() {
        let settings = read(
            "[rules]\n\"ste-verbs.nominalized-action\" = \"off\"\n",
            ConfigLayer::Project,
        );
        assert_eq!(settings[0].path, ["rules", NEW]);
        assert_eq!(
            renamed_rules(&settings)[0].rule(),
            "ste-verbs.nominalized-action"
        );
    }

    #[test]
    fn a_bare_key_in_a_style_layer_names_the_rule_of_its_plugin() {
        let settings = read(
            "[rules]\n\"ste-verbs.nominalized-action\" = \"off\"\n",
            ConfigLayer::Style,
        );
        assert_eq!(settings[0].path, ["rules", "ste-verbs.nominalized-action"]);
        assert_eq!(renamed_rules(&settings).len(), 0);
    }

    fn lost(text: &str) -> Vec<(String, Vec<String>, bool)> {
        read(text, ConfigLayer::Project)
            .iter()
            .map(|s| {
                (
                    s.path[1].clone(),
                    s.renamed.iter().map(|r| r.from.clone()).collect(),
                    s.renamed.as_ref().is_some_and(|r| r.lost_to.is_some()),
                )
            })
            .collect()
    }

    #[test]
    fn the_new_id_wins_over_the_old_ones_in_the_same_table() {
        for new in [NEW, "prose-inflation.nominalized-verb"] {
            let text = format!(
                "[rules]\n\"core:ste-verbs.nominalized-action\" = \"off\"\n\"ste-verbs.nominalized-action\" = \"off\"\n\"{new}\" = \"error\"\n"
            );
            let settings = read(&text, ConfigLayer::Project);
            let found = renamed_rules(&settings);
            assert_eq!(found.len(), 2, "{new}");
            for note in &found {
                assert_eq!(
                    note.message().split("; ").nth(1),
                    Some(
                        format!("the entry was not applied because \"{new}\" is also set").as_str()
                    ),
                    "{new}"
                );
            }
            // Neither loser moved, and the resolver skips both.
            assert_eq!(settings[0].path[1], "core:ste-verbs.nominalized-action");
            assert_eq!(settings[1].path[1], "ste-verbs.nominalized-action");
        }
    }

    /// The rules merged by the owner's rule review (2026-12-25) are read as the rule that
    /// holds their check now. Beside the survivor in one table, the survivor's own entry wins
    /// in either order, so the merged rule's level never decides.
    #[test]
    fn a_merged_rule_reads_as_its_survivor_and_loses_to_the_survivors_own_entry() {
        for (old, new) in [
            (
                "ste-practices.word-sense-incorrect",
                "core:ste-words.word-used-outside-permitted-sense",
            ),
            (
                "ste-verbs.nominalized-action",
                "core:prose-inflation.nominalized-verb",
            ),
            (
                "orwell.unsupported-evaluative",
                "core:prose-inflation.slop-lexicon",
            ),
        ] {
            let alone = read(
                &format!("[rules]\n\"core:{old}\" = \"off\"\n"),
                ConfigLayer::Project,
            );
            assert_eq!(alone[0].path, ["rules", new], "{old}");
            assert_eq!(renamed_rules(&alone)[0].renamed_to(), new, "{old}");
            let merged = format!("\"core:{old}\" = \"off\"\n");
            let survivor = format!("\"{new}\" = \"error\"\n");
            for text in [
                format!("[rules]\n{merged}{survivor}"),
                format!("[rules]\n{survivor}{merged}"),
            ] {
                let settings = read(&text, ConfigLayer::Project);
                let applied: Vec<_> = settings
                    .iter()
                    .filter(|s| s.renamed.as_ref().is_none_or(|r| r.lost_to.is_none()))
                    .map(|s| (s.path[1].as_str(), s.value.clone()))
                    .collect();
                assert_eq!(applied, [(new, json!("error"))], "{text}");
            }
        }
    }

    #[test]
    fn the_qualified_old_id_beats_the_bare_one_when_the_new_id_is_absent() {
        let text = "[rules]\n\"ste-verbs.nominalized-action\" = \"off\"\n\"core:ste-verbs.nominalized-action\" = \"error\"\n";
        let settings = read(text, ConfigLayer::Project);
        assert_eq!(settings[1].path[1], NEW);
        assert_eq!(settings[0].path[1], "ste-verbs.nominalized-action");
        let found = renamed_rules(&settings);
        assert_eq!(found.len(), 2);
        assert!(found[0].message().ends_with(
            "the entry was not applied because \"core:ste-verbs.nominalized-action\" is also set"
        ));
        assert!(found[1].message().ends_with("the new id is used"));
        assert_eq!(lost(text).iter().filter(|(_, _, l)| *l).count(), 1);
    }

    /// The loser names the key that the user wrote, whatever the input order and whether or
    /// not the winner moved to the new id.
    #[test]
    fn a_loser_names_the_winner_as_written_in_either_order() {
        let q = "\"core:ste-verbs.nominalized-action\" = \"error\"\n";
        let b = "\"ste-verbs.nominalized-action\" = \"off\"\n";
        for (rules, winner) in [
            (format!("{q}{b}"), "core:ste-verbs.nominalized-action"),
            (format!("{b}{q}"), "core:ste-verbs.nominalized-action"),
        ] {
            let found = renamed_rules(&read(&format!("[rules]\n{rules}"), ConfigLayer::Project));
            let losers: Vec<_> = found
                .iter()
                .filter(|n| n.message().contains("not applied"))
                .collect();
            assert_eq!(losers.len(), 1);
            let loser = losers[0];
            assert!(
                loser
                    .message()
                    .ends_with(&format!("because \"{winner}\" is also set")),
                "{}",
                loser.message()
            );
        }
        // With the new id present, every old spelling names it.
        for rules in [format!("{q}{b}"), format!("{b}{q}")] {
            let found = renamed_rules(&read(
                &format!("[rules]\n{rules}\"{NEW}\" = \"error\"\n"),
                ConfigLayer::Project,
            ));
            assert_eq!(found.len(), 2);
            for n in &found {
                assert!(
                    n.message()
                        .ends_with(&format!("because \"{NEW}\" is also set")),
                    "{}",
                    n.message()
                );
            }
        }
    }

    /// The spelling rule left in 3.0, so its old ids are not renamed: a key stays as written
    /// and is an unknown rule id.
    #[test]
    fn the_removed_spelling_ids_stay_as_written() {
        for key in [
            "core:ste-words.spelling",
            "ste-words.spelling",
            "core:spelling.locale-variant",
        ] {
            let settings = read(
                &format!("[rules]\n\"{key}\" = \"off\"\n"),
                ConfigLayer::Project,
            );
            assert_eq!(settings[0].path, ["rules", key], "{key}");
            assert_eq!(settings[0].value, json!("off"));
            assert!(renamed_rules(&settings).is_empty(), "{key}");
        }
    }
}
