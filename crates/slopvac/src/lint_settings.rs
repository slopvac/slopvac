//! The engine settings of one file: the project config and the command line, merged by the
//! precedence in `docs/contract/profiles.md`, section 3.
//!
//! The profile name sets the thresholds and the `severity_shift`. The 2.x category and rule
//! levels of a profile are the styles `core:legacy-<profile>`, which apply only when a config
//! lists them. Without one, rules report at the levels of their definitions. Config and
//! styles share one layer stack, so the resolver decides every level. An unknown category name
//! in the config is an error, and an unknown rule id is a warning notice.
//!
//! Styles, genre chains and plugin configs come from the plugins of the run: the core plugin
//! ([`presets`]) and, in a run with synced plugins, theirs (`Catalog::presets`). A document's
//! `slopvac:` front-matter block and its inline directives join the stack as the
//! `front-matter` and `directive` layers ([`DocumentLayers`]), each value with its file, line
//! and column. The engine chooses the genre of each document, so the genre in the settings
//! only names the genre of a document that no detection reaches.

use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::Value as Json;
use slopvac_config::Level as WordLevel;
use slopvac_config::frontmatter::{Policy, Read as FrontMatterRead};
use slopvac_config::{
    ConfigLevel, GroupedKey, LevelFrom, LoadedConfig, Resolved, ResolvedLevel, Setting, describe,
};
use slopvac_config::{
    Inputs, PluginFile, PresetFailure, Presets, RenamedRule, UnknownRule, flatten::is_rule_map,
    renamed_fixer_rules, renamed_rules, unknown_rules,
};
use slopvac_context::GenreAssignment;
use slopvac_engine::{CategoryDials, Kind, Level, Settings};
use slopvac_messages::Catalog as _;
use slopvac_model::{
    CategoryName, ConfigLayer, ConfigSource, GenreRef, GenreResult, GenreSource, KebabName,
    NonEmptyString, Notice, NoticeData, NoticeLevel, NoticeMessage, RESERVED_ID, RuleId, Severity,
};
use slopvac_plugin_loader::Plugins;
use slopvac_rules::MatchKind;
use slopvac_styles::{BuiltinSource, Style};

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::lint_messages::{LintOptionError, LintSettingsText};
use crate::rule_catalog::Catalog;

/// The genre of a document that no assignment, declaration or detection reaches, as the
/// engine's genre registry defaults it.
const DEFAULT_GENRE: &str = "consumer";

/// What the command line adds on top of the files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// `--min-score`.
    pub min_score: Option<f64>,
    /// `--max-per-100-words`.
    pub max_per_100_words: Option<f64>,
    /// `--category`: when not empty, only these categories run.
    pub only_categories: Vec<String>,
    /// `--disable`: categories and rule ids that do not run.
    pub disable: Vec<String>,
    /// `--mode`: the mode of every input, over the `mode` key of each config.
    pub mode: Option<slopvac_engine::Mode>,
    /// Whether an input that `--mode` does not set takes the `mode` key of its own config, as
    /// `lint` does (config.md, section 1.3). Otherwise it is prose.
    pub config_mode: bool,
    /// Whether the run checked each `--category` and `--disable` name against every catalogue
    /// of its plugin sets (`check_selection`). A name then selects nothing in a catalogue
    /// that does not define it, rather than stopping the run.
    pub selection_checked: bool,
}

/// Where the mode of a run came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeOrigin {
    /// `--mode`.
    Flag,
    /// The `mode` key of the root config.
    Config,
    /// Neither: the default, prose.
    Default,
}

impl ModeOrigin {
    /// How a message names the origin.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Flag => "--mode",
            Self::Config => "the mode key of the config",
            Self::Default => "the default",
        }
    }
}

/// The mode of standard input, read once: `--mode`, else the `mode` key of the root config,
/// else prose. A named or walked input takes the `mode` key of its own config
/// ([`Overrides::config_mode`]).
#[derive(Debug, Clone)]
pub struct RunMode {
    /// The mode.
    pub mode: slopvac_engine::Mode,
    /// Where it came from.
    pub origin: ModeOrigin,
    /// The `--explain-config` entry of the `mode` key, which every input shows under `--mode`.
    entry: slopvac_config::Explained,
}

impl RunMode {
    /// The mode that `flag` names, else the one the root `config` sets, else prose.
    #[must_use]
    pub fn new(flag: Option<slopvac_engine::Mode>, config: Option<&LoadedConfig>) -> Self {
        let (mode, origin, entry) = match flag {
            Some(mode) => {
                let entry = mode_entry(mode, slopvac_config::bare_source(ConfigLayer::Cli));
                (mode, ModeOrigin::Flag, entry)
            }
            None => config.map_or_else(Self::default_entry, Self::from_config),
        };
        Self {
            mode,
            origin,
            entry,
        }
    }

    /// Prose, with no config to say otherwise.
    fn default_entry() -> (slopvac_engine::Mode, ModeOrigin, slopvac_config::Explained) {
        let mode = slopvac_engine::Mode::Prose;
        let entry = mode_entry(mode, slopvac_config::bare_source(ConfigLayer::Core));
        (mode, ModeOrigin::Default, entry)
    }

    fn from_config(
        config: &LoadedConfig,
    ) -> (slopvac_engine::Mode, ModeOrigin, slopvac_config::Explained) {
        let resolved = resolve(config, Path::new(""), &DocumentLayers::default(), presets());
        let Some(entry) = resolved.explain().into_iter().find(|e| e.path == "mode") else {
            return Self::default_entry();
        };
        let mode = match entry.value.as_str() {
            Some("code-comments") => slopvac_engine::Mode::CodeComments,
            _ => slopvac_engine::Mode::Prose,
        };
        let origin = if entry.source.layer == ConfigLayer::Core {
            ModeOrigin::Default
        } else {
            ModeOrigin::Config
        };
        (mode, origin, entry)
    }

    /// The `--explain-config` entry of `mode` that every input shows under `--mode`, not the
    /// value of the input's own config.
    pub(crate) fn entry(&self) -> &slopvac_config::Explained {
        &self.entry
    }
}

/// The mode that the `mode` key of `config`, with its `extends`, sets: prose when no layer
/// sets it.
pub(crate) fn config_mode(config: &LoadedConfig) -> slopvac_engine::Mode {
    mode_of(&resolve(
        config,
        Path::new(""),
        &DocumentLayers::default(),
        presets(),
    ))
}

/// The mode that the `mode` key of `resolved` sets: prose when no layer sets it.
fn mode_of(resolved: &Resolved) -> slopvac_engine::Mode {
    match resolved.get(&["mode"]).and_then(Json::as_str) {
        Some("code-comments") => slopvac_engine::Mode::CodeComments,
        _ => slopvac_engine::Mode::Prose,
    }
}

fn mode_entry(mode: slopvac_engine::Mode, source: ConfigSource) -> slopvac_config::Explained {
    let name = match mode {
        slopvac_engine::Mode::CodeComments => "code-comments",
        slopvac_engine::Mode::Prose => "prose",
    };
    slopvac_config::Explained {
        path: "mode".to_owned(),
        value: Json::from(name),
        source,
        overridden: Vec::new(),
    }
}

const LEGACY: [(&str, &str); 6] = [
    (
        "legacy-strict",
        include_str!("../../../docs/contract/compat/profiles/legacy-strict.toml"),
    ),
    (
        "legacy-normal",
        include_str!("../../../docs/contract/compat/profiles/legacy-normal.toml"),
    ),
    (
        "legacy-relaxed",
        include_str!("../../../docs/contract/compat/profiles/legacy-relaxed.toml"),
    ),
    (
        "legacy-strict-vocabulary",
        include_str!("../../../docs/contract/compat/profiles/legacy-strict-vocabulary.toml"),
    ),
    (
        "legacy-normal-vocabulary",
        include_str!("../../../docs/contract/compat/profiles/legacy-normal-vocabulary.toml"),
    ),
    (
        "legacy-relaxed-vocabulary",
        include_str!("../../../docs/contract/compat/profiles/legacy-relaxed-vocabulary.toml"),
    ),
];

/// The thresholds of a profile (`docs/contract/profiles.md`, section 2).
fn profile_thresholds(profile: &str) -> (Option<f64>, Option<usize>, Option<f64>) {
    match profile {
        "strict" => (Some(1.5), Some(0), Some(85.0)),
        "relaxed" => (Some(8.0), None, None),
        _ => (Some(3.0), Some(0), Some(70.0)),
    }
}

fn legacy_style(name: &str) -> &'static Style {
    static STYLES: OnceLock<BTreeMap<&'static str, Style>> = OnceLock::new();
    let styles = STYLES.get_or_init(|| {
        LEGACY
            .iter()
            .map(|(name, text)| {
                (
                    *name,
                    Style::parse(name, text).expect("the shipped profile style parses"),
                )
            })
            .collect()
    });
    styles.get(name).unwrap_or_else(|| &styles["legacy-normal"])
}

/// The rule a config or command-line key names. `Ok(None)` when no rule has the key, and an
/// error when a bare key is the local id of rules in more than one plugin.
fn rule_id_of(rules: &Catalog, key: &str) -> Result<Option<RuleId>, LintOptionError> {
    match rules.rules_named(key).as_slice() {
        [] => Ok(None),
        [rule] => Ok(Some(rule.id().clone())),
        many => Err(LintOptionError::AmbiguousRule {
            name: format!("{key:?}"),
            candidates: many
                .iter()
                .map(|r| r.id().as_str())
                .collect::<Vec<_>>()
                .join(", "),
        }),
    }
}

/// The category a config or command-line key names. `Ok(None)` when no plugin has the key,
/// and an error when a bare key is the id of categories in more than one plugin.
pub(crate) fn category_of(
    rules: &Catalog,
    key: &str,
) -> Result<Option<CategoryName>, LintOptionError> {
    match rules.categories_named(key).as_slice() {
        [] => Ok(None),
        [(plugin, category)] => Ok(Some(CategoryName::of(plugin, category.id()))),
        many => Err(LintOptionError::AmbiguousCategory {
            name: format!("{key:?}"),
            candidates: many
                .iter()
                .map(|(plugin, c)| format!("{plugin}:{}", c.id()))
                .collect::<Vec<_>>()
                .join(", "),
        }),
    }
}

/// The rule keys of a config that are notices and not errors: an id no rule has, and an id
/// that 3.0 renamed, which the source layer already moved to the new id.
#[derive(Default)]
struct RuleNotes {
    unknown: Vec<UnknownRule>,
    renamed: Vec<RenamedRule>,
}

/// Check the names a config uses against the catalogue. A key may be bare (`orwell.x`,
/// `orwell`) or qualified (`core:orwell.x`, `core:orwell`); both resolve to the same rule or
/// category, and the layer that wrote an entry decides which wins, never its spelling.
///
/// An unknown or renamed rule id is collected in `notes`, since the run goes on. An unknown
/// category stops the run.
fn check_names(
    settings: &[Setting],
    rules: &Catalog,
    root: &Path,
    notes: &mut RuleNotes,
) -> Result<(), Box<Located>> {
    for setting in settings {
        let located = |error| {
            Box::new(Located {
                error,
                source: Some(setting.source.clone()),
            })
        };
        match setting.path.as_slice() {
            [head, key, ..] if head == "categories" => match category_of(rules, key) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    let unknown = LintOptionError::UnknownCategory {
                        location: describe(&redacted(&setting.source, root)),
                        category: format!("{key:?}"),
                    };
                    return Err(located(CliError::escaping(
                        unknown.code(),
                        &slopvac_messages::render(&unknown),
                    )));
                }
                Err(ambiguous) => return Err(located(ambiguous.into())),
            },
            // An alias entry that lost to the canonical key in its table applies to nothing, so
            // its bare name is not validated: it may be ambiguous between plugins. It stays in
            // `renamed_rules`, which reports its notice.
            [head, ..]
                if is_rule_map(head)
                    && setting
                        .renamed
                        .as_ref()
                        .is_some_and(|r| r.lost_to.is_some()) => {}
            // An unknown rule is a notice, so only an ambiguous one stops the run.
            [head, key, ..] if is_rule_map(head) => {
                if let Some(refused) = rule_key_refusal(rules, head, key, setting, root) {
                    return Err(located(refused));
                }
            }
            _ => {}
        }
    }
    notes.unknown.extend(unknown_rules(settings, |key| {
        matches!(rule_id_of(rules, key), Ok(Some(_)))
    }));
    notes.renamed.extend(renamed_rules(settings));
    Ok(())
}

/// The settings map of metric rule thresholds.
const RULE_THRESHOLDS: &str = "rule_thresholds";

/// The refusal of the rule key `key` under the map `head`: a bare id that more than one plugin
/// ships, or a `rule_thresholds` key that names no metric rule. An unknown id is a notice, so
/// it is no refusal.
fn rule_key_refusal(
    rules: &Catalog,
    head: &str,
    key: &str,
    setting: &Setting,
    root: &Path,
) -> Option<CliError> {
    if let Err(ambiguous) = rule_id_of(rules, key) {
        return Some(ambiguous.into());
    }
    if head == RULE_THRESHOLDS {
        return threshold_without_metric(rules, key, setting, root);
    }
    None
}

/// The refusal of a `rule_thresholds` key that names a rule of another kind than a metric,
/// or `None` when the key names a metric rule or no rule at all.
fn threshold_without_metric(
    rules: &Catalog,
    key: &str,
    setting: &Setting,
    root: &Path,
) -> Option<CliError> {
    let named = rules.rules_named(key);
    let [rule] = named.as_slice() else {
        return None;
    };
    if rule.kind() == MatchKind::Metric {
        return None;
    }
    let refused = LintOptionError::RuleThresholdNotMetric {
        location: describe(&redacted(&setting.source, root)),
        rule: format!("{key:?}"),
    };
    Some(CliError::escaping(
        refused.code(),
        &slopvac_messages::render(&refused),
    ))
}

/// Check the names in a document's `slopvac:` front matter as a config file's are: an unknown
/// or ambiguous category and an ambiguous rule id stop the document, a `rule_thresholds` key
/// for a rule that is no metric stops it too, and an unknown rule id is a warning notice. The
/// rule keys of its inline directives, under `rules` and `rule_thresholds`, are checked the
/// same way. The message names the document, not its text.
///
/// # Errors
/// `config-unknown-category`, `ambiguous-category`, `ambiguous-rule` or
/// `config-rule-threshold-not-metric`.
pub(crate) fn validate_front_matter(
    blocks: &DocumentBlocks,
    rules: &Catalog,
    root: &Path,
) -> Result<Vec<Notice>, CliError> {
    let mut notes = RuleNotes::default();
    check_names(&blocks.front_matter.settings, rules, root, &mut notes)
        .map_err(|located| located.error)?;
    let directive_rule_keys: Vec<Setting> = blocks
        .directives
        .settings
        .iter()
        .filter(|s| s.path.first().is_some_and(|head| is_rule_map(head)))
        .cloned()
        .collect();
    check_names(&directive_rule_keys, rules, root, &mut notes).map_err(|located| located.error)?;
    rule_notices(notes)
}

/// The notices of `notes`: a warning for each unknown rule id, then an info notice for each
/// renamed one, each id at each source once.
fn rule_notices(notes: RuleNotes) -> Result<Vec<Notice>, CliError> {
    let mut out = without_repeats(notes.unknown, UnknownRule::source, UnknownRule::rule)
        .iter()
        .map(unknown_rule_notice)
        .collect::<Result<Vec<_>, _>>()?;
    for renamed in without_repeats(notes.renamed, RenamedRule::source, RenamedRule::rule) {
        out.push(renamed_rule_notice(&renamed)?);
    }
    Ok(out)
}

/// The info notice for a rule id on the command line that 3.0 renamed, or `None` when `name`
/// is not one. It carries no file, line or column.
///
/// # Errors
/// An internal error when the notice text is empty, which the registry rules out.
pub fn renamed_on_command_line(name: &str) -> Result<Option<Notice>, CliError> {
    let Some(new) = slopvac_model::renamed_rule(name) else {
        return Ok(None);
    };
    let source = slopvac_config::bare_source(ConfigLayer::Cli);
    renamed_rule_notice(&RenamedRule::new(name, new, None, source)).map(Some)
}

/// The info notices for the rule ids that `--disable` and `--category` name as a renamed id.
///
/// # Errors
/// As [`renamed_on_command_line`].
pub fn override_notices(cli: &Overrides) -> Result<Vec<Notice>, CliError> {
    let mut out = Vec::new();
    for name in cli.disable.iter().chain(&cli.only_categories) {
        out.extend(renamed_on_command_line(name)?);
    }
    Ok(out)
}

