//! Rewrite of one 2.x config document into the 3.0 shape.
//!
//! The input is TOML text. The output keeps comments and key order. Settings with no
//! 3.0 equivalent are collected as [`Dropped`] and block the rewrite.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::{Code, ConfigError, LoadedConfig, PluginFile, Presets, Setting};
use toml_edit::{Array, DocumentMut, Item, RawString, Table, TableLike, Value, value};

use crate::capped::{Blockers, SourceLabel};
use crate::limits::{Budget, Kind};
use crate::messages::{MigratePhrase, MigrateText, path_reason};
use crate::nesting::{self, Refusal, TABLES_KEY};
use crate::provenance::{KeyLines, KeyPath, key_lines};
use crate::walk::is_repository;
use crate::{Dropped, Error, Options, RenameTable, overrides, preserve_doc};

const THRESHOLD_KEYS: &[&str] = &[
    "max_total_per_100_words",
    "max_errors",
    "max_warnings",
    "min_score",
    "max_unicode_dashes",
];
const CATEGORY_KEYS: &[&str] = &[
    "severity",
    "minimum_severity",
    "max_per_100_words",
    "weight",
];
const GUIDANCE_KEYS: &[&str] = &["write", "review", "review_depth", "report"];
const TOP_KEYS: &[&str] = &[
    "mode",
    "profile",
    "categories",
    "rules",
    "thresholds",
    "vale",
    "locale",
    "vocabulary",
    "guidance",
    "overrides",
    "exclude",
];
const OVERRIDE_KEYS: &[&str] = &[
    "files",
    "profile",
    "categories",
    "rules",
    "thresholds",
    "vale",
    "locale",
    "vocabulary",
    "guidance",
];

/// The result of a successful rewrite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rewrite {
    /// The 3.0 document text.
    pub text: String,
    /// One line per change that is not a plain copy.
    pub notes: Vec<String>,
    /// The categories that 3.0 no longer has and the rewrite dropped, with lines in
    /// `text`'s source. A caller that embeds the source in a larger file maps the
    /// lines first, then renders each with [`Dropped::category_removed_notice`].
    pub removed_categories: Vec<Dropped>,
    /// The rules that 3.0 no longer has and the rewrite dropped, with the same line
    /// rules as `removed_categories`. Render each with [`Dropped::rule_removed_notice`].
    pub removed_rules: Vec<Dropped>,
}

/// Rewrite 2.x config text. `file` names the source in diagnostics.
///
/// Returns every unrepresentable setting at once, so a user fixes them in one pass.
pub fn migrate_config(
    text: &str,
    file: impl AsRef<Path>,
    renames: &RenameTable,
    options: Options,
) -> Result<Rewrite, Error> {
    migrate_config_in(text, file.as_ref(), renames, options, None)
}

/// [`migrate_config`] for text that came from a `[tool.slopvac]` table. `outer` holds the
/// line of every key in the file that holds the table, so each blocker is given its line in
/// that file before its key is clipped for display.
pub(crate) fn migrate_config_in(
    text: &str,
    file: &Path,
    renames: &RenameTable,
    options: Options,
    outer: Option<&KeyLines>,
) -> Result<Rewrite, Error> {
    let shown = file.display().to_string();
    nesting::check(text).map_err(|refusal| match refusal {
        Refusal::TooDeep(e) => Error::Dropped(vec![e.dropped(file, TABLES_KEY)]),
        Refusal::Invalid(e) => Error::toml(&shown, text, &e),
        Refusal::ParserFailed => Error::Parse {
            file: shown.clone(),
            message: MigratePhrase::ParserFailed.as_static().to_owned(),
        },
    })?;
    let own = key_lines(text).map_err(|e| Error::Parse {
        file: shown.clone(),
        message: e,
    })?;
    let lines = Lines { own: &own, outer };
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| Error::toml(&shown, text, &e))?;
    if !is_legacy(text, &shown)? {
        return Err(Error::AlreadyMigrated { file: shown });
    }
    let original = doc.clone();
    let checked = overrides::check(&original, &shown, lines)?;
    let mut cx = Cx {
        file: SourceLabel::new(file),
        lines,
        renames,
        checked,
        dropped: Blockers::default(),
        notes: Vec::new(),
        removed_categories: Vec::new(),
        removed_rules: Vec::new(),
        preserve: options.preserve_behavior,
        project_levels: Vec::new(),
        head_comment: String::new(),
    };
    migrate_scope(
        doc.as_table_mut(),
        &KeyPath::default(),
        Scope::Project,
        &mut cx,
    );
    if cx.dropped.is_empty() && options.preserve_behavior {
        preserve_doc::apply(
            &original,
            &mut doc,
            &mut preserve_doc::Ctx {
                file: &cx.file,
                lines,
                renames,
                checked,
                dropped: &mut cx.dropped,
                notes: &mut cx.notes,
            },
        )?;
    }
    if cx.dropped.is_empty() {
        doc.insert("schema_version", value(3));
        let body = doc.to_string();
        let text = if cx.head_comment.is_empty() {
            body
        } else {
            format!("{}\n{body}", cx.head_comment)
        };
        Ok(Rewrite {
            text,
            notes: cx.notes,
            removed_categories: cx.removed_categories,
            removed_rules: cx.removed_rules,
        })
    } else {
        Err(Error::Dropped(cx.dropped.finish()))
    }
}

