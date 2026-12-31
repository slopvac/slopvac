//! `slopvac validate`: check config, front matter and inline directives without linting, and,
//! through a [`ContentChecks`] hook, the terms files, blocklists and path-source plugins that a
//! config names.
//!
//! The CLI crate wires `command` and `run` into its tree. The checks are plain functions so the
//! language server and tests call them directly.

use std::fs;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use clap::{Arg, ArgAction, ArgMatches, Command};
use ignore::{WalkBuilder, WalkState};
use slopvac_fs::ProseKind;
use slopvac_messages::Catalog;

use crate::diag::{Code, SourceFile, render};
use crate::directives;
use crate::discover::Discovery;
use crate::error::{ConfigError, error_line};
use crate::frontmatter::{self, Policy};
use crate::load::LoadedConfig;
use crate::messages::{ConfigMessage, ConfigPhrase, ConfigText};
use crate::presets::Presets;
use crate::prune::WalkPruner;
use crate::read::{MAX_DOCUMENT_BYTES, ReadFailure, read_text};
use crate::version::UpgradeHelp;

/// The JSON Schema of the `slopvac:` front-matter block, for editors.
pub const FRONTMATTER_SCHEMA: &str = include_str!("../../../schemas/v3/frontmatter.schema.json");

/// The JSON Schema of `slopvac.toml`, for editors.
pub const CONFIG_SCHEMA: &str = include_str!("../../../schemas/v3/config.schema.json");

/// One thing wrong, already rendered for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file it was found in.
    pub file: String,
    /// The error class. `None` for a [`Finding`] of a [`ContentChecks`] hook, whose code is
    /// not a config code and is part of `rendered`.
    pub code: Option<Code>,
    /// Plain-text output with the source line and a pointer.
    pub rendered: String,
}

/// Which `[terms]` list names a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermList {
    /// `terms.files`.
    Files,
    /// `terms.blocklists`.
    Blocklists,
}

impl TermList {
    /// The key in the `[terms]` table.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Blocklists => "blocklists",
        }
    }
}

/// What a [`ContentChecks`] hook found wrong with one file a config names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The file, as the report names it: never an absolute path outside the project.
    pub file: String,
    /// The rendered error, code included.
    pub rendered: String,
    /// The file could not be read, so the check is incomplete. Otherwise its content is
    /// invalid.
    pub unreadable: bool,
}

/// A note of a [`ContentChecks`] hook that leaves the exit code alone, such as a terms pattern
/// whose search work can grow fast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// The file it concerns, as the report names it.
    pub file: String,
    /// The rendered warning, code included.
    pub rendered: String,
}

/// What the check of the terms files of one config found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermsCheck {
    /// The refusals, as for [`ContentChecks::terms_file`].
    pub findings: Vec<Finding>,
    /// The warnings.
    pub warnings: Vec<Warning>,
}

/// Checks of the files a config names whose loaders live outside this crate: the contents of
/// terms files and blocklists, and the plugins with a path source. The CLI crate implements
/// it; this crate cannot depend on those loaders, because they depend on it.
pub trait ContentChecks {
    /// Check the terms file or blocklist at `path`, which `list` names. The path exists, or it
    /// could not be inspected: the check refuses a path that is not a readable regular file.
    /// `cwd` is the directory the run shows paths relative to.
    fn terms_file(&self, list: TermList, path: &Path, cwd: &Path) -> Option<Finding>;

    /// Check the terms files of `config`: each of `listed`, the existing files that a
    /// `terms.files` list of its files or of their `[[genres]]` and `[[overrides]]` blocks
    /// names, and each file that a lint reads for one of its settings groups, such as the
    /// default `.slopvac/terms.toml`. Each file is read once, and every check of it reads that
    /// one load. The default checks each of `listed` with [`Self::terms_file`].
    fn terms_files(&self, config: &LoadedConfig, listed: &[&Path], cwd: &Path) -> TermsCheck {
        let _ = config;
        TermsCheck {
            findings: listed
                .iter()
                .filter_map(|path| self.terms_file(TermList::Files, path, cwd))
                .collect(),
            warnings: Vec::new(),
        }
    }