/// The info notice of a rule id that 3.0 renamed. It carries the old id, the new id, `line`
/// and `column` in its data.
fn renamed_rule_notice(renamed: &RenamedRule) -> Result<Notice, CliError> {
    let source = renamed.source();
    let message = NoticeMessage::new(
        KebabName::new(renamed.code()).map_err(|e| internal("notice code", e))?,
        NonEmptyString::new(renamed.message()).map_err(|e| internal("notice", e))?,
    );
    let mut notice = Notice::from_catalog_data(
        NoticeLevel::Info,
        message,
        NoticeData::config_renamed_rule(
            renamed.rule(),
            renamed.renamed_to(),
            source.line,
            source.column,
        ),
    );
    notice.path = renamed.shown_file();
    Ok(notice)
}

/// The warning notice of a rule id that no loaded rule has. It names the config file as the
/// report may show it (policies.md, 1.7) and carries `rule`, `line` and `column` in its data.
fn unknown_rule_notice(unknown: &UnknownRule) -> Result<Notice, CliError> {
    let source = unknown.source();
    let message = NoticeMessage::new(
        KebabName::new(unknown.code()).map_err(|e| internal("notice code", e))?,
        NonEmptyString::new(unknown.message()).map_err(|e| internal("notice", e))?,
    );
    // The notice takes its code from the data, so the two cannot disagree.
    let mut notice = Notice::from_catalog_data(
        NoticeLevel::Warning,
        message,
        NoticeData::config_unknown_rule(unknown.rule(), source.line, source.column),
    );
    notice.path = unknown.shown_file();
    Ok(notice)
}

/// A config failure and the place in the config it is about, when it has one. The error
/// shows the place redacted, and `source` keeps its identity for a caller that must find the
/// file again.
#[derive(Debug)]
pub struct Located {
    /// The failure, as `slopvac lint` reports it.
    pub error: CliError,
    /// Where in the config the failure is.
    pub source: Option<ConfigSource>,
}

/// `source` with its file shown as policies section 1.7 says: relative to `root` under it,
/// else `<external>/<file name>`.
pub(crate) fn redacted(source: &ConfigSource, root: &Path) -> ConfigSource {
    let mut shown = source.clone();
    shown.file = source
        .file
        .as_ref()
        .map(|file| slopvac_fs::display_under_root(&root.join(file), root));
    shown
}

/// `source` with its file labelled as [`LoadedConfig::file_labels`] labels it, so the lint report
/// and `--explain-config` name each config file alike. A file that is not one of the config's
/// files, such as a document, is shown as [`redacted`] shows it.
pub(crate) fn redacted_in(source: &ConfigSource, config: &LoadedConfig) -> ConfigSource {
    config.labeled_source(source)
}

/// The label of each config file (see [`LoadedConfig::file_labels`]) and whether it was pulled in by `extends`.
pub(crate) fn config_files(config: &LoadedConfig) -> Vec<(String, bool)> {
    config
        .files
        .iter()
        .zip(config.file_labels())
        .map(|(f, label)| (label, f.layer == slopvac_model::ConfigLayer::Extends))
        .collect()
}

/// Check a config against the catalogue.
///
/// Returns one `config-unknown-rule` warning notice for each rule id that a config file, an
/// `extends` target or a block names and no rule has.
///
/// # Errors
/// `config-unknown-category`, naming the file and line of the key, and `unknown-style` for a
/// `styles` entry that does not ship.
pub fn validate(config: &LoadedConfig, rules: &Catalog) -> Result<Vec<Notice>, CliError> {
    validate_located(config, rules).map_err(|located| located.error)
}

/// As [`validate`], for a config whose plugins the run does not load, against `core`, the
/// core catalogue: only the `rules` and `categories` keys qualified with `core:` are checked,
/// since a bare key or a key of another plugin may name what an unloaded plugin defines.
/// Styles, plugin layers and the blocklist notice are not checked. A renamed key that
/// `reported` holds gets no notice, as for [`validate_in_run`].
///
/// # Errors
/// `config-unknown-category` for a `core:` category that the core does not define.
pub(crate) fn validate_core_keys(
    config: &LoadedConfig,
    core: &Catalog,
    reported: &mut ReportedRenames,
) -> Result<Vec<Notice>, CliError> {
    let is_core = |setting: &&Setting| {
        matches!(setting.path.as_slice(), [head, key, ..]
            if (is_rule_map(head) || head == "categories") && key.starts_with("core:"))
    };
    let mut notes = RuleNotes::default();
    for file in &config.files {
        let blocks = file.blocks.iter().map(|block| &block.settings);
        for settings in std::iter::once(&file.settings).chain(blocks) {
            let core_keys: Vec<Setting> = settings.iter().filter(is_core).cloned().collect();
            check_names(&core_keys, core, &config.root, &mut notes)
                .map_err(|located| located.error)?;
        }
    }
    reported.keep_new(config, &mut notes.renamed);
    rule_notices(notes)
}

/// The notices of a config check. A declarative run hands a refusal to `record` and goes on
/// with no notice, so one refused config does not stop the inputs of the others. Any other run
/// stops at the refusal.
pub(crate) fn notices_or_record(
    checked: Result<Vec<Notice>, CliError>,
    declarative: bool,
    record: impl FnOnce(&CliError),
) -> Result<Vec<Notice>, CliError> {
    match checked {
        Err(err) if declarative => {
            record(&err);
            Ok(Vec::new())
        }
        checked => checked,
    }
}

/// As [`validate`], with the place of a failure.
///
/// # Errors
/// As [`validate`]; `source` names the key of a `config-unknown-category`.
pub fn validate_located(
    config: &LoadedConfig,
    rules: &Catalog,
) -> Result<Vec<Notice>, Box<Located>> {
    validate_reported(config, rules, &mut ReportedRenames::default(), None)
}

/// As [`validate_located`], for `slopvac validate`, which checks the configs of several
/// projects in one run: an unknown style shows its file from `cwd`, the directory of the run,
/// as two projects can name their config files alike.
///
/// # Errors
/// As [`validate`].
pub(crate) fn validate_from(
    config: &LoadedConfig,
    rules: &Catalog,
    cwd: &Path,
) -> Result<Vec<Notice>, Box<Located>> {
    validate_reported(config, rules, &mut ReportedRenames::default(), Some(cwd))
}

/// As [`validate`], for one config of a run that checks several: a renamed key that
/// `reported` holds, which an earlier config of the run read from the same file, gets no
/// second notice.
///
/// # Errors
/// As [`validate`].
pub(crate) fn validate_in_run(
    config: &LoadedConfig,
    rules: &Catalog,
    reported: &mut ReportedRenames,
) -> Result<Vec<Notice>, CliError> {
    validate_reported(config, rules, reported, None).map_err(|located| located.error)
}

/// The renamed keys that a run has reported, by the file that holds each key and not by the
/// label the report gives that file: two configs label one fragment from their own roots, and
/// two fragments can share a label.
#[derive(Default)]
pub(crate) struct ReportedRenames(HashSet<RenamedSite>);

/// The identity of a config file, as [`LoadedConfig::file_labels`] tells files apart.
#[derive(PartialEq, Eq, Hash)]
enum FileIdentity {
    /// The resolved path of a file on disk, kept as a path: two names that are not UTF-8 can
    /// read alike as text.
    Disk(PathBuf),
    /// The plugin file that a source names, for a file that is not on disk.
    Plugin(String),
}

/// Where a renamed key sits: the identity of its file ([`file_identity`]), its line and column,
/// and the old id. The layer is left out, as one file is the project config of one config and
/// an `extends` target of another.
type RenamedSite = (
    FileIdentity,
    Option<NonZeroUsize>,
    Option<NonZeroUsize>,
    String,
);

impl ReportedRenames {
    /// Keep the keys of `renamed`, which `config` read, that the run has not reported yet. A
    /// key of no file is always kept.
    fn keep_new(&mut self, config: &LoadedConfig, renamed: &mut Vec<RenamedRule>) {
        renamed.retain(|key| {
            let source = key.source();
            let Some(file) = file_identity(config, source) else {
                return true;
            };
            self.0
                .insert((file, source.line, source.column, key.rule().to_owned()))
        });
    }
}

/// The identity of the file of `source`, one of the files of `config`.
fn file_identity(config: &LoadedConfig, source: &ConfigSource) -> Option<FileIdentity> {
    let display = source.file.as_deref()?;
    let resolved = config
        .files
        .iter()
        .find(|file| file.display == display)
        .and_then(|file| file.resolved.as_ref());
    Some(resolved.map_or_else(
        || FileIdentity::Plugin(display.to_owned()),
        |path| FileIdentity::Disk(path.clone()),
    ))
}

/// The notices of [`validate_located`]; a renamed key that `reported` holds gets none. An
/// unknown style shows its file from `invocation`, else from the root of `config`.
fn validate_reported(
    config: &LoadedConfig,
    rules: &Catalog,
    reported: &mut ReportedRenames,
    invocation: Option<&Path>,
) -> Result<Vec<Notice>, Box<Located>> {
    // The `styles` setting that won is the one with the bad name.
    let styles = config
        .files
        .iter()
        .flat_map(|file| file.settings.iter())
        .rfind(|setting| setting.path == ["styles"])
        .map(|setting| setting.source.clone());
    check_style_names(config, rules).map_err(|error| {
        Box::new(Located {
            error,
            source: styles.clone(),
        })
    })?;
    if let Some(name) = unknown_style(config, rules.presets()) {
        // With no `styles` setting in a file, the list is the core default.
        let location = styles.as_ref().map_or_else(
            || slopvac_config::layer_name(ConfigLayer::Core).to_owned(),
            |source| {
                let shown = match (invocation, file_identity(config, source)) {
                    (Some(cwd), Some(FileIdentity::Disk(path))) => ConfigSource {
                        file: Some(crate::redact::shown_path(&path, cwd)),
                        ..source.clone()
                    },
                    _ => redacted(source, &config.root),
                };
                describe(&shown)
            },
        );
        let unknown = LintOptionError::UnknownStyle {
            location,
            name: format!("{name:?}"),
            shipped: shipped_styles(),
        };
        return Err(Box::new(Located {
            error: CliError::escaping(unknown.code(), &slopvac_messages::render(&unknown)),
            source: styles,
        }));
    }
    let mut notes = RuleNotes::default();
    for file in &config.files {
        check_names(&file.settings, rules, &config.root, &mut notes)?;
        for block in &file.blocks {
            check_names(&block.settings, rules, &config.root, &mut notes)?;
        }
    }
    check_plugin_layers(config, rules, &mut notes)?;
    // Only the `hooks.fixers` list that won routes findings, so only its renamed ids report.
    if let Some(fixers) = config.project_setting(&["hooks", "fixers"]) {
        notes.renamed.extend(renamed_fixer_rules(fixers));
    }
    reported.keep_new(config, &mut notes.renamed);
    let conflicts = style_conflicts(config, rules);
    // A config that `extends` reaches twice, by a repeated entry or a diamond, is applied
    // twice. Its keys are the same keys, so each id at each source location reports once.
    let mut notices = rule_notices(notes).map_err(|error| {
        Box::new(Located {
            error,
            source: None,
        })
    })?;
    notices.extend(conflicts.iter().map(slopvac_styles::Conflict::notice));
    notices.extend(blocklists_unused_notice(config, rules)?);
    Ok(notices)
}

/// The rules that read `terms.blocklists`. Each ships off. Both the vocabulary sweep and
/// `ste-verbs.verb-form-not-listed` need a blocklist to check anything.
const BLOCKLIST_RULES: [&str; 4] = [
    "core:ste-verbs.verb-form-not-listed",
    "core:ste-words.word-outside-controlled-vocabulary",
    "core:ste-words.word-used-in-wrong-part-of-speech",
    "core:ste-words.verb-or-adjective-form-not-permitted",
];

/// The info notice for a config that sets `terms.blocklists` while none of the rules that read
/// it is on. It reads the config's own settings, with no file's blocks or document layers, and
/// returns nothing when those settings fail to build: that failure has its own error.
fn blocklists_unused_notice(
    config: &LoadedConfig,
    rules: &Catalog,
) -> Result<Option<Notice>, Box<Located>> {
    let resolved = config.resolve_base(&Inputs {
        presets: rules.presets(),
        front_matter: &[],
        directives: &[],
        cli: &[],
        env: &[],
    });
    if crate::lint_terms::inputs(&resolved, config.project_root())
        .blocklists
        .is_empty()
    {
        return Ok(None);
    }
    let Ok(settings) = build(rules, &resolved, Vec::new(), &Overrides::default()) else {
        return Ok(None);
    };
    let on = BLOCKLIST_RULES.iter().any(|id| {
        RuleId::new(*id)
            .ok()
            .and_then(|id| settings.rule_levels.get(&id))
            .is_some_and(|level| *level != Level::Off)
    });
    if on {
        return Ok(None);
    }
    let source = config
        .files
        .iter()
        .flat_map(|file| file.settings.iter())
        .rfind(|setting| setting.path == ["terms", "blocklists"])
        .map(|setting| redacted_in(&setting.source, config));
    let file = source.as_ref().and_then(|source| source.file.clone());
    let place = match (&file, source.as_ref().map(|s| (s.line, s.column))) {
        (Some(file), Some((Some(line), Some(column)))) => format!("{file}:{line}:{column}"),
        (Some(file), _) => file.clone(),
        _ => "terms.blocklists".to_owned(),
    };
    let text = crate::rule_catalog::messages::RuleCatalogNotice::BlocklistsUnused {
        place,
        rules: BLOCKLIST_RULES.join(", "),
    };
    let message = NoticeMessage::try_from_catalog(&text).map_err(|error| {
        Box::new(Located {
            error: internal("notice", error),
            source: None,
        })
    })?;
    let mut notice = Notice::from_catalog(NoticeLevel::Info, message);
    notice.path = file;
    Ok(Some(notice))
}

/// The declared conflicts among the styles that `config` lists.
#[must_use]
pub fn style_conflicts(config: &LoadedConfig, rules: &Catalog) -> Vec<slopvac_styles::Conflict> {
    rules.style_conflicts(&listed_styles(config))
}

/// Drop the repeats of a rule id at one source: the same layer, file, line and column. The
/// source is compared before it is shown, so two files with the same name stay apart, and the
/// same position in two layers stays two findings.
fn without_repeats<T>(
    mut unknown: Vec<T>,
    source_of: fn(&T) -> &ConfigSource,
    rule_of: fn(&T) -> &str,
) -> Vec<T> {
    let mut seen = HashSet::new();
    unknown.retain(|u| {
        let source = source_of(u);
        seen.insert((
            rule_of(u).to_owned(),
            source.layer,
            source.file.clone(),
            source.line,
            source.column,
        ))
    });
    unknown
}

/// Check the keys of the plugin layers that `config` can reach as a config file's keys are
/// checked: the plugin styles that it lists and every genre of the run's plugins, each with its
/// parents. The core's layers name only core categories and rules.
fn check_plugin_layers(
    config: &LoadedConfig,
    rules: &Catalog,
    notes: &mut RuleNotes,
) -> Result<(), Box<Located>> {
    let Some(context) = rules.context() else {
        return Ok(());
    };
    let presets = context.presets();
    let listed = listed_styles(config);
    let genres = context.genres().ids();
    let layers = presets.style_layers(&listed).into_iter().chain(
        genres
            .iter()
            .filter(|id| id.contains(':'))
            .flat_map(|id| presets.genre_chain(id)),
    );
    for layer in layers {
        let own: Vec<Setting> = layer
            .into_iter()
            .filter(|s| !s.source.file.as_deref().is_some_and(is_core_file))
            .collect();
        check_names(&own, rules, &config.root, notes)?;
    }
    Ok(())
}

/// Whether `file` is a file of the core plugin, as a preset's provenance shows it.
fn is_core_file(file: &str) -> bool {
    file.starts_with(&format!("plugin:{RESERVED_ID}/"))
}

/// The names that the project's `styles` list holds.
fn listed_styles(config: &LoadedConfig) -> Vec<String> {
    config
        .project_value(&["styles"])
        .iter()
        .filter_map(Json::as_array)
        .flatten()
        .filter_map(Json::as_str)
        .map(str::to_owned)
        .collect()
}

/// The roots that the preflight walks: each listed style once, in first-seen order. The walk
/// resolves each root in full, so a style listed twice must not cost two resolutions.
fn preflight_roots(config: &LoadedConfig) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut roots = listed_styles(config);
    roots.retain(|name| seen.insert(name.clone()));
    roots
}

/// The first name in the project's `styles` list that names no style of `presets`. `lint`,
/// `rules` and `explain` refuse the same names through it.
pub(crate) fn unknown_style(config: &LoadedConfig, presets: &dyn Presets) -> Option<String> {
    listed_styles(config)
        .into_iter()
        .find(|name| presets.style(name).is_none())
}