/// Load `text`, the migrated config that would be written at `path`, through the 3.0
/// config loader, so `migrate` never writes a config that 3.0 refuses. `label` names it in
/// the error. Only the directory of `path` must exist.
///
/// No plugin is consulted: migrate writes no `extends` or genre, and a style name is checked
/// when the lint resolves it.
///
/// # Errors
/// [`Error::InvalidOutput`], with every problem the loader names as its [`LoadRefusal`].
pub(crate) fn check_loads(path: &Path, label: &str, text: &str) -> Result<LoadedConfig, Error> {
    slopvac_config::load_text(path, label, text.to_owned(), &NoPlugins).map_err(|e| {
        Error::InvalidOutput {
            file: label.to_owned(),
            cause: LoadRefusal::new(e),
        }
    })
}

/// Where the planner may read a config: the canonical migration root and the repository that
/// holds it (`docs/contract/config.md`, sections 2 and 5).
#[derive(Debug, Clone)]
pub(crate) struct Bounds {
    /// The canonical migration root.
    pub(crate) base: PathBuf,
    /// The nearest directory at or above `base` that holds `.git`, or `None` when no
    /// repository holds the root.
    pub(crate) repository: Option<PathBuf>,
}

impl Bounds {
    /// The bounds of the migration root `base`, which is canonical.
    pub(crate) fn of(base: PathBuf) -> Self {
        let repository = base
            .ancestors()
            .find(|dir| is_repository(dir))
            .map(Path::to_owned);
        Self { base, repository }
    }

    /// `path` for a message: relative to the migration root, or `<external>/<file name>`.
    fn shown(&self, path: &Path) -> String {
        slopvac_fs::display_under_root(path, &self.base)
    }

    /// [`Bounds::shown`] as the path a blocker carries, which keeps the bytes of a directory
    /// name that is not UTF-8. A file outside the root is `<external>/<file name>`, and that
    /// name is UTF-8: it comes from an `extends` string or is a config file name.
    fn shown_file(&self, path: &Path) -> PathBuf {
        match slopvac_fs::lexical_normalize(path).strip_prefix(&self.base) {
            Ok(relative) if !relative.as_os_str().is_empty() => relative.to_owned(),
            _ => self.shown(path).into(),
        }
    }

    /// Refuse a file that an `extends` entry names before it is read: one that is a symlink or
    /// sits below one that counts ([`crate::symlink::resolve`]), one that resolves into a
    /// repository nested below the project's, and one that resolves outside the project's
    /// repository. With no repository around the root, a file in a repository below the root
    /// is in a nested one, and a file in any other repository is outside. The bounds apply to
    /// the resolved path, not to its spelling.
    ///
    /// `Ok` is the resolved path, which is the one to read.
    fn check_layer(&self, file: &Path) -> Result<PathBuf, Error> {
        let resolved = crate::symlink::resolve(file, &self.base)
            .map_err(|link| crate::messages::config_symlink(&self.shown(&link)))?;
        self.check_resolved(file, &resolved)
    }

    /// The bounds part of [`Bounds::check_layer`], for `resolved`, the path that `file`
    /// resolves to with every link on it checked. The part of `resolved` that exists is
    /// canonicalized first, so the bounds, which are canonical, compare the path on disk and
    /// not a spelling of it, such as one in another case on a case-insensitive volume.
    fn check_resolved(&self, file: &Path, resolved: &Path) -> Result<PathBuf, Error> {
        let resolved = crate::symlink::canonical_prefix(resolved);
        let refuse = |why: MigratePhrase| {
            Err(Error::Unsafe(path_reason(
                &self.shown(file),
                why.as_static(),
            )))
        };
        if let Some(repository) = &self.repository
            && !resolved.starts_with(repository)
        {
            return refuse(MigratePhrase::WhyOutsideRepository);
        }
        for dir in resolved.ancestors().skip(1) {
            if self.repository.as_deref() == Some(dir) {
                break;
            }
            if is_repository(dir) {
                return refuse(
                    if self.repository.is_some() || dir.starts_with(&self.base) {
                        MigratePhrase::WhyNestedRepository
                    } else {
                        MigratePhrase::WhyOutsideRepository
                    },
                );
            }
        }
        Ok(resolved)
    }

