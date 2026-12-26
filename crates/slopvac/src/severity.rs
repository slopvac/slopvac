//! The severity a rule reports at after the config layers.
//!
//! `rules` and `explain` show it next to the severity the rule ships with. The layers come
//! from `--config`, else the nearest `slopvac.toml`, with the bundled style presets
//! underneath (docs/contract/profiles.md, section 3).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use clap::ArgMatches;
use slopvac_config::{Discovery, Inputs, LoadedConfig, Presets, Resolved, describe, load_labeled};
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
    /// The directory of the config the settings came from, which its terms paths are relative
    /// to. Empty when no config was found.
    root: Option<std::path::PathBuf>,
    /// The directory the command ran in, which diagnostics show paths relative to.
    cwd: std::path::PathBuf,
    /// Bare names that more than one plugin ships: category ids and local rule ids. A bare
    /// config key for such a name names none of them.
    shared: HashSet<String>,
    /// Categories whose rules ship off, as a report names them.
    off_by_default: BTreeSet<CategoryName>,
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
                return Err(crate::engine::config_not_found(path, &cwd));
            }
            Some(
                load_labeled(path, &shown, presets)
                    .map(Arc::new)
                    .map_err(|e| crate::engine::config_error(&e, &cwd))?,
            )
        } else {
            Discovery::new(presets)
                .nearest(&cwd)
                .map_err(|e| crate::engine::config_error(&e, &cwd))?
        };
        // The `--config` file or the config nearest the working directory: the run's root.
        let run_root = config
            .as_deref()
            .map(crate::engine::plugin_sets::config_file);
        let plugins = RunPlugins::of(config.as_deref(), run_root.as_deref())?;
        let catalog = Catalog::load_with(
            &plugins,
            &lint_settings::declared_contexts(),
            Purpose::Describe,
        )?;
        let Some(config) = config else {
            return Ok((Self::unconfigured().with_cwd(cwd), catalog));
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
            return Err(CliError::under_code(
                code,
                &SeverityMessage::UnknownStyle {
                    name: format!("{name:?}"),
                    shipped: lint_settings::shipped_styles(),
                },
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
        Ok((
            Self::from_config(&config, catalog.presets()).with_cwd(cwd),
            catalog,
        ))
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
            root: Some(config.root.clone()),
            cwd: std::path::PathBuf::new(),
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
            root: None,
            cwd: std::path::PathBuf::new(),
            shared: HashSet::new(),
            off_by_default: BTreeSet::new(),
        }
    }

    /// The resolved config these severities answer from.
    #[must_use]
    pub(crate) fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    /// This with the directory the command ran in.
    fn with_cwd(mut self, cwd: std::path::PathBuf) -> Self {
        self.cwd = cwd;
        self
    }

    /// The directory the command ran in.
    #[must_use]
    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The directory of the config, which its terms paths are relative to; `None` with no config.
    #[must_use]
    pub(crate) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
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
        let reported = CategoryName::of(&rule.id().pack_id(), rule.category());
        let key = lint_settings::CategoryKey {
            qualified: &qualified,
            bare: self.bare(category),
            off_by_default: self.off_by_default.contains(&reported),
            style_enables: lint_settings::style_enables(&reported),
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

    /// `Severities::load` over a refused config shows its file name and quoted values escaped,
    /// keeps the real newlines between the diagnostic's lines, and gives the report the raw text.
    #[test]
    fn a_refused_config_is_shown_escaped_with_a_raw_report_message() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a\u{1b}b.toml");
        std::fs::write(
            &path,
            "schema_version = 3\n\n[categories]\n\"no\\u001bpe\" = \"off\"\n",
        )
        .expect("write");
        let words = [
            "slopvac".as_ref(),
            "rules".as_ref(),
            "--config".as_ref(),
            path.as_os_str(),
        ];
        let matches = crate::cli::command()
            .try_get_matches_from(words)
            .expect("the arguments parse");
        let (_, m) = matches.subcommand().expect("a subcommand");
        let Err(shown) = Severities::load(m, &mut Vec::new()) else {
            panic!("the config is refused");
        };
        assert_eq!(shown.code, "config-invalid-value");
        assert!(!shown.message.contains('\u{1b}'), "{:?}", shown.message);
        assert!(
            shown.message.contains("a\\u{1b}b.toml:"),
            "{}",
            shown.message
        );
        assert!(shown.message.contains("\n "), "{}", shown.message);
        let raw = shown.report_message.expect("a report message");
        assert!(raw.contains('\u{1b}'), "{raw:?}");
    }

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