/// Refuse a project `styles` list that reaches a bare style name that more than one of the
/// run's plugins, the core included, defines: a listed name or the parent of a listed style.
/// `lint`, `rules` and `explain` check it before [`unknown_style`], as genres are checked.
///
/// # Errors
/// `plugin-name-ambiguous` naming each qualified style, at the `styles` setting that won.
pub(crate) fn check_style_names(config: &LoadedConfig, rules: &Catalog) -> Result<(), CliError> {
    let Some(context) = rules.context() else {
        return Ok(());
    };
    let at = config
        .files
        .iter()
        .flat_map(|file| file.settings.iter())
        .rfind(|setting| setting.path == ["styles"])
        .and_then(|setting| place_of(&setting.source))
        .and_then(|(file, line, column)| {
            Some(slopvac_plugin_loader::Reference::new(
                file,
                u32::try_from(line.get()).ok()?,
                u32::try_from(column.get()).ok()?,
            ))
        });
    let roots = preflight_roots(config);
    let Err(err) = context.check_style_names(&roots, at.as_ref()) else {
        return Ok(());
    };
    match err.code() {
        Some(code) => Err(CliError::escaping(code, &err.to_string())),
        None => Ok(()),
    }
}

/// The names of every style that ships, for the unknown-style message.
pub(crate) fn shipped_styles() -> String {
    BuiltinSource::names()
        .map(str::to_owned)
        .chain(LEGACY.iter().map(|(name, _)| format!("core:{name}")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The compat styles, qualified as a config lists them, in the order of [`LEGACY`].
pub(crate) fn compat_style_names() -> Vec<String> {
    LEGACY
        .iter()
        .map(|(name, _)| format!("core:{name}"))
        .collect()
}

/// The name a config lists to ask for the 2.x levels of a profile: `core:legacy-normal`,
/// `core:legacy-strict` or `core:legacy-relaxed`, or the vocabulary companion of one, such as
/// `core:legacy-normal-vocabulary`. `slopvac migrate --preserve-behavior` writes them. Nothing
/// applies them by default (docs/contract/profiles.md, section 1).
pub(crate) fn legacy_name(listed: &str) -> Option<&'static Style> {
    let name = listed.strip_prefix("core:")?;
    LEGACY
        .iter()
        .any(|(known, _)| *known == name)
        .then(|| legacy_style(name))
}

/// Qualify the bare `categories` and `rules` keys of a shipped layer to the plugin `core`,
/// which owns every shipped preset. A plugin's layer comes qualified to its own plugin, so this
/// changes only a `core:legacy-*` style. A key written in a config file keeps its own spelling,
/// so the two never meet: a bare key that two plugins share stays ambiguous for a file and is
/// `core`'s for a preset.
fn qualified_to_core(mut layer: Vec<Setting>) -> Vec<Setting> {
    for setting in &mut layer {
        setting.qualify_to(RESERVED_ID);
    }
    layer
}

/// The styles, genres and configs of a run's plugins, the core's included, plus the
/// `core:legacy-<profile>` styles.
pub(crate) struct ShippedPresets {
    plugins: Arc<Plugins>,
}

impl ShippedPresets {
    /// The presets of `plugins`.
    pub(crate) const fn new(plugins: Arc<Plugins>) -> Self {
        Self { plugins }
    }

    /// The declared conflicts among the styles that `listed` activates, in the sequence that
    /// [`Presets::style_layers`] applies: runs of ordinary styles with their parents, and each
    /// legacy style at its place. A list that does not resolve has none; the run reports that
    /// failure elsewhere.
    pub(crate) fn style_conflicts(&self, listed: &[String]) -> Vec<slopvac_styles::Conflict> {
        let source = ShippedStyles(self.plugins.style_source());
        let mut applied = Vec::new();
        let mut run: Vec<String> = Vec::new();
        let flush = |run: &mut Vec<String>, applied: &mut Vec<(String, Style)>| {
            if let Ok(styles) = slopvac_styles::apply_order(run, &source) {
                applied.extend(styles);
            }
            run.clear();
        };
        for name in listed {
            if let Some(style) = legacy_name(name) {
                flush(&mut run, &mut applied);
                applied.push((name.clone(), style.clone()));
            } else {
                run.push(name.clone());
            }
        }
        flush(&mut run, &mut applied);
        slopvac_styles::conflicts(&applied, &source)
    }

    /// Refuse a bare name that two plugins define among the styles that the `styles` list
    /// `listed` reaches, its parents included, as [`Plugins::check_style_names`] does. A legacy
    /// style is no style of a plugin.
    pub(crate) fn check_style_names(
        &self,
        listed: &[String],
        at: Option<&slopvac_plugin_loader::Reference>,
    ) -> Result<(), slopvac_plugin_loader::RegistryError> {
        let ordinary: Vec<String> = listed
            .iter()
            .filter(|n| legacy_name(n).is_none())
            .cloned()
            .collect();
        self.plugins.check_style_names(&ordinary, at)
    }
}

/// The styles of the plugins plus the `core:legacy-*` styles, for conflict detection.
struct ShippedStyles<'a>(slopvac_plugin_loader::PluginStyles<'a>);

impl slopvac_styles::StyleSource for ShippedStyles<'_> {
    fn load(&self, name: &str) -> Result<Style, slopvac_styles::StyleError> {
        legacy_name(name).map_or_else(|| self.0.load(name), |style| Ok(style.clone()))
    }

    fn canonical(&self, name: &str) -> String {
        self.0.canonical(name)
    }
}

impl Presets for ShippedPresets {
    fn style(&self, name: &str) -> Option<Vec<Setting>> {
        match legacy_name(name) {
            Some(style) => Some(style.layer().to_vec()),
            None => self.plugins.style(name),
        }
        .map(qualified_to_core)
    }

    fn style_layers(&self, listed: &[String]) -> Vec<Vec<Setting>> {
        // Runs of ordinary styles go to the style stack together, so a shared parent
        // applies once. A legacy style is one layer at its place in the list.
        let mut layers = Vec::new();
        let mut run: Vec<String> = Vec::new();
        for name in listed {
            if let Some(style) = legacy_name(name) {
                if !run.is_empty() {
                    layers.extend(self.plugins.style_layers(&std::mem::take(&mut run)));
                }
                layers.push(style.layer().to_vec());
            } else {
                run.push(name.clone());
            }
        }
        if !run.is_empty() {
            layers.extend(self.plugins.style_layers(&run));
        }
        layers.into_iter().map(qualified_to_core).collect()
    }

    fn check_styles(&self, listed: &[String]) -> Result<(), PresetFailure> {
        let ordinary: Vec<String> = listed
            .iter()
            .filter(|n| legacy_name(n).is_none())
            .cloned()
            .collect();
        self.plugins.check_styles(&ordinary)
    }

    fn genre_settings(&self, listed: &[String]) -> bool {
        let ordinary: Vec<String> = listed
            .iter()
            .filter(|n| legacy_name(n).is_none())
            .cloned()
            .collect();
        listed
            .iter()
            .filter_map(|n| legacy_name(n))
            .all(|style| style.genre_settings)
            && self.plugins.genre_settings(&ordinary)
    }

    fn genre_chain(&self, name: &str) -> Vec<Vec<Setting>> {
        self.plugins
            .genre_chain(name)
            .into_iter()
            .map(qualified_to_core)
            .collect()
    }

    fn plugin_config(&self, name: &str) -> Option<PluginFile> {
        self.plugins.plugin_config(name)
    }
}

/// The presets of a run without synced plugins: the core plugin's.
#[must_use]
pub fn presets() -> &'static (dyn Presets + Send + Sync) {
    core_presets()
}

pub(crate) fn core_presets() -> &'static ShippedPresets {
    static PRESETS: OnceLock<ShippedPresets> = OnceLock::new();
    PRESETS.get_or_init(|| {
        ShippedPresets::new(Arc::new(
            #[expect(
                clippy::expect_used,
                reason = "the core plugin is compiled into the binary, so a failed load is a build defect"
            )]
            Plugins::core().expect("the embedded core plugin loads"),
        ))
    })
}

/// The genres a document can take: the registry that the engine chooses genres from.
pub(crate) fn genre_registry() -> &'static slopvac_context::GenreRegistry {
    static GENRES: OnceLock<slopvac_context::GenreRegistry> = OnceLock::new();
    GENRES.get_or_init(|| {
        #[expect(
            clippy::expect_used,
            reason = "the built-in genres are compiled into the binary, so a failed load is a build defect"
        )]
        slopvac_context::builtin_genres().expect("the built-in genres load")
    })
}

/// The context tags that the genres of a run declare. No plugin tagger may emit one.
#[expect(
    clippy::expect_used,
    reason = "the built-in genres are compiled into the binary, so a failed read is a build defect"
)]
pub(crate) fn declared_contexts() -> Vec<String> {
    genre_registry()
        .declared_context_tags()
        .expect("the built-in genres declare their contexts")
}

/// Check that the genre that a layer of `resolved` names is one the run's registry holds, as
/// the engine checks it before it lints the document, and return its key: the bare id of a
/// built-in genre and `<plugin>:<genre>` for a plugin's. `slopvac lint`, `--explain-config`,
/// the language server and `slopvac migrate` all build settings through
/// [`build_with_origins`], which calls this, so each refuses the same genre. `None` when no
/// layer names a genre. The last `[[genres]]` block that matches the document keeps its
/// contexts when a higher layer names another genre, so its name must not be ambiguous
/// either.
///
/// # Errors
/// `plugin-name-ambiguous` when the name, or the name of that `[[genres]]` block, is bare and
/// more than one of the run's plugins, the core included, has a genre of that name. Otherwise
/// `config-invalid-value` at the location of the `genre` key. That message names the
/// location and never the value, which is document or config text (policies.md, section
/// 1.7).
pub(crate) fn check_genre(
    resolved: &Resolved,
    catalog: &Catalog,
) -> Result<Option<String>, CliError> {
    let Some(name) = resolved.get(&["genre"]).and_then(Json::as_str) else {
        return Ok(None);
    };
    let place = resolved.source(&["genre"]).and_then(place_of);
    let context = catalog.context();
    if let Some(names) = context.map(crate::rule_catalog::RunContext::genre_names) {
        check_unambiguous(names, name, place)?;
        // The engine applies this block's contexts whichever layer picks the genre.
        if let Some(block) = resolved
            .history(&["genre"])
            .iter()
            .rfind(|c| c.source.layer == ConfigLayer::Override)
            && let Some(assigned) = block.value.as_str()
        {
            check_unambiguous(names, assigned, place_of(&block.source))?;
        }
    }
    let genres: &slopvac_context::GenreRegistry = match context {
        Some(context) => context.genres(),
        None => genre_registry(),
    };
    if let Some(key) = genres.key(name) {
        return Ok(Some(key.to_owned()));
    }
    Err(genre_unregistered(place))
}

/// The `config-invalid-value` refusal of a `genre` key at `place` that names no registered
/// genre. It names the place, never the value.
fn genre_unregistered(place: Option<(&str, NonZeroUsize, NonZeroUsize)>) -> CliError {
    let text = match place {
        Some((file, line, column)) => {
            slopvac_messages::render(&LintSettingsText::GenreUnregistered {
                location: format!("{file}:{line}:{column}"),
            })
        }
        None => slopvac_messages::render(&LintSettingsText::GenreUnregisteredUnplaced),
    };
    CliError::escaping(slopvac_config::Code::InvalidValue.as_str(), &text)
}

/// Check the genre of each `[[genres]]` block of `config` against `catalog`, as
/// [`check_genre`] checks it for a document that the block matches, so `slopvac validate`
/// refuses a block whether or not a document under it is checked.
///
/// # Errors
/// As [`check_genre`], for the first block whose genre is ambiguous or not registered.
pub(crate) fn check_genre_blocks(config: &LoadedConfig, catalog: &Catalog) -> Result<(), CliError> {
    let context = catalog.context();
    let genres: &slopvac_context::GenreRegistry = match context {
        Some(context) => context.genres(),
        None => genre_registry(),
    };
    let blocks = config.files.iter().flat_map(|file| file.blocks.iter());
    for setting in blocks
        .filter(|block| block.genre().is_some())
        .flat_map(|block| block.settings.iter())
        .filter(|setting| setting.path == ["genre"])
    {
        let Some(name) = setting.value.as_str() else {
            continue;
        };
        let place = place_of(&setting.source);
        if let Some(names) = context.map(crate::rule_catalog::RunContext::genre_names) {
            check_unambiguous(names, name, place)?;
        }
        if genres.key(name).is_none() {
            return Err(genre_unregistered(place));
        }
    }
    Ok(())
}

/// The file, line and column that `source` points at, when it names all three.
fn place_of(source: &ConfigSource) -> Option<(&str, NonZeroUsize, NonZeroUsize)> {
    Some((source.file.as_deref()?, source.line?, source.column?))
}

/// Refuse a bare genre `name` that more than one of the run's plugins has, with
/// `plugin-name-ambiguous` at `place` when it is known. A qualified name passes.
pub(crate) fn check_unambiguous(
    names: &slopvac_plugin_loader::Registry<()>,
    name: &str,
    place: Option<(&str, NonZeroUsize, NonZeroUsize)>,
) -> Result<(), CliError> {
    if name.contains(':') {
        return Ok(());
    }
    let at = place.and_then(|(file, line, column)| {
        Some(slopvac_plugin_loader::Reference::new(
            file,
            u32::try_from(line.get()).ok()?,
            u32::try_from(column.get()).ok()?,
        ))
    });
    let resolved = match &at {
        Some(at) => names.resolve_at(name, at),
        None => names.resolve(name),
    };
    if let Err(err) = resolved
        && let Some(code) = err.code()
    {
        return Err(CliError::escaping(code, &err.to_string()));
    }
    Ok(())
}

/// What the document's own `slopvac:` front-matter block and inline directives read as, with
/// their diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentBlocks {
    /// The `slopvac:` front-matter block.
    pub front_matter: FrontMatterRead,
    /// The inline directives.
    pub directives: FrontMatterRead,
}

impl DocumentBlocks {
    /// Read the document `text` of the engine kind `kind`, shown as `shown`, under the policy
    /// of `config` (the core policy when `config` is `None`).
    ///
    /// A standalone HTML file has no front matter, as the engine reads it, so a block at its
    /// top is prose and only its inline directives count. Every reader of a document's own
    /// settings goes through here, so lint, `--explain-config` and the language server agree.
    #[must_use]
    pub fn read(text: &str, shown: &str, kind: Kind, config: Option<&LoadedConfig>) -> Self {
        let policy = config.map_or_else(Policy::core, Policy::from_config);
        let front_matter = kind != Kind::Html;
        let blocks = slopvac_config::document::Blocks::read(text, shown, front_matter, &policy);
        Self {
            front_matter: blocks.front_matter,
            directives: blocks.directives,
        }
    }

    /// The genre the document declares for itself
    /// ([`slopvac_config::document::declared_genre`]).
    #[must_use]
    pub fn declared_genre(&self) -> Option<String> {
        slopvac_config::document::declared_genre(&self.front_matter, &self.directives)
    }
}

/// The settings a document carries itself: its `slopvac:` front-matter block and its inline
/// directives, each already limited by the project's `[frontmatter] allow` list. A block with
/// a diagnostic contributes nothing, and the run reports the diagnostic elsewhere.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocumentLayers {
    front_matter: Vec<Setting>,
    directives: Vec<Setting>,
    /// The genre that the engine chose for the document, with its source. When no layer names
    /// a genre, it supplies the genre layer and the genre of the settings.
    detected_genre: Option<GenreResult>,
}

impl DocumentLayers {
    /// Read the layers of the document `text` of the engine kind `kind`, shown as `shown`,
    /// under the policy of `config` (the core policy when `config` is `None`). See
    /// [`DocumentBlocks::read`].
    #[must_use]
    pub fn read(text: &str, shown: &str, kind: Kind, config: Option<&LoadedConfig>) -> Self {
        Self::from_blocks(&DocumentBlocks::read(text, shown, kind, config))
    }

    /// The layers of blocks that were read already.
    #[must_use]
    pub fn from_blocks(blocks: &DocumentBlocks) -> Self {
        Self {
            front_matter: blocks.front_matter.settings.clone(),
            directives: blocks.directives.settings.clone(),
            detected_genre: None,
        }
    }

    /// The same layers with the genre that the engine chose for the document.
    #[must_use]
    pub fn with_detected_genre(mut self, genre: Option<GenreResult>) -> Self {
        self.detected_genre = genre;
        self
    }

    /// The genre that the engine chose for the document, if it was asked.
    #[must_use]
    pub fn detected_genre(&self) -> Option<&GenreResult> {
        self.detected_genre.as_ref()
    }
}

/// The `[[genres]]` assignments of `config`, in the order they apply, for the engine to match
/// against each document's root-relative path.
#[must_use]
pub fn genre_assignments(config: &LoadedConfig) -> Vec<GenreAssignment> {
    config
        .genre_assignments()
        .into_iter()
        .map(|(files, genre)| GenreAssignment {
            files: files.to_vec(),
            genre: genre.to_owned(),
        })
        .collect()
}

