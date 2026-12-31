//! The term inputs of an engine: project terms files, the terms files of the listed plugins,
//! blocklists and the term-casing rule plugin, from the resolved `terms` settings.
//!
//! `terms.allow` already reaches the engine as `Settings::allowed_words`. `terms.files` and
//! `terms.blocklists` are paths relative to the file that holds the value
//! (docs/contract/config.md), so each is resolved against that file's directory. The terms
//! files of the plugins that the root config lists come with the run's plugins, and they rank
//! after the project's files and before the built-in list. Every engine the CLI builds, for
//! `lint` and for the language server, goes through `build_with_entries`, over the entries that
//! `read_entries` read.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value as Json;
use slopvac_config::{ConfigLayer, Resolved, UpgradeHelp};
use slopvac_engine::{
    CORE_PLUGIN, CompiledTermPatterns, Engine, EngineError, MAX_TERM_PATTERN_BYTES, Settings,
    TermPatternRefusal, terms_rule_set,
};
use slopvac_messages::Catalog as _;
use slopvac_model::{PluginId, SchemaVersion};
use slopvac_plugin_loader::LoadedPlugin;
use slopvac_rules::RuleSet;
use slopvac_terms::{
    Blocklist, MAX_TERMS_FILE_BYTES, TermEntry, TermPattern, TermsError, TermsFile,
};

use crate::errors::CliError;

pub(crate) mod messages;
use messages::TermsMessage;

/// An error with the code and text of `message`.
fn refusal(message: &TermsMessage) -> CliError {
    CliError::from_catalog(message)
}

/// An `engine-unavailable` error whose detail is `detail`.
pub(crate) fn engine_unavailable(detail: String) -> CliError {
    refusal(&TermsMessage::EngineUnavailable { detail })
}

/// The files that feed an engine's term checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermInputs {
    /// `terms.files`, in priority order.
    pub files: Vec<PathBuf>,
    /// `terms.blocklists`, in priority order.
    pub blocklists: Vec<PathBuf>,
    /// The entries of the listed plugins' terms files. They rank after `files` and before the
    /// built-in list.
    pub plugins: PluginTerms,
    /// The help of a refusal for a terms file or blocklist newer than this build.
    pub upgrade: UpgradeHelp,
}

impl TermInputs {
    /// These inputs with `upgrade` as the help of a refusal for a file newer than this build.
    #[must_use]
    pub(crate) fn with_upgrade(mut self, upgrade: UpgradeHelp) -> Self {
        self.upgrade = upgrade;
        self
    }

    /// These inputs with `plugins` as the entries of the listed plugins' terms files.
    #[must_use]
    pub(crate) fn with_plugins(mut self, plugins: PluginTerms) -> Self {
        self.plugins = plugins;
        self
    }
}

/// What terms files declare: the terms, and the patterns whose matches exempt their span,
/// each compiled once.
#[derive(Debug, Default)]
pub struct TermDecls {
    /// The terms, in rank order.
    pub terms: Vec<TermEntry>,
    /// The patterns, in rank order, compiled against the run's byte budget.
    pub patterns: CompiledTermPatterns,
}

impl TermDecls {
    /// The declarations of no file, whose patterns may take what is left of `byte_budget`
    /// compiled bytes once `spent` are taken.
    fn within(byte_budget: usize, spent: usize) -> Self {
        Self {
            terms: Vec::new(),
            patterns: CompiledTermPatterns::with_byte_budget(byte_budget).after_spent(spent),
        }
    }

    /// Compile the `patterns` of a file, shown as `shown`, after the patterns already added.
    ///
    /// # Errors
    /// What `refuse` makes of the refusal of the first pattern the engine refuses, or the
    /// `engine-unavailable` refusal of the first pattern past the byte budget.
    fn add_file(
        &mut self,
        shown: &str,
        patterns: &[TermPattern],
        refuse: impl Fn(&TermsError) -> CliError,
    ) -> Result<(), CliError> {
        self.patterns
            .add_file(shown, patterns)
            .map_err(|refusal| match refusal {
                TermPatternRefusal::Pattern { entry, problem } => {
                    refuse(&TermsError::pattern(shown, entry, problem))
                }
                TermPatternRefusal::Count { limit, pattern } => {
                    engine_unavailable(EngineError::TermPatternCount { limit, pattern }.to_string())
                }
                TermPatternRefusal::Bytes { limit, pattern } => {
                    engine_unavailable(EngineError::TermPatternBytes { limit, pattern }.to_string())
                }
            })
    }
}

/// The patterns of one terms file of a plugin, read and not yet compiled, shown as `shown`.
#[derive(Clone, PartialEq, Eq)]
struct PluginPatterns {
    shown: String,
    patterns: Vec<TermPattern>,
}

/// What the terms files of the listed plugins declare: their terms, and the patterns of each
/// file, which compile with the project's patterns, after them, when an engine is built.
#[derive(Clone, Default, PartialEq, Eq)]
struct PluginDecls {
    terms: Vec<TermEntry>,
    files: Vec<PluginPatterns>,
}