    /// Check the plugins that `config` lists with a path source.
    fn plugins(&self, config: &LoadedConfig, cwd: &Path) -> Vec<Finding>;

    /// Check the settings of `config` that need the rule catalogue, as `lint` checks them: the
    /// rule, category and style names, and the genre of each `[[genres]]` block. The default
    /// checks nothing.
    fn settings(&self, config: &LoadedConfig, cwd: &Path) -> Vec<Finding> {
        let _ = (config, cwd);
        Vec::new()
    }

    /// Check the genre that the document at `file` names in its front
    /// matter or a directive against the genres that `lint` registers for it: the built-in ones
    /// and those of the plugins that `config`, the config that governs the document, lists. A
    /// document under no config takes the built-in genres only. A genre that no layer registers is a finding with
    /// the code and text that `lint` gives it. The document that names no genre, or a
    /// registered one, gives `None`. `front_matter` and `directives` are the blocks that the
    /// check of the document read, with the format's rules applied (an HTML document has no
    /// front matter), so the check and `lint` read the same settings.
    fn document_genre(
        &self,
        config: Option<&LoadedConfig>,
        file: &Path,
        front_matter: &frontmatter::Read,
        directives: &frontmatter::Read,
    ) -> Option<Finding>;

    /// Whether the document at `file` has a front-matter block, by the format that `lint`
    /// gives it: its name decides, as the engine's file kinds do. A standalone HTML document
    /// has none.
    fn has_front_matter(&self, file: &Path) -> bool;

    /// The help of a `schema_version` above the supported one, from the run's lookup of the
    /// install channel. The default names no command.
    fn upgrade(&self) -> UpgradeHelp {
        UpgradeHelp::default()
    }
}

/// A [`ContentChecks`] that checks nothing, for a caller with no loaders.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoContentChecks;

impl ContentChecks for NoContentChecks {
    fn terms_file(&self, _: TermList, _: &Path, _: &Path) -> Option<Finding> {
        None
    }

    fn plugins(&self, _: &LoadedConfig, _: &Path) -> Vec<Finding> {
        Vec::new()
    }

    fn document_genre(
        &self,
        _: Option<&LoadedConfig>,
        _: &Path,
        _: &frontmatter::Read,
        _: &frontmatter::Read,
    ) -> Option<Finding> {
        None
    }

    // No engine here to classify by: the shared name classifier stands in for it.
    fn has_front_matter(&self, file: &Path) -> bool {
        prose_kind(file) != Some(ProseKind::Html)
    }
}

/// What a validation run found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// How many documents and config files were read.
    pub checked: usize,
    /// Every problem, in the order found.
    pub problems: Vec<Problem>,
    /// Every warning, in the order found. A warning leaves the exit code alone.
    pub warnings: Vec<Warning>,
    incomplete: bool,
}

impl Report {
    /// Process exit code: 0 when clean, 1 for problems in documents and in the files a config
    /// names, and 2 when the check is incomplete: a config did not load, a path did not exist,
    /// a file or directory could not be read, or the front-matter parser failed on a document
    /// (a contained panic, not malformed input, which exits 1). A run that skipped something
    /// never reports clean.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self.incomplete {
            2
        } else {
            u8::from(!self.problems.is_empty())
        }
    }
}