    /// Read a file that an `extends` entry names as one more layer of a config: refused by
    /// [`Bounds::check_layer`] before any read, charged to `budget`, and passed through
    /// [`nesting::check`] before the loader parses it. The read takes the resolved path, which
    /// the check bounded.
    ///
    /// `Err(Ok(e))` is a read that the loader reports as it does its own failed read, such as
    /// a missing file. `Err(Err(e))` is a refusal that stops the plan.
    fn read_layer(
        &self,
        file: &Path,
        budget: &mut Budget,
    ) -> Result<String, Result<std::io::Error, Error>> {
        let resolved = self.check_layer(file).map_err(Err)?;
        let text = budget
            .read_regular(&resolved, &self.shown(file), Kind::Config)
            .map_err(|e| match e {
                Error::Io { source, .. } => Ok(source),
                e @ (Error::RunLimit { .. } | Error::Unsafe(_)) => Err(e),
                other => Ok(std::io::Error::other(other.to_string())),
            })?;
        match nesting::check(&text) {
            Ok(()) => Ok(text),
            Err(Refusal::TooDeep(e)) => Err(Err(Error::Dropped(vec![
                e.dropped(&self.shown_file(file), TABLES_KEY),
            ]))),
            // The loader would parse what `toml_edit` refused, so it gets no text.
            Err(Refusal::Invalid(e)) => Err(Ok(std::io::Error::other(crate::parse_detail(
                &text,
                e.span(),
                e.message(),
            )))),
            Err(Refusal::ParserFailed) => Err(Ok(std::io::Error::other(
                MigratePhrase::ParserFailed.as_static(),
            ))),
        }
    }
}

/// Load `text`, a 3.0 config that would sit at `path`, with everything it extends, through
/// the 3.0 config loader, for the `exclude` list that `slopvac lint` applies under it.
///
/// The caller has passed `text` through [`nesting::check`]. Each file it extends is read
/// through [`Bounds`]: it is checked for its place and its nesting and charged to `budget`
/// before the loader parses it.
///
/// `Ok(None)` when the loader refuses the config for another reason than an `extends` budget.
/// Lint then refuses the config, and so does the comparison, so the excludes do not matter
/// there.
///
/// # Errors
/// A file it extends that [`Bounds`] refuses, or that passes the run's [`Limits`](crate::Limits)
/// or nests too deep. An `extends` graph over a budget of the loader, such as a chain deeper
/// than [`slopvac_config::MAX_EXTENDS_DEPTH`], is [`Error::Lint`], as the comparison would
/// report it.
pub(crate) fn load_scope(
    path: &Path,
    label: &str,
    text: &str,
    bounds: &Bounds,
    budget: &mut Budget,
) -> Result<Option<LoadedConfig>, Error> {
    match load_bounded(path, label, text.to_owned(), &NoPlugins, bounds, budget)? {
        Ok(config) => Ok(Some(config)),
        Err(ConfigError::Rejected(rejected))
            if rejected
                .diagnostics
                .iter()
                .any(|d| d.code == Code::BudgetExceeded) =>
        {
            let cause = LoadRefusal::new(ConfigError::Rejected(rejected));
            Err(Error::Lint(path_reason(label, &cause.to_string())))
        }
        Err(_) => Ok(None),
    }
}

/// Load `text`, the config at `path`, through the 3.0 config loader, with each file it extends
/// read by [`Bounds::read_layer`].
///
/// The outer `Err` is a refusal of a file it extends that stops the run. The inner result is
/// the loader's own.
fn load_bounded(
    path: &Path,
    label: &str,
    text: String,
    presets: &dyn Presets,
    bounds: &Bounds,
    budget: &mut Budget,
) -> Result<Result<LoadedConfig, ConfigError>, Error> {
    let mut refused = None;
    let loaded = {
        let mut read = |file: &Path| {
            bounds.read_layer(file, budget).map_err(|e| match e {
                Ok(io) => io,
                Err(e) => {
                    refused = Some(e);
                    // The loader reports this error, and the caller gets `refused` instead.
                    std::io::Error::from(std::io::ErrorKind::Other)
                }
            })
        };
        slopvac_config::load_text_reading(path, label, text, presets, &mut read)
    };
    match refused {
        Some(e) => Err(e),
        None => Ok(loaded),
    }
}

/// The loader that the comparison loads each config with, so every file an `extends` entry
/// names is checked and read as the planner reads it: refused by its resolved place before any
/// read, charged to the run's budget, and checked for nesting (`docs/contract/config.md`,
/// section 5). The comparison opens no `extends` file any other way.
pub struct Layers<'a> {
    bounds: &'a Bounds,
    budget: &'a mut Budget,
}

impl<'a> Layers<'a> {
    pub(crate) fn new(bounds: &'a Bounds, budget: &'a mut Budget) -> Self {
        Self { bounds, budget }
    }

    /// Load `text`, the config at `path` that `label` names, with everything it extends.
    ///
    /// The inner result is the loader's own, as [`slopvac_config::load_text`] gives it.
    ///
    /// # Errors
    /// A file it extends that the bounds refuse, such as a symlink or a file outside the
    /// project's repository, one that passes the run's [`Limits`](crate::Limits), or one that
    /// nests too deep. Nothing is read from a refused file.
    pub fn load_text(
        &mut self,
        path: &Path,
        label: &str,
        text: String,
        presets: &dyn Presets,
    ) -> Result<Result<LoadedConfig, ConfigError>, Error> {
        load_bounded(path, label, text, presets, self.bounds, self.budget)
    }
}

impl std::fmt::Debug for Layers<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layers").finish_non_exhaustive()
    }
}