/// Each key of `resolved` with its final value and the values it replaced, for
/// `--explain-config`. A `categories` or `rules` key is grouped under the catalogue entry it
/// names, so `x`, `core:x` and a shipped preset's `core:x` are one entry with one history. The
/// entry shows under its qualified id (`<plugin>:<id>`), whichever way a layer spelled it. A
/// key that names no entry, or more than one, keeps its own spelling, the one of the
/// contribution that won. A shipped preset's bare keys load as `core:<key>` (see
/// `qualified_to_core`); when such a key names no entry it shows as the preset's author wrote it.
pub(crate) fn explain(
    resolved: &Resolved,
    catalog: &Catalog,
    run_mode: Option<&slopvac_config::Explained>,
) -> Vec<slopvac_config::Explained> {
    let mut explained = explain_layers(resolved, catalog);
    if let Some(run) = run_mode
        && let Some(entry) = explained.iter_mut().find(|e| e.path == "mode")
    {
        *entry = run.clone();
    }
    add_profile_thresholds(&mut explained);
    explained
}

/// The thresholds that the profile supplies, each as a key of its own with the origin of
/// `profile.name`, the layer that chose the profile. A threshold that a layer sets keeps its
/// own entry, and a profile with no value for a threshold adds none. `max_unicode_dashes` is
/// 0 in every profile (profiles.md, section 2).
fn add_profile_thresholds(explained: &mut Vec<slopvac_config::Explained>) {
    let Some(profile) = explained.iter().find(|e| e.path == "profile.name") else {
        return;
    };
    let name = profile.value.as_str().unwrap_or("normal").to_owned();
    let source = profile.source.clone();
    let (density, errors, score) = profile_thresholds(&name);
    let supplied = [
        ("thresholds.max_errors", errors.map(Json::from)),
        (
            "thresholds.max_total_per_100_words",
            density.map(Json::from),
        ),
        ("thresholds.max_unicode_dashes", Some(Json::from(0))),
        ("thresholds.min_score", score.map(Json::from)),
    ];
    for (path, value) in supplied {
        let Some(value) = value else { continue };
        if explained.iter().any(|e| e.path == path) {
            continue;
        }
        let at = explained.partition_point(|e| e.path.split('.').lt(path.split('.')));
        explained.insert(
            at,
            slopvac_config::Explained {
                path: path.to_owned(),
                value,
                source: source.clone(),
                overridden: Vec::new(),
            },
        );
    }
}

fn explain_layers(resolved: &Resolved, catalog: &Catalog) -> Vec<slopvac_config::Explained> {
    resolved.explain_grouped(|path, contribution| {
        let mut shown = path.to_vec();
        let mut group = path.to_vec();
        let mut rank = 0;
        let mut fallback = None;
        if let [head, key, ..] = shown.as_mut_slice()
            && (head == "categories" || is_rule_map(head))
        {
            rank = spelling_rank(key);
            // A preset key keeps the spelling its author wrote, whether or not it resolves.
            if is_inherited(contribution.source.layer)
                && let Some(bare) = key.strip_prefix(&format!("{RESERVED_ID}:"))
            {
                fallback = Some(path.to_vec());
                *key = bare.to_owned();
            }
            // An entry that names one catalogue entry shows under that entry's qualified id,
            // whichever way a layer spelled it, so every key reads one way.
            if let Some(identity) = identity_of(catalog, head, &path[1]) {
                group[1].clone_from(&identity);
                *key = identity;
                fallback = None;
            }
        }
        let key = GroupedKey::new(group, shown, rank);
        match fallback {
            Some(fallback) => key.with_fallback(fallback),
            None => key,
        }
    })
}

/// The rank of a spelling of a `categories` or `rules` key when one layer writes a key more
/// than one way: the qualified spelling (0) wins over the bare one (1). `build` lists the
/// spellings it reads in this order, and `explain` ranks by it, so both report one value.
fn spelling_rank(key: &str) -> usize {
    usize::from(!key.contains(':'))
}

/// `spellings` in the order that wins a tie, by [`spelling_rank`].
fn by_rank<T>(mut spellings: Vec<(&str, T)>) -> Vec<T> {
    spellings.sort_by_key(|(key, _)| spelling_rank(key));
    spellings.into_iter().map(|(_, v)| v).collect()
}

/// The `<plugin>:<id>` of the one category or rule that `key` names under `section`.
fn identity_of(catalog: &Catalog, section: &str, key: &str) -> Option<String> {
    match section {
        "categories" => match catalog.categories_named(key).as_slice() {
            [(plugin, category)] => Some(format!("{}:{}", plugin.as_str(), category.id().as_str())),
            _ => None,
        },
        "rules" | RULE_THRESHOLDS => match catalog.rules_named(key).as_slice() {
            [rule] => Some(rule.id().as_str().to_owned()),
            _ => None,
        },
        _ => None,
    }
}

/// The merged settings of the file at `rel`, with the layers of its own document and the
/// styles and genre chains of `presets`, the run's (`Catalog::presets`).
#[must_use]
pub fn resolve(
    config: &LoadedConfig,
    rel: &Path,
    layers: &DocumentLayers,
    presets: &dyn Presets,
) -> Resolved {
    // Detection names a genre of the run, not user text: a core genre is `core:<id>` here, so a
    // plugin genre of the same bare name cannot make it ambiguous. Reports keep the bare id.
    let detected = layers.detected_genre.as_ref().map(|g| {
        let id = g.id.as_str();
        if id.contains(':') {
            id.to_owned()
        } else {
            format!("{RESERVED_ID}:{id}")
        }
    });
    config.resolve_detecting(
        rel,
        &Inputs {
            presets,
            front_matter: &layers.front_matter,
            directives: &layers.directives,
            cli: &[],
            env: &[],
        },
        detected.as_deref(),
    )
}

/// The engine level that a config level sets for a rule.
///
/// `ConfigLevel` is non-exhaustive, so a variant added later reaches the wildcard arm. That arm
/// returns `None`, so this config entry sets no level for the rule.
fn engine_level(level: ConfigLevel) -> Option<Level> {
    match level {
        ConfigLevel::Off => Some(Level::Off),
        ConfigLevel::On(severity) => Some(Level::On(severity)),
        _ => None,
    }
}

/// The level a config word names, or `None` for a word that names none. The spellings come
/// from [`WordLevel::ALL`], the one declaration.
pub(crate) fn level_of(name: &str) -> Option<Level> {
    word_level(name).map(engine_of)
}

fn word_level(name: &str) -> Option<WordLevel> {
    WordLevel::ALL.into_iter().find(|l| l.as_str() == name)
}

fn engine_of(level: WordLevel) -> Level {
    match level {
        WordLevel::Error => Level::On(Severity::Error),
        WordLevel::Warning => Level::On(Severity::Warning),
        WordLevel::Suggestion => Level::On(Severity::Suggestion),
        WordLevel::Off => Level::Off,
    }
}

fn word_of(level: Level) -> WordLevel {
    match level {
        Level::Off => WordLevel::Off,
        Level::On(Severity::Suggestion) => WordLevel::Suggestion,
        Level::On(Severity::Warning) => WordLevel::Warning,
        Level::On(Severity::Error) => WordLevel::Error,
    }
}

fn number(resolved: &Resolved, path: &[&str]) -> Option<f64> {
    resolved.get(path).and_then(Json::as_f64)
}

fn count(resolved: &Resolved, path: &[&str]) -> Option<usize> {
    resolved
        .get(path)
        .and_then(Json::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// Strength of a level: `ALL` lists strongest first, so the rank counts from its end.
fn rank(level: WordLevel) -> usize {
    let at = WordLevel::ALL.iter().position(|l| *l == level).unwrap_or(0);
    WordLevel::ALL.len() - 1 - at
}

/// The config word for `level`: `off`, `suggestion`, `warning` or `error`.
pub(crate) fn level_word(level: Level) -> &'static str {
    word_of(level).as_str()
}

/// Raise `level` to `floor`. `off` as the floor sets none.
fn floored(level: Level, floor: Option<&str>) -> Level {
    let (Level::On(_), Some(floor)) = (level, floor) else {
        return level;
    };
    match word_level(floor) {
        Some(f)
            if matches!(f, WordLevel::Error | WordLevel::Warning)
                && rank(word_of(level)) < rank(f) =>
        {
            engine_of(f)
        }
        _ => level,
    }
}

/// Move `level` along suggestion, warning, error by `shift`. `off` stays off.
pub(crate) fn shifted(level: Level, shift: i64) -> Level {
    const RANKS: [Severity; 3] = [Severity::Suggestion, Severity::Warning, Severity::Error];
    let Level::On(severity) = level else {
        return level;
    };
    let Some(at) = RANKS.iter().position(|r| *r == severity) else {
        return level;
    };
    let top = i64::try_from(RANKS.len() - 1).unwrap_or(0);
    let to = (i64::try_from(at).unwrap_or(0) + shift).clamp(0, top);
    Level::On(RANKS[usize::try_from(to).unwrap_or(0)])
}

/// Thresholds: the profile's, then the config's, then the command line's.
fn apply_thresholds(settings: &mut Settings, profile: &str, resolved: &Resolved, cli: &Overrides) {
    let (density, errors, score) = profile_thresholds(profile);
    let t = &mut settings.thresholds;
    t.max_total_per_100_words =
        number(resolved, &["thresholds", "max_total_per_100_words"]).or(density);
    t.max_errors = count(resolved, &["thresholds", "max_errors"]).or(errors);
    t.max_warnings = count(resolved, &["thresholds", "max_warnings"]);
    t.min_score = number(resolved, &["thresholds", "min_score"]).or(score);
    t.max_unicode_dashes =
        Some(count(resolved, &["thresholds", "max_unicode_dashes"]).unwrap_or(0));
    if let Some(n) = cli.min_score {
        t.min_score = Some(n);
    }
    if let Some(n) = cli.max_per_100_words {
        t.max_total_per_100_words = Some(n);
    }
}

fn internal(what: &str, err: impl std::fmt::Display) -> CliError {
    let text = LintSettingsText::SettingsInvalid {
        what: what.to_owned(),
        detail: err.to_string(),
    };
    CliError::escaping(text.code(), &slopvac_messages::render(&text))
}

/// What a `--category` or `--disable` name selects, with the plugin resolved.
enum Selected {
    /// A category, by the name a report gives it.
    Category(CategoryName),
    /// A rule.
    Rule(RuleId),
}

/// What a `--category` or `--disable` name selects: a category, or a rule in either form.
/// A qualified name keeps its plugin, and a bare name that two plugins share is an error. A
/// name that `rules` does not define is an error unless `checked`: the run found it in another
/// catalogue of its plugin sets ([`check_selection`]), so it selects nothing here.
fn selected(rules: &Catalog, names: &[String], checked: bool) -> Result<Vec<Selected>, CliError> {
    let mut out = Vec::new();
    for name in names {
        match select_one(rules, name)? {
            Some(selected) => out.push(selected),
            None if checked => {}
            None => return Err(selection_unknown(name)),
        }
    }
    Ok(out)
}

/// What the `--category` or `--disable` name `name` selects in `rules`, `None` when it
/// defines no such category or rule.
fn select_one(rules: &Catalog, name: &str) -> Result<Option<Selected>, CliError> {
    // A renamed rule id is read as the new one; `override_notices` reports it.
    let name = slopvac_model::renamed_rule(name).map_or(name, |new| new);
    if let Some(category) = category_of(rules, name)? {
        return Ok(Some(Selected::Category(category)));
    }
    Ok(rule_id_of(rules, name)?.map(Selected::Rule))
}

/// The usage error of a `--category` or `--disable` name that selects nothing.
fn selection_unknown(name: &str) -> CliError {
    let name = slopvac_model::renamed_rule(name).map_or(name, |new| new);
    IoMessage::usage(&IoMessage::SelectionUnknown {
        name: format!("{name:?}"),
    })
}

/// Check each `--category` and `--disable` name of `cli` against `catalogs`, the catalogues
/// of a run's plugin sets: each name must select in at least one of them, or be qualified
/// with a plugin of `failed`, which a config lists though its set did not load. A bare
/// name that two plugins of one catalogue share is an error.
///
/// # Errors
/// The usage error of the first name that no catalogue defines, or the ambiguity error of a
/// name.
pub(crate) fn check_selection(
    catalogs: &[&Catalog],
    failed: &std::collections::BTreeSet<String>,
    cli: &Overrides,
) -> Result<(), CliError> {
    for name in cli.disable.iter().chain(&cli.only_categories) {
        let mut found = name
            .split_once(':')
            .is_some_and(|(plugin, _)| failed.contains(plugin));
        for rules in catalogs {
            found |= select_one(rules, name)?.is_some();
        }
        if !found {
            return Err(selection_unknown(name));
        }
    }
    Ok(())
}

/// Whether the level came from a rule definition, a style or the genre chain, which the
/// profile's `severity_shift` moves. A level that a config `rules` or `categories` entry
/// sets is final.
fn is_inherited(layer: ConfigLayer) -> bool {
    matches!(
        layer,
        ConfigLayer::Core | ConfigLayer::Style | ConfigLayer::Genre
    )
}

/// The settings of a file before any category or rule is set: profile, genre, thresholds and
/// the severity shift. A genre that a layer names is `explicit`. Otherwise the genre is the one
/// the engine chose for the document, `detected` or `default` as it says, and without one the
/// registry's default genre.
fn base_settings(
    catalog: &Catalog,
    resolved: &Resolved,
    detected: Option<&GenreResult>,
    sources: Vec<ConfigSource>,
    cli: &Overrides,
    key: GenreKey,
) -> Result<Settings, CliError> {
    let profile = resolved
        .get(&["profile", "name"])
        .and_then(Json::as_str)
        .unwrap_or("normal");
    let named = match key {
        GenreKey::Checked => resolved.get(&["genre"]).and_then(Json::as_str),
        GenreKey::Ignored => None,
    };
    let genre = match (named, detected) {
        (Some(_), _) => {
            // A qualified name resolves through the run's genres: a plugin genre stays
            // `<plugin>:<genre>`, and a built-in one, even written `core:<genre>`, is bare.
            let key = check_genre(resolved, catalog)?.unwrap_or_default();
            GenreResult {
                id: GenreRef::new(key).map_err(|e| internal("genre", e))?,
                source: GenreSource::Explicit,
                reasons: Vec::new(),
            }
        }
        (None, Some(chosen)) => GenreResult {
            id: chosen.id.clone(),
            source: chosen.source,
            reasons: Vec::new(),
        },
        (None, None) => GenreResult {
            id: GenreRef::new(DEFAULT_GENRE).map_err(|e| internal("genre", e))?,
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    };
    let mut settings = Settings::new(
        NonEmptyString::new(profile).map_err(|e| internal("profile", e))?,
        genre,
    );
    settings.config_sources = sources;
    if let Some(mode) = cli.mode {
        settings.mode = mode;
    } else if cli.config_mode {
        settings.mode = mode_of(resolved);
    }
    settings.genre_settings = resolved.genre_settings();
    apply_thresholds(&mut settings, profile, resolved, cli);
    settings.severity_shift = severity_shift(resolved);
    Ok(settings)
}

/// The profile's `severity_shift`, or 0 when no layer sets one.
pub(crate) fn severity_shift(resolved: &Resolved) -> i64 {
    resolved
        .get(&["profile", "severity_shift"])
        .and_then(Json::as_i64)
        .unwrap_or(0)
}

/// The paths of the category's `minimum_severity`, one for each key that names the category.
fn floor_paths<'k>(category: &CategoryKey<'k>) -> Vec<Vec<&'k str>> {
    let mut paths = vec![(
        category.qualified,
        vec!["categories", category.qualified, "minimum_severity"],
    )];
    if let Some(bare) = category.bare {
        paths.push((bare, vec!["categories", bare, "minimum_severity"]));
    }
    by_rank(paths)
}

/// The category's `minimum_severity`, read by every key that names the category.
pub(crate) fn category_floor<'r>(
    resolved: &'r Resolved,
    category: &CategoryKey<'r>,
) -> Option<&'r str> {
    resolved
        .get_by_any(&floor_paths(category))
        .and_then(Json::as_str)
}

/// The layer and location that set the category's `minimum_severity`.
pub(crate) fn floor_source<'r>(
    resolved: &'r Resolved,
    category: &CategoryKey<'r>,
) -> Option<&'r ConfigSource> {
    resolved.source_by_any(&floor_paths(category))
}

/// The config keys that name one category: its qualified key, and the bare key when no other
/// plugin ships the same id.
pub(crate) struct CategoryKey<'a> {
    /// `<plugin>:<category>`.
    pub(crate) qualified: &'a str,
    /// The category id, when a bare key may name it.
    pub(crate) bare: Option<&'a str>,
    /// The rules of the category ship off. Only a config `rules` or `categories` entry turns
    /// one on. A genre or style level does not.
    pub(crate) off_by_default: bool,
}

/// The level that a layer gives one rule, as lint applies it.
pub(crate) struct LayeredLevel {
    /// The level after the profile shift and the category floor. `None` when the layer's
    /// level is one this build does not know, so the rule keeps the level of its definition.
    pub(crate) level: Option<Level>,
    /// The entry that won, with its layer and location.
    pub(crate) named: ResolvedLevel,
    /// What decided the final level.
    pub(crate) decided: Decided,
}