/// Validate the config that applies to `cwd` (or `explicit`, relative to `cwd` as the user typed
/// it) and every document under `paths`. With paths and no `explicit` file, the config of
/// `cwd` is not looked up: each document's own config, and the config of each directory
/// operand, is checked once. `checks` checks the contents of the terms files,
/// blocklists and path-source plugins that each config names, and the genre that each document
/// declares.
///
/// A path that is a directory is walked for documents. With no paths the run checks the
/// config alone.
pub fn validate(
    cwd: &Path,
    explicit: Option<&Path>,
    paths: &[PathBuf],
    presets: &dyn Presets,
    checks: &dyn ContentChecks,
) -> Report {
    let mut report = Report::default();
    let discovery = Discovery::new(presets).with_upgrade(checks.upgrade());
    let config = match run_config(cwd, explicit, paths, &discovery) {
        Ok(c) => c,
        Err(e) => {
            report.incomplete = true;
            report.problems.push(config_problem(&e));
            return report;
        }
    };
    let mut configs = Checked {
        seen: Vec::new(),
        cwd,
        checks,
    };
    if let Some(c) = &config {
        configs.once(c, &mut report);
    }
    if explicit.is_none() {
        configs.dir_operands(paths, &discovery, &mut report);
    }
    let explicit = explicit.and(config.as_ref());
    for file in collect(paths, cwd, explicit, &mut report) {
        let Ok(config) = file_config(explicit, &file, &discovery, &mut report) else {
            continue;
        };
        if let Some(c) = &config {
            configs.once(c, &mut report);
        }
        let doc = Document {
            config: config.as_deref(),
            checks,
        };
        check_document(&file, cwd, &doc, &mut report);
    }
    report
}

/// The config that applies to the whole run: the `explicit` file, else none when `paths` names
/// any operand, else the config of `cwd`.
fn run_config(
    cwd: &Path,
    explicit: Option<&Path>,
    paths: &[PathBuf],
    discovery: &Discovery<'_>,
) -> Result<Option<Arc<LoadedConfig>>, ConfigError> {
    match explicit {
        Some(p) => discovery.explicit_in(cwd, p).map(Some),
        None if !paths.is_empty() => Ok(None),
        None => discovery.nearest(cwd),
    }
}

/// The config of `file`: the `explicit` one when given, else, as `lint` does, the nearest
/// config of the target's canonical parent, not the alias's. `Err` when that config does not
/// load, which `report` records.
fn file_config(
    explicit: Option<&Arc<LoadedConfig>>,
    file: &Path,
    discovery: &Discovery<'_>,
    report: &mut Report,
) -> Result<Option<Arc<LoadedConfig>>, ()> {
    if let Some(config) = explicit {
        return Ok(Some(Arc::clone(config)));
    }
    config_parent(file).map_or(Ok(None), |dir| nearest_or_report(discovery, &dir, report))
}

/// The configs that a run checked, so each is checked once.
struct Checked<'a> {
    seen: Vec<*const LoadedConfig>,
    cwd: &'a Path,
    checks: &'a dyn ContentChecks,
}

impl Checked<'_> {
    /// Check the config of each directory operand of `paths`, as lint checks it, even when the
    /// walk reaches no document under it.
    fn dir_operands(&mut self, paths: &[PathBuf], discovery: &Discovery<'_>, report: &mut Report) {
        for dir in paths
            .iter()
            .map(|p| self.cwd.join(p))
            .filter(|p| p.is_dir())
        {
            if let Ok(Some(c)) = nearest_or_report(discovery, &dir, report) {
                self.once(&c, report);
            }
        }
    }

    /// Check `config` unless the run checked it already.
    fn once(&mut self, config: &Arc<LoadedConfig>, report: &mut Report) {
        check_config_once(config, &mut self.seen, self.cwd, self.checks, report);
    }
}

/// The nearest config of `dir`, or `Err` when it does not load, which `report` records.
fn nearest_or_report(
    discovery: &Discovery<'_>,
    dir: &Path,
    report: &mut Report,
) -> Result<Option<Arc<LoadedConfig>>, ()> {
    discovery.nearest(dir).map_err(|e| {
        report.incomplete = true;
        report.problems.push(config_problem(&e));
    })
}