/// A config above the migration root, as [`load_scope_text`] loads it.
#[derive(Debug)]
pub(crate) enum AboveScope {
    /// The config, or `None` when it is not TOML or the loader refuses it, as
    /// [`load_scope`] says.
    Loaded(Option<Box<LoadedConfig>>),
    /// Its own text nests deeper than `migrate` parses: the refusal for a document whose
    /// nearest config it is. Lint skips it when it encloses a nearer config, so it excludes
    /// nothing then.
    TooDeep(Error),
}

/// Load `text`, the config at `path` above the migration root, as [`load_scope`] does, after
/// [`nesting::check`] passes it.
///
/// A config that the loader refuses loads as `None`: lint skips such a config when it
/// encloses a nearer one and refuses it when it is the nearest, as the comparison does, so no
/// document is excluded by it here. Text that nests too deep is [`AboveScope::TooDeep`], for
/// the caller to refuse only where it is the nearest config.
///
/// # Errors
/// As [`load_scope`]: a file it extends that nests too deep still stops the plan.
pub(crate) fn load_scope_text(
    path: &Path,
    text: &str,
    bounds: &Bounds,
    budget: &mut Budget,
) -> Result<AboveScope, Error> {
    let label = bounds.shown(path);
    match nesting::check(text) {
        Ok(()) => load_scope(path, &label, text, bounds, budget)
            .map(|config| AboveScope::Loaded(config.map(Box::new))),
        Err(Refusal::TooDeep(e)) => Ok(AboveScope::TooDeep(Error::Dropped(vec![
            e.dropped(&bounds.shown_file(path), TABLES_KEY),
        ]))),
        Err(Refusal::Invalid(_) | Refusal::ParserFailed) => Ok(AboveScope::Loaded(None)),
    }
}

/// Why the 3.0 loader refused a config that `migrate` produced, by the loader's codes.
///
/// Its text pairs each code with the value-free summary of the loader's message catalog, and
/// the key of the problem when the loader names one. It keeps no rejected value, no source
/// span and no path. A failed read
/// keeps the operating-system error as its source, which names no path.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoadRefusal {
    /// The loader read the config and refused it: one code per problem, in document order,
    /// and the dotted key of each, empty for a problem of no key.
    #[error("{}", describe_at(.0, .1))]
    Rejected(Vec<Code>, Vec<String>),
    /// The loader could not resolve the directory the config would sit in.
    #[error("{}", describe(&[Code::Io]))]
    Unreadable(#[source] std::io::Error),
    /// The config is larger than the loader accepts.
    #[error("{}", describe(&[Code::TooLarge]))]
    TooLarge,
}

impl LoadRefusal {
    fn new(error: ConfigError) -> Self {
        match error {
            ConfigError::Rejected(rejected) => Self::Rejected(
                rejected.diagnostics.iter().map(|d| d.code).collect(),
                rejected
                    .diagnostics
                    .iter()
                    .map(|d| d.path.join("."))
                    .collect(),
            ),
            ConfigError::Io { source, .. } => Self::Unreadable(source),
            ConfigError::TooLarge { .. } => Self::TooLarge,
        }
    }

    /// The dotted key of each problem the loader placed, in the order it gave them. A problem
    /// of the whole file, such as a read that failed, names no key.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        let keys: &[String] = match self {
            Self::Rejected(_, keys) => keys,
            Self::Unreadable(_) | Self::TooLarge => &[],
        };
        keys.iter()
            .map(String::as_str)
            .filter(|key| !key.is_empty())
    }

    /// The code of each problem, in the order the loader gave them.
    pub fn codes(&self) -> impl Iterator<Item = Code> + '_ {
        let codes: &[Code] = match self {
            Self::Rejected(codes, _) => codes,
            Self::Unreadable(_) => &[Code::Io],
            Self::TooLarge => &[Code::TooLarge],
        };
        codes.iter().copied()
    }
}

/// Each code with the summary that the loader's catalog gives it, joined into one line.
fn describe(codes: &[Code]) -> String {
    describe_at(codes, &[])
}