/// What decided the final level of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decided {
    /// The entry that won: its level stands, or the floor gives the same level.
    Entry,
    /// The profile's `severity_shift`: the floored level differs from the floored level
    /// without the shift.
    Shift,
    /// The category's `minimum_severity`: the shift changed nothing, and the floor raised the
    /// level with the shift or without it.
    Floor,
}

/// The level that the layers give `rule`, or `None` when no layer names it or its category.
///
/// `bare_rule` says whether the rule's local id may name it as a bare key. The order follows
/// `docs/contract/config.md`, section 1.2: the level the layers pick, unfloored; then the
/// profile's `severity_shift` when that level comes from a rule definition, a style or the
/// genre chain; then the category's `minimum_severity` when a category entry set the level. A
/// level that a config `rules` or `categories` entry sets is final, and the shift leaves it.
pub(crate) fn layered_level(
    resolved: &Resolved,
    rule: &slopvac_rules::LoadedRule,
    category: &CategoryKey<'_>,
    bare_rule: bool,
    shift: i64,
    floor: Option<&str>,
) -> Option<LayeredLevel> {
    let id = rule.id();
    // A judgement rule has no finding to grade: a category entry never sets its level, only
    // a `rules` entry does (docs/contract/profiles.md).
    let mut categories: Vec<(&str, &str)> = Vec::new();
    if rule.kind() != MatchKind::Judgement {
        categories.push((category.qualified, category.qualified));
        if let Some(bare) = category.bare {
            categories.push((bare, bare));
        }
    }
    let categories = by_rank(categories);
    let mut keys = vec![(id.as_str(), id.as_str())];
    if bare_rule {
        keys.push((id.local(), id.local()));
    }
    let keys = by_rank(keys);
    let named = resolved.level_by_any_unfloored(&keys, &categories)?;
    let inherited = is_inherited(named.source.layer);
    if inherited && category.off_by_default {
        return None;
    }
    let by_category = named.from == LevelFrom::Category;
    let floor_of = |l: Level| if by_category { floored(l, floor) } else { l };
    let outcome = engine_level(named.level).map(|base| {
        let moved = if inherited {
            shifted(base, shift)
        } else {
            base
        };
        let level = floor_of(moved);
        let unshifted = floor_of(base);
        // The shift decides when the floored level differs without it. Otherwise the floor
        // decides when it raised the level, shifted or not.
        let decided = if level != unshifted {
            Decided::Shift
        } else if level != moved || unshifted != base {
            Decided::Floor
        } else {
            Decided::Entry
        };
        (level, decided)
    });
    Some(LayeredLevel {
        level: outcome.map(|(level, _)| level),
        named,
        decided: outcome.map_or(Decided::Entry, |(_, decided)| decided),
    })
}

/// Whether the layers set the category's own `severity` entry to off. It reads the category
/// keys as [`layered_level`] reads them. The profile's `severity_shift` and the category's
/// `minimum_severity` never move `off`, so neither one enters here.
fn category_is_off(resolved: &Resolved, category: &CategoryKey<'_>) -> bool {
    let mut keys = vec![(category.qualified, category.qualified)];
    if let Some(bare) = category.bare {
        keys.push((bare, bare));
    }
    resolved
        .level_by_any_unfloored(&[], &by_rank(keys))
        .is_some_and(|named| engine_level(named.level) == Some(Level::Off))
}

/// The score weight of a category: 0 when the command line or the layers turn the category
/// off, otherwise the weight at `paths`, or `None` to keep the weight of the rule data.
fn category_weight<'a>(
    resolved: &'a Resolved,
    category: &CategoryKey<'_>,
    paths: &[Vec<&'a str>],
    off_on_the_command_line: bool,
) -> Option<f64> {
    if off_on_the_command_line || category_is_off(resolved, category) {
        return Some(0.0);
    }
    resolved.get_by_any(paths).and_then(Json::as_f64)
}

/// The categories that `--disable` or `--category` turns off as a whole, by the name a report
/// gives each: `--disable` names the category, or a `--category` list names neither the
/// category nor a rule in it. A rule set may carry its own copy of a category that another set
/// also carries (the spelling set's `ste-words`), so the decision reads every copy: a rule
/// that `--category` names in any copy keeps the whole category on. A rule that either flag
/// names turns off at most that rule or the rest of its category, never the whole category.
fn turned_off_on_the_command_line(
    rules: &Catalog,
    disabled: &[Selected],
    only: &[Selected],
    only_given: bool,
) -> HashSet<CategoryName> {
    let copies = || {
        rules.sets().iter().flat_map(|set| {
            set.categories()
                .iter()
                .map(move |c| (CategoryName::of(set.plugin(), c.id()), c))
        })
    };
    let kept: HashSet<CategoryName> = copies()
        .filter(|(name, category)| {
            only.iter().any(|n| match n {
                Selected::Category(c) => c == name,
                Selected::Rule(r) => category.rules().iter().any(|rule| rule.id() == r),
            })
        })
        .map(|(name, _)| name)
        .collect();
    copies()
        .map(|(name, _)| name)
        .filter(|name| {
            let disabled_whole = disabled
                .iter()
                .any(|n| matches!(n, Selected::Category(c) if c == name));
            disabled_whole || (only_given && !kept.contains(name))
        })
        .collect()
}

/// What the layers say about the level of one rule.
struct RuleLevel {
    /// The level a layer set, after the profile shift and the category floor.
    level: Option<Level>,
    /// Whether a config `rules` entry named the rule.
    named_by_config: bool,
    /// The layer and location that set the level, when one did.
    source: Option<ConfigSource>,
}

/// Whether a bare config key `local` names the rule of that local id: exactly one rule has
/// it. Lint and rule inspection both decide a bare rule key with this, so the two agree on a
/// shared id and on a removed core id, which names no rule (`Catalog::rules_named`).
pub(crate) fn bare_rule_key(rules: &Catalog, local: &str) -> bool {
    rules.rules_named(local).len() == 1
}

/// The level that the config gives one rule, and whether a config `rules` entry named it.
///
/// Only a `rules` entry from a config layer counts as naming the rule: a category entry, a
/// preset, a style and the genre chain turn rules on without naming them.
fn rule_level(
    rules: &Catalog,
    resolved: &Resolved,
    rule: &slopvac_rules::LoadedRule,
    category: &CategoryKey<'_>,
    shift: i64,
    floor: Option<&str>,
) -> RuleLevel {
    let bare_rule = bare_rule_key(rules, rule.id().local());
    let Some(LayeredLevel { level, named, .. }) =
        layered_level(resolved, rule, category, bare_rule, shift, floor)
    else {
        // No layer names the rule: the engine shifts its genre or definition level.
        return RuleLevel {
            level: None,
            named_by_config: false,
            source: None,
        };
    };
    let by_config = named.from == LevelFrom::Rule && !is_inherited(named.source.layer);
    RuleLevel {
        named_by_config: by_config && level.is_some(),
        level,
        source: Some(named.source),
    }
}

/// The threshold that the layers give a metric rule in `rule_thresholds`, read as
/// [`rule_level`] reads its `rules` key: the highest layer wins, and in one layer the qualified
/// key wins over the bare one. `None` for a rule of another kind, or when no layer sets one.
fn rule_threshold(
    rules: &Catalog,
    resolved: &Resolved,
    rule: &slopvac_rules::LoadedRule,
) -> Option<f64> {
    if rule.kind() != MatchKind::Metric {
        return None;
    }
    let id = rule.id();
    let mut keys = vec![(id.as_str(), vec![RULE_THRESHOLDS, id.as_str()])];
    if bare_rule_key(rules, id.local()) {
        keys.push((id.local(), vec![RULE_THRESHOLDS, id.local()]));
    }
    resolved.get_by_any(&by_rank(keys)).and_then(Json::as_f64)
}

/// A rule whose level a layer set, with that level and the layer that set it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RuleOrigin {
    /// The qualified id.
    pub(crate) id: RuleId,
    /// The level lint applies to the rule.
    pub(crate) level: Level,
    /// Where the level came from.
    pub(crate) source: ConfigSource,
}

/// Build the engine settings for a file from its resolved config.
///
/// `sources` is copied to each report document.
///
/// # Errors
/// `usage` for a `--category` or `--disable` name that the catalogue lacks, and
/// `ambiguous-category` or `ambiguous-rule` for a bare name that more than one plugin ships.
pub fn build(
    rules: &Catalog,
    resolved: &Resolved,
    sources: Vec<ConfigSource>,
    cli: &Overrides,
) -> Result<Settings, CliError> {
    build_with_origins(rules, resolved, None, sources, cli).map(|(settings, _)| settings)
}

/// [`build`], and the rules whose level a layer set, each with that layer. `--explain-config`
/// reads them, so it shows the levels lint applies.
///
/// # Errors
/// As [`build`].
pub(crate) fn build_with_origins(
    rules: &Catalog,
    resolved: &Resolved,
    detected: Option<&GenreResult>,
    sources: Vec<ConfigSource>,
    cli: &Overrides,
) -> Result<(Settings, Vec<RuleOrigin>), CliError> {
    build_keyed(rules, resolved, detected, sources, cli, GenreKey::Checked)
}

/// The settings of the probe engine that reads the documents of a config and detects the
/// genre of each. They come from one file's resolved config, and the genre that a layer names
/// for that file is left out: it decides neither the parse nor the genres of the other
/// documents, and each document's own settings still check it through [`build_with_origins`].
///
/// # Errors
/// As [`build`].
pub(crate) fn build_probe(
    rules: &Catalog,
    resolved: &Resolved,
    sources: Vec<ConfigSource>,
    cli: &Overrides,
) -> Result<Settings, CliError> {
    build_keyed(rules, resolved, None, sources, cli, GenreKey::Ignored).map(|(s, _)| s)
}

/// Whether the settings take the genre that a layer names, checked, or leave it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenreKey {
    Checked,
    Ignored,
}

fn build_keyed(
    rules: &Catalog,
    resolved: &Resolved,
    detected: Option<&GenreResult>,
    sources: Vec<ConfigSource>,
    cli: &Overrides,
    key: GenreKey,
) -> Result<(Settings, Vec<RuleOrigin>), CliError> {
    let mut settings = base_settings(rules, resolved, detected, sources, cli, key)?;
    settings.off_by_default.clone_from(rules.off_by_default());
    let mut origins = Vec::new();

    let shift = severity_shift(resolved);
    let disabled = selected(rules, &cli.disable, cli.selection_checked)?;
    let only = selected(rules, &cli.only_categories, cli.selection_checked)?;
    // A `--category` list that names only what another catalogue of the run defines still
    // limits this one: nothing here runs.
    let only_given = !cli.only_categories.is_empty();
    let off_on_the_command_line =
        turned_off_on_the_command_line(rules, &disabled, &only, only_given);
    let categories = rules
        .sets()
        .iter()
        .flat_map(|set| set.categories().iter().map(move |c| (set.plugin(), c)));
    for (plugin, category) in categories {
        let name = category.id().as_str();
        let qualified = format!("{plugin}:{name}");
        let reported = CategoryName::of(plugin, category.id());
        // A bare key names this category only when no other plugin ships the same id. The
        // shipped presets are qualified to `core` when they load.
        let bare_category = rules.categories_named(name).len() == 1;
        let field = |f: &'static str| {
            let mut paths = vec![(
                qualified.as_str(),
                vec!["categories", qualified.as_str(), f],
            )];
            if bare_category {
                paths.push((name, vec!["categories", name, f]));
            }
            by_rank(paths)
        };
        // `"none"` clears the budget; it is stored as null and must not fall back to the
        // budget in the rule data.
        let budget = resolved.get_by_any(&field("max_per_100_words"));
        let key = CategoryKey {
            qualified: &qualified,
            bare: bare_category.then_some(name),
            off_by_default: settings.off_by_default.contains(&reported),
        };
        let floor = category_floor(resolved, &key);
        // An off category counts for nothing in the score, as in 2.x (docs/contract/profiles.md,
        // M7), so it weighs 0 whatever weight a layer gives it. That holds for a category that
        // the layers set off and for one that `--disable` or `--category` turns off. Its dials
        // get the weight and no level: the engine takes a category level as the level of each
        // rule without one, so `off` there would also turn off the category's judgement rules,
        // and a category entry never sets a judgement rule's level (see `layered_level`). The
        // other rules of the category are off through `rule_levels` below. Every copy of a
        // category reads the same layers and flags under the same name, so the first copy sets
        // its dials for all of them.
        let off = off_on_the_command_line.contains(&reported);
        let weight = category_weight(resolved, &key, &field("weight"), off);
        settings
            .categories
            .entry(reported.clone())
            .or_insert_with(|| {
                CategoryDials::default()
                    .with_weight(weight)
                    .with_max_per_100_words(budget.and_then(Json::as_f64))
                    .with_budget_cleared(budget.is_some_and(Json::is_null))
            });
        for rule in category.rules() {
            let id = rule.id();
            let RuleLevel {
                level,
                named_by_config,
                source,
            } = rule_level(rules, resolved, rule, &key, shift, floor);
            settings
                .rule_thresholds
                .extend(rule_threshold(rules, resolved, rule).map(|t| (id.clone(), t)));
            if let Some(level) = level {
                settings.rule_levels.insert(id.clone(), level);
                if let Some(source) = source {
                    origins.push(RuleOrigin {
                        id: id.clone(),
                        level,
                        source,
                    });
                }
            }
            let hit = |list: &[Selected]| {
                list.iter().any(|n| match n {
                    Selected::Category(c) => *c == reported,
                    Selected::Rule(r) => r == id,
                })
            };
            if hit(&disabled) || (only_given && !hit(&only)) {
                settings.rule_levels.insert(id.clone(), Level::Off);
            }
            let named_by_only = only
                .iter()
                .any(|n| matches!(n, Selected::Rule(r) if r == id));
            let on = settings
                .rule_levels
                .get(id)
                .is_none_or(|l| *l != Level::Off);
            if on && (named_by_only || (named_by_config && level.is_some())) {
                settings.named_rules.insert(id.clone());
            }
        }
    }

    if let Some(words) = resolved.get(&["terms", "allow"]).and_then(Json::as_array) {
        settings.allowed_words = words
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
    }
    Ok((settings, origins))
}

/// The `config_sources` of a document: the built-in defaults, then each config file.
#[must_use]
pub fn config_sources(files: &[(String, bool)]) -> Vec<ConfigSource> {
    let mut out = vec![ConfigSource {
        layer: ConfigLayer::Core,
        file: None,
        line: None,
        column: None,
    }];
    out.extend(files.iter().map(|(display, extended)| ConfigSource {
        layer: if *extended {
            ConfigLayer::Extends
        } else {
            ConfigLayer::Project
        },
        file: Some(display.clone()),
        line: None,
        column: None,
    }));
    out
}

#[cfg(test)]
pub(crate) mod tests {

    /// A run checks the keys of a plugin's genres but not those of the core's, so a built-in
    /// genre that names no rule or category of the core would be read and then ignored. Every
    /// built-in genre's chain is checked here, as a run checks a plugin's.
    #[test]
    fn every_built_in_genre_names_only_core_rules_and_categories() {
        let rules = Catalog::load().expect("the rules load");
        let mut unknown = Vec::new();
        for id in super::genre_registry().ids() {
            let layers = super::core_presets().genre_chain(id);
            assert!(!layers.is_empty(), "the genre {id} has no chain");
            for layer in layers {
                let mut notes = RuleNotes::default();
                check_names(&layer, &rules, Path::new("."), &mut notes)
                    .unwrap_or_else(|located| panic!("the genre {id}: {}", located.error));
                unknown.extend(notes.unknown.iter().map(|u| format!("{id}: {}", u.rule())));
            }
        }
        assert_eq!(unknown, Vec::<String>::new());
    }

    /// The `core:legacy-*` presets are not in the core plugin: the binary embeds them apart, and
    /// they read a bare key as a core rule too. Each must parse, and none names the old id.
    #[test]
    fn no_legacy_preset_names_the_old_spelling_rule() {
        for (name, text) in super::LEGACY {
            let style = Style::parse(name, text)
                .unwrap_or_else(|e| panic!("the legacy preset {name} does not parse: {e}"));
            let old: Vec<&str> = style
                .rules
                .keys()
                .map(String::as_str)
                .filter(|key| slopvac_model::renamed_rule(key).is_some())
                .collect();
            assert_eq!(old, Vec::<&str>::new(), "{name}");
        }
    }

    /// Each config spelling names one engine level, written out here and not derived from the
    /// conversion functions, so swapping two of them in both directions turns this red.
    const SPELLINGS: [(&str, Level); 4] = [
        ("error", Level::On(Severity::Error)),
        ("warning", Level::On(Severity::Warning)),
        ("suggestion", Level::On(Severity::Suggestion)),
        ("off", Level::Off),
    ];