/// The directory whose nearest config governs `file`: the parent of its canonical path, or of
/// the path itself when it cannot be resolved.
fn config_parent(file: &Path) -> Option<PathBuf> {
    fs::canonicalize(file)
        .ok()
        .and_then(|c| c.parent().map(Path::to_path_buf))
        .or_else(|| file.parent().map(Path::to_path_buf))
}

/// Count a loaded config and check its referenced files, once per distinct config.
fn check_config_once(
    config: &Arc<LoadedConfig>,
    seen: &mut Vec<*const LoadedConfig>,
    cwd: &Path,
    checks: &dyn ContentChecks,
    report: &mut Report,
) {
    let id = Arc::as_ptr(config);
    if seen.contains(&id) {
        return;
    }
    seen.push(id);
    report.checked += config.files.len();
    let entries = term_entries(config, cwd);
    let mut listed: Vec<&Path> = Vec::new();
    for entry in &entries {
        // Only a path that does not exist is missing. Any other failure to stat it, and a path
        // that is not a regular file, goes to the capped loader, which refuses it.
        if missing(&entry.path) {
            report.problems.push(entry.missing());
        } else if entry.list == TermList::Files {
            if !listed.contains(&entry.path.as_path()) {
                listed.push(&entry.path);
            }
        } else if let Some(finding) = checks.terms_file(entry.list, &entry.path, cwd) {
            add_finding(report, finding);
        }
    }
    let terms = checks.terms_files(config, &listed, cwd);
    for finding in terms.findings {
        add_finding(report, finding);
    }
    report.warnings.extend(terms.warnings);
    for finding in checks.plugins(config, cwd) {
        add_finding(report, finding);
    }
    for finding in checks.settings(config, cwd) {
        add_finding(report, finding);
    }
}

/// Whether `path` does not exist. Any other failure to stat it is not missing.
fn missing(path: &Path) -> bool {
    fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Record what a [`ContentChecks`] hook found. An unreadable file makes the check incomplete.
fn add_finding(report: &mut Report, finding: Finding) {
    report.incomplete |= finding.unreadable;
    report.problems.push(Problem {
        file: finding.file,
        code: None,
        rendered: finding.rendered,
    });
}

fn config_problem(e: &ConfigError) -> Problem {
    match e {
        ConfigError::Rejected(r) => Problem {
            file: r.file.clone(),
            code: r.diagnostics.first().map(|d| d.code),
            rendered: r.render(),
        },
        ConfigError::Io { path, .. } | ConfigError::TooLarge { path, .. } => Problem {
            file: path.clone(),
            code: Some(e.code()),
            rendered: e.render(),
        },
    }
}

/// The documents under `paths`. A directory walk leaves out the built-in directories that the
/// governing config does not re-include: `explicit` when `--config` names it, else the nearest
/// config of each directory, as for `lint`.
fn collect(
    paths: &[PathBuf],
    cwd: &Path,
    explicit: Option<&Arc<LoadedConfig>>,
    report: &mut Report,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let pruner = Arc::new(explicit.map_or_else(WalkPruner::new, |c| {
        WalkPruner::new().with_config(Arc::clone(c))
    }));
    for p in paths {
        let p = if p.is_absolute() {
            p.clone()
        } else {
            cwd.join(p)
        };
        let shown = shown_path(&p, cwd);
        if p.is_dir() {
            let mut found = Vec::new();
            let mut failures = Vec::new();
            let mut walk = WalkBuilder::new(&p);
            walk.standard_filters(false)
                .hidden(false)
                .follow_links(false);
            pruner.walk(walk, |entry| {
                match entry {
                    Ok(e) => {
                        let f = e.into_path();
                        if f.is_file() && prose_kind(&f).is_some() {
                            found.push(f);
                        }
                    }
                    Err(err) => failures.push(err.io_error().map_or(
                        ConfigPhrase::ReasonDirectory.as_static(),
                        crate::error::reason,
                    )),
                }
                WalkState::Continue
            });
            for reason in failures {
                unreadable(
                    report,
                    &shown,
                    &ConfigText::UnreadableInside {
                        path: shown.clone(),
                        reason: reason.to_owned(),
                    },
                );
            }
            found.sort();
            out.extend(found);
        } else if p.exists() {
            out.push(p);
        } else {
            unreadable(
                report,
                &shown,
                &ConfigMessage::Io {
                    path: shown.clone(),
                    reason: ConfigPhrase::ReasonNotFound.text(),
                },
            );
        }
    }
    out
}

/// Record a path that could not be read. The check is incomplete.
fn unreadable(report: &mut Report, file: &str, message: &dyn Catalog) {
    unreadable_with(report, file, Code::Io, message);
}

/// Record a path that could not be read, under `code`. The check is incomplete.
fn unreadable_with(report: &mut Report, file: &str, code: Code, message: &dyn Catalog) {
    report.incomplete = true;
    report.problems.push(Problem {
        file: file.to_owned(),
        code: Some(code),
        rendered: error_line(code, message),
    });
}

/// The prose kind of a file, by name suffix as lint classifies it: a bare `.md` has no extension
/// to `Path::extension` but is a Markdown file.
fn prose_kind(path: &Path) -> Option<ProseKind> {
    path.file_name()
        .map(|n| n.to_string_lossy())
        .and_then(|n| ProseKind::from_file_name(&n))
}

/// The configs and checks that apply to one document.
struct Document<'a> {
    /// The config that governs the document, which names the plugins of its genres.
    config: Option<&'a LoadedConfig>,
    checks: &'a dyn ContentChecks,
}