/// [`describe`], with the key of each problem that `keys` names after its code.
fn describe_at(codes: &[Code], keys: &[String]) -> String {
    codes
        .iter()
        .enumerate()
        .map(|(at, code)| {
            let code = code.as_str();
            let place = keys
                .get(at)
                .filter(|key| !key.is_empty())
                .map_or_else(String::new, |key| format!(" at `{key}`"));
            slopvac_config::error_entries()
                .iter()
                .find(|entry| entry.code == code)
                .map_or_else(
                    || format!("{code}{place}"),
                    |entry| format!("{code}{place}: {}", entry.summary),
                )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The loader's view of plugins for [`check_loads`]: none.
struct NoPlugins;

impl Presets for NoPlugins {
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

/// Whether the migration chain starts at the 2.x to 3.0 step for this text.
///
/// The version gate of `slopvac-config` decides, so migrate and the 3.0 loader always
/// agree. A file the gate refuses as 2.x needs the step. A file it accepts, or one from a
/// newer slopvac, needs none.
fn is_legacy(text: &str, file: &str) -> Result<bool, Error> {
    let root = slopvac_config::tree::parse_toml(text)
        .map_err(|e| Error::parse(file, text, e.span, &e.message))?;
    // The version gate leaves a non-integer to the schema, so a value like `"3"` would pass
    // for migrated. Refuse it here, with its line.
    if let Some(entry) = root.entry("schema_version")
        && !matches!(entry.node.value, slopvac_config::tree::Value::Int(_))
    {
        return Err(Error::InvalidType {
            file: file.to_owned(),
            line: line_of(text, entry.node.span.start),
            message: MigratePhrase::ReasonVersionNotInteger
                .as_static()
                .to_owned(),
        });
    }
    Ok(matches!(
        slopvac_config::version::check_version(&root, text),
        Err(d) if d.code == slopvac_config::Code::LegacyVersion
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Project,
    Override,
}

/// The lines of a config's keys. When the config came from a `[tool.slopvac]` table, a key
/// that the holding file also has takes its line in that file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lines<'a> {
    own: &'a KeyLines,
    outer: Option<&'a KeyLines>,
}

impl Lines<'_> {
    /// The line of the key at `path`, or 1 when the config has no such key.
    pub(crate) fn of(&self, path: &KeyPath) -> usize {
        self.own.line(path).map_or(1, |own| {
            self.outer
                .and_then(|o| o.line(&path.below(&["tool", "slopvac"])))
                .unwrap_or(own)
        })
    }
}

struct Cx<'a> {
    /// The source label, copied once, at the first record, and shared by every record.
    file: SourceLabel<'a>,
    lines: Lines<'a>,
    renames: &'a RenameTable,
    checked: overrides::Checked,
    dropped: Blockers,
    notes: Vec<String>,
    removed_categories: Vec<Dropped>,
    removed_rules: Vec<Dropped>,
    /// Whether the run keeps the 2.x levels (`--preserve-behavior`).
    preserve: bool,
    /// Rule and category keys the project layer gives a level, which beat a rule entry that an
    /// override synthesizes.
    project_levels: Vec<String>,
    /// The 2.x comment before a first-in-file `[vocabulary]` table. It described the file, so
    /// the new file keeps it at the head, not under the `[terms]` table that took the key.
    head_comment: String,
}

impl Cx<'_> {
    /// Drop a category that 3.0 no longer has and go on, with a
    /// `migrate-category-removed` notice and no exit 2.
    fn drop_category_note(&mut self, path: &KeyPath, reason: &str) {
        self.removed_categories.push(Dropped::new(
            Arc::clone(self.file.shared()),
            path.to_string(),
            self.lines.of(path),
            reason,
        ));
    }
    /// Drop a rule that 3.0 no longer has and go on, with a `migrate-rule-removed`
    /// notice and no exit 2.
    fn drop_rule_note(&mut self, path: &KeyPath) {
        self.removed_rules.push(Dropped::new(
            Arc::clone(self.file.shared()),
            path.to_string(),
            self.lines.of(path),
            MigratePhrase::ReasonRuleGone.as_static(),
        ));
    }
    fn drop_key(&mut self, path: &KeyPath, reason: impl AsRef<str>) {
        self.dropped.record(
            self.file.shared(),
            &path.to_string(),
            self.lines.of(path),
            reason.as_ref(),
        );
    }
}

fn keys_of(t: &dyn TableLike) -> Vec<String> {
    t.iter().map(|(k, _)| k.to_owned()).collect()
}

fn migrate_scope(t: &mut dyn TableLike, path: &KeyPath, scope: Scope, cx: &mut Cx<'_>) {
    let allowed = if scope == Scope::Project {
        TOP_KEYS
    } else {
        OVERRIDE_KEYS
    };
    let mut moved_blocklist = false;
    if scope == Scope::Project {
        cx.project_levels = level_keys(t, "rules");
        cx.project_levels.extend(level_keys(t, "categories"));
    }
    let original_keys = keys_of(t);
    for key in original_keys.iter().cloned() {
        let kp = path.key(&key);
        if scope == Scope::Project && key == "schema_version" {
            if t.get("schema_version").and_then(Item::as_integer) != Some(2) {
                cx.drop_key(&kp, MigratePhrase::ReasonExpectedTwo.as_static());
            }
            continue;
        }
        if !allowed.contains(&key.as_str()) {
            cx.drop_key(&kp, MigratePhrase::ReasonNoEquivalentRewrite.as_static());
            continue;
        }
        match key.as_str() {
            "categories" => migrate_categories(t, &key, &kp, cx),
            "rules" => migrate_rules(t, &key, &kp, cx),
            "thresholds" => check_keys(t, &key, &kp, THRESHOLD_KEYS, cx),
            "locale" => migrate_locale(t, &kp, cx),
            "vocabulary" => {
                let first = path.to_string().is_empty()
                    && original_keys
                        .iter()
                        .find(|k| *k != "schema_version")
                        .is_some_and(|k| *k == key);
                moved_blocklist = migrate_vocabulary(t, &kp, first, cx);
            }
            "vale" => migrate_vale(t, &kp, cx),
            "guidance" => {
                if scope == Scope::Override {
                    cx.drop_key(&kp, MigratePhrase::ReasonGuidanceOverride.as_static());
                } else {
                    check_keys(t, &key, &kp, GUIDANCE_KEYS, cx);
                }
            }
            "overrides" => migrate_overrides(t, &kp, cx),
            _ => {}
        }
    }
    if moved_blocklist && !cx.preserve {
        turn_on_vocabulary_rules(t, &cx.project_levels);
    }
}

/// Turn on the rules that read a word blocklist, at their catalogue level `warning`. They are
/// STE rules, which ship off, so without them a moved blocklist would check nothing. A rule
/// that the scope's `rules` names, or whose category its `categories` names, keeps that entry
/// when the entry sets a level.
/// `--preserve-behavior` sets them through the vocabulary companion style instead.
fn turn_on_vocabulary_rules(t: &mut dyn TableLike, project_levels: &[String]) {
    let named = |keys: &[String], id: &str| {
        keys.iter()
            .any(|k| k == id || k.strip_prefix("core:") == Some(id))
    };
    let rules = level_keys(t, "rules");
    let categories = level_keys(t, "categories");
    let missing: Vec<&str> = crate::preserve_doc::VOCABULARY_RULES
        .into_iter()
        .filter(|id| {
            let category = id.split_once('.').map_or(*id, |(c, _)| c);
            !named(&rules, id)
                && !named(&categories, category)
                && !named(project_levels, id)
                && !named(project_levels, category)
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    if !t.contains_key("rules") {
        t.insert("rules", Item::Table(Table::new()));
    }
    let Some(table) = t.get_mut("rules").and_then(Item::as_table_like_mut) else {
        return;
    };
    for id in missing {
        table.insert(&format!("core:{id}"), value("warning"));
    }
}

/// The keys of the table at `key` that set a level: a bare level, or a table with `severity`
/// or `level`. A category that sets only `weight` or `minimum_severity` leaves the rule's
/// level to the entry the migration adds.
fn level_keys(t: &dyn TableLike, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(Item::as_table_like)
        .map_or_default(|table| {
            table
                .iter()
                .filter(|(_, v)| {
                    v.as_table_like()
                        .is_none_or(|e| e.contains_key("severity") || e.contains_key("level"))
                })
                .map(|(k, _)| k.to_owned())
                .collect()
        })
}

/// Flag keys of a sub-table that 3.0 does not know. Known keys copy as they are.
fn check_keys(t: &mut dyn TableLike, key: &str, path: &KeyPath, known: &[&str], cx: &mut Cx<'_>) {
    let Some(sub) = t.get_mut(key).and_then(Item::as_table_like_mut) else {
        return;
    };
    for k in keys_of(sub) {
        if !known.contains(&k.as_str()) {
            cx.drop_key(&path.key(&k), MigratePhrase::ReasonNoEquivalent.as_static());
        }
    }
}

fn migrate_overrides(t: &mut dyn TableLike, path: &KeyPath, cx: &mut Cx<'_>) {
    for (i, table) in overrides::tables_mut(cx.checked, t).into_iter().enumerate() {
        migrate_scope(table, &path.index(i), Scope::Override, cx);
    }
}

/// Take every entry out of the map-like table at `key`, so the caller can put
/// renamed entries back in the original order with their comments.
fn drain(t: &mut dyn TableLike, key: &str) -> Option<Vec<(toml_edit::Key, Item)>> {
    let sub = t.get_mut(key)?.as_table_like_mut()?;
    let names = keys_of(sub);
    let mut out = Vec::new();
    for name in names {
        let k = sub.key(&name).cloned()?;
        let item = sub.remove(&name)?;
        out.push((k, item));
    }
    Some(out)
}

/// An entry ready to go back into its map: the new name, the old key (for its decor),
/// the new item, and comment text that sat on a table header or inner key and now
/// leads the entry.
type Entry = (String, toml_edit::Key, Item, String);

fn restore(t: &mut dyn TableLike, key: &str, entries: Vec<Entry>) {
    let Some(sub) = t.get_mut(key).and_then(Item::as_table_like_mut) else {
        return;
    };
    for (name, old, item, carried) in entries {
        let is_value = item.is_value();
        sub.insert(&name, item);
        if let Some(mut k) = sub.key_mut(&name) {
            *k.leaf_decor_mut() = old.leaf_decor().clone();
            *k.dotted_decor_mut() = old.dotted_decor().clone();
            if is_value {
                let own = k
                    .leaf_decor()
                    .prefix()
                    .and_then(RawString::as_str)
                    .unwrap_or("")
                    .to_owned();
                k.leaf_decor_mut().set_prefix(format!("{own}{carried}"));
                k.leaf_decor_mut().set_suffix(" ");
            }
        }
    }
}

/// When a table holds only `severity`, the bare level that replaces it and the
/// comments the table carried: the text before its header and before the key.
fn collapse_severity(item: &Item) -> Option<(Item, String)> {
    let tl = item.as_table_like().filter(|tl| tl.len() == 1)?;
    let sev = tl.get("severity")?.clone();
    let mut carried = String::new();
    if let Item::Table(table) = item {
        carried.push_str(&comments(
            table
                .decor()
                .prefix()
                .and_then(RawString::as_str)
                .unwrap_or(""),
        ));
        carried.push_str(&comments(
            table
                .decor()
                .suffix()
                .and_then(RawString::as_str)
                .unwrap_or(""),
        ));
    }
    if let Some(key) = tl.key("severity") {
        carried.push_str(&comments(
            key.leaf_decor()
                .prefix()
                .and_then(RawString::as_str)
                .unwrap_or(""),
        ));
    }
    Some((sev, carried))
}

fn level_only(
    item: Item,
    path: &KeyPath,
    allowed: &[&str],
    cx: &mut Cx<'_>,
) -> Option<(Item, String)> {
    if item.is_str() {
        return Some((item, String::new()));
    }
    let Some(tl) = item.as_table_like() else {
        cx.drop_key(path, MigratePhrase::ReasonExpectedLevelOrTable.as_static());
        return None;
    };
    let mut ok = true;
    for (k, _) in tl.iter() {
        if !allowed.contains(&k) {
            cx.drop_key(&path.key(k), MigratePhrase::ReasonNoEquivalent.as_static());
            ok = false;
        }
    }
    if !ok {
        return None;
    }
    if let Some(collapsed) = collapse_severity(&item) {
        return Some(collapsed);
    }
    Some((item, String::new()))
}

fn migrate_categories(t: &mut dyn TableLike, key: &str, path: &KeyPath, cx: &mut Cx<'_>) {
    let Some(entries) = drain(t, key) else { return };
    let mut out = Vec::new();
    for (k, item) in entries {
        let kp = path.key(k.get());
        if cx.renames.is_removed_category(k.get()) {
            cx.drop_category_note(&kp, MigratePhrase::ReasonCategoryGone.as_static());
            continue;
        }
        let Some(new) = cx.renames.category(k.get()) else {
            cx.drop_key(&kp, MigratePhrase::ReasonUnknownCategory.as_static());
            continue;
        };
        if let Some((item, carried)) = level_only(item, &kp, CATEGORY_KEYS, cx) {
            if new != k.get() {
                cx.notes.push(
                    MigrateText::NoteRenamedCategory {
                        from: k.get().to_owned(),
                        to: new.clone(),
                    }
                    .to_string(),
                );
            }
            out.push((new, k, item, carried));
        }
    }
    restore(t, key, out);
}

fn migrate_rules(t: &mut dyn TableLike, key: &str, path: &KeyPath, cx: &mut Cx<'_>) {
    let Some(entries) = drain(t, key) else { return };
    let mut out = Vec::new();
    for (k, item) in entries {
        let kp = path.key(k.get());
        if cx.renames.is_removed(k.get()) {
            cx.drop_rule_note(&kp);
            continue;
        }
        let Some(new) = cx.renames.rule(k.get()) else {
            cx.drop_key(&kp, MigratePhrase::ReasonUnknownRuleId.as_static());
            continue;
        };
        if item.is_table_like() {
            let Some((sev, carried)) = collapse_severity(&item) else {
                cx.drop_key(&kp, MigratePhrase::ReasonRuleLevelOnly.as_static());
                continue;
            };
            out.push((new, k, sev, carried));
        } else if item.is_str() {
            out.push((new, k, item, String::new()));
        } else {
            cx.drop_key(&kp, MigratePhrase::ReasonExpectedLevel.as_static());
        }
    }
    restore(t, key, out);
}

fn terms_table(t: &mut dyn TableLike) -> Option<&mut dyn TableLike> {
    if !t.contains_key("terms") {
        t.insert("terms", Item::Table(Table::new()));
    }
    t.get_mut("terms")?.as_table_like_mut()
}

/// The comment lines in a run of decor text. Blank lines are layout, not content.
fn comments(text: &str) -> String {
    text.split_inclusive('\n')
        .map(str::trim_start)
        .filter(|l| l.starts_with('#'))
        .map(|l| {
            if l.ends_with('\n') {
                l.to_owned()
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

/// The comments before an entry: those before its key and, for a table, those before
/// its header.
fn leading(parent: &dyn TableLike, name: &str) -> String {
    let mut out = String::new();
    if let Some(Item::Table(table)) = parent.get(name) {
        out.push_str(&comments(
            table
                .decor()
                .prefix()
                .and_then(RawString::as_str)
                .unwrap_or(""),
        ));
    }
    if let Some(key) = parent.key(name) {
        out.push_str(&comments(
            key.leaf_decor()
                .prefix()
                .and_then(RawString::as_str)
                .unwrap_or(""),
        ));
    }
    out
}

fn set_leading(t: &mut dyn TableLike, name: &str, prefix: &str) {
    if prefix.is_empty() {
        return;
    }
    if let Some(mut key) = t.key_mut(name) {
        let decor = key.leaf_decor_mut();
        decor.set_prefix(prefix);
        decor.set_suffix(" ");
    }
}

fn migrate_locale(t: &mut dyn TableLike, path: &KeyPath, cx: &mut Cx<'_>) {
    let Some(item) = t.get("locale") else { return };
    let Some(tl) = item.as_table_like() else {
        return;
    };
    let mut ok = true;
    for (k, _) in tl.iter() {
        if k.starts_with("x-") {
            cx.notes.push(
                MigrateText::NoteDroppedExtensionKey {
                    key: path.key(k).to_string(),
                }
                .to_string(),
            );
        } else if k != "default" && k != "allow" {
            cx.drop_key(&path.key(k), MigratePhrase::ReasonNoEquivalent.as_static());
            ok = false;
        }
    }
    if let Some(value) = tl.get("default").and_then(Item::as_str)
        && !slopvac_config::supported_locales().contains(&value)
    {
        let reason = MigrateText::ReasonLocaleUnsupported {
            allowed: slopvac_config::supported_locales().join(", "),
        }
        .to_string();
        cx.drop_key(&path.key("default"), reason);
        ok = false;
    }
    if !ok {
        return;
    }
    let default = tl.get("default").cloned();
    let allow = tl.get("allow").cloned();
    let header = leading(t, "locale");
    let default_lead = format!("{header}{}", leading(tl, "default"));
    let allow_lead = if default.is_some() {
        leading(tl, "allow")
    } else {
        format!("{header}{}", leading(tl, "allow"))
    };
    t.remove("locale");
    if let Some(d) = default {
        t.insert("locale", d);
        set_leading(t, "locale", &default_lead);
        cx.notes.push(
            MigrateText::NoteMovedDefault {
                path: path.to_string(),
            }
            .to_string(),
        );
    }
    if let Some(a) = allow {
        if let Some(terms) = terms_table(t) {
            terms.insert("allow", a);
            set_leading(terms, "allow", &allow_lead);
        }
        cx.notes.push(
            MigrateText::NoteMovedAllow {
                path: path.to_string(),
            }
            .to_string(),
        );
    }
}

/// Move `vocabulary.path` to `terms.blocklists`. Returns whether it moved a blocklist.
///
/// `first` says the `vocabulary` entry opens the document. Its leading comment then moves to
/// the head of the new file; otherwise it goes with the key it was written above.
fn migrate_vocabulary(t: &mut dyn TableLike, path: &KeyPath, first: bool, cx: &mut Cx<'_>) -> bool {
    let Some(item) = t.get("vocabulary") else {
        return false;
    };
    let Some(tl) = item.as_table_like() else {
        return false;
    };
    let mut ok = true;
    for (k, _) in tl.iter() {
        if k.starts_with("x-") {
            cx.notes.push(
                MigrateText::NoteDroppedExtensionKey {
                    key: path.key(k).to_string(),
                }
                .to_string(),
            );
        } else if k != "path" {
            cx.drop_key(&path.key(k), MigratePhrase::ReasonNoEquivalent.as_static());
            ok = false;
        }
    }
    if !ok {
        return false;
    }
    let above = leading(t, "vocabulary");
    let lead = if first {
        cx.head_comment = above;
        leading(tl, "path")
    } else {
        format!("{above}{}", leading(tl, "path"))
    };
    let file = tl.get("path").and_then(Item::as_value).cloned();
    t.remove("vocabulary");
    let Some(mut file) = file else {
        return false;
    };
    let suffix = file
        .decor()
        .suffix()
        .and_then(RawString::as_str)
        .unwrap_or("")
        .to_owned();
    file.decor_mut().clear();
    let mut arr = Array::new();
    arr.push(file);
    let mut v = Value::from(arr);
    v.decor_mut().set_prefix(" ");
    v.decor_mut().set_suffix(suffix);
    if let Some(terms) = terms_table(t) {
        terms.insert("blocklists", Item::Value(v));
        set_leading(terms, "blocklists", &lead);
    }
    cx.notes.push(
        MigrateText::NoteMovedBlocklistPath {
            path: path.to_string(),
        }
        .to_string(),
    );
    true
}

fn migrate_vale(t: &mut dyn TableLike, path: &KeyPath, cx: &mut Cx<'_>) {
    let Some(tl) = t.get("vale").and_then(Item::as_table_like) else {
        return;
    };
    let enabled = tl.get("enabled").and_then(Item::as_bool);
    let mut ok = true;
    for (k, _) in tl.iter() {
        let kp = path.key(k);
        match (k, enabled) {
            ("enabled", Some(true)) => {
                cx.drop_key(&kp, MigratePhrase::ReasonValeEnabled.as_static());
                ok = false;
            }
            ("enabled", None) => {
                cx.drop_key(&kp, MigratePhrase::ReasonExpectedBoolean.as_static());
                ok = false;
            }
            ("enabled" | "binary" | "config" | "styles", Some(false)) => {}
            ("binary" | "config" | "styles", _) => {
                cx.drop_key(&kp, MigratePhrase::ReasonValeSetting.as_static());
                ok = false;
            }
            _ => {
                cx.drop_key(&kp, MigratePhrase::ReasonNoEquivalent.as_static());
                ok = false;
            }
        }
    }
    if ok && enabled == Some(false) {
        t.remove("vale");
        cx.notes.push(
            MigrateText::NoteDeletedVale {
                path: path.to_string(),
            }
            .to_string(),
        );
    } else if ok {
        cx.drop_key(path, MigratePhrase::ReasonValeTable.as_static());
    }
}

/// The one-based line of byte `offset` in `text`.
pub(crate) fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .bytes()
        .filter(|b| *b == b'\n')
        .count()
        + 1
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
