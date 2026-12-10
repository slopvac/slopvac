//! The severity a rule reports at after the config layers.
//!
//! `rules` and `explain` show it next to the severity the rule ships with. The layers come
//! from `--config`, else the nearest `slopvac.toml`, with the bundled style presets
//! underneath (docs/contract/profiles.md, section 3).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use clap::ArgMatches;
use slopvac_config::{
    ConfigError, Discovery, Inputs, LoadedConfig, Presets, Rejected, Resolved, describe,
    load_labeled,
};
use slopvac_messages::Catalog as _;
use slopvac_model::CategoryName;
use slopvac_rules::LoadedRule;

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::lint_messages::LintOptionError;
use crate::lint_settings::{self, Decided};
use crate::redact;
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};

pub(crate) mod messages;
use messages::SeverityMessage;

/// A rule's severity after the layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// `error`, `warning`, `suggestion` or `off`.
    pub level: String,
    /// What the rule ships with.
    pub shipped: String,
    /// The layer and location that changed it, when something did.
    pub from: Option<String>,
}

impl Effective {
    /// Whether the config moved the severity.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.level != self.shipped
    }
}

/// Resolved settings, ready to answer per rule.
pub struct Severities {
    resolved: Resolved,
    /// Bare names that more than one plugin ships: category ids and local rule ids. A bare
    /// config key for such a name names none of them.
    shared: HashSet<String>,
    /// Categories whose rules ship off, as a report names them.
    off_by_default: BTreeSet<CategoryName>,
}