fn check_document(file: &Path, cwd: &Path, doc: &Document<'_>, report: &mut Report) {
    let config = doc.config;
    let shown = shown_path(file, cwd);
    // The path is relative to the config root when it is under it, else absolute: a nested
    // config linked from outside the repository has its root there, but an enclosing config
    // still matches the document by its absolute path, as lint does (`config_for_file`).
    if let Some(c) = config
        && let Ok(canon) = fs::canonicalize(file)
        && c.is_excluded(canon.strip_prefix(&c.root).unwrap_or(&canon))
    {
        return;
    }
    let text = match read_text(file, MAX_DOCUMENT_BYTES) {
        Ok(t) => t,
        Err(ReadFailure::TooLarge(cap)) => {
            let message = ConfigMessage::DocumentTooLarge {
                path: shown.clone(),
                cap,
            };
            unreadable_with(report, &shown, Code::DocumentTooLarge, &message);
            return;
        }
        Err(ReadFailure::Io(e) | ReadFailure::Missing(e)) => {
            let message = ConfigMessage::Io {
                path: shown.clone(),
                reason: crate::error::reason(&e).to_owned(),
            };
            unreadable(report, &shown, &message);
            return;
        }
    };
    report.checked += 1;
    let policy = config.map_or_else(Policy::core, Policy::from_config);
    // An HTML document has no front matter; lint skips it too (`DocumentBlocks::read` in
    // `crates/slopvac/src/lint_settings.rs`). Directives still apply.
    let front_matter = if doc.checks.has_front_matter(file) {
        frontmatter::read(&text, &shown, &policy)
    } else {
        frontmatter::Read::default()
    };
    // A contained parser failure means the block was not read: the run is incomplete.
    report.incomplete |= front_matter.parser_failure;
    let inline = directives::read(&text, &shown, &policy);
    for d in front_matter.diagnostics.iter().chain(&inline.diagnostics) {
        report.problems.push(Problem {
            file: shown.clone(),
            code: Some(d.code),
            rendered: render(
                SourceFile {
                    name: &shown,
                    text: &text,
                },
                std::slice::from_ref(d),
            ),
        });
    }
    if let Some(finding) = doc
        .checks
        .document_genre(config, file, &front_matter, &inline)
    {
        add_finding(report, finding);
    }
}

