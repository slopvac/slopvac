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