/// Redact every backtick-quoted absolute path in `text`.
///
/// The config diagnostics quote the user's own value in backticks, such as the value of a
/// bad `locale` or an unknown key. When the quoted text is an absolute path, it can hold
/// spaces and the directories above the project, so the whole quoted text is replaced with
/// `redact::shown_path` (policies.md, 1.7).
fn redact_quoted(text: &str, cwd: &Path) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('`') {
        let (head, tail) = rest.split_at(open);
        out.push_str(head);
        let tail = &tail[1..];
        let Some(close) = tail.find('`') else {
            out.push('`');
            rest = tail;
            continue;
        };
        let quoted = &tail[..close];
        out.push('`');
        if Path::new(quoted).is_absolute() {
            out.push_str(&redact::shown_path(Path::new(quoted), cwd));
        } else {
            out.push_str(quoted);
        }
        out.push('`');
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Describe a refused config from its structured fields: each diagnostic's message, its
/// `file:line:column` pointer and its help. The source excerpt is left out because it
/// quotes the user's own text, paths included. The first diagnostic's code leads the error;
/// each later one starts with its own `error[code]:` so no code is lost.
fn describe_rejected(rejected: &Rejected, cwd: &Path) -> String {
    rejected
        .diagnostics
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let (line, column) = d.location(&rejected.text);
            // The templates hold no edge spaces: the separator and the indent are layout, set
            // here, so the printed text keeps its bytes.
            let mut text = if i == 0 {
                String::new()
            } else {
                let mut lead = slopvac_messages::render(&SeverityMessage::LaterCode {
                    code: d.code.as_str().to_owned(),
                });
                lead.push(' ');
                lead
            };
            text.push_str(&redact_quoted(&d.message, cwd));
            text.push_str("\n ");
            text.push_str(&slopvac_messages::render(&SeverityMessage::Location {
                file: rejected.file.clone(),
                line,
                column,
            }));
            if let Some(help) = &d.help {
                text.push('\n');
                text.push_str(&slopvac_messages::render(&SeverityMessage::Help));
                text.push(' ');
                text.push_str(&redact_quoted(help, cwd));
            }
            text
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn config_error(err: &ConfigError, cwd: &Path) -> CliError {
    let message = match err {
        ConfigError::Rejected(rejected) => describe_rejected(rejected, cwd),
        other @ (ConfigError::Io { .. } | ConfigError::TooLarge { .. }) => other.to_string(),
    };
    CliError::new(err.code().as_str(), message)
}

impl Severities {
    /// Read the config the command names, or the nearest one, load the rules of the synced
    /// plugins that it lists, and resolve it with their presets, as `slopvac lint` does.
    ///
    /// # Errors
    /// `config-not-found` for a missing `--config` file, `unknown-style` for a style
    /// that no loaded pack supplies, the config error code for a file that is refused, the
    /// codes `slopvac lint` gives for a category or rule key that no plugin has or that two
    /// share, and the code of a plugin that does not load. The notice of an unknown rule id goes
    /// to `err`, as lint's text report shows it.
    pub fn load(m: &ArgMatches, err: &mut dyn std::io::Write) -> Result<(Self, Catalog), CliError> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let presets = lint_settings::presets();
        let config = if let Some(path) = m.get_one::<std::path::PathBuf>("config") {
            let shown = redact::shown_path(path, &cwd);
            if !path.is_file() {
                // Not escaped, as before: slopvac-8l4.21.26 tracks the fix.
                let refusal = SeverityMessage::ConfigNotFound { shown };
                return Err(CliError::new(
                    refusal.code(),
                    slopvac_messages::render(&refusal),
                ));
            }
            Some(
                load_labeled(path, &shown, presets)
                    .map(Arc::new)
                    .map_err(|e| config_error(&e, &cwd))?,
            )
        } else {
            Discovery::new(presets)
                .nearest(&cwd)
                .map_err(|e| config_error(&e, &cwd))?
        };
        let plugins = RunPlugins::of(config.as_deref())?;
        let catalog = Catalog::load_with(
            &plugins,
            &lint_settings::declared_contexts(),
            Purpose::Describe,
        )?;
        let Some(config) = config else {
            return Ok((Self::unconfigured(), catalog));
        };
        // Lint's own check, so the three commands accept and refuse the same names.
        lint_settings::check_style_names(&config, &catalog)?;
        if let Some(name) = lint_settings::unknown_style(&config, catalog.presets()) {
            // The code is the one `lint_messages` registers. The text has no file prefix, so
            // it is its own entry. The name is debug-quoted and not escaped, as before:
            // slopvac-8l4.21.26 tracks the fix.
            let code = LintOptionError::UnknownStyle {
                name: String::new(),
                shipped: String::new(),
            }
            .code();
            return Err(CliError::new(
                code,
                slopvac_messages::render(&SeverityMessage::UnknownStyle {
                    name: format!("{name:?}"),
                    shipped: lint_settings::shipped_styles(),
                }),
            ));
        }
        for notice in lint_settings::validate(&config, &catalog)? {
            // A failed write is an output failure, as for the lint report.
            writeln!(err, "{}", slopvac_report::render_notice(&notice)).map_err(|e| {
                IoMessage::output_failed(&IoMessage::RunOutputFailed {
                    kind: e.kind().to_string(),
                })
            })?;
        }
        Ok((Self::from_config(&config, catalog.presets()), catalog))
    }

    /// Resolve `config` with the styles and genres of `presets`. There is no document path, so
    /// it resolves at the empty path, and only a path-scoped layer (`[[overrides]]`,
    /// `[[genres]]`) whose `files` pattern matches the empty path, such as `**`, applies here.
    #[must_use]
    fn from_config(config: &LoadedConfig, presets: &dyn Presets) -> Self {
        let inputs = Inputs {
            presets,
            front_matter: &[],
            directives: &[],
            cli: &[],
            env: &[],
        };
        Self {
            resolved: config.resolve(Path::new(""), &inputs),
            shared: HashSet::new(),
            off_by_default: BTreeSet::new(),
        }
    }

    /// `name` when a bare config key may name it: no other plugin shares it.
    fn bare<'n>(&self, name: &'n str) -> Option<&'n str> {
        (!self.shared.contains(name)).then_some(name)
    }

    /// Severities for a run with no config.
    #[must_use]
    pub fn unconfigured() -> Self {
        Self {
            resolved: Resolved::default(),
            shared: HashSet::new(),
            off_by_default: BTreeSet::new(),
        }
    }

    /// The resolved config these severities answer from.
    #[must_use]
    pub(crate) fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    /// Note which bare names more than one plugin of `rules` ships, so that a bare config
    /// key does not reach the rules of every plugin that shares the name.
    #[must_use]
    pub fn for_catalog(mut self, rules: &Catalog) -> Self {
        self.shared = rules
            .categories()
            .map(|c| c.id().as_str())
            .filter(|name| rules.categories_named(name).len() > 1)
            .chain(
                rules
                    .rules()
                    .map(|r| r.id().local())
                    .filter(|local| rules.rules_named(local).len() > 1),
            )
            .map(str::to_owned)
            .collect();
        self.off_by_default.clone_from(rules.off_by_default());
        self
    }

    /// The effective severity of `rule`: the level that lint applies.
    ///
    /// The level comes from the calculation lint uses (`lint_settings::layered_level`). The
    /// profile's `severity_shift` moves a level that a style, the genre chain or the rule
    /// definition gives, and a `rules` or `categories` entry in a config file sets the level
    /// outright.
    #[must_use]
    pub fn of(&self, rule: &LoadedRule, shipped: &str) -> Effective {
        let category = rule.category().as_str();
        let qualified = format!("{}:{category}", rule.id().pack());
        let key = lint_settings::CategoryKey {
            qualified: &qualified,
            bare: self.bare(category),
            off_by_default: self
                .off_by_default
                .contains(&CategoryName::of(&rule.id().pack_id(), rule.category())),
        };
        let shift = lint_settings::severity_shift(&self.resolved);
        let floor = lint_settings::category_floor(&self.resolved, &key);
        let bare_rule = self.bare(rule.id().local()).is_some();
        let layered =
            lint_settings::layered_level(&self.resolved, rule, &key, bare_rule, shift, floor);
        if let Some(layered) = layered
            && let Some(level) = layered.level
        {
            let entry = || Some(describe(&layered.named.source));
            let from = match layered.decided {
                Decided::Shift => self.shift_from(),
                Decided::Floor => lint_settings::floor_source(&self.resolved, &key)
                    .map(describe)
                    .or_else(entry),
                Decided::Entry => entry(),
            };
            return Effective {
                level: lint_settings::level_word(level).to_owned(),
                shipped: shipped.to_owned(),
                from,
            };
        }
        // No layer names the rule. A rule of a category that ships off stays off, and the shift
        // moves the level of any other definition.
        if self
            .off_by_default
            .contains(&CategoryName::of(&rule.id().pack_id(), rule.category()))
        {
            return Effective {
                level: "off".to_owned(),
                shipped: shipped.to_owned(),
                from: None,
            };
        }
        let moved = lint_settings::level_of(shipped)
            .map(|level| lint_settings::shifted(level, shift))
            .map(lint_settings::level_word)
            .filter(|level| *level != shipped);
        match moved {
            Some(level) => Effective {
                level: level.to_owned(),
                shipped: shipped.to_owned(),
                from: self.shift_from(),
            },
            None => Effective {
                level: shipped.to_owned(),
                shipped: shipped.to_owned(),
                from: None,
            },
        }
    }

    /// Where the profile's `severity_shift` came from, for a level that it moved.
    fn shift_from(&self) -> Option<String> {
        self.resolved
            .source(&["profile", "severity_shift"])
            .map(|s| {
                slopvac_messages::render(&SeverityMessage::ShiftFrom {
                    origin: describe(s),
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_catalog::catalog_of;
    use rstest::rstest;

    /// The severities that the config text `body` gives, over `rules`.
    fn severities(rules: &Catalog, body: &str) -> Severities {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, format!("schema_version = 3\n{body}")).expect("write");
        let config =
            slopvac_config::load(&path, lint_settings::presets()).expect("the config loads");
        Severities::from_config(&config, lint_settings::presets()).for_catalog(rules)
    }

    /// The levels of `alpha:style.hit` and `beta:style.hit` that `categories` gives them, over
    /// two plugins that each ship a category `style` whose rule ships as a warning.
    fn levels(categories: &str) -> (String, String) {
        let rules = catalog_of(&[("alpha", "style"), ("beta", "style")]);
        let severities = severities(&rules, categories);
        let level = |id: &str| {
            let id = slopvac_model::RuleId::new(id).expect("a rule id");
            let rule = rules.get(&id).expect("the rule exists");
            severities.of(rule, "warning").level
        };
        (level("alpha:style.hit"), level("beta:style.hit"))
    }

    /// A refused config shows its file name and the value it quotes escaped, with the codes and
    /// the layout newlines as they were.
    #[test]
    fn a_refused_config_is_shown_escaped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a\u{1b}b.toml");
        std::fs::write(
            &path,
            "schema_version = 3\n\n[categories]\n\"no\\u001bpe\" = \"off\"\n",
        )
        .expect("write");
        let err = slopvac_config::load_labeled(&path, "a\u{1b}b.toml", lint_settings::presets())
            .map(drop)
            .expect_err("the config is refused");
        let shown = config_error(&err, dir.path());
        assert!(!shown.message.contains('\u{1b}'), "{:?}", shown.message);
        assert!(
            shown.message.contains("a\\u{1b}b.toml:"),
            "{}",
            shown.message
        );
        assert!(shown.message.contains("\n "), "{}", shown.message);
        assert_eq!(shown.code, "config-unknown-category");
    }

    #[rstest]
    #[case::bare_key_shared_by_two_plugins(
        "[categories.style]\nseverity = \"error\"\n",
        "warning",
        "warning"
    )]
    #[case::qualified_key_names_one_plugin(
        "[categories.\"alpha:style\"]\nseverity = \"error\"\n",
        "error",
        "warning"
    )]
    fn a_category_key_reaches_only_the_plugin_it_names(
        #[case] config: &str,
        #[case] alpha: &str,
        #[case] beta: &str,
    ) {
        assert_eq!(levels(config), (alpha.to_owned(), beta.to_owned()));
    }

    /// The shipped `ste` style turns `ste-practices.latin-abbreviation` off by its bare name,
    /// and a plugin ships a rule with the same local id. The shipped rule is `core`'s.
    #[test]
    fn a_shipped_preset_rule_level_stays_with_core_when_a_plugin_shares_the_rule_id() {
        let rules = crate::lint_settings::tests::core_and_a_plugin_sharing_a_preset_rule();
        let severities = severities(&rules, "styles = [\"ste\"]\n");
        let level = |id: &str| {
            let id = slopvac_model::RuleId::new(id).expect("a rule id");
            let rule = rules.get(&id).expect("the rule exists");
            severities.of(rule, "warning").level
        };
        assert_eq!(level("core:ste-practices.latin-abbreviation"), "off");
        assert_eq!(level("alpha:ste-practices.latin-abbreviation"), "warning");
    }
}