/// One `terms.files` or `terms.blocklists` entry of a file in the config chain.
struct TermEntry {
    list: TermList,
    /// The entry as the report names it: as written when it is relative and stays under the
    /// working directory, else by `slopvac_fs::display_physical`, so no message prints the
    /// directories outside the project (policies.md, 1.7).
    name: String,
    /// The entry joined to the directory of the config file that holds it, as lint joins it:
    /// `..` is left for the file system to resolve after any link.
    path: PathBuf,
    /// The config file, as the report names it.
    file: String,
    line: usize,
    column: usize,
}

impl TermEntry {
    /// The problem of an entry that names no file.
    fn missing(&self) -> Problem {
        let message = ConfigText::TermFileMissing {
            key: self.list.key().to_owned(),
            name: self.name.clone(),
            file: self.file.clone(),
            line: self.line,
            column: self.column,
        };
        Problem {
            file: self.file.clone(),
            code: Some(Code::InvalidValue),
            rendered: error_line(Code::InvalidValue, &message),
        }
    }
}

/// Whether `path` resolves, after links, to a place under `root`. A path that cannot be placed
/// with certainty does not.
fn resolves_under(path: &Path, root: &Path) -> bool {
    match (
        slopvac_fs::resolve_physical(path),
        slopvac_fs::resolve_physical(root),
    ) {
        (Some(path), Some(root)) => path.starts_with(root),
        _ => false,
    }
}

/// Every `terms.files` and `terms.blocklists` entry in the config chain, in file order.
fn term_entries(config: &LoadedConfig, cwd: &Path) -> Vec<TermEntry> {
    let mut out = Vec::new();
    for file in &config.files {
        let dir = Path::new(&file.display)
            .parent()
            .map_or_else(|| config.root.clone(), |p| config.root.join(p));
        // The whole-file settings, then each `[[genres]]` and `[[overrides]]` block: a lint
        // reads the lists of a block for the documents it matches.
        let scopes = std::iter::once(&file.settings).chain(file.blocks.iter().map(|b| &b.settings));
        for (settings, list) in scopes
            .flat_map(|settings| [TermList::Files, TermList::Blocklists].map(|l| (settings, l)))
        {
            let Some(s) = settings.iter().find(|s| s.path == ["terms", list.key()]) else {
                continue;
            };
            for name in s
                .value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
            {
                let path = dir.join(name);
                let name = if Path::new(name).is_relative() && resolves_under(&path, cwd) {
                    name.to_owned()
                } else {
                    slopvac_fs::display_physical(&path, cwd)
                };
                out.push(TermEntry {
                    list,
                    name,
                    path,
                    file: file.display.clone(),
                    line: s.source.line.map_or(1, NonZeroUsize::get),
                    column: s.source.column.map_or(1, NonZeroUsize::get),
                });
            }
        }
    }
    out
}

/// The `validate` subcommand definition.
#[must_use]
pub fn command() -> Command {
    Command::new("validate")
        .about(ConfigPhrase::ValidateAbout.as_static())
        .arg(
            Arg::new("paths")
                .num_args(0..)
                .value_parser(clap::value_parser!(PathBuf))
                .help(ConfigPhrase::ValidatePaths.as_static()),
        )
        .arg(
            Arg::new("config")
                .long("config")
                .value_parser(clap::value_parser!(PathBuf))
                .help(ConfigPhrase::ValidateConfig.as_static()),
        )
        .arg(
            Arg::new("schema")
                .long("schema")
                .value_parser(["frontmatter", "config"])
                .help(ConfigPhrase::ValidateSchema.as_static()),
        )
        .arg(
            Arg::new("quiet")
                .long("quiet")
                .short('q')
                .action(ArgAction::SetTrue)
                .help(ConfigPhrase::ValidateQuiet.as_static()),
        )
}