/// Check each pattern of `file`, shown as `shown`, as the engine compiles it, and return the
/// compiled patterns: their sizes, and those with a slow shape, which a lint warns about. A
/// file that passes has no pattern a lint refuses. The limits on the files of a settings group
/// together are not checked here.
///
/// # Errors
/// The refusal of the first pattern the engine refuses, by its place in `patterns`.
pub(crate) fn check_patterns(
    shown: &str,
    file: &TermsFile,
) -> Result<CompiledTermPatterns, TermsError> {
    let mut set = CompiledTermPatterns::with_byte_budget(usize::MAX);
    set.add_file(shown, &file.patterns)
        .map_err(|refusal| match refusal {
            TermPatternRefusal::Pattern { entry, problem } => {
                TermsError::pattern(shown, entry, problem)
            }
            // One file holds at most 64 patterns, under the cap of 256, and the budget here is
            // unbounded, so neither group refusal can come.
            TermPatternRefusal::Count { pattern, .. }
            | TermPatternRefusal::Bytes { pattern, .. } => {
                TermsError::pattern(shown, pattern, slopvac_terms::EntryProblem::PatternLimit)
            }
        })?;
    Ok(set)
}

/// The terms files that a lint reads for a document of `config` outside every override: its
/// `terms.files`, or the default `.slopvac/terms.toml` when no layer sets the list and the file
/// is not missing. `slopvac validate` checks the same files.
pub(crate) fn config_terms_files(config: &slopvac_config::LoadedConfig) -> Vec<PathBuf> {
    inputs(
        &config.resolve_base(&no_document_inputs()),
        config.project_root(),
    )
    .files
}

/// The inputs of a resolve for no document: the presets of a run, and no front matter,
/// directive, flag or environment setting.
fn no_document_inputs() -> slopvac_config::Inputs<'static> {
    slopvac_config::Inputs {
        presets: crate::lint_settings::presets(),
        front_matter: &[],
        directives: &[],
        cli: &[],
        env: &[],
    }
}

/// The `terms.files` lists that a lint reads for the settings groups of `config`, each once:
/// that of the documents outside every block ([`config_terms_files`]), then, for each
/// `[[genres]]` or `[[overrides]]` block that sets `terms.files`, that of a document the block
/// matches. `slopvac validate` counts the patterns of each list against the group cap.
pub(crate) fn config_terms_groups(config: &slopvac_config::LoadedConfig) -> Vec<Vec<PathBuf>> {
    let mut groups = vec![config_terms_files(config)];
    let blocks = config.files.iter().flat_map(|f| f.blocks.iter());
    for block in blocks.filter(|b| b.settings.iter().any(|s| s.path == ["terms", "files"])) {
        let resolved = config.resolve_block(block, &no_document_inputs());
        let files = inputs(&resolved, config.project_root()).files;
        if !groups.contains(&files) {
            groups.push(files);
        }
    }
    groups
}

/// The `term-pattern-slow` warning of each slow pattern of `set`, as `lint` renders a warning
/// notice: `warning[<code>]: <message>`.
pub(crate) fn slow_warnings(set: &CompiledTermPatterns) -> Vec<String> {
    set.slow()
        .iter()
        .map(|pattern| {
            let notice = pattern.notice();
            format!("warning[{}]: {}", notice.code, notice.message)
        })
        .collect()
}

/// The `term-pattern-slow` warning of each slow pattern of `files`, once each, as
/// [`slow_warnings`] renders it. A file in `checked`, which the command read and checked, gives
/// the warnings of that read, and is not read again; another file is read here. A file that
/// does not load, or whose patterns are refused, gives none; the caller reports it.
pub(crate) fn slow_pattern_warnings(
    files: &[PathBuf],
    checked: &[(PathBuf, Vec<String>)],
    cwd: &Path,
) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for file in files {
        let lines = if let Some((_, lines)) = checked.iter().find(|(path, _)| path == file) {
            lines.clone()
        } else {
            let shown = shown_terms_file(file, cwd);
            TermsFile::load(file)
                .and_then(|read| check_patterns(&shown, &read))
                .map_or_else(|_| Vec::new(), |set| slow_warnings(&set))
        };
        out.extend(lines.into_iter().filter(|line| seen.insert(line.clone())));
    }
    out
}

/// The path of a terms file as a run shows it, in messages and in the place of a pattern: its
/// redacted URL for a URL, else the path relative to `cwd`.
pub(crate) fn shown_terms_file(path: &Path, cwd: &Path) -> String {
    url_label(path).unwrap_or_else(|| crate::redact::shown_path(path, cwd))
}

/// The declarations of the terms files of the plugins that the root config lists, in the order
/// the config lists the plugins, then in `provides` order. A run reads them once, when it loads
/// its plugins, and compiles their patterns with the project's when it builds an engine. The
/// debug form gives only the counts, so an engine key or a log line carries no term and no
/// pattern.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PluginTerms(Arc<PluginDecls>);

impl PluginTerms {
    /// Whether no listed plugin supplies a term or a pattern.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.terms.is_empty() && self.0.files.is_empty()
    }
}

impl std::fmt::Debug for PluginTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let patterns: usize = self.0.files.iter().map(|f| f.patterns.len()).sum();
        f.debug_tuple("PluginTerms")
            .field(&self.0.terms.len())
            .field(&patterns)
            .finish()
    }
}