    /// Every spelling the config declares maps to its engine level and back, and no other
    /// spelling is a level.
    #[test]
    fn every_config_level_spelling_maps_to_its_engine_level_both_ways() {
        let declared: Vec<&str> = WordLevel::ALL.iter().map(|l| l.as_str()).collect();
        let written: Vec<&str> = SPELLINGS.iter().map(|(w, _)| *w).collect();
        assert_eq!(declared, written);
        for (word, level) in SPELLINGS {
            assert_eq!(level_of(word), Some(level), "{word} to engine");
            assert_eq!(level_word(level), word, "engine to {word}");
        }
        for unknown in ["", "Error", "fatal", "info", "warn", "error "] {
            assert_eq!(level_of(unknown), None, "{unknown:?} is no level");
        }
    }

    /// A floor of `error` or `warning` raises a weaker level to itself and leaves a stronger
    /// one; `suggestion`, `off` and a missing floor change nothing; an `off` level stays off.
    #[rstest::rstest]
    #[case::suggestion_to_error(
        Level::On(Severity::Suggestion),
        Some("error"),
        Level::On(Severity::Error)
    )]
    #[case::warning_to_error(
        Level::On(Severity::Warning),
        Some("error"),
        Level::On(Severity::Error)
    )]
    #[case::error_stays_under_error(
        Level::On(Severity::Error),
        Some("error"),
        Level::On(Severity::Error)
    )]
    #[case::suggestion_to_warning(
        Level::On(Severity::Suggestion),
        Some("warning"),
        Level::On(Severity::Warning)
    )]
    #[case::warning_stays_under_warning(
        Level::On(Severity::Warning),
        Some("warning"),
        Level::On(Severity::Warning)
    )]
    #[case::error_stays_under_warning(
        Level::On(Severity::Error),
        Some("warning"),
        Level::On(Severity::Error)
    )]
    #[case::suggestion_floor_sets_none(
        Level::On(Severity::Warning),
        Some("suggestion"),
        Level::On(Severity::Warning)
    )]
    #[case::off_floor_sets_none(
        Level::On(Severity::Warning),
        Some("off"),
        Level::On(Severity::Warning)
    )]
    #[case::unknown_floor_sets_none(
        Level::On(Severity::Suggestion),
        Some("fatal"),
        Level::On(Severity::Suggestion)
    )]
    #[case::no_floor(Level::On(Severity::Suggestion), None, Level::On(Severity::Suggestion))]
    #[case::off_stays_off(Level::Off, Some("error"), Level::Off)]
    fn a_floor_raises_only_a_weaker_level(
        #[case] level: Level,
        #[case] floor: Option<&str>,
        #[case] expected: Level,
    ) {
        assert_eq!(floored(level, floor), expected);
    }

    #[test]
    fn an_internal_error_is_shown_escaped() {
        let err = internal("genre", "a\u{1b}b\\c");
        assert_eq!(err.message, "genre: a\\u{1b}b\\\\c");
    }
    use super::*;
    use crate::rule_catalog::{catalog_of, catalog_with_rules};
    use rstest::rstest;
    use serde_json::json;
    use slopvac_config::load;

    /// No plugins behind the loader: these tests cover the settings builder, not plugins.
    struct NoPresets;

    impl Presets for NoPresets {
        fn style(&self, _name: &str) -> Option<Vec<Setting>> {
            None
        }

        fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
            Vec::new()
        }

        fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
            None
        }
    }

    // Each root handed to the preflight costs one full resolution.
    #[test]
    fn the_preflight_walks_each_listed_root_once_in_first_seen_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        let listed = ["b", "a", "b", "c", "a", "b"];
        std::fs::write(&path, format!("schema_version = 3\nstyles = {listed:?}\n"))
            .expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        let walks = preflight_roots(&loaded);
        assert_eq!(walks.len(), 3, "{walks:?}");
        assert_eq!(walks, ["b", "a", "c"]);
    }

    /// The settings that `config` (the text of a `slopvac.toml`) gives to a file.
    fn settings(config: &str) -> Result<Settings, CliError> {
        settings_over(&Catalog::load().expect("the rules load"), config)
    }

    /// The settings that `config` gives to a file, over the catalogue `rules`.
    fn settings_over(rules: &Catalog, config: &str) -> Result<Settings, CliError> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        validate(&loaded, rules)?;
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        build(rules, &resolved, Vec::new(), &Overrides::default())
    }

    /// A catalogue of two plugins, `alpha` and `beta`, that each ship a category `style`.
    fn two_plugins_with_one_category_id() -> Catalog {
        catalog_of(&[("alpha", "style"), ("beta", "style")])
    }

    /// The `explain` paths of `config` (the text of a `slopvac.toml`) over the catalogue `rules`.
    fn explained_paths(rules: &Catalog, config: &str) -> Vec<String> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        explain(&resolved, rules, None)
            .into_iter()
            .map(|e| e.path)
            // The core layer sets every STE category off; those entries are not under test.
            .filter(|p| p.starts_with("categories") && !p.starts_with("categories.ste-"))
            .collect()
    }

    #[test]
    fn explain_keeps_categories_of_two_plugins_with_one_local_id_apart() {
        let rules = catalog_of(&[("core", "style"), ("alpha", "style")]);
        let config =
            format!("{HEAD}\n[categories]\n\"core:style\" = \"off\"\n\"alpha:style\" = \"off\"\n");
        assert_eq!(
            explained_paths(&rules, &config),
            [
                "categories.\"alpha:style\".severity",
                "categories.\"core:style\".severity",
            ]
        );
    }

    // Both spellings in one layer: the qualified key wins the tie, as it does for `lint`
    // (`a_qualified_and_a_bare_key_in_one_layer_resolve_the_same_in_either_order`), so the one
    // entry shows the qualified spelling and its value. The bare value is the replaced one.
    #[test]
    fn explain_merges_the_bare_and_qualified_spellings_of_one_category() {
        let rules = catalog_of(&[("core", "style"), ("alpha", "tone")]);
        let config = format!("{HEAD}\n[categories]\n\"core:style\" = \"off\"\nstyle = \"error\"\n");
        assert_eq!(
            explained_paths(&rules, &config),
            ["categories.\"core:style\".severity"]
        );
    }

    /// `explain` over the shipped catalogue for `config`, with the shipped presets.
    fn explained_with_presets(config: &str) -> Vec<slopvac_config::Explained> {
        explained_with_presets_over(&Catalog::load().expect("the rules load"), config)
    }

    /// `explain` over `rules` for `config`, with the shipped presets.
    fn explained_with_presets_over(
        rules: &Catalog,
        config: &str,
    ) -> Vec<slopvac_config::Explained> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, presets()).expect("the config loads");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        explain(&resolved, rules, None)
    }

    // `explain` and `lint` read one value for a key that one layer spells both ways, in either
    // order, for a category and for a rule.
    #[rstest]
    #[case::category_qualified_first(
        "[categories]\n\"core:orwell\" = \"off\"\norwell = \"error\"\n",
        "categories.\"core:orwell\".severity",
        "core:orwell.stale-figure"
    )]
    #[case::category_bare_first(
        "[categories]\norwell = \"error\"\n\"core:orwell\" = \"off\"\n",
        "categories.\"core:orwell\".severity",
        "core:orwell.stale-figure"
    )]
    #[case::rule_qualified_first(
        "[rules]\n\"core:prose-inflation.slop-lexicon\" = \"off\"\n\"prose-inflation.slop-lexicon\" = \"error\"\n",
        "rules.\"core:prose-inflation.slop-lexicon\"",
        "core:prose-inflation.slop-lexicon"
    )]
    #[case::rule_bare_first(
        "[rules]\n\"prose-inflation.slop-lexicon\" = \"error\"\n\"core:prose-inflation.slop-lexicon\" = \"off\"\n",
        "rules.\"core:prose-inflation.slop-lexicon\"",
        "core:prose-inflation.slop-lexicon"
    )]
    fn explain_reports_the_value_that_lint_uses_for_a_key_spelled_both_ways(
        #[case] entries: &str,
        #[case] shown: &str,
        #[case] rule: &str,
    ) {
        let config = format!("{HEAD}\n{entries}");
        let explained = explained_with_presets(&config);
        let entry = explained
            .iter()
            .find(|e| e.path == shown)
            .unwrap_or_else(|| panic!("no entry {shown}: {explained:?}"));
        let s = settings(&config).unwrap();
        assert_eq!(level(&s, rule), Some(Level::Off));
        assert_eq!(entry.value, json!("off"));
    }

    // A plugin ships a category `ste-vocabulary`, and the project sets it by its bare name,
    // which `explain` shows as the plugin's qualified id. The `ste` preset's `ste-vocabulary`
    // names no core category, so it keeps the spelling of its author and the two entries stay
    // apart.
    #[test]
    fn a_preset_key_stays_qualified_when_its_bare_spelling_is_another_entries_path() {
        let rules = catalog_of(&[("core", "style"), ("alpha", "ste-vocabulary")]);
        let config =
            format!("{HEAD}styles = [\"ste\"]\n\n[categories]\nste-vocabulary = \"error\"\n");
        let explained = explained_with_presets_over(&rules, &config);
        let entries: Vec<(&str, &serde_json::Value)> = explained
            .iter()
            .filter(|e| e.path.contains("ste-vocabulary"))
            .map(|e| (e.path.as_str(), &e.value))
            .collect();
        assert_eq!(
            entries,
            [
                (
                    "categories.\"alpha:ste-vocabulary\".severity",
                    &json!("error")
                ),
                ("categories.ste-vocabulary.severity", &json!("off")),
            ]
        );
    }

    // A preset key keeps the spelling its author wrote, whether or not it names a catalogue
    // entry. `ste-vocabulary` names no category.
    #[test]
    fn a_preset_key_keeps_its_own_spelling_when_it_names_no_catalogue_entry() {
        let explained = explained_with_presets(&format!("{HEAD}styles = [\"ste\"]\n"));
        let paths: Vec<&str> = explained
            .iter()
            .map(|e| e.path.as_str())
            .filter(|p| p.contains("ste-vocabulary"))
            .collect();
        assert_eq!(paths, ["categories.ste-vocabulary.severity"]);
    }

    /// The settings that the command-line `cli` gives over `rules` and an empty config.
    fn settings_with(rules: &Catalog, cli: &Overrides) -> Result<Settings, CliError> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, HEAD).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        build(rules, &resolved, Vec::new(), cli)
    }

    fn level(settings: &Settings, rule: &str) -> Option<Level> {
        settings
            .rule_levels
            .get(&RuleId::new(rule).expect("a rule id"))
            .copied()
    }

    const HEAD: &str = "schema_version = 3\n";
    /// The 2.x `normal` levels apply only when the config lists the legacy style.
    const LEGACY: &str = "schema_version = 3\nstyles = [\"core:legacy-normal\"]\n";
    const COMMAND_PROMPT: &str = "core:prose-craft.command-prompt";
    const WARNING: Level = Level::On(Severity::Warning);
    const ERROR: Level = Level::On(Severity::Error);

    #[test]
    fn the_profile_turns_a_rule_off_and_a_category_entry_does_not_revive_it() {
        // The `normal` style sets `prose-craft.command-prompt` to off.
        assert_eq!(
            level(&settings(LEGACY).unwrap(), COMMAND_PROMPT),
            Some(Level::Off)
        );
        let config = format!("{LEGACY}\n[categories]\nprose-craft = \"warning\"\n");
        assert_eq!(
            level(&settings(&config).unwrap(), COMMAND_PROMPT),
            Some(Level::Off)
        );
    }

    #[test]
    fn without_the_legacy_style_a_rule_reports_at_its_definition_level() {
        // `prose-craft.command-prompt` ships as a warning. Only the legacy style turns it off.
        assert_eq!(level(&settings(HEAD).unwrap(), COMMAND_PROMPT), None);
        let listed = settings(LEGACY).unwrap();
        assert_eq!(level(&listed, COMMAND_PROMPT), Some(Level::Off));
    }

    #[test]
    fn a_rules_entry_revives_a_rule_the_profile_turns_off() {
        let config = format!("{LEGACY}\n[rules]\n\"{COMMAND_PROMPT}\" = \"warning\"\n");
        assert_eq!(
            level(&settings(&config).unwrap(), COMMAND_PROMPT),
            Some(WARNING)
        );
    }

    #[test]
    fn a_minimum_severity_alone_raises_the_inherited_category_level() {
        // `ste-punctuation` is a suggestion category in the `normal` style, and the rule has
        // no entry of its own.
        let rule = "core:ste-punctuation.semicolon-used";
        let base = settings(LEGACY).unwrap();
        assert_eq!(level(&base, rule), Some(Level::On(Severity::Suggestion)));
        let config =
            format!("{LEGACY}\n[categories.ste-punctuation]\nminimum_severity = \"error\"\n");
        assert_eq!(level(&settings(&config).unwrap(), rule), Some(ERROR));
    }

    #[test]
    fn bare_rule_keys_and_qualified_category_keys_resolve_to_the_catalogue() {
        let config = format!(
            "{HEAD}\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n\n\
             [categories]\n\"core:orwell\" = \"off\"\n"
        );
        let s = settings(&config).unwrap();
        assert_eq!(
            level(&s, "core:prose-inflation.slop-lexicon"),
            Some(Level::Off)
        );
        assert_eq!(level(&s, "core:orwell.stale-figure"), Some(Level::Off));
    }

    #[test]
    fn a_config_entry_for_one_plugins_category_leaves_the_other_plugins_category_alone() {
        let rules = two_plugins_with_one_category_id();
        let config = format!("{HEAD}\n[categories.\"alpha:style\"]\nweight = 0.0\n");
        let s = settings_over(&rules, &config).unwrap();
        let dials: Vec<(&str, Option<f64>)> = s
            .categories
            .iter()
            .map(|(name, d)| (name.as_str(), d.weight))
            .collect();
        assert_eq!(dials, [("alpha:style", Some(0.0)), ("beta:style", None)]);
    }

    #[rstest]
    #[case::category("[categories.style]\nweight = 0.0\n", "ambiguous-category")]
    #[case::rule("[rules]\n\"style.hit\" = \"off\"\n", "ambiguous-rule")]
    fn a_bare_config_key_that_two_plugins_share_is_refused(
        #[case] table: &str,
        #[case] code: &str,
    ) {
        let rules = two_plugins_with_one_category_id();
        let error = settings_over(&rules, &format!("{HEAD}\n{table}")).unwrap_err();
        assert_eq!(error.code, code);
        assert!(error.message.contains("alpha:style"), "{}", error.message);
        assert!(error.message.contains("beta:style"), "{}", error.message);
    }

    #[test]
    fn a_bare_category_key_that_one_plugin_has_applies_to_that_plugin() {
        let rules = catalog_of(&[("alpha", "style"), ("beta", "tone")]);
        let config = format!("{HEAD}\n[categories.style]\nweight = 0.0\n");
        let s = settings_over(&rules, &config).unwrap();
        let dials: Vec<(&str, Option<f64>)> = s
            .categories
            .iter()
            .map(|(name, d)| (name.as_str(), d.weight))
            .collect();
        assert_eq!(dials, [("alpha:style", Some(0.0)), ("beta:tone", None)]);
    }

    #[rstest]
    #[case::a_category("alpha:style")]
    #[case::a_rule("alpha:style.hit")]
    fn disabling_a_qualified_name_leaves_the_other_plugin_alone(#[case] name: &str) {
        let rules = two_plugins_with_one_category_id();
        let cli = Overrides {
            disable: vec![name.to_owned()],
            ..Overrides::default()
        };
        let s = settings_with(&rules, &cli).unwrap();
        assert_eq!(level(&s, "alpha:style.hit"), Some(Level::Off));
        assert_eq!(level(&s, "beta:style.hit"), None);
    }

    #[test]
    fn selecting_a_qualified_category_runs_only_that_plugins_category() {
        let rules = two_plugins_with_one_category_id();
        let cli = Overrides {
            only_categories: vec!["alpha:style".to_owned()],
            ..Overrides::default()
        };
        let s = settings_with(&rules, &cli).unwrap();
        assert_eq!(level(&s, "alpha:style.hit"), None);
        assert_eq!(level(&s, "beta:style.hit"), Some(Level::Off));
    }

    #[rstest]
    #[case::disable("style", true, "ambiguous-category")]
    #[case::select("style", false, "ambiguous-category")]
    #[case::disable_rule("style.hit", true, "ambiguous-rule")]
    fn a_bare_command_line_name_that_two_plugins_share_is_refused(
        #[case] name: &str,
        #[case] disable: bool,
        #[case] code: &str,
    ) {
        let rules = two_plugins_with_one_category_id();
        let mut cli = Overrides::default();
        let list = if disable {
            &mut cli.disable
        } else {
            &mut cli.only_categories
        };
        list.push(name.to_owned());
        assert_eq!(settings_with(&rules, &cli).unwrap_err().code, code);
    }

    #[test]
    fn a_shipped_preset_dial_stays_with_core_when_a_plugin_shares_the_category_id() {
        // The shipped `ste` style gives `ste-words` a weight of 0.8 by its bare name.
        let mut sets = Catalog::load().expect("the rules load").into_sets();
        sets.extend(catalog_of(&[("alpha", "ste-words")]).into_sets());
        let rules = Catalog::from_sets(sets);
        let config = format!("{HEAD}styles = [\"ste\"]\n");
        let s = settings_over(&rules, &config).unwrap();
        let weight = |name: &str| s.categories[&CategoryName::new(name).unwrap()].weight;
        assert_eq!(weight("ste-words"), Some(0.8));
        assert_eq!(weight("alpha:ste-words"), None);
    }

    /// The catalogue of the shipped rules and a plugin `alpha` that ships a rule with the same
    /// local id as the core rule `ste-practices.latin-abbreviation`, which the `ste` style
    /// turns off by its bare name.
    pub(crate) fn core_and_a_plugin_sharing_a_preset_rule() -> Catalog {
        let mut sets = Catalog::load().expect("the rules load").into_sets();
        sets.extend(
            catalog_with_rules(&[("alpha", "ste-practices", "latin-abbreviation")]).into_sets(),
        );
        Catalog::from_sets(sets)
    }

    #[test]
    fn a_shipped_preset_rule_level_stays_with_core_when_a_plugin_shares_the_rule_id() {
        let rules = core_and_a_plugin_sharing_a_preset_rule();
        let s = settings_over(&rules, &format!("{HEAD}styles = [\"ste\"]\n")).unwrap();
        assert_eq!(
            level(&s, "core:ste-practices.latin-abbreviation"),
            Some(Level::Off)
        );
        assert_eq!(level(&s, "alpha:ste-practices.latin-abbreviation"), None);
    }

    #[test]
    fn an_ambiguous_bare_key_never_reaches_core_when_a_config_file_wrote_it() {
        // `validate` refuses the key, so the settings builder must not use it either.
        let rules = core_and_a_plugin_sharing_a_preset_rule();
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        let text = format!("{HEAD}[rules]\n\"ste-practices.latin-abbreviation\" = \"error\"\n");
        std::fs::write(&path, text).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        let s = build(&rules, &resolved, Vec::new(), &Overrides::default()).unwrap();
        // `off` is the core layer's STE default, not the ambiguous `error` entry.
        assert_eq!(
            level(&s, "core:ste-practices.latin-abbreviation"),
            Some(Level::Off)
        );
        assert_eq!(level(&s, "alpha:ste-practices.latin-abbreviation"), None);
    }

    /// A bare key that names the removed core rule 134 (`ste-words.spelling` or
    /// `spelling.locale-variant`) stays an unknown rule id when one or two plugins ship a rule
    /// of that local id: the run goes on, the plugin rules keep their levels, and the
    /// qualified id still sets one.
    #[rstest]
    #[case::the_2x_id_one_plugin("ste-words", "spelling", &["alpha"])]
    #[case::the_2x_id_two_plugins("ste-words", "spelling", &["alpha", "beta"])]
    #[case::the_3x_id_one_plugin("spelling", "locale-variant", &["alpha"])]
    #[case::the_3x_id_two_plugins("spelling", "locale-variant", &["alpha", "beta"])]
    fn a_bare_removed_core_id_names_no_plugin_rule(
        #[case] category: &str,
        #[case] rule: &str,
        #[case] plugins: &[&str],
    ) {
        let triples: Vec<(&str, &str, &str)> =
            plugins.iter().map(|p| (*p, category, rule)).collect();
        let rules = catalog_with_rules(&triples);
        let bare = format!("{category}.{rule}");
        let config = format!("{HEAD}[rules]\n\"{bare}\" = \"off\"\n");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, &config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        let notices = validate(&loaded, &rules).expect("the config validates");
        let codes: Vec<&str> = notices.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(codes, ["config-unknown-rule"]);
        let untouched = settings_over(&rules, HEAD).expect("the defaults build");
        let s = settings_over(&rules, &config).expect("the settings build");
        for plugin in plugins {
            let id = format!("{plugin}:{bare}");
            assert_eq!(level(&s, &id), level(&untouched, &id), "{id}");
            assert_ne!(level(&s, &id), Some(Level::Off), "{id}");
        }
        let qualified = format!("{HEAD}[rules]\n\"alpha:{bare}\" = \"off\"\n");
        let s = settings_over(&rules, &qualified).expect("the settings build");
        assert_eq!(level(&s, &format!("alpha:{bare}")), Some(Level::Off));
    }

    /// `a.b` as an unknown rule at `slopvac.toml:4:1` in `layer`.
    fn unknown_in(layer: ConfigLayer) -> Vec<UnknownRule> {
        let mut setting = Setting::bare(layer, &["rules", "a.b"], Json::from("off"));
        setting.source = slopvac_config::located_source(layer, Some("slopvac.toml".into()), 4, 1);
        unknown_rules(&[setting], |_| false)
    }

    #[test]
    fn an_unknown_rule_notice_quotes_the_key_in_its_text_and_keeps_it_raw_in_its_data() {
        let mut setting = Setting::bare(ConfigLayer::Project, &["rules", "a b"], Json::from("off"));
        setting.source =
            slopvac_config::located_source(ConfigLayer::Project, Some("slopvac.toml".into()), 4, 1);
        let found = unknown_rules(&[setting], |_| false);
        let notice = unknown_rule_notice(&found[0]).expect("a notice");
        assert!(notice.message.as_str().contains("unknown rule \"a b\";"));
        let data = serde_json::to_value(&notice.data).expect("data");
        assert_eq!(data["rule"], "a b");
    }

    #[test]
    fn the_same_unknown_rule_at_one_source_reports_once() {
        let twice = [
            unknown_in(ConfigLayer::Extends),
            unknown_in(ConfigLayer::Extends),
        ]
        .concat();
        assert_eq!(
            without_repeats(twice, UnknownRule::source, UnknownRule::rule).len(),
            1
        );
    }

    #[test]
    fn the_same_position_in_two_layers_stays_two_findings() {
        let both = [
            unknown_in(ConfigLayer::Project),
            unknown_in(ConfigLayer::Override),
        ]
        .concat();
        assert_eq!(
            without_repeats(both, UnknownRule::source, UnknownRule::rule).len(),
            2
        );
    }

    #[test]
    fn an_unknown_category_is_a_config_error_naming_the_line() {
        let category = settings(&format!("{HEAD}\n[categories]\nnope = \"off\"\n"));
        let error = category.unwrap_err();
        assert_eq!(error.code, "config-unknown-category");
        assert!(error.message.contains("slopvac.toml:"), "{}", error.message);
    }

    #[test]
    fn an_unknown_rule_does_not_stop_the_settings_and_levels_the_known_rules_keep() {
        let config = format!(
            "{HEAD}\n[rules]\n\"orwell.nope\" = \"off\"\n\"{COMMAND_PROMPT}\" = \"warning\"\n"
        );
        assert_eq!(
            level(&settings(&config).unwrap(), COMMAND_PROMPT),
            Some(WARNING)
        );
    }

    #[test]
    fn a_listed_built_in_style_outranks_the_profile_and_an_unknown_style_is_an_error() {
        // The `ste` preset sets this rule to a suggestion, above the profile's category level.
        let rule = "core:ste-nouns.multiword-noun-too-long";
        let with = settings(&format!("{HEAD}styles = [\"ste\"]\n")).unwrap();
        assert_eq!(level(&with, rule), Some(Level::On(Severity::Suggestion)));
        let error = settings(&format!("{HEAD}styles = [\"nope\"]\n")).unwrap_err();
        assert_eq!(error.code, "unknown-style");
    }

    #[test]
    fn severity_shift_moves_inherited_levels_and_keeps_authored_levels_and_off() {
        let config = format!(
            "{LEGACY}\n[profile]\nname = \"normal\"\nseverity_shift = 1\n\n[rules]\n\
             \"core:prose-inflation.slop-lexicon\" = \"warning\"\n"
        );
        let s = settings(&config).unwrap();
        // Inherited from the style: warning in `prose-craft`, moved up to error.
        assert_eq!(level(&s, "core:prose-craft.hyphens"), Some(ERROR));
        // Authored in the config: final.
        assert_eq!(
            level(&s, "core:prose-inflation.slop-lexicon"),
            Some(WARNING)
        );
        // Off stays off.
        assert_eq!(level(&s, COMMAND_PROMPT), Some(Level::Off));
        let down = format!("{LEGACY}\n[profile]\nname = \"normal\"\nseverity_shift = -1\n");
        let s = settings(&down).unwrap();
        assert_eq!(
            level(&s, "core:prose-craft.hyphens"),
            Some(Level::On(Severity::Suggestion))
        );
        // The lowest level stays where it is.
        assert_eq!(
            level(&s, "core:ste-punctuation.semicolon-used"),
            Some(Level::On(Severity::Suggestion))
        );
    }

    #[test]
    fn a_qualified_and_a_bare_key_in_one_layer_resolve_the_same_in_either_order() {
        let rule = "core:prose-inflation.slop-lexicon";
        for entries in [
            "\"core:prose-inflation.slop-lexicon\" = \"off\"\n\"prose-inflation.slop-lexicon\" = \"error\"\n",
            "\"prose-inflation.slop-lexicon\" = \"error\"\n\"core:prose-inflation.slop-lexicon\" = \"off\"\n",
        ] {
            let s = settings(&format!("{HEAD}\n[rules]\n{entries}")).unwrap();
            // The qualified key wins on a tie, whatever the order it was written in.
            assert_eq!(level(&s, rule), Some(Level::Off), "{entries}");
        }
        for entries in [
            "\"core:orwell\" = \"off\"\norwell = \"error\"\n",
            "orwell = \"error\"\n\"core:orwell\" = \"off\"\n",
        ] {
            let s = settings(&format!("{HEAD}\n[categories]\n{entries}")).unwrap();
            assert_eq!(
                level(&s, "core:orwell.stale-figure"),
                Some(Level::Off),
                "{entries}"
            );
        }
    }

    #[test]
    fn a_none_budget_clears_the_budget_and_an_absent_one_keeps_the_rule_data() {
        let id = CategoryName::new("orwell").unwrap();
        let absent = settings(HEAD).unwrap();
        assert!(!absent.categories[&id].budget_cleared);
        let cleared = settings(&format!(
            "{HEAD}\n[categories.orwell]\nmax_per_100_words = \"none\"\n"
        ))
        .unwrap();
        assert!(cleared.categories[&id].budget_cleared);
        assert_eq!(cleared.categories[&id].max_per_100_words, None);
        let set = settings(&format!(
            "{HEAD}\n[categories.\"core:orwell\"]\nmax_per_100_words = 2.5\n"
        ))
        .unwrap();
        assert_eq!(set.categories[&id].max_per_100_words, Some(2.5));
        assert!(!set.categories[&id].budget_cleared);
    }

    /// The weight and level of the dials that `config` gives the core category `name`.
    fn dials_of(config: &str, name: &str) -> (Option<f64>, Option<Level>) {
        let s = settings(config).unwrap();
        let dials = &s.categories[&CategoryName::new(name).unwrap()];
        (dials.weight, dials.level)
    }

    // An off category counts for nothing in the score, as in 2.x (profiles.md, M7). It gets
    // weight 0 and no level, so its judgement rules keep the level of their definition.
    #[test]
    fn an_off_category_has_weight_zero() {
        let config = format!("{HEAD}\n[categories]\norwell = \"off\"\n");
        assert_eq!(dials_of(&config, "orwell"), (Some(0.0), None));
        // An authored weight does not outlast the off level.
        let weighted = format!("{HEAD}\n[categories.orwell]\nseverity = \"off\"\nweight = 2.0\n");
        assert_eq!(dials_of(&weighted, "orwell"), (Some(0.0), None));
        // A category that is on keeps the weight that a layer gives it.
        let on = format!("{HEAD}\n[categories.orwell]\nseverity = \"warning\"\nweight = 2.0\n");
        assert_eq!(dials_of(&on, "orwell"), (Some(2.0), None));
    }

    // This test pins the choice of a zero weight over `CategoryDials::with_level(Level::Off)`.
    // The engine takes a category level as the level of each rule without one, so an off
    // category level would turn off `core:orwell.concrete-floor`, a judgement rule that a
    // category entry never sets (docs/contract/profiles.md). The rule keeps the level of its
    // definition, or the level of its own `rules` entry.
    #[test]
    fn an_off_category_leaves_its_judgement_rules_at_their_own_level() {
        const JUDGEMENT: &str = "core:orwell.concrete-floor";
        let config = format!("{HEAD}\n[categories]\norwell = \"off\"\n");
        let rules = Catalog::load().expect("the rules load");
        let rule = rules
            .rules_named(JUDGEMENT)
            .into_iter()
            .next()
            .expect("orwell ships the judgement rule");
        assert_eq!(rule.kind(), MatchKind::Judgement);
        let s = settings(&config).unwrap();
        let dials = &s.categories[&CategoryName::new("orwell").unwrap()];
        assert_eq!(dials.level, None, "the off category sets no category level");
        assert_eq!(level(&s, JUDGEMENT), None, "the definition level stands");
        let named = format!("{config}\n[rules]\n\"{JUDGEMENT}\" = \"error\"\n");
        assert_eq!(level(&settings(&named).unwrap(), JUDGEMENT), Some(ERROR));
    }

    // `core:legacy-relaxed` sets `ai-tells-agentic` to off. A config entry above the style
    // turns it back on, and the category keeps its weight.
    #[test]
    fn a_style_that_sets_a_category_off_gives_it_weight_zero_until_a_config_revives_it() {
        let relaxed = "schema_version = 3\nstyles = [\"core:legacy-relaxed\"]\n";
        assert_eq!(dials_of(relaxed, "ai-tells-agentic"), (Some(0.0), None));
        let revived = format!("{relaxed}\n[categories]\nai-tells-agentic = \"warning\"\n");
        assert_eq!(dials_of(&revived, "ai-tells-agentic"), (None, None));
        // The shift and the floor never move `off`.
        let shifted = format!(
            "{relaxed}\n[profile]\nname = \"relaxed\"\nseverity_shift = 1\n\n\
             [categories.ai-tells-agentic]\nminimum_severity = \"error\"\n"
        );
        assert_eq!(dials_of(&shifted, "ai-tells-agentic"), (Some(0.0), None));
    }

    // 2.x had no terms category, so each `core:legacy-*` style sets `terms` off. A run under a
    // legacy style reports no `terms.casing` finding, and the category counts for nothing.
    #[rstest]
    #[case::strict("core:legacy-strict")]
    #[case::normal("core:legacy-normal")]
    #[case::relaxed("core:legacy-relaxed")]
    fn a_legacy_style_turns_the_terms_category_off(#[case] style: &str) {
        let config = format!("{HEAD}styles = [\"{style}\"]\n");
        assert_eq!(dials_of(&config, "terms"), (Some(0.0), None));
        let s = settings(&config).unwrap();
        assert_eq!(level(&s, "core:terms.casing"), Some(Level::Off));
    }

    /// A config that gives `orwell` and `prose-craft` their own weights.
    const WEIGHTED: &str = "schema_version = 3\n[categories.orwell]\nweight = 2.0\n\n[categories.prose-craft]\nweight = 3.0\n";

    /// The settings that `config` and the command-line `cli` give to a file.
    fn settings_under(config: &str, cli: &Overrides) -> Settings {
        let rules = Catalog::load().expect("the rules load");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        validate(&loaded, &rules).expect("the config validates");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        build(&rules, &resolved, Vec::new(), cli).expect("settings")
    }

    /// The weight of each category in `settings`, by the name a report gives it.
    fn weights(settings: &Settings) -> BTreeMap<String, Option<f64>> {
        settings
            .categories
            .iter()
            .map(|(name, dials)| (name.as_str().to_owned(), dials.weight))
            .collect()
    }

    fn disabling(names: &[&str]) -> Overrides {
        Overrides {
            disable: names.iter().map(|n| (*n).to_owned()).collect(),
            ..Overrides::default()
        }
    }

    fn selecting(names: &[&str]) -> Overrides {
        Overrides {
            only_categories: names.iter().map(|n| (*n).to_owned()).collect(),
            ..Overrides::default()
        }
    }

    // `--disable <category>` turns the whole category off, so it counts for nothing in the
    // score, as in 2.x (profiles.md, M7). It gets weight 0 and no category level, as a
    // category that a config sets off does, and the other weights stay.
    #[rstest]
    #[case::bare("orwell")]
    #[case::qualified("core:orwell")]
    fn disabling_a_category_on_the_command_line_gives_it_weight_zero(#[case] name: &str) {
        let mut expected = weights(&settings_under(WEIGHTED, &Overrides::default()));
        assert_eq!(expected["orwell"], Some(2.0));
        expected.insert("orwell".to_owned(), Some(0.0));
        let s = settings_under(WEIGHTED, &disabling(&[name]));
        assert_eq!(weights(&s), expected);
        let dials = &s.categories[&CategoryName::new("orwell").unwrap()];
        assert_eq!(dials.level, None, "the flag sets no category level");
    }

    // `--category` turns off every category that it neither names nor names a rule of, so
    // those weigh 0. A named category, and the category of a named rule, keep their weight.
    #[rstest]
    #[case::a_category(&["orwell"], &["orwell"])]
    #[case::two_categories(&["orwell", "core:prose-craft"], &["orwell", "prose-craft"])]
    #[case::a_rule(&[NAMED_RULE], &["prose-craft"])]
    #[case::a_bare_rule(&["prose-craft.sentence-length"], &["prose-craft"])]
    #[case::a_rule_and_a_category(&[NAMED_RULE, "orwell"], &["orwell", "prose-craft"])]
    // The spelling rule set carries its own copy of `ste-words`: a rule in either copy keeps
    // the whole category weighted.
    #[case::a_core_rule_in_a_split_category(
        &["core:ste-words.approved-word-substitution", "orwell"],
        &["orwell", "ste-words"]
    )]
    fn selecting_on_the_command_line_gives_every_unselected_category_weight_zero(
        #[case] names: &[&str],
        #[case] kept: &[&str],
    ) {
        let base = weights(&settings_under(WEIGHTED, &Overrides::default()));
        assert_eq!(
            (base["orwell"], base["prose-craft"]),
            (Some(2.0), Some(3.0))
        );
        let expected: BTreeMap<String, Option<f64>> = base
            .iter()
            .map(|(name, weight)| {
                let weight = if kept.contains(&name.as_str()) {
                    *weight
                } else {
                    Some(0.0)
                };
                (name.clone(), weight)
            })
            .collect();
        assert_eq!(
            weights(&settings_under(WEIGHTED, &selecting(names))),
            expected
        );
    }

    // `--disable <rule-id>` turns off one rule, never a whole category, so no weight moves.
    #[rstest]
    #[case::qualified(NAMED_RULE)]
    #[case::bare("prose-craft.sentence-length")]
    fn disabling_a_rule_on_the_command_line_changes_no_weight(#[case] name: &str) {
        assert_eq!(
            weights(&settings_under(WEIGHTED, &disabling(&[name]))),
            weights(&settings_under(WEIGHTED, &Overrides::default()))
        );
    }

    #[test]
    fn a_qualified_command_line_category_zeroes_only_that_plugins_weight() {
        let rules = two_plugins_with_one_category_id();
        let weights_with = |cli: &Overrides| weights(&settings_with(&rules, cli).unwrap());
        let pair = |alpha: Option<f64>, beta: Option<f64>| {
            BTreeMap::from([
                ("alpha:style".to_owned(), alpha),
                ("beta:style".to_owned(), beta),
            ])
        };
        assert_eq!(
            weights_with(&disabling(&["alpha:style"])),
            pair(Some(0.0), None)
        );
        assert_eq!(
            weights_with(&selecting(&["alpha:style"])),
            pair(None, Some(0.0))
        );
        assert_eq!(
            weights_with(&selecting(&["alpha:style.hit"])),
            pair(None, Some(0.0))
        );
    }

    #[test]
    fn the_category_floor_holds_after_the_severity_shift() {
        // `ste-punctuation` is a suggestion category. A shift of -1 cannot go lower, and the
        // floor of warning raises the shifted level.
        let config = format!(
            "{LEGACY}\n[profile]\nname = \"normal\"\nseverity_shift = -1\n\n\
             [categories.ste-punctuation]\nminimum_severity = \"warning\"\n"
        );
        let s = settings(&config).unwrap();
        assert_eq!(
            level(&s, "core:ste-punctuation.semicolon-used"),
            Some(WARNING)
        );
        // A category at error shifted down by one lands on warning, which the floor allows.
        let config = format!(
            "{LEGACY}\n[profile]\nname = \"normal\"\nseverity_shift = -1\n\n\
             [categories.orwell]\nminimum_severity = \"warning\"\n"
        );
        let s = settings(&config).unwrap();
        assert_eq!(level(&s, "core:orwell.stale-figure"), Some(WARNING));
    }

    #[test]
    fn the_floor_applies_once_after_a_positive_shift() {
        // legacy-normal makes `ste-punctuation` a suggestion category. A shift of +1 raises
        // it to warning, and a floor of warning keeps it there. Flooring first would have
        // lifted it to warning and the shift on to error.
        let config = format!(
            "{LEGACY}\n[profile]\nname = \"normal\"\nseverity_shift = 1\n\n\
             [categories.ste-punctuation]\nminimum_severity = \"warning\"\n"
        );
        let s = settings(&config).unwrap();
        assert_eq!(
            level(&s, "core:ste-punctuation.semicolon-used"),
            Some(WARNING)
        );
    }

    #[test]
    fn a_nonzero_shift_leaves_unnamed_rules_to_the_engine() {
        // No layer names this rule, so the engine shifts its genre or definition level. An
        // entry here would outrank the genre levels.
        let config = format!("{HEAD}\n[profile]\nname = \"normal\"\nseverity_shift = 1\n");
        let s = settings(&config).unwrap();
        assert_eq!(s.severity_shift, 1);
        assert_eq!(
            level(&s, "core:docs-discipline.history-internal-reference"),
            None
        );
    }

    /// The rules that the settings of `config` mark as named by the user.
    fn named(config: &str, overrides: &Overrides) -> Vec<String> {
        let rules = Catalog::load().expect("the rules load");
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        validate(&loaded, &rules).expect("the config validates");
        let resolved = resolve(
            &loaded,
            Path::new("doc.md"),
            &DocumentLayers::default(),
            presets(),
        );
        let settings = build(&rules, &resolved, Vec::new(), overrides).expect("settings");
        settings
            .named_rules
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    #[rstest::rstest]
    #[case::rules_entry("[rules]\n\"core:prose-craft.sentence-length\" = \"warning\"\n", &["core:prose-craft.sentence-length"])]
    #[case::bare_rules_entry("[rules]\n\"prose-craft.sentence-length\" = \"warning\"\n", &["core:prose-craft.sentence-length"])]
    #[case::rules_entry_off("[rules]\n\"core:prose-craft.sentence-length\" = \"off\"\n", &[])]
    #[case::category_entry("[categories]\n\"core:prose-craft\" = \"warning\"\n", &[])]
    #[case::style_and_genre_only("styles = [\"core:legacy-normal\"]\n", &[])]
    fn only_a_rules_entry_names_a_rule(#[case] body: &str, #[case] expected: &[&str]) {
        assert_eq!(
            named(&format!("{HEAD}{body}"), &Overrides::default()),
            expected
        );
    }

    const NAMED_RULE: &str = "core:prose-craft.sentence-length";
    const NAMED_IN_CONFIG: &str =
        "schema_version = 3\n[rules]\n\"core:prose-craft.sentence-length\" = \"warning\"\n";

    #[test]
    fn a_rule_selected_by_id_on_the_command_line_is_named() {
        let only = Overrides {
            only_categories: vec![NAMED_RULE.to_owned()],
            ..Overrides::default()
        };
        assert_eq!(named(HEAD, &only), [NAMED_RULE]);
    }

    #[test]
    fn disabling_a_rule_that_the_config_names_removes_it_from_the_named_set() {
        assert_eq!(named(NAMED_IN_CONFIG, &Overrides::default()), [NAMED_RULE]);
        for disable in [NAMED_RULE, "prose-craft"] {
            let overrides = Overrides {
                disable: vec![disable.to_owned()],
                ..Overrides::default()
            };
            assert_eq!(
                named(NAMED_IN_CONFIG, &overrides),
                Vec::<String>::new(),
                "--disable {disable}"
            );
        }
    }

    #[test]
    fn a_category_on_the_command_line_does_not_name_its_rules() {
        let overrides = Overrides {
            only_categories: vec!["prose-craft".to_owned()],
            ..Overrides::default()
        };
        assert_eq!(named(HEAD, &overrides), Vec::<String>::new());
    }

    #[test]
    fn front_matter_and_directive_values_keep_their_file_line_and_column() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = LoadedConfig::without_files(dir.path().to_path_buf());
        let text = "---\nslopvac:\n  v: 3\n  terms:\n    allow: [zorblax]\n---\n\n<!-- slopvac: locale=en-GB -->\n";
        let layers = DocumentLayers::read(text, "doc.md", Kind::Markdown, Some(&config));
        let resolved = resolve(&config, Path::new("doc.md"), &layers, presets());
        let at = |path: &[&str]| {
            let s = resolved.source(path).expect("the key has a source");
            (s.layer, s.file.clone(), s.line.map(std::num::NonZero::get))
        };
        assert_eq!(
            at(&["terms", "allow"]),
            (ConfigLayer::FrontMatter, Some("doc.md".to_owned()), Some(5))
        );
        assert_eq!(
            at(&["locale"]),
            (ConfigLayer::Directive, Some("doc.md".to_owned()), Some(8))
        );
    }

    /// No command reaches `settings-invalid` on a config that passed its checks, so this test
    /// builds the one layer that can: an empty profile name, which the settings builder refuses
    /// as an internal failure. No contract document states the text; it is the one main printed.
    #[test]
    fn an_empty_profile_name_is_refused_as_settings_invalid() {
        let resolved = Resolved::from_layers([vec![Setting::bare(
            ConfigLayer::Project,
            &["profile", "name"],
            json!(""),
        )]]);
        let rules = Catalog::load().expect("the rules load");
        let error = build(&rules, &resolved, Vec::new(), &Overrides::default())
            .expect_err("an empty profile name is refused");
        assert_eq!(
            error,
            CliError::escaping("settings-invalid", "profile: invalid text: empty string")
        );
    }

    /// A core metric rule and a core token rule, in the category `cat`.
    const DENSITY: &str = "core:cat.density";
    const WORD: &str = "core:cat.word";

    /// The catalogue of [`DENSITY`] and [`WORD`]: loading it costs far less than the core's.
    fn threshold_catalog() -> Catalog {
        let file = json!({
            "schema_version": 3, "id": "cat", "title": "t", "description": "d",
            "rules": [
                {
                    "id": "density", "name": "n", "message": "{match} per 1000 words.",
                    "severity": "suggestion", "scope": "document",
                    "match": {"kind": "metric", "metric": "dash_per_1000_words", "threshold": 3},
                    "citation": {"source": "s"}
                },
                {
                    "id": "word", "name": "n", "message": "Found {match}.", "severity": "warning",
                    "match": {"kind": "tokens", "tokens": ["leverage"]},
                    "citation": {"source": "s"}
                }
            ],
        });
        let set = slopvac_rules::RuleSet::from_sources(
            &slopvac_model::PluginId::new("core").expect("a plugin id"),
            vec![(PathBuf::from("cat.json"), file.to_string())],
            &slopvac_rules::CompileOptions::default(),
        )
        .expect("the rule set loads");
        Catalog::from_sets(vec![set])
    }

    fn threshold(settings: &Settings, rule: &str) -> Option<f64> {
        settings
            .rule_thresholds
            .get(&RuleId::new(rule).expect("a rule id"))
            .copied()
    }

    /// The config `config` written to a scratch directory and loaded.
    fn loaded(config: &str) -> (tempfile::TempDir, LoadedConfig) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("slopvac.toml");
        std::fs::write(&path, config).expect("write config");
        let loaded = load(&path, &NoPresets).expect("the config loads");
        (dir, loaded)
    }

    /// The settings that `config` gives `doc.md` with the text `doc`, its front matter read
    /// under the config's `[frontmatter] allow`.
    fn document_settings(config: &str, doc: &str) -> Result<Settings, CliError> {
        let rules = threshold_catalog();
        let (_dir, loaded) = loaded(config);
        let layers = DocumentLayers::read(doc, "doc.md", Kind::Markdown, Some(&loaded));
        // No style or genre layer: the core plugin that holds them costs a test 100 ms.
        let resolved = resolve(&loaded, Path::new("doc.md"), &layers, &NoPresets);
        build(&rules, &resolved, Vec::new(), &Overrides::default())
    }

    /// `rule_thresholds` gives a metric rule its threshold, keyed qualified or bare, and an
    /// override and front matter each set it above the project config, higher or lower
    /// (`docs/contract/config.md`, section 4).
    #[rstest]
    #[case::none(HEAD.to_owned(), "", None)]
    #[case::qualified(format!("{HEAD}[rule_thresholds]\n\"{DENSITY}\" = 5\n"), "", Some(5.0))]
    #[case::bare(format!("{HEAD}[rule_thresholds]\n\"cat.density\" = 1.5\n"), "", Some(1.5))]
    #[case::an_override_raises_it(
        format!(
            "{HEAD}[rule_thresholds]\n\"{DENSITY}\" = 5\n\n\
             [[overrides]]\nfiles = [\"doc.md\"]\nrule_thresholds.\"{DENSITY}\" = 8\n"
        ),
        "",
        Some(8.0)
    )]
    #[case::front_matter_lowers_it(
        format!(
            "{HEAD}[frontmatter]\nallow = [\"rule_thresholds\"]\n\n\
             [rule_thresholds]\n\"{DENSITY}\" = 5\n"
        ),
        "---\nslopvac:\n  v: 3\n  rule_thresholds:\n    cat.density: 2\n---\n# T\n",
        Some(2.0)
    )]
    #[case::a_directive_sets_it_above_front_matter(
        format!(
            "{HEAD}[frontmatter]\nallow = [\"rule_thresholds\"]\n\n\
             [rule_thresholds]\n\"{DENSITY}\" = 5\n"
        ),
        "---\nslopvac:\n  v: 3\n  rule_thresholds:\n    cat.density: 4\n---\n\
         <!-- slopvac: rule_thresholds.core:cat.density=2 -->\n# T\n",
        Some(2.0)
    )]
    fn rule_thresholds_layer_as_rules_do(
        #[case] config: String,
        #[case] doc: &str,
        #[case] expected: Option<f64>,
    ) {
        let settings = document_settings(&config, doc).expect("the settings build");
        assert_eq!(threshold(&settings, DENSITY), expected);
    }

    /// A `rules` directive names a rule by its whole id, dots included, and sets its level.
    #[test]
    fn a_rules_directive_sets_the_level_of_a_dotted_rule_id() {
        let settings = document_settings(
            &format!("{HEAD}[frontmatter]\nallow = [\"rules\"]\n"),
            "<!-- slopvac: rules.core:cat.word=off -->\n# T\n",
        )
        .expect("the settings build");
        assert_eq!(
            settings
                .rule_levels
                .get(&RuleId::new(WORD).expect("a rule id")),
            Some(&Level::Off)
        );
    }

    /// The names of a document's front matter and inline directives, checked as a lint run
    /// checks them.
    fn checked_document(config: &str, doc: &str) -> Result<Vec<Notice>, CliError> {
        let (_dir, loaded) = loaded(config);
        let blocks = DocumentBlocks::read(doc, "doc.md", Kind::Markdown, Some(&loaded));
        validate_front_matter(&blocks, &threshold_catalog(), &loaded.root)
    }

    /// An inline directive's `rule_thresholds` key is checked as a config key is: one for a
    /// rule that is no metric is refused, and one that no rule has is an unknown rule.
    #[test]
    fn a_directive_threshold_is_checked_as_a_config_threshold_is() {
        let config = format!("{HEAD}[frontmatter]\nallow = [\"rule_thresholds\"]\n");
        let refused = checked_document(
            &config,
            "<!-- slopvac: rule_thresholds.core:cat.word=2 -->\n# T\n",
        )
        .expect_err("a token rule has no threshold");
        assert_eq!(refused.code, "config-rule-threshold-not-metric");
        let notices = checked_document(
            &config,
            "<!-- slopvac: rule_thresholds.core:no.such=2 -->\n# T\n",
        )
        .expect("an unknown rule is a notice");
        let codes: Vec<&str> = notices.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(codes, ["config-unknown-rule"]);
    }

    /// The names that the project file of `config` uses, checked as [`validate`] checks them,
    /// without the style check, which loads the core plugin.
    fn checked_names(config: &str) -> (Result<(), Box<Located>>, RuleNotes) {
        let (_dir, loaded) = loaded(config);
        let mut notes = RuleNotes::default();
        let checked = check_names(
            &loaded.files[0].settings,
            &threshold_catalog(),
            &loaded.root,
            &mut notes,
        );
        (checked, notes)
    }

    /// A `rule_thresholds` key that names a rule of another kind is refused.
    #[test]
    fn a_threshold_for_a_rule_that_is_no_metric_is_refused() {
        let (checked, _) = checked_names(&format!("{HEAD}[rule_thresholds]\n\"{WORD}\" = 2\n"));
        let refused = checked.expect_err("a token rule has no threshold");
        assert_eq!(refused.error.code, "config-rule-threshold-not-metric");
    }

    /// A `rule_thresholds` key that no rule has is an unknown rule, which the run reports as
    /// the `config-unknown-rule` notice.
    #[test]
    fn a_threshold_for_an_unknown_rule_is_an_unknown_rule() {
        let (checked, notes) =
            checked_names(&format!("{HEAD}[rule_thresholds]\n\"core:no.such\" = 2\n"));
        checked.expect("an unknown rule is a notice");
        let unknown: Vec<&str> = notes.unknown.iter().map(UnknownRule::rule).collect();
        assert_eq!(unknown, ["core:no.such"]);
    }
}