/// Run the subcommand, writing to `out`. `checks` is passed to [`validate`]. Returns the exit
/// code.
pub fn run(
    matches: &ArgMatches,
    cwd: &Path,
    presets: &dyn Presets,
    checks: &dyn ContentChecks,
    out: &mut dyn Write,
) -> std::io::Result<u8> {
    if let Some(which) = matches.get_one::<String>("schema") {
        let schema = if which == "frontmatter" {
            FRONTMATTER_SCHEMA
        } else {
            CONFIG_SCHEMA
        };
        out.write_all(schema.as_bytes())?;
        return Ok(0);
    }
    let paths: Vec<PathBuf> = matches
        .get_many::<PathBuf>("paths")
        .map_or_default(|v| v.cloned().collect());
    let config = matches.get_one::<PathBuf>("config");
    let report = validate(cwd, config.map(PathBuf::as_path), &paths, presets, checks);
    for p in &report.problems {
        writeln!(out, "{}\n", p.rendered)?;
    }
    for w in &report.warnings {
        writeln!(out, "{}\n", w.rendered)?;
    }
    if !matches.get_flag("quiet") {
        let summary = ConfigText::ValidateSummary {
            checked: report.checked,
            problems: report.problems.len(),
        };
        writeln!(out, "{summary}")?;
    }
    Ok(report.exit_code())
}

/// How a document is named in the report: as written, relative to `cwd`, when it sits under
/// it and still resolves there after links and `..`, else by `slopvac_fs::display_physical`
/// (`<external>/<file name>`), so no run prints the directories above or beside the project
/// (policies.md, 1.7). This is the provenance that the document's settings carry; the file's
/// own name picks its syntax and is never taken from here.
fn shown_path(path: &Path, cwd: &Path) -> String {
    match path.strip_prefix(cwd) {
        Ok(rel) if resolves_under(path, cwd) => slash_path(rel),
        _ if path.is_absolute() => slopvac_fs::display_physical(path, cwd),
        _ => slash_path(path),
    }
}

/// A relative `path` with `/` between components on every platform, so output reads the
/// same on Windows. A path with a root or a drive prefix (`C:foo`) keeps its native form.
fn slash_path(path: &Path) -> String {
    if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
        return path.display().to_string();
    }
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::*;
    use crate::frontmatter::inject_parser_failure;
    use crate::presets::PluginFile;
    use crate::source::Setting;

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

    #[test]
    fn a_parser_failure_shows_its_location_and_none_of_the_block() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let doc = "+++\nsecret_marker = \"hidden\"\nslopvac = 1\n+++\nBody.\n";
        std::fs::write(cwd.join("a.md"), doc).unwrap();
        let report = {
            let _fail = inject_parser_failure();
            validate(
                &cwd,
                None,
                &[cwd.join("a.md")],
                &NoPresets,
                &NoContentChecks,
            )
        };
        assert_eq!(report.problems.len(), 1);
        let problem = &report.problems[0];
        assert_eq!(problem.code, Some(Code::Parse));
        assert!(
            problem.rendered.contains("config-parse"),
            "{}",
            problem.rendered
        );
        assert!(
            problem.rendered.contains("a.md:2:1"),
            "{}",
            problem.rendered
        );
        assert!(
            !problem.rendered.contains("secret_marker"),
            "{}",
            problem.rendered
        );
        assert!(!problem.rendered.contains("hidden"), "{}", problem.rendered);
        assert_eq!(report.exit_code(), 2);
    }

    #[test]
    fn malformed_front_matter_exits_one_not_two() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(cwd.join("a.md"), "+++\nslopvac = =\n+++\nBody.\n").unwrap();
        let report = validate(
            &cwd,
            None,
            &[cwd.join("a.md")],
            &NoPresets,
            &NoContentChecks,
        );
        assert_eq!(report.problems.len(), 1);
        assert_eq!(report.exit_code(), 1);
    }
}