/// The terms of the plugins `listed`, in that order, read from their loaded plugins in `plugins`.
/// A plugin that the config does not list adds none, even when a listed plugin requires it.
///
/// # Errors
/// `terms-file-too-large` for a file over the terms file cap, and `terms-invalid` for one that
/// is not a valid terms file, with `upgrade` as the help for a file newer than this build.
/// The message names the file as `plugin:<id>/<path>` and holds none of its text.
pub(crate) fn plugin_terms(
    listed: &[PluginId],
    plugins: &[LoadedPlugin],
    upgrade: &UpgradeHelp,
) -> Result<PluginTerms, CliError> {
    let mut entries = PluginDecls::default();
    for id in listed {
        let Some(plugin) = plugins.iter().find(|p| &p.manifest().id == id) else {
            continue;
        };
        for (path, text) in plugin.terms() {
            let shown = format!("plugin:{id}/{}", path.as_str());
            let what = TermsMessage::LoadTermsFile;
            if text.len() as u64 > MAX_TERMS_FILE_BYTES {
                let error = TermsError::TooLarge {
                    code: slopvac_terms::file_too_large_code(),
                    path: shown.clone(),
                    cap: MAX_TERMS_FILE_BYTES,
                };
                return Err(failed_as(shown, &what, &error, upgrade));
            }
            let file = TermsFile::parse(&shown, text)
                .map_err(|e| failed_as(shown.clone(), &what, &e, upgrade))?;
            entries.terms.extend(file.terms);
            if !file.patterns.is_empty() {
                entries.files.push(PluginPatterns {
                    shown,
                    patterns: file.patterns,
                });
            }
        }
    }
    Ok(PluginTerms(Arc::new(entries)))
}

/// The term-casing rule plugin.
///
/// # Errors
/// `engine-unavailable` when the shipped term plugin does not load.
pub fn casing_rule_set() -> Result<RuleSet, CliError> {
    terms_rule_set(&PluginId::new(CORE_PLUGIN).expect("the core plugin id is valid"))
        .map_err(|e| engine_unavailable(e.to_string()))
}

/// The project terms file that is read when `terms.files` is not set.
const DEFAULT_TERMS_FILE: &str = ".slopvac/terms.toml";

fn paths_at(resolved: &Resolved, key: &str, root: &Path) -> Vec<PathBuf> {
    let path = ["terms", key];
    let Some(list) = resolved.get(&path).and_then(Json::as_array) else {
        return Vec::new();
    };
    // The paths are relative to the file that holds the value: the directory of the config
    // file, or the project root when no file is known. A style lives in a plugin, outside the
    // project root, so a value from the style layer names no files. The layer decides, never
    // the file name: a local config may sit in a directory named `plugin:<id>`.
    let source = resolved.source(&path);
    if source.is_some_and(|s| s.layer == ConfigLayer::Style) {
        return Vec::new();
    }
    let base = match source.and_then(|s| s.file.as_deref()) {
        Some(file) => root
            .join(file)
            .parent()
            .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
        None => root.to_path_buf(),
    };
    list.iter()
        .filter_map(Json::as_str)
        .map(|p| base.join(p))
        .collect()
}

/// The term files and blocklists the resolved settings name. `root` is the directory of the
/// project config, which the config sources are relative to, or `None` for the core defaults
/// of a file under no config: those name no file and read no default terms file, whatever the
/// working directory (config.md, section 2, rule 4). The inputs hold no plugin terms: a run
/// adds the terms of its listed plugins after it loads them.
#[must_use]
pub fn inputs(resolved: &Resolved, root: Option<&Path>) -> TermInputs {
    let Some(root) = root else {
        return TermInputs::default();
    };
    let mut files = paths_at(resolved, "files", root);
    // Without a `terms.files` setting, lint reads the project file `.slopvac/terms.toml` when
    // it exists (plugins.md, README). Any `terms.files` list replaces that default. Only a
    // missing file is skipped: any other failure to reach it, such as a directory on the way
    // that denies traversal, is read like a listed file and so reports the coded `terms-io`.
    if resolved.get(&["terms", "files"]).is_none() {
        let default = root.join(DEFAULT_TERMS_FILE);
        let missing =
            std::fs::metadata(&default).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !missing {
            files.push(default);
        }
    }
    TermInputs {
        files,
        blocklists: paths_at(resolved, "blocklists", root),
        plugins: PluginTerms::default(),
        upgrade: UpgradeHelp::default(),
    }
}

/// A terms error as a message that holds no word, term or key from the file, and a path that is
/// safe to show. The file's text never reaches stderr, a report or the language server: only
/// the entry number and the kind of failure do.
/// A URL named as a file shows as its redacted URL, kept out of the path form that would fold
/// its `://` to `:/`. Any other file resolves physically, so a link out of the root shows as
/// `<external>/<file name>` (config.md, 1.4.1). A file newer than this build is refused with
/// `upgrade` as the help.
fn failed(
    path: &Path,
    what: &TermsMessage,
    error: &TermsError,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> CliError {
    failed_as(shown_terms_file(path, cwd), what, error, upgrade)
}

/// A URL that a config named as a terms file or blocklist, as it shows: redacted, and kept
/// out of the path form that would fold its `://` to `:/`. `None` for any other path.
#[must_use]
pub fn url_label(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let at = raw.find("://")?;
    // `paths_at` joined the URL onto the config file's directory, which ends at a `/`.
    let start = raw[..at].rfind('/').map_or(0, |slash| slash + 1);
    Some(crate::redact::redact_embedded_urls(&raw[start..]))
}

/// [`failed`] for a file shown as `shown`.
fn failed_as(
    shown: String,
    what: &TermsMessage,
    error: &TermsError,
    upgrade: &UpgradeHelp,
) -> CliError {
    let version = || SchemaVersion::VALUE.to_string();
    let say = slopvac_messages::render;
    let detail = match error {
        // A read never writes; a write refusal reads as a file that cannot be reached.
        TermsError::Io { .. } | TermsError::Write { .. } => say(&TermsMessage::NotReadable),
        TermsError::TooLarge { cap, .. } => say(&TermsMessage::TooLarge { cap: *cap }),
        TermsError::Parse {
            at: Some((line, column)),
            ..
        } => say(&TermsMessage::MalformedAt {
            line: *line,
            column: *column,
        }),
        TermsError::Parse { .. } => say(&TermsMessage::Malformed),
        TermsError::MissingSchemaVersion { .. } => {
            say(&TermsMessage::NoSchemaVersion { version: version() })
        }
        TermsError::SchemaVersion { .. } if error.is_newer_version() => {
            say(&TermsMessage::SchemaVersionNewer {
                supported: version(),
                help: upgrade.text().to_owned(),
            })
        }
        TermsError::SchemaVersion { .. } => {
            say(&TermsMessage::SchemaVersionUnsupported { version: version() })
        }
        TermsError::UnknownKey {
            parent: Some(entry),
            ..
        } => say(&TermsMessage::UnknownKeyIn {
            entry: entry.clone(),
        }),
        TermsError::UnknownKey { .. } => say(&TermsMessage::UnknownKey),
        TermsError::Entry {
            number: Some(number),
            problem,
            ..
        } => say(&TermsMessage::EntryNumbered {
            number: *number,
            problem: problem.describe().to_owned(),
        }),
        TermsError::Entry { problem, .. } => say(&TermsMessage::EntryUnnumbered {
            problem: problem.describe().to_owned(),
        }),
    };
    refused_as(shown, what, &detail, error)
}

/// The refusal of the file shown as `shown`, with `detail`, one of the `cli-terms-*` sentences,
/// as the reason. Its code is `terms-io` for a file that cannot be read, `terms-file-too-large`
/// for one over the cap, and `terms-invalid` for anything else.
fn refused_as(shown: String, what: &TermsMessage, detail: &str, error: &TermsError) -> CliError {
    let say = slopvac_messages::render;
    // The path is the user's own text, so it is escaped for the terminal. The report keeps it raw.
    let invalid = |shown: String| TermsMessage::Invalid {
        shown,
        what: say(what),
        detail: detail.to_owned(),
    };
    let on_terminal = invalid(slopvac_sanitize::line(&shown));
    // The catalog entry owns the wording; the code is the one the contract gives the cause.
    let code = match error {
        TermsError::Io { .. } | TermsError::Write { .. } => crate::owners::terms_io_code(),
        TermsError::TooLarge { code, .. } => code,
        TermsError::Parse { .. }
        | TermsError::MissingSchemaVersion { .. }
        | TermsError::SchemaVersion { .. }
        | TermsError::UnknownKey { .. }
        | TermsError::Entry { .. } => on_terminal.code(),
    };
    CliError::under_code(code, &on_terminal).with_report_message(&say(&invalid(shown)))
}

/// Read and check the blocklist at `path` as a run reads it, for `slopvac validate`. `cwd` is
/// the directory the message shows the path relative to.
///
/// # Errors
/// As [`check_terms_file`].
pub(crate) fn check_blocklist(
    path: &Path,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> Result<(), (CliError, bool)> {
    Blocklist::load(path)
        .map(drop)
        .map_err(|e| load_refusal(path, &TermsMessage::LoadBlocklist, &e, cwd, upgrade))
}

/// Read the terms file at `path` once, as a run reads it, and check each pattern as the engine
/// compiles it, for `slopvac validate`. `cwd` is the directory the message shows the path
/// relative to.
///
/// # Errors
/// For a file that could not be read, the read refusal under the code that the contract and
/// `slopvac terms` give it, `terms-io` or `terms-file-too-large`, with `true`. For a malformed
/// file or a refused pattern, the `terms-invalid` refusal that a run gives it, with `false`; a
/// file newer than this build has `upgrade` as its help.
pub(crate) fn check_terms_file(
    path: &Path,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> Result<CompiledTermPatterns, (CliError, bool)> {
    check_terms_file_reading(path, cwd, upgrade, &TermsFile::load)
}

/// [`check_terms_file`] with the file read by `read`.
///
/// # Errors
/// As [`check_terms_file`].
pub(crate) fn check_terms_file_reading(
    path: &Path,
    cwd: &Path,
    upgrade: &UpgradeHelp,
    read: &ReadTerms<'_>,
) -> Result<CompiledTermPatterns, (CliError, bool)> {
    let shown = shown_terms_file(path, cwd);
    read(path)
        .and_then(|file| check_patterns(&shown, &file))
        .map_err(|e| load_refusal(path, &TermsMessage::LoadTermsFile, &e, cwd, upgrade))
}

/// The refusal of a terms file or blocklist that did not load, with whether the read itself
/// failed.
fn load_refusal(
    path: &Path,
    what: &TermsMessage,
    error: &TermsError,
    cwd: &Path,
    upgrade: &UpgradeHelp,
) -> (CliError, bool) {
    if read_refused(error) {
        (crate::owners::terms_error(error, upgrade), true)
    } else {
        (failed(path, what, error, cwd, upgrade), false)
    }
}

/// Whether `error` is a refusal of the read itself, not of the file's content. Every read
/// refusal of a terms file exits 2 (policies.md, section 1.9): a file over the cap, and an I/O
/// failure of any refusal kind, `not-utf8` and `symlink` included, which the terms crate
/// reports as [`TermsError::Io`].
const fn read_refused(error: &TermsError) -> bool {
    match error {
        TermsError::Io { .. } | TermsError::TooLarge { .. } | TermsError::Write { .. } => true,
        TermsError::Parse { .. }
        | TermsError::MissingSchemaVersion { .. }
        | TermsError::SchemaVersion { .. }
        | TermsError::UnknownKey { .. }
        | TermsError::Entry { .. } => false,
    }
}

/// How a terms file is read. Production passes [`TermsFile::load`]; a test passes a reader that
/// changes the file after the read.
pub(crate) type ReadTerms<'a> = dyn Fn(&Path) -> Result<TermsFile, TermsError> + 'a;

/// The entries of `terms.files`, then the plugins' entries, in rank order. Each file is read
/// once, and the engine gets the entries that passed validation. A second read by the engine
/// could fail with a message that holds the file's text. Each pattern compiles once, here, and
/// the patterns of the project's and the plugins' files share one byte budget,
/// [`MAX_TERM_PATTERN_BYTES`], with the groups of the run compiled before them: `spent` is
/// what those took, and it grows by what this group compiles.
///
/// # Errors
/// `terms-io` for a terms file that cannot be read, `terms-file-too-large` for one over the cap,
/// and `terms-invalid` for one that is malformed or holds a refused pattern.
/// `engine-unavailable` for the first pattern past the byte budget.
pub(crate) fn read_entries(
    terms: &TermInputs,
    cwd: &Path,
    read_terms: &ReadTerms<'_>,
    spent: &mut usize,
) -> Result<TermDecls, CliError> {
    let entries = read_declared(terms, read_terms, cwd)?.compile_after(
        terms,
        cwd,
        MAX_TERM_PATTERN_BYTES,
        *spent,
    )?;
    *spent = entries.patterns.spent();
    Ok(entries)
}

/// Where a terms file with patterns comes from, for the message of a refused pattern.
#[derive(Debug)]
enum DeclaredIn {
    /// A file of `terms.files`.
    Project(PathBuf),
    /// A plugin's file, shown as `plugin:<id>/<path>`.
    Plugin(String),
}

/// What terms files declare, read and not yet compiled: the terms, and the patterns of each
/// file, in rank order. The debug form lists the terms and, for each file, its pattern sources
/// in order, so an engine key built from it changes with a term, a source or the file or entry
/// that holds a source, which a failure names. An engine found under that key compiles nothing.
pub(crate) struct DeclaredTerms {
    terms: Vec<TermEntry>,
    files: Vec<(DeclaredIn, Vec<TermPattern>)>,
}

impl std::fmt::Debug for DeclaredTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let files = self.files.iter().map(|(from, patterns)| {
            let sources = patterns.iter().map(|p| &p.pattern).collect::<Vec<_>>();
            (from, sources)
        });
        f.debug_struct("DeclaredTerms")
            .field("terms", &self.terms)
            .field("patterns", &files.collect::<Vec<_>>())
            .finish()
    }
}

/// The entries of `terms.files`, then the plugins' entries, in rank order, read once and not yet
/// compiled. The cheap limits are checked as each file arrives: once a file holds a pattern
/// past the group cap of [`MAX_GROUP_TERM_PATTERNS`](slopvac_engine::MAX_GROUP_TERM_PATTERNS)
/// or one longer than an authored pattern may be, no later file is read and no later pattern
/// kept. The compile refuses the patterns at or before that one, as it would with them all.
///
/// # Errors
/// `terms-io` for a terms file that cannot be read, `terms-file-too-large` for one over the cap,
/// and `terms-invalid` for one that is malformed.
pub(crate) fn read_declared(
    terms: &TermInputs,
    read_terms: &ReadTerms<'_>,
    cwd: &Path,
) -> Result<DeclaredTerms, CliError> {
    let mut declared = DeclaredTerms {
        terms: Vec::new(),
        files: Vec::new(),
    };
    let what = TermsMessage::LoadTermsFile;
    let mut kept = 0;
    for file in &terms.files {
        let mut loaded =
            read_terms(file).map_err(|e| failed(file, &what, &e, cwd, &terms.upgrade))?;
        let refused_at = first_cheap_refusal(&loaded.patterns, kept);
        if let Some(at) = refused_at {
            loaded.patterns.truncate(at + 1);
        }
        kept += loaded.patterns.len();
        declared.terms.extend(loaded.terms);
        declared
            .files
            .push((DeclaredIn::Project(file.clone()), loaded.patterns));
        if refused_at.is_some() {
            return Ok(declared);
        }
    }
    // The plugins' entries come after the project's, so a project term wins over a plugin term
    // with the same text, and both win over the built-in list.
    declared.terms.extend(terms.plugins.0.terms.iter().cloned());
    for file in &terms.plugins.0.files {
        declared.files.push((
            DeclaredIn::Plugin(file.shown.clone()),
            file.patterns.clone(),
        ));
    }
    Ok(declared)
}

/// The index in `patterns` of the first pattern that a compile refuses on a cheap limit, with
/// `before` patterns ahead of them in the group: the first past the group cap, or the first
/// longer than an authored pattern may be.
fn first_cheap_refusal(patterns: &[TermPattern], before: usize) -> Option<usize> {
    let room = slopvac_engine::MAX_GROUP_TERM_PATTERNS.saturating_sub(before);
    let too_long = patterns
        .iter()
        .position(|p| p.pattern.len() > slopvac_rules::MAX_AUTHORED_PATTERN_BYTES);
    let past_cap = (patterns.len() > room).then_some(room);
    match (too_long, past_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl DeclaredTerms {
    /// Compile the patterns, in rank order, within `byte_budget` compiled bytes.
    ///
    /// # Errors
    /// `terms-invalid` for a refused pattern, and `engine-unavailable` for the first pattern
    /// past the byte budget.
    pub(crate) fn compile(
        self,
        terms: &TermInputs,
        cwd: &Path,
        byte_budget: usize,
    ) -> Result<TermDecls, CliError> {
        self.compile_after(terms, cwd, byte_budget, 0)
    }

    /// [`DeclaredTerms::compile`] with `spent` bytes of `byte_budget` already taken by the
    /// groups of the run compiled before this one.
    ///
    /// # Errors
    /// As [`DeclaredTerms::compile`].
    fn compile_after(
        self,
        terms: &TermInputs,
        cwd: &Path,
        byte_budget: usize,
        spent: usize,
    ) -> Result<TermDecls, CliError> {
        let mut entries = TermDecls::within(byte_budget, spent);
        let what = TermsMessage::LoadTermsFile;
        for (from, patterns) in &self.files {
            match from {
                DeclaredIn::Project(file) => {
                    let refuse = |e: &TermsError| failed(file, &what, e, cwd, &terms.upgrade);
                    entries.add_file(&shown_terms_file(file, cwd), patterns, refuse)?;
                }
                DeclaredIn::Plugin(shown) => {
                    let refuse =
                        |e: &TermsError| failed_as(shown.clone(), &what, e, &terms.upgrade);
                    entries.add_file(shown, patterns, refuse)?;
                }
            }
        }
        entries.terms = self.terms;
        Ok(entries)
    }
}

/// Build the engine for `sets` and `settings` with the project's terms and blocklists, over
/// entries that [`read_entries`] already read.
pub(crate) fn build_with_entries(
    context: Option<&crate::rule_catalog::RunContext>,
    sets: Vec<Arc<RuleSet>>,
    settings: Settings,
    terms: &TermInputs,
    entries: TermDecls,
    cwd: &Path,
) -> Result<Engine, CliError> {
    build_reading(context, sets, settings, terms, entries, cwd, &|file| {
        Blocklist::load(file)
    })
}

/// How a blocklist is read. A run passes [`Blocklist::load`]; `slopvac migrate` passes a reader
/// that answers from the files it would write.
pub(crate) type ReadBlocklist<'a> = dyn Fn(&Path) -> Result<Blocklist, TermsError> + 'a;

/// [`build_with_entries`] with the blocklists read through `read_blocklist`.
pub(crate) fn build_reading(
    context: Option<&crate::rule_catalog::RunContext>,
    sets: Vec<Arc<RuleSet>>,
    settings: Settings,
    terms: &TermInputs,
    entries: TermDecls,
    cwd: &Path,
    read_blocklist: &ReadBlocklist<'_>,
) -> Result<Engine, CliError> {
    let mut blocklist = Blocklist::default();
    for file in &terms.blocklists {
        let loaded = read_blocklist(file)
            .map_err(|e| failed(file, &TermsMessage::LoadBlocklist, &e, cwd, &terms.upgrade))?;
        blocklist.merge(loaded);
    }
    let unavailable = |e: slopvac_engine::EngineError| engine_unavailable(e.to_string());
    let mut engine = crate::rule_catalog::engine(context, sets, settings).map_err(unavailable)?;
    if !terms.files.is_empty() || !terms.plugins.is_empty() {
        engine = engine
            .with_term_entries(entries.terms)
            .with_compiled_term_patterns(entries.patterns);
    }
    if !blocklist.is_empty() {
        // The engine's message can quote a word of the blocklist, so it is not forwarded.
        engine = engine.with_blocklist(&blocklist).map_err(|_| {
            engine_unavailable(slopvac_messages::render(
                &TermsMessage::BlocklistUncompilable,
            ))
        })?;
    }
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint_settings::{self, Overrides};
    use crate::rule_catalog::Catalog;
    use slopvac_config::LoadedConfig;
    use slopvac_engine::Input;

    const SENTINEL: &str = "SENTINEL-NOT-A-TERMS-FILE {{{";

    /// A terms file that does not load is refused with the place of the problem: the entry
    /// that holds an unknown key, and the line and column the parser points at for a missing
    /// field or a value of the wrong type. The key and the value stay out (bead
    /// slopvac-8l4.23.177.135).
    #[test]
    fn a_refused_terms_file_names_the_place_of_the_problem() {
        let refusal = |error: TermsError| {
            let what = TermsMessage::LoadTermsFile;
            let refused = failed_as("t.toml".to_owned(), &what, &error, &UpgradeHelp::default());
            assert_eq!(refused.code, "terms-invalid");
            refused.to_string()
        };
        let unknown = refusal(TermsError::UnknownKey {
            path: "t.toml".to_owned(),
            key: "terms[2].zz-secret".to_owned(),
            parent: Some("terms[2]".to_owned()),
        });
        assert!(unknown.contains("terms[2]"), "{unknown}");
        assert!(!unknown.contains("zz-secret"), "{unknown}");
        let text = "schema_version = 3\n\n[[terms]]\nterm = 3\n";
        let Err(malformed) = slopvac_terms::TermsFile::parse("t.toml", text) else {
            panic!("a term that is a number is refused");
        };
        let malformed = refusal(malformed);
        assert!(malformed.contains("line 4"), "{malformed}");
    }

    /// A local config in a directory named `plugin:local` names its files on disk, so its
    /// `terms.files` and `terms.blocklists` stay, resolved against that directory. Its
    /// `ConfigSource.file` starts with `plugin:`, the form a plugin file also takes.
    #[cfg(unix)]
    #[test]
    fn a_local_config_under_a_plugin_colon_directory_keeps_its_terms() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let base = root.join("plugin:local");
        std::fs::create_dir(&base).expect("base dir");
        std::fs::write(
            base.join("base.toml"),
            "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nblocklists = [\"block.toml\"]\n",
        )
        .expect("base config");
        let config = root.join("slopvac.toml");
        std::fs::write(
            &config,
            format!(
                "schema_version = 3\nextends = [\"{}\"]\n",
                base.join("base.toml").display()
            ),
        )
        .expect("config");
        let loaded =
            slopvac_config::load(&config, lint_settings::presets()).expect("the config loads");
        let resolved = lint_settings::resolve(
            &loaded,
            Path::new("doc.md"),
            &lint_settings::DocumentLayers::default(),
            lint_settings::presets(),
        );
        let file = resolved
            .source(&["terms", "files"])
            .and_then(|s| s.file.clone());
        assert_eq!(file.as_deref(), Some("plugin:local/base.toml"));
        assert_eq!(
            inputs(&resolved, Some(&root)),
            TermInputs {
                files: vec![base.join("terms.toml")],
                blocklists: vec![base.join("block.toml")],
                plugins: PluginTerms::default(),
                upgrade: UpgradeHelp::default(),
            }
        );
    }

    /// Presets with one style, `house`, whose `terms.files` and `terms.blocklists` come from a
    /// style file inside a plugin, in layer `style`.
    struct HouseStyle;

    impl slopvac_config::Presets for HouseStyle {
        fn style(&self, name: &str) -> Option<Vec<slopvac_config::Setting>> {
            let setting = |key: &str, value: &str| slopvac_config::Setting {
                path: vec!["terms".to_owned(), key.to_owned()],
                value: serde_json::json!([value]),
                source: slopvac_config::ConfigSource {
                    layer: ConfigLayer::Style,
                    file: Some("plugin:acme/styles/house.toml".to_owned()),
                    line: std::num::NonZeroUsize::new(1),
                    column: std::num::NonZeroUsize::new(1),
                },
                renamed: None,
            };
            (name == "house").then(|| {
                vec![
                    setting("files", "terms.toml"),
                    setting("blocklists", "block.toml"),
                ]
            })
        }

        fn genre_chain(&self, _name: &str) -> Vec<Vec<slopvac_config::Setting>> {
            Vec::new()
        }

        fn plugin_config(&self, _name: &str) -> Option<slopvac_config::PluginFile> {
            None
        }
    }

    /// A style lives in a plugin, outside the project root, so the `terms.files` and
    /// `terms.blocklists` that a style sets name no files.
    #[test]
    fn the_terms_files_and_blocklists_of_a_style_are_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let config = root.join("slopvac.toml");
        std::fs::write(&config, "schema_version = 3\nstyles = [\"house\"]\n").expect("config");
        let presets = HouseStyle;
        let loaded = slopvac_config::load(&config, &presets).expect("the config loads");
        let resolved = loaded.resolve(
            Path::new("doc.md"),
            &slopvac_config::Inputs {
                presets: &presets,
                front_matter: &[],
                directives: &[],
                cli: &[],
                env: &[],
            },
        );
        for key in ["files", "blocklists"] {
            let source = resolved.source(&["terms", key]).expect("the style sets it");
            assert_eq!(source.layer, ConfigLayer::Style, "terms.{key}");
        }
        assert_eq!(inputs(&resolved, Some(&root)), TermInputs::default());
    }

    /// A terms file that a `terms` command read and checked warns from that read and is not
    /// read again: here it is not on disk. A file the command did not read is read here. Each
    /// warning comes once.
    #[test]
    fn slow_pattern_warnings_reads_only_the_files_the_command_did_not_check() {
        let dir = tempfile::tempdir().expect("tempdir");
        let checked_file = dir.path().join("checked.toml");
        let other = dir.path().join("other.toml");
        std::fs::write(
            &other,
            "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '\\b(?:ACME-\\d+)+\\b'\n",
        )
        .expect("terms");
        let recorded = "warning[term-pattern-slow]: from the command's read".to_owned();
        let checked = [(
            checked_file.clone(),
            vec![recorded.clone(), recorded.clone()],
        )];
        let lines =
            slow_pattern_warnings(&[checked_file, other.clone(), other], &checked, dir.path());
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], recorded, "{lines:?}");
        assert!(
            lines[1].starts_with(
                "warning[term-pattern-slow]: terms pattern 1 of other.toml has a nested repeat"
            ),
            "{lines:?}"
        );
    }

    #[test]
    fn a_validated_terms_file_is_not_read_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("terms.toml");
        std::fs::write(
            &file,
            "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
        )
        .expect("terms");
        let config = LoadedConfig::without_files(dir.path().to_path_buf());
        let resolved = lint_settings::resolve(
            &config,
            Path::new("doc.md"),
            &lint_settings::DocumentLayers::default(),
            lint_settings::presets(),
        );
        let catalog = Catalog::load().expect("the rules load");
        let settings = lint_settings::build(&catalog, &resolved, Vec::new(), &Overrides::default())
            .expect("settings");
        let inputs = TermInputs {
            files: vec![file.clone()],
            blocklists: Vec::new(),
            plugins: PluginTerms::default(),
            upgrade: UpgradeHelp::default(),
        };
        // The one read returns the valid file, then the file on disk becomes unreadable
        // content. Anything that read the path again would fail on the sentinel.
        let read_once = |path: &Path| {
            let loaded = TermsFile::load(path);
            std::fs::write(path, SENTINEL).expect("replace the file");
            loaded
        };
        let engine = catalog
            .engine_reading(settings, &inputs, dir.path(), &read_once, &mut 0)
            .unwrap_or_else(|e| panic!("the validated entries govern the engine: {e}"));
        let doc = engine
            .lint(&Input::markdown(
                "doc.md",
                "The team deploys zorblax today.\n",
            ))
            .expect("lint");
        let matched: Vec<&str> = doc
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == "core:terms.casing")
            .map(slopvac_model::Finding::matched_text)
            .collect();
        assert_eq!(matched, ["zorblax"]);
    }

    /// The patterns of the project's terms files and the plugins' share one byte budget, in
    /// rank order, and each compiles once. With the budget spent on the project's pattern, the
    /// plugin's first pattern is refused for the budget before it compiles; with room left, it
    /// compiles and its syntax refusal names the plugin file and the entry.
    #[rstest::rstest]
    #[case::budget_spent(0, "engine-unavailable", "at pattern 2", 1)]
    #[case::room_left(64, "terms-invalid", "plugin:acme/terms/words.toml", 2)]
    fn the_project_and_plugin_patterns_share_one_budget_in_rank_order(
        #[case] room: usize,
        #[case] code: &str,
        #[case] named: &str,
        #[case] compiled: usize,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("terms.toml");
        let project = r"\bACME-STD-\d+\b";
        std::fs::write(
            &file,
            format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{project}'\n"),
        )
        .expect("terms");
        let plugins = PluginTerms(Arc::new(PluginDecls {
            terms: Vec::new(),
            files: vec![PluginPatterns {
                shown: "plugin:acme/terms/words.toml".to_owned(),
                patterns: vec![TermPattern {
                    pattern: "(".to_owned(),
                    description: None,
                }],
            }],
        }));
        let inputs = TermInputs {
            files: vec![file],
            ..TermInputs::default()
        }
        .with_plugins(plugins);
        let limit = slopvac_engine::check_term_pattern(project)
            .expect("the project pattern compiles")
            .compiled_size()
            + room;
        let before = slopvac_engine::term_pattern_compiles();
        let Err(err) = read_declared(&inputs, &TermsFile::load, dir.path())
            .and_then(|declared| declared.compile(&inputs, dir.path(), limit))
        else {
            panic!("the plugin pattern must be refused");
        };
        assert_eq!(err.code, code, "{}", err.message);
        assert!(err.message.contains(named), "{}", err.message);
        assert_eq!(slopvac_engine::term_pattern_compiles() - before, compiled);
    }

    /// `count` valid patterns, each unique to `file`.
    fn valid_patterns(file: usize, count: usize) -> Vec<TermPattern> {
        (0..count)
            .map(|i| TermPattern {
                pattern: format!(r"\bACME-{file}-{i}-\d+\b"),
                description: None,
            })
            .collect()
    }

    /// The cheap limits are checked as each file arrives: past the group cap, or at a pattern
    /// longer than an authored pattern may be, no later file is read, and the refusal is the
    /// one that the compile of every file gives.
    #[rstest::rstest]
    #[case::group_cap(&[64, 64, 64, 64, 64], None, 5, "engine-unavailable", "pattern 257")]
    #[case::too_long(&[3, 64], Some(1), 1, "terms-invalid", "longer than 8192 bytes")]
    fn the_declarations_stop_at_the_first_file_past_a_cheap_limit(
        #[case] counts: &[usize],
        #[case] too_long_at: Option<usize>,
        #[case] reads: usize,
        #[case] code: &str,
        #[case] named: &str,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let files: Vec<PathBuf> = (0..=counts.len())
            .map(|f| dir.path().join(format!("terms-{f}.toml")))
            .collect();
        let inputs = TermInputs {
            files: files.clone(),
            ..TermInputs::default()
        };
        let calls = std::cell::Cell::new(0_usize);
        let read = |path: &Path| {
            let f = files.iter().position(|p| p == path).expect("a listed file");
            calls.set(calls.get() + 1);
            assert!(
                f < reads,
                "file {f} is read after the first file past a cheap limit"
            );
            let mut patterns = valid_patterns(f, counts[f]);
            if let (Some(at), 0) = (too_long_at, f) {
                patterns[at].pattern = "a".repeat(8193);
            }
            Ok(TermsFile {
                schema_version: 3,
                terms: Vec::new(),
                patterns,
            })
        };
        let Err(err) = read_entries(&inputs, dir.path(), &read, &mut 0) else {
            panic!("the declarations must be refused");
        };
        assert_eq!(calls.get(), reads);
        assert_eq!(err.code, code, "{}", err.message);
        assert!(err.message.contains(named), "{}", err.message);
    }
}
