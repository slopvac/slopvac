//! The lint backend: discovery, configuration, the engine and report assembly.
//!
//! The CLI codes against [`Linter`]. [`EngineLinter`] discovers the files, loads the nearest
//! `slopvac.toml` for each, builds one [`slopvac_engine::Engine`] per distinct settings, lints
//! every input and assembles the v3 [`Report`] with its summary and gate.
//!
//! Rules come from [`crate::rule_catalog`]; see that module for what is still a stub.

use std::collections::{BTreeMap, HashMap, HashSet, hash_map};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::lint_messages::{LintFixMessage, LintFixReason};
use slopvac_comments::Language;
use slopvac_config::{ConfigError, Discovery, LoadedConfig, WalkPruner};
use slopvac_engine::discover::{
    DiscoverError, DiscoveredFile, FileKind, Options, Selection, Skipped, discover, resolve_target,
};
use slopvac_engine::{
    AclCheckFailed, BinaryInput, BinaryRead, Engine, EngineError, ExtractedInput, ExtractedSegment,
    FileContext, FileFix, FixError, Input, Kind, PluginFixes, Preparsed, Root, RootChanged,
    fix_file_with,
};
use slopvac_messages::Catalog as _;
use slopvac_model::{
    Document, InputFormat, KebabName, NonEmptyString, Notice, NoticeData, NoticeLevel,
    NoticeMessage, Report, SchemaVersion,
};
use slopvac_sanitize::line;

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Overrides};
use crate::lint_terms::{self, TermInputs};
use crate::plugin_fixers::Fixers;
use crate::redact;
use crate::rule_catalog::{Catalog, ExtractorRoute, Purpose, RunPlugins};
use crate::severity::messages::SeverityMessage;
use crate::stdin::StdinPlan;
use crate::summary::summarize;

pub(crate) mod messages;
pub(crate) mod plugin_sets;
mod reporter;
use messages::{EngineMessage, InputPhrase};
pub use messages::{message_entries, phrase_entries};
use plugin_sets::{ConfigKey, PluginSets, SetInfo, config_file};

/// What the CLI asks the engine to lint.
#[derive(Debug, Clone, Default)]
pub struct LintRequest {
    /// Project root. Paths outside it are redacted in messages.
    pub root: PathBuf,
    /// Files to lint. Empty with `stdin` set means standard input.
    pub targets: Vec<PathBuf>,
    /// Raw stdin bytes, when `--stdin` was given.
    pub stdin: Option<Vec<u8>>,
    /// Parser name and mode for the stdin document, set with `stdin`.
    pub stdin_plan: Option<StdinPlan>,
    /// `--stdin-filename`, resolved once by the run: the absolute path whose config the stdin
    /// document takes, and where its config walk starts. `None` walks from `root`. The report
    /// still names the document `<stdin>`.
    pub stdin_identity: Option<crate::stdin::Identity>,
    /// `--config`: use this file instead of the nearest `slopvac.toml`.
    pub config: Option<PathBuf>,
    /// `--mode`: the mode of every input. `None` takes the mode of each input from the `mode`
    /// key of its own config (config.md, section 1.3).
    pub mode: Option<slopvac_engine::Mode>,
    /// Settings from the command line.
    pub overrides: Overrides,
    /// `--fix`: write the safe replacements back to each file before it is reported.
    pub fix: bool,
    /// `--dry-run`: with `fix`, compute each fix and the diff it would make, and write nothing.
    /// The report is then of the files as they are.
    pub dry_run: bool,
    /// `--out`: the file the report goes to. It must not be an input.
    pub out: Option<PathBuf>,
    /// `--offline`: a mapped plugin that declares network use does not start.
    pub offline: bool,
    /// The clock that the extraction deadline of each binary container reads, from
    /// [`crate::Env::clock`]. `None` is the system clock.
    pub binary_clock: Option<&'static dyn slopvac_extract::Clock>,
    /// `--diff-base` or `--diff-working-tree`: lint only the targets with changed lines, and
    /// report only the findings on them.
    pub diff_scope: Option<crate::diff_scope::Scope>,
    /// The help of a refusal for a config, terms file or blocklist newer than this build: the
    /// upgrade command of the install channel, looked up once per run.
    pub upgrade: slopvac_config::UpgradeHelp,
    /// `--format plugin:<plugin>:<hook>`: the reporter that renders the report. The run checks
    /// it before it lints any document.
    pub reporter: Option<crate::output::PluginFormat>,
    /// The `mode` entry of `--mode`, when given. `--explain-config` shows it for every input
    /// instead of the `mode` of the input's own config.
    pub run_mode: Option<slopvac_config::Explained>,
}

/// The result of one run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// Documents checked.
    pub documents: usize,
    /// Whether at least one gate failed.
    pub gate_failed: bool,
    /// Documents that could not be checked, or checked only in part.
    pub incomplete: Vec<CliError>,
    /// The v3 report for the documents that were checked.
    pub report: Report,
    /// Text of each checked document by report path, for formats that need columns.
    pub sources: HashMap<String, String>,
    /// A refusal that stopped the run before anything was written, as when `--out` names an
    /// input. The CLI reports it and writes no report.
    pub refusal: Option<CliError>,
    /// The reporter that the run's `--format plugin:<plugin>:<hook>` selected, checked and
    /// ready to render. `None` for a built-in format, and for a run that stopped before it
    /// linted: such a run renders nothing.
    pub(crate) reporter: Option<crate::plugin_host::Reporter>,
    /// The unified diff of every file that a `--dry-run` fix would change, in file order.
    pub diff: String,
    /// The network policy of the run's own network actions, the update check and the reporter:
    /// the strictest of its participating configs (config.md, section 1.3.5). `None` when the
    /// run stopped before it found them.
    pub(crate) network: Option<crate::preflight::Network>,
}

impl Default for RunOutcome {
    fn default() -> Self {
        Self {
            documents: 0,
            gate_failed: false,
            incomplete: Vec::new(),
            report: assemble(&[], Vec::new(), true),
            sources: HashMap::new(),
            refusal: None,
            reporter: None,
            diff: String::new(),
            network: None,
        }
    }
}

/// The report of `documents`, with run-level `notices`. The run passes only when it is
/// `complete` and every document passed its gate, so an incomplete run never reports a pass.
fn assemble(documents: &[Document], notices: Vec<Notice>, complete: bool) -> Report {
    let mut summary = summarize(documents);
    summary.passed &= complete;
    Report {
        schema_version: SchemaVersion,
        slopvac_version: NonEmptyString::new(env!("CARGO_PKG_VERSION"))
            .expect("the package version is not empty"),
        summary,
        documents: documents.to_vec(),
        notices,
    }
}

/// The engine contract the CLI depends on.
pub trait Linter {
    /// Lint the request.
    fn lint(&self, request: &LintRequest) -> RunOutcome;

    /// Explain the settings of each input of the request, without linting it.
    fn explain_config(&self, request: &LintRequest) -> ExplainOutcome;
}

/// The result of `--explain-config`.
#[derive(Debug, Default)]
pub struct ExplainOutcome {
    /// One block per input, each headed by its redacted path.
    pub text: String,
    /// The records of the inputs that resolved, for `--format json`.
    pub inputs: Vec<crate::explain_config::ExplainInput>,
    /// Inputs that could not be read, or a failure that stopped the run.
    pub incomplete: Vec<CliError>,
    /// The listed synced plugins whose files of some kinds the run does not apply, in the
    /// order the root config lists them. They leave the explanation complete.
    pub content_not_applied: Vec<slopvac_model::PluginContentNotAppliedNoticeData>,
    /// What `lint` would report when the run could not start, as when a config cannot be
    /// read. `--format json` prints it as `lint --format json` does.
    pub refusal: Option<RunOutcome>,
    /// The network policy of the run, as [`RunOutcome`] has it.
    pub(crate) network: Option<crate::preflight::Network>,
}

/// The linter backed by `slopvac-engine`.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineLinter;

/// One input that is ready to lint.
struct Item {
    shown: String,
    text: String,
    kind: Kind,
    /// Config of the file and the file's path relative to the config root.
    config: Option<(Arc<LoadedConfig>, PathBuf)>,
    /// The directory that holds the file, canonical. Not set for standard input.
    dir: Option<PathBuf>,
    /// The file, canonical. Not set for standard input. `--fix` writes here.
    path: Option<PathBuf>,
    /// The path discovery found the file by, as built from the target and not canonical: for
    /// a named link, the link. Not set for standard input.
    operand: Option<PathBuf>,
    /// A binary container, which `Engine::lint_binary` reads. `text` is then empty: the
    /// container has no text of its own to read, fix or show.
    container: Option<Container>,
    /// The extractor hook that reads the file, when `[hooks.extractors]` maps its suffix. The
    /// file is read as text, and the hook splits it into the segments that are linted.
    extracted: Option<ExtractorRoute>,
    /// A file whose suffix `[hooks.extractors]` maps, selected by a [`Hooks::Declare`] run,
    /// which has no route to read it with. `text` is empty: the file is not read.
    unrouted: bool,
}

/// A binary container to lint, as discovery found it.
struct Container {
    /// The file name discovery selected it by, which picks the candidate format. For a
    /// named symlink it is the link's name, not the name of the file it resolves to.
    name: String,
    /// Whether the user named the file, rather than a directory walk finding it.
    named: bool,
    /// Where in the run a skip of the file goes, so that a read failure that the probe finds
    /// keeps its place in discovery order.
    slot: Slot,
}

/// The counts of a run's notices and errors when discovery reached an input.
#[derive(Clone, Copy)]
struct Slot {
    notices: usize,
    incomplete: usize,
}

/// The length and a hash of a file's bytes, to tell that two reads of the file saw the same
/// bytes. It is not a security boundary.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fingerprint(usize, u64);

impl Fingerprint {
    fn of(bytes: &[u8]) -> Self {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::hash::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self(bytes.len(), hasher.finish())
    }
}

/// Whether a run calls the hooks that its configs route.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Hooks {
    /// `lint`: each routed plugin is preflighted, and the run calls its hooks.
    #[default]
    Call,
    /// `slopvac genre`: the catalogues hold the genres of each config and no route, so no
    /// plugin is preflighted or started. A file of a mapped suffix is selected unread
    /// ([`Item::unrouted`]).
    Declare,
}

/// The run so far.
#[derive(Default)]
struct Run {
    /// The diffs of a dry run.
    diff: String,
    /// The config files whose failure the run has reported, by code and physical file, so one
    /// broken config is reported once however many documents sit under it, and two files that
    /// share a shown name are reported apart.
    failed_configs: HashSet<(&'static str, PathBuf)>,
    /// The config files that the catalogue rejected: their documents are not read.
    rejected_configs: HashSet<PathBuf>,
    incomplete: Vec<CliError>,
    notices: Vec<Notice>,
    /// What stops a lint run before it writes a fix or a report.
    refusal: Option<CliError>,
    /// The network policy of the run, once its participating configs are known.
    network: Option<crate::preflight::Network>,
    /// The compiled bytes of terms patterns that the engines of the run's settings groups took
    /// so far, against the run's one byte budget (plugins.md, section 6).
    term_pattern_bytes: usize,
    /// Whether the run calls the hooks that its configs route.
    hooks: Hooks,
    /// The notices and incomplete entries spliced in at collection slots so far, as
    /// `(notice slot, notices, incomplete slot, entries)`, so a later set's splice lands at
    /// its own place.
    spliced: Vec<(usize, usize, usize, usize)>,
    /// Each named input that `exclude` covers, in the order of its notice, for the lines of
    /// `--explain-config`, which name it as its record would.
    excluded: Vec<Excluded>,
}

/// A named input, file or directory, that `exclude` covers.
#[derive(Debug)]
struct Excluded {
    /// The input as the lint notice shows it.
    shown: String,
    /// The path it resolved to. `None` for the `--stdin-filename` of standard input, whose line
    /// names it as the notice does.
    path: Option<PathBuf>,
    /// The pattern that covers it, or for a directory each pattern that covers one of its files.
    patterns: Vec<String>,
}

impl Excluded {
    /// The message of its `input-excluded` notice, naming the input as `shown`.
    fn message(&self, shown: &str) -> EngineMessage {
        match self.patterns.as_slice() {
            [pattern] => EngineMessage::InputExcluded {
                shown: shown.to_owned(),
                pattern: pattern.clone(),
            },
            patterns => EngineMessage::InputExcludedPatterns {
                shown: shown.to_owned(),
                patterns: patterns
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
            },
        }
    }
}

impl Run {
    /// Record a config that did not load: an exit-2 error and a report notice that names the
    /// config file. The documents under it are not linted. A config is reported once.
    fn config_failed(&mut self, err: &ConfigError, root: &Path) {
        let error = config_error(err, root);
        // The identity is the file before redaction: the shown path hides the directory of a
        // file outside the root, so two such files can show one name.
        let file = err.source_file().map_or_else(
            || PathBuf::from(error.path.as_deref().unwrap_or_default()),
            |file| std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf()),
        );
        if self.failed_configs.insert((error.code, file)) {
            self.notices.push(failure_notice(&error, root));
            self.incomplete.push(error);
        }
    }

    /// Record a config whose catalogue did not build, such as a plugin load that failed: an
    /// exit-2 error and a report notice, once for each code and config file. The inputs under
    /// it are not linted, and the inputs of other configs are.
    fn catalogue_failed(&mut self, error: &CliError, config: Option<&LoadedConfig>, root: &Path) {
        let file = config.map_or_default(config_file);
        self.rejected_configs.insert(file.clone());
        if self.failed_configs.insert((error.code, file)) {
            self.notices.push(failure_notice(error, root));
            self.incomplete.push(error.clone());
        }
    }

    /// Record an input that was not checked: an exit-2 error and a report notice.
    ///
    /// `message` is raw text that may hold a hostile file name. The report formats escape it
    /// for their own output, so the notice keeps it raw. The error goes to stderr as it is,
    /// so it carries the message escaped once.
    fn skip(&mut self, code: &'static str, shown: &str, message: String) {
        let error = CliError::from_text(code, line(&message));
        self.notices.push(Self::skip_notice(code, shown, message));
        self.incomplete.push(error);
    }

    /// `skip` with the typed detail of the refusal in the notice and the error. The code is
    /// the code of `data`.
    fn skip_with_data(&mut self, shown: &str, message: String, data: NoticeData) {
        let code = data.code();
        let error = CliError::from_text(code, line(&message)).with_data(data);
        self.notices
            .push(error.notice_with_data(Self::skip_notice(code, shown, message)));
        self.incomplete.push(error);
    }

    /// The warning notice of a skipped input, with no data.
    fn skip_notice(code: &'static str, shown: &str, message: String) -> Notice {
        let message = NoticeMessage::new(
            KebabName::new(code).expect("skip codes are kebab-case"),
            NonEmptyString::new(message).expect("messages are not empty"),
        );
        Notice::from_catalog(NoticeLevel::Warning, message).with_path(shown)
    }

    /// Record a document whose settings were refused: an exit-2 error and a report notice
    /// with the error's own code. The document is not linted.
    fn refuse(&mut self, shown: &str, error: CliError) {
        let raw = error
            .report_message
            .clone()
            .unwrap_or_else(|| error.message.clone());
        let message = NoticeMessage::new(
            KebabName::new(error.code).expect("error codes are kebab-case"),
            NonEmptyString::new(raw).expect("messages are not empty"),
        );
        let notice = Notice::from_catalog(NoticeLevel::Warning, message).with_path(shown);
        self.notices.push(error.notice_with_data(notice));
        self.incomplete.push(error);
    }

    /// Record what is wrong with a document's `slopvac:` block: an exit-2 error and a report
    /// notice for each diagnostic. The block then contributes nothing and the document is
    /// still linted. The error text is escaped for a terminal; the notice keeps the raw
    /// text, which each report format escapes for itself.
    fn front_matter_errors(&mut self, item: &Item, blocks: &DocumentBlocks) {
        for e in block_errors(&item.shown, &item.text, blocks) {
            let message = NoticeMessage::new(
                KebabName::new(e.code).expect("diagnostic codes are kebab-case"),
                NonEmptyString::new(e.raw).expect("messages are not empty"),
            );
            self.notices.push(
                Notice::from_catalog(NoticeLevel::Warning, message).with_path(item.shown.clone()),
            );
            self.incomplete.push(CliError::from_text(e.code, e.escaped));
        }
    }

    /// Report each config other than the run root whose `[[plugins]]` entries list variables
    /// that the run did not grant: a warning notice at the root of the report, once per config.
    /// It leaves the run complete: the plugins ran, with the baseline environment.
    fn env_ignored(&mut self, sets: &PluginSets) {
        self.env_ignored_of(sets.env_ignored());
    }

    /// The `plugin-env-nested-ignored` warning for each config of `ignored`.
    fn env_ignored_of(&mut self, ignored: &[slopvac_model::PluginEnvNestedIgnoredNoticeData]) {
        self.notices
            .extend(ignored.iter().map(crate::rule_catalog::env_nested_notice));
    }

    /// Report each listed synced plugin whose files of some kinds the run does not apply: a
    /// warning notice at the root of the report, and an exit-2 error while such content makes
    /// the run incomplete.
    /// A plugin that two configs of the run list is reported once.
    fn content_not_applied(&mut self, sets: &PluginSets) {
        for data in not_applied_once(sets) {
            if crate::rule_catalog::MAKES_RUN_INCOMPLETE {
                self.incomplete
                    .push(crate::rule_catalog::content_error(&data));
            }
            self.notices
                .push(crate::rule_catalog::content_notice(&data));
        }
        let mut ignored = Vec::new();
        for notice in sets.catalogs().flat_map(Catalog::settings_ignored) {
            if !ignored.contains(&notice) {
                ignored.push(notice);
            }
        }
        self.notices.extend(ignored);
    }

    /// Record a named input that the `exclude` pattern `pattern` covers. A named file of a
    /// hook-mapped kind is skipped with its reason (hook wiring design, section 2); any other
    /// gets an info notice that names the pattern. A walked file is dropped silently. `path` is
    /// the path the input resolved to, as [`Excluded::path`] holds it.
    fn named_excluded(
        &mut self,
        (shown, path): (&str, Option<&Path>),
        extracted: bool,
        pattern: String,
    ) {
        if extracted {
            self.skip_unsupported(shown, &slopvac_engine::discover::excluded_reason());
        }
        let excluded = Excluded {
            shown: shown.to_owned(),
            path: path.map(Path::to_path_buf),
            patterns: vec![pattern],
        };
        let text = excluded.message(shown);
        if let Ok(message) = NoticeMessage::try_from_catalog(&text) {
            self.excluded.push(excluded);
            self.notices
                .push(Notice::from_catalog(NoticeLevel::Info, message).with_path(shown));
        }
    }

    /// Record the notice of a named directory whose files `exclude` all covers: the one
    /// pattern that covers them all, or each pattern that covers one of them.
    fn excluded_directory(&mut self, (shown, path): (&str, &Path), mut patterns: Vec<String>) {
        if patterns.len() == 1
            && let Some(pattern) = patterns.pop()
        {
            return self.named_excluded((shown, Some(path)), false, pattern);
        }
        let code = EngineMessage::InputExcluded {
            shown: String::new(),
            pattern: String::new(),
        }
        .code();
        let excluded = Excluded {
            shown: shown.to_owned(),
            path: Some(path.to_path_buf()),
            patterns,
        };
        let text = excluded.message(shown);
        self.excluded.push(excluded);
        let message = NoticeMessage::new(
            KebabName::new(code).expect("notice codes are kebab-case"),
            NonEmptyString::new(slopvac_messages::render(&text)).expect("messages are not empty"),
        );
        self.notices
            .push(Notice::from_catalog(NoticeLevel::Info, message).with_path(shown));
    }

    /// Record an input that no reader handles.
    fn skip_unsupported(&mut self, shown: &str, reason: &str) {
        let unsupported = EngineMessage::InputUnsupported {
            shown: shown.to_owned(),
            reason: reason.to_owned(),
        };
        self.skip(
            unsupported.code(),
            shown,
            slopvac_messages::render(&unsupported),
        );
    }

    /// Record an input that is not UTF-8.
    fn skip_not_utf8(&mut self, shown: &str) {
        let sentence = EngineMessage::InputNotUtf8 {
            shown: shown.to_owned(),
        };
        let refusal = IoMessage::InputNotUtf8 {
            detail: slopvac_messages::render(&sentence),
        };
        self.skip(refusal.code(), shown, refusal.text());
    }

    /// Record an input that cannot be read, with the sentence that says why.
    fn skip_unreadable(&mut self, shown: &str, sentence: String) {
        let refusal = IoMessage::InputUnreadable { detail: sentence };
        self.skip(refusal.code(), shown, refusal.text());
    }

    /// Record a file the engine could not lint: not checked, so the run exits 2.
    fn skip_engine_error(&mut self, shown: &str, err: &EngineError) {
        // `EngineError` is `#[non_exhaustive]`, so a new variant lands in `lint-failed` until
        // it gets a code of its own.
        // Every refused budget has this code. The `budget` and `limit` keys say which one.
        let failed = EngineMessage::LintFailed {
            shown: shown.to_owned(),
            detail: err.raw_message(),
        };
        let message = slopvac_messages::render(&failed);
        match err.budget() {
            Some((budget, limit)) => self.skip_with_data(
                shown,
                message,
                NoticeData::context_budget_exceeded(budget, limit as u64, shown),
            ),
            None => self.skip(failed.code(), shown, message),
        }
    }
}

/// The engine kind for a discovered file, or why there is none.
///
/// A source file or a TOML file is read as comments. `file_name` picks the dialect, such as
/// `.tsx`.
fn kind_of_file(kind: &FileKind, file_name: &str) -> Result<Kind, &'static str> {
    match kind {
        // Plain text is read as Markdown, as 2.x reads it. A file that an extractor hook reads
        // is linted by its segments, as Markdown, so the kind only fits the item.
        FileKind::Markdown | FileKind::Text | FileKind::Extracted => Ok(Kind::Markdown),
        FileKind::Mdx => Ok(Kind::Mdx),
        FileKind::Rst => Ok(Kind::Rst),
        FileKind::Html => Ok(Kind::Html),
        FileKind::Toml => Ok(Kind::Comments(Language::Toml)),
        FileKind::Source(name) => Language::from_name(name)
            .map(|language| Kind::Comments(language.refine(file_name)))
            .ok_or(InputPhrase::NoParser.as_static()),
        // A container is read as bytes by `Engine::lint_binary`, never by a text parser.
        FileKind::Binary => Err(InputPhrase::NoParser.as_static()),
    }
}

/// [`kind_of_file`] for the file at `path`, which names the dialect.
pub(crate) fn kind_of_path(kind: &FileKind, path: &Path) -> Result<Kind, &'static str> {
    kind_of_file(kind, &file_name(path))
}

/// The file name of `path`, with the same lossy conversion as discovery
/// (`discover::file_name`): invalid bytes become U+FFFD and the extension survives.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned())
}

fn kind_of_language(plan: &StdinPlan) -> Result<Kind, &'static str> {
    if plan.mode != "prose" {
        // Stdin has no file name, so no dialect is refined.
        return Language::from_name(&plan.language)
            .map(Kind::Comments)
            .ok_or(InputPhrase::NoParser.as_static());
    }
    match plan.language.as_str() {
        // Plain text is read as Markdown, as 2.x reads it.
        "markdown" | "text" => Ok(Kind::Markdown),
        "mdx" => Ok(Kind::Mdx),
        "rst" => Ok(Kind::Rst),
        "html" => Ok(Kind::Html),
        _ => Err(InputPhrase::NoParser.as_static()),
    }
}

/// Redact every backtick-quoted absolute path in `text`.
///
/// The config diagnostics quote the user's own value in backticks, such as the value of a bad
/// `locale` or an unknown key. When the quoted text is an absolute path, the whole quoted text
/// is replaced with `redact::shown_path` (policies.md, 1.7).
fn redact_quoted(text: &str, root: &Path) -> String {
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
            out.push_str(&redact::shown_path(Path::new(quoted), root));
        } else {
            out.push_str(quoted);
        }
        out.push('`');
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    out
}

/// A refused config from its structured fields: each diagnostic's message, its
/// `file:line:column` pointer and its help. The source excerpt is left out because it quotes
/// the user's own text, paths included.
///
/// `esc` escapes the untrusted parts: the message and help quote the user's own values, and
/// the pointer holds the file's name. The layout separators and the `error[..]` prefixes are
/// ours and stay: `layout` puts each part on its own line for stderr, or on one line for a
/// report notice.
fn describe_rejected(
    rejected: &slopvac_config::Rejected,
    file: &str,
    root: &Path,
    esc: &dyn Fn(&str) -> String,
    layout: Layout,
) -> String {
    let (pointer, help, next) = layout.separators();
    rejected
        .diagnostics
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let mut text = if i == 0 {
                String::new()
            } else {
                // The separator is layout: the template holds no edge space.
                let mut lead = slopvac_messages::render(&SeverityMessage::LaterCode {
                    code: d.code.as_str().to_owned(),
                });
                lead.push(' ');
                lead
            };
            let place = match d.position(&rejected.text) {
                Some((line, column)) => SeverityMessage::Location {
                    file: esc(file),
                    line,
                    column,
                },
                None => SeverityMessage::LocationFile { file: esc(file) },
            };
            text.push_str(&esc(&redact_quoted(
                &unloaded_shown(rejected, &d.message, root),
                root,
            )));
            text.push_str(pointer);
            text.push_str(&slopvac_messages::render(&place));
            if let Some(help_text) = &d.help {
                text.push_str(help);
                text.push_str(&slopvac_messages::render(&SeverityMessage::Help));
                text.push(' ');
                text.push_str(&esc(&redact_quoted(help_text, root)));
            }
            text
        })
        .collect::<Vec<_>>()
        .join(next)
}

/// `message` with the extended file it quotes, the one the load could not read, named as the
/// project places it ([`redact::shown_in_repository`]) rather than against the config's own
/// directory (config.md, section 1.4.1). Any other message is returned as it is.
fn unloaded_shown(rejected: &slopvac_config::Rejected, message: &str, root: &Path) -> String {
    match (&rejected.unloaded, &rejected.unloaded_label) {
        (Some(file), Some(label)) => message.replacen(
            &format!("`{label}`"),
            &format!("`{}`", redact::shown_in_repository(file, root)),
            1,
        ),
        _ => message.to_owned(),
    }
}

/// Where the parts of a refused config's description go.
#[derive(Clone, Copy)]
enum Layout {
    /// Each pointer and help on a line of its own, as stderr shows a diagnostic.
    Lines,
    /// Everything on one line, as a report notice carries it: the notice's `path` names the
    /// file, and a text report prints the notice on one line (lint-report.md).
    Flat,
}

impl Layout {
    /// The separators before the pointer, before the help and between two diagnostics.
    fn separators(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Layout::Lines => ("\n ", "\n", "\n"),
            Layout::Flat => (" ", "; ", "; "),
        }
    }
}

/// The text of a refused config, with `esc` applied to every untrusted part.
fn config_message(
    err: &ConfigError,
    root: &Path,
    esc: &dyn Fn(&str) -> String,
    layout: Layout,
) -> String {
    match err {
        ConfigError::Rejected(rejected) => {
            // The label inside the error is relative to the config's own directory, which
            // names no file the user can find when a nested config fails. A file elsewhere in
            // the project shows with `..` (config.md, section 1.4.1).
            let file = err.source_file().map_or_else(
                || rejected.file.clone(),
                |f| redact::shown_in_repository(f, root),
            );
            describe_rejected(rejected, &file, root, esc, layout)
        }
        ConfigError::Io { path, .. } | ConfigError::TooLarge { path, .. } => {
            // The path is the label the caller gave, which may be absolute. Discovery labels
            // the nearest config with its file name alone, which would show a config above the
            // root as one inside it, so such a label shows the file it names. The rest of the
            // message is fixed wording, so escaping the whole line escapes the path.
            let label = Path::new(path.as_str());
            let file = err
                .source_file()
                .filter(|_| label.parent() == Some(Path::new("")));
            esc(&err.to_string().replace(
                path.as_str(),
                &redact::shown_in_repository(file.unwrap_or(label), root),
            ))
        }
    }
}

/// The text of a refused config as stderr lays it out, each pointer and help on a line of its
/// own, with nothing escaped and URL credentials stripped: what `migrate` reports, which
/// escapes it once. A report notice carries the one-line form of [`config_error`].
pub(crate) fn config_error_lines(err: &ConfigError, root: &Path) -> String {
    redact::strip_url_userinfo(&config_message(err, root, &str::to_owned, Layout::Lines))
}

pub(crate) fn config_error(err: &ConfigError, root: &Path) -> CliError {
    let message = config_message(err, root, &|text| line(text), Layout::Lines);
    // The notice is one line: a text report prints it as `notice[<code>]: <message>`, where
    // a newline would show as an escape. `migrate` takes its text from
    // [`config_error_lines`] instead.
    let raw = config_message(err, root, &str::to_owned, Layout::Flat);
    let mut error = CliError::from_text(err.code().as_str(), message).with_report_message(&raw);
    // The notice names the config file as the message does: relative to the root, with `..`
    // elsewhere in the project, or `<external>/<name>` outside it (config.md, section 1.4.1).
    if let Some(file) = err.source_file() {
        error = error.with_path(redact::shown_in_repository(file, root));
    }
    match budget_data(err) {
        Some(data) => error.with_data(data),
        None => error,
    }
}

/// The `data.budget`, `data.limit` and `data.path` of a synced plugin load that passed a rules
/// budget (`rules-budget-exceeded`), the same way [`budget_data`] reports them for a config
/// budget. `None` for any other [`slopvac_plugin_loader::SyncedError`].
///
/// `data.path` is the directory or file the refusal names, shown through [`redact::shown_path`]:
/// relative to `root` when it sits under it, as a directory that sync used in place does, or as a
/// plugin store under `XDG_DATA_HOME` does when that points inside the project; otherwise
/// `<external>/<name>`, where the name is the directory's own for a store tree in the default
/// data directory, or the file name for a rule-entries refusal that points at a rule file. A
/// refusal with no tree, which only a plugin no directory holds can give, writes none.
pub(crate) fn synced_budget_data(
    err: &slopvac_plugin_loader::SyncedError,
    root: &Path,
) -> Option<NoticeData> {
    let (budget, limit) = err.budget()?;
    let path = err.budget_tree().map(|tree| redact::shown_path(tree, root));
    Some(NoticeData::rules_budget_exceeded(
        budget.as_str(),
        limit,
        path,
    ))
}

/// The `budget`, `limit` and `path` keys of a refused config's budget diagnostic.
///
/// Only `ConfigError::Rejected` carries budget data, and the loader builds it with exactly one
/// diagnostic per refusal, so the first diagnostic with data is the only one. The path needs no
/// further redaction: `slopvac-config` already shows it root-relative, or `<external>/<name>`
/// outside the root, and a test pins that for an `extends` target outside the project.
fn budget_data(err: &ConfigError) -> Option<NoticeData> {
    let ConfigError::Rejected(rejected) = err else {
        return None;
    };
    let budget = rejected
        .diagnostics
        .iter()
        .find_map(|d| d.data.as_deref())?;
    Some(NoticeData::config_budget_exceeded(
        budget.budget.as_str(),
        budget.limit,
        budget.path.as_str(),
    ))
}

/// The refusal of a `--config` file that does not exist, with the path as given, relative to
/// `root` when it is absolute.
pub(crate) fn config_not_found(given: &Path, root: &Path) -> CliError {
    let shown = redact::shown_path(given, root);
    let refusal = SeverityMessage::ConfigNotFound {
        shown: shown.clone(),
    };
    // The message and the notice `path` carry the same label.
    CliError::escaping(refusal.code(), &slopvac_messages::render(&refusal)).with_path(shown)
}

/// The outcome of a run that could not start because of `error`: no documents, and a notice
/// that marks the report unsuccessful.
pub(crate) fn refused(request: &LintRequest, error: &CliError) -> RunOutcome {
    failed(request, Run::default(), error)
}

/// Finds the config of each directory once.
struct Configs<'a> {
    discovery: Discovery<'a>,
    explicit: Option<Arc<LoadedConfig>>,
}

impl Configs<'_> {
    fn of(&self, dir: &Path) -> Result<Option<Arc<LoadedConfig>>, ConfigError> {
        match &self.explicit {
            Some(config) => Ok(Some(Arc::clone(config))),
            None => self.discovery.nearest(dir),
        }
    }

    /// The `exclude` pattern of a config that encloses the config file `nearest`, below the
    /// walk's ceiling, that covers the absolute `document`; of the `--config` file when one is
    /// given.
    fn enclosing_excluded_by(&self, nearest: &Path, document: &Path) -> Option<String> {
        match &self.explicit {
            Some(config) => document
                .strip_prefix(&config.root)
                .ok()
                .and_then(|rel| config.excluded_by(rel)),
            None => self.discovery.enclosing_excluded_by(nearest, document),
        }
    }
}

impl Linter for EngineLinter {
    fn lint(&self, request: &LintRequest) -> RunOutcome {
        let mut run = Run::default();
        // Open the root once, before any file is collected, so a later swap of its path for
        // a link cannot move a fix elsewhere.
        let root = request.fix.then(|| Root::open(&request.root));
        match prepare(request, &mut run, Purpose::Match) {
            Ok((sets, items)) => {
                if let Some(refusal) = run.refusal {
                    return RunOutcome {
                        refusal: Some(refusal),
                        network: run.network,
                        ..RunOutcome::default()
                    };
                }
                run.content_not_applied(&sets);
                run.env_ignored(&sets);
                let mut outcome = lint_items(request, root.as_ref(), items, &sets, run);
                outcome.reporter = sets.first().reporter();
                // The plugins shut down before the verdict: what their final drain finds, such
                // as a breach of the whole-run budget, makes the run incomplete.
                let finished = sets.finish();
                outcome.report.summary.passed &= finished.is_empty();
                outcome.incomplete.extend(finished);
                outcome
            }
            Err(err) => failed(request, run, &err),
        }
    }

    fn explain_config(&self, request: &LintRequest) -> ExplainOutcome {
        let mut run = Run::default();
        // The explanation resolves settings and matches no rule against the text, so its
        // rules skip the JIT.
        let (sets, items) = match prepare(request, &mut run, Purpose::Describe) {
            Ok(prepared) => prepared,
            Err(err) => {
                let refusal = failed(request, run, &err);
                return ExplainOutcome {
                    incomplete: refusal.incomplete.clone(),
                    network: refusal.network,
                    refusal: Some(refusal),
                    ..ExplainOutcome::default()
                };
            }
        };
        // Each set reads its inputs and ends its plugins before the next set starts, as in
        // `lint` (config.md, section 1.3.5).
        let mut detected = vec![None; items.len()];
        let mut unreadable = vec![false; items.len()];
        let roots = project_roots(request, &items);
        for (catalog, part) in set_parts(&items, &sets) {
            let mut reads = preparse((request, &roots), &items, part.as_deref(), &sets);
            reads.skip_unreadable(&items, &mut run);
            for &index in members(part.as_deref(), items.len()).iter() {
                unreadable[index] = reads.unreadable(index);
                detected[index] = reads.take_detected(index);
            }
            drop(reads);
            if part.is_some() {
                run.incomplete.extend(sets.reap(catalog));
            }
        }
        let explainer = Explainer {
            request,
            sets: &sets,
            none: LoadedConfig::without_files(request.root.clone()),
        };
        let mut text = String::new();
        let mut inputs = Vec::new();
        let labels = explain_labels(&items, &request.root);
        for (index, (item, shown)) in items.iter().zip(&labels).enumerate() {
            if unreadable[index] {
                continue;
            }
            let detected = detected[index].take();
            explainer.explain_input((item, shown), detected, (&mut text, &mut inputs), &mut run);
        }
        excluded_lines(&run.excluded, &request.root, &mut text);
        let content_not_applied = not_applied_once(&sets);
        content_lines(&content_not_applied, &mut text);
        for data in sets.env_ignored() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&crate::rule_catalog::env_nested_message(data));
            text.push('\n');
        }
        // A mapped extractor that read an input shuts down before the exit code is settled: what
        // its final drain finds makes the explanation incomplete, as it makes `lint`.
        run.incomplete.extend(sets.finish());
        ExplainOutcome {
            text,
            inputs,
            incomplete: run.incomplete,
            content_not_applied,
            refusal: None,
            network: run.network,
        }
    }
}

/// What `--explain-config` explains each input with.
struct Explainer<'a> {
    request: &'a LintRequest,
    sets: &'a PluginSets,
    /// The config of an input that no config covers.
    none: LoadedConfig,
}

/// How the record of each of `items` names it. A file elsewhere in the repository shows
/// relative to `root` with `..`, as its config files do (config.md, section 1.4.1), where a lint
/// report shows `<external>`; a file in another repository, even one nested below `root`, shows
/// as `<external>`. Each path is classified first and the labels are then made unique, so two
/// external files that share a name keep apart as the report keeps them.
fn explain_labels(items: &[Item], root: &Path) -> Vec<String> {
    let mut labels: Vec<String> = items
        .iter()
        .map(|item| explain_label(&item.shown, item.path.as_deref(), root))
        .collect();
    unique_labels(&mut labels);
    labels
}

/// How `--explain-config` names an input that a lint run shows as `shown` and that resolved to
/// `path`, before labels are made unique: as [`explain_labels`] describes.
fn explain_label(shown: &str, path: Option<&Path>, root: &Path) -> String {
    let external = |label: &str| label.starts_with(slopvac_fs::EXTERNAL);
    match path {
        Some(path) => {
            let classified = redact::shown_in_repository(path, root);
            // A label in the repository keeps the name the user gave, a symlink's own.
            if external(&classified) || external(shown) {
                classified
            } else {
                shown.to_owned()
            }
        }
        None => shown.to_owned(),
    }
}

impl Explainer<'_> {
    /// Append the text and the record of `item`, shown as `shown`, whose genre the probe
    /// detected as `detected`, or record in `run` why the input has none.
    fn explain_input(
        &self,
        (item, shown): (&Item, &str),
        detected: Option<slopvac_model::GenreResult>,
        (text, inputs): (&mut String, &mut Vec<crate::explain_config::ExplainInput>),
        run: &mut Run,
    ) {
        let Ok((index, catalog)) = self.sets.of(item.config.as_ref().map(|(c, _)| c.as_ref()))
        else {
            return;
        };
        let (config, rel) = match &item.config {
            Some((config, rel)) => (config.as_ref(), rel.clone()),
            None => (&self.none, PathBuf::from(&item.shown)),
        };
        // The same document inputs as the lint of the file takes, and the same errors in
        // them: a block that a lint run refuses makes the explanation incomplete. The block's
        // origins name the input as the record's heading does.
        let mut blocks = if item.extracted.is_some() {
            read_block(item)
        } else {
            let under = item.config.as_ref().map(|(config, _)| &**config);
            read_block_under(&item.text, shown, item.kind, under)
        };
        for e in block_errors(&item.shown, &item.text, &blocks) {
            run.incomplete.push(CliError::from_text(e.code, e.escaped));
        }
        // A front matter block that names a category or rule that lint refuses is refused
        // here too, and contributes nothing; the input keeps its record. The unknown-rule
        // notices have no place in the explanation.
        if let Err(err) = lint_settings::validate_front_matter(&blocks, catalog, &self.request.root)
        {
            run.incomplete.push(err);
            blocks.front_matter = slopvac_config::frontmatter::Read::default();
        }
        let layers = DocumentLayers::from_blocks(&blocks).with_detected_genre(detected);
        let resolved = lint_settings::resolve(config, &rel, &layers, catalog.presets());
        // A genre that lint refuses gets the same refusal here, and no record.
        if let Err(err) = lint_settings::check_genre(&resolved, catalog) {
            run.incomplete.push(err);
            return;
        }
        let explained = crate::explain_label::ShownSettings::new(
            lint_settings::explain(&resolved, catalog, self.request.run_mode.as_ref()),
            config,
        );
        let root = redact::shown_in_repository(&config.root, &self.request.root);
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&slopvac_sanitize::line(shown));
        text.push('\n');
        text.push_str(&slopvac_config::render_explain(
            config,
            explained.as_slice(),
            &root,
        ));
        // The levels come from the function lint builds its settings with.
        match lint_settings::build_with_origins(
            catalog,
            &resolved,
            layers.detected_genre(),
            lint_settings::config_sources(&lint_settings::config_files(config)),
            &Overrides::default(),
        ) {
            Ok((settings, origins)) => inputs.push(
                crate::explain_config::ExplainInput::new(
                    shown, &root, config, &settings, &explained, &origins, catalog,
                )
                .with_front_matter_resolved(front_matter_resolved(
                    item.config.as_ref().map(|(c, _)| &**c),
                ))
                .with_plugin_set(self.sets.info(index), &self.request.root),
            ),
            Err(err) => run.incomplete.push(err),
        }
    }
}

/// Each listed plugin whose files of some kinds the run does not apply, once, in the order of
/// the run's catalogues and of each config's list.
fn not_applied_once(sets: &PluginSets) -> Vec<slopvac_model::PluginContentNotAppliedNoticeData> {
    let mut out: Vec<slopvac_model::PluginContentNotAppliedNoticeData> = Vec::new();
    for data in sets.catalogs().flat_map(Catalog::content_not_applied) {
        if !out.contains(data) {
            out.push(data.clone());
        }
    }
    out
}

/// One line per plugin, after the inputs, with the text of the lint notice.
fn content_lines(
    not_applied: &[slopvac_model::PluginContentNotAppliedNoticeData],
    text: &mut String,
) {
    for data in not_applied {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&crate::rule_catalog::content_message(data));
        text.push('\n');
    }
}

/// A line of the text form for each named input that an `exclude` pattern covers, with the
/// text of its `input-excluded` notice: the input and the pattern. The input has no record, and
/// the line names it as a record would ([`explain_label`]), relative to `root`.
fn excluded_lines(excluded: &[Excluded], root: &Path, text: &mut String) {
    for input in excluded {
        if !text.is_empty() {
            text.push('\n');
        }
        let shown = explain_label(&input.shown, input.path.as_deref(), root);
        let message = slopvac_messages::render(&input.message(&shown));
        text.push_str(&slopvac_sanitize::line(&message));
        text.push('\n');
    }
}

/// Whether the front matter and inline directives of an input under `config` take part in
/// resolution: the policy of `config`, or the core policy when no config applies.
fn front_matter_resolved(config: Option<&LoadedConfig>) -> bool {
    config
        .map_or_else(
            slopvac_config::frontmatter::Policy::core,
            slopvac_config::frontmatter::Policy::from_config,
        )
        .enabled
}

/// Load the configs, the rules for `purpose` and the inputs of a run, or say why it cannot
/// start.
fn prepare(
    request: &LintRequest,
    run: &mut Run,
    purpose: Purpose,
) -> Result<(PluginSets, Vec<Item>), CliError> {
    let configs = configs_of(request)?;
    let (sets, found) = plugin_sets(request, &configs, purpose, run)?;
    let Discovered {
        targets,
        dirs,
        refused,
    } = found;
    if purpose == Purpose::Match {
        run.refusal = out_names_input(request, &targets, &refused);
        if run.refusal.is_some() {
            return Ok((sets, Vec::new()));
        }
    }
    let mut sets = sets;
    sets.check_selection(&request.overrides)?;
    #[cfg(test)]
    before_validation::run();
    let notices = validate_configs(request, &dirs, &configs, &sets, run)?;
    run.notices.extend(notices);
    let items = collect(request, &targets, &configs, &sets, run)?;
    Ok((sets, items))
}

/// One input that `lint` selects and reads, as another command reads it.
pub(crate) struct SelectedInput {
    /// The path as `lint` shows it.
    pub(crate) shown: String,
    /// The text, read and checked as UTF-8 as `lint` reads it. Empty for a container.
    pub(crate) text: String,
    /// The engine kind `lint` gives the file.
    pub(crate) kind: Kind,
    /// The path discovery found the file by, before it resolves: for a named link, the link.
    pub(crate) operand: Option<PathBuf>,
    /// Whether `lint` reads the input through a reader of its own: a binary container's
    /// extractor, or the extractor hook of a mapped suffix. `text` is then not what it lints.
    pub(crate) read_by_extractor: bool,
    /// The config `lint` read the file under, and the file's path relative to the config
    /// root, as the one lookup of the run found them. `None` under no config.
    pub(crate) config: Option<(Arc<LoadedConfig>, PathBuf)>,
}

/// What `lint` selects for a request: the inputs it reads, the errors of the inputs it
/// refuses, the notices of the run, in run order, and the catalogue of each input's config.
pub(crate) struct SelectedInputs {
    pub(crate) inputs: Vec<SelectedInput>,
    pub(crate) refused: Vec<CliError>,
    pub(crate) notices: Vec<Notice>,
    /// The catalogues the run built: [`PluginSets::of`] the config of an input gives the
    /// catalogue `lint` reads it with.
    pub(crate) sets: PluginSets,
    /// The network policy `lint` takes from the configs of the same inputs.
    pub(crate) network: Option<crate::preflight::Network>,
    /// The directories no RST interpreter is taken from in the run, as `lint` computes them:
    /// [`project_roots`], which also covers each named directory.
    pub(crate) roots: Vec<PathBuf>,
}

/// The inputs of `request` through the same [`prepare`] that `lint` runs: one discovery of
/// each operand, the kind table, config exclusions and the UTF-8 read, before any command
/// reads a document of its own.
pub(crate) fn select_inputs(
    request: &LintRequest,
    hooks: Hooks,
) -> Result<SelectedInputs, CliError> {
    let mut run = Run {
        hooks,
        ..Run::default()
    };
    let (sets, items) = prepare(request, &mut run, Purpose::Match)?;
    let roots = project_roots(request, &items);
    Ok(SelectedInputs {
        inputs: items
            .into_iter()
            .map(|item| SelectedInput {
                shown: item.shown,
                text: item.text,
                kind: item.kind,
                operand: item.operand,
                read_by_extractor: item.container.is_some()
                    || item.extracted.is_some()
                    || item.unrouted,
                config: item.config,
            })
            .collect(),
        refused: run.incomplete,
        notices: run.notices,
        sets,
        network: run.network,
        roots,
    })
}

/// The config lookup of a run: the `--config` file, or discovery.
fn configs_of(request: &LintRequest) -> Result<Configs<'static>, CliError> {
    let mut configs = Configs {
        discovery: Discovery::new(lint_settings::presets()).with_upgrade(request.upgrade.clone()),
        explicit: None,
    };
    if let Some(given) = &request.config {
        if !request.root.join(given).is_file() {
            return Err(config_not_found(given, &request.root));
        }
        // A config that cannot be read lints nothing (policies V7).
        let config = configs
            .discovery
            .explicit_in(&request.root, given)
            .map_err(|err| config_error(&err, &request.root))?;
        configs.explicit = Some(config);
    }
    Ok(configs)
}

/// What discovery found for a run: each target's files, and the directories whose configs the
/// run checks. The directories are computed once, from the one metadata read of each operand,
/// so the configs that load plugins and the configs that validation checks are the same set,
/// even when an operand is renamed between the two phases.
struct Discovered {
    /// What each target reached, in operand order.
    targets: Vec<Result<TargetFiles, DiscoverError>>,
    /// The output of [`config_dirs`] for `targets`.
    dirs: ConfigDirs,
    /// The paths that each failed target reaches otherwise ([`discover_targets`]).
    refused: Vec<PathBuf>,
}

impl Discovered {
    fn of(
        request: &LintRequest,
        (targets, refused): (Vec<Result<TargetFiles, DiscoverError>>, Vec<PathBuf>),
    ) -> Self {
        let dirs = config_dirs(request, &targets);
        Self {
            targets,
            dirs,
            refused,
        }
    }
}

/// Each directory whose config the run checks, in path order, and whether the run names it.
type ConfigDirs = BTreeMap<PathBuf, bool>;

/// What each target reaches, and the catalogues of the run (config.md, section 1.3.5). Each
/// input takes the plugins, `[hooks]` and `[formats]` of its own config, and inputs with one
/// nearest config share one load. A run that selects a plugin reporter takes them from its one
/// participating config, or the `--config` file ([`reporter::config`]).
///
/// # Errors
/// `reporter-config-ambiguous`, and the failure of the reporter's config or catalogue, in a run
/// that selects a plugin reporter; and the failure of the core catalogue.
fn plugin_sets(
    request: &LintRequest,
    configs: &Configs<'_>,
    purpose: Purpose,
    run: &mut Run,
) -> Result<(PluginSets, Discovered), CliError> {
    // Each file of a mapped suffix is selected under its own config's `[hooks.extractors]`.
    let found = Discovered::of(request, discover_targets(request, configs));
    let participants = reporter::participating(request, &found, configs);
    let network = reporter::network(request, &participants);
    run.network = Some(network);
    // The run's root config, the one config whose `env` entries grant: the `--config` file, or
    // the config nearest the working directory. A config that does not load grants nothing
    // (config.md, section 1.3.1).
    let run_root = configs
        .of(&request.root)
        .ok()
        .flatten()
        .map(|c| config_file(&c));
    if request.reporter.is_some() {
        let root = reporter::config(request, participants, configs)?;
        // The reporter's config is offline for the whole run, the update check included, also
        // when the diff scope keeps no input and the reporter falls back to it. Its
        // `update_check = false` holds the same way. It can only make the run more offline or
        // quieter, never less (config.md, section 1.3.5).
        if let Some(network) = run.network.as_mut()
            && let Some(config) = root.as_deref()
        {
            let own = crate::preflight::Network::of(config);
            network.offline |= own.offline;
            if own.update_check == Some(false) {
                network.update_check = Some(false);
            }
        }
        return Ok((
            reporter_sets(request, root.as_deref(), run_root.as_deref(), purpose, run)?,
            found,
        ));
    }
    let reached = reached_configs(request, &found, configs);
    // Document hooks are offline when any participating config is (config.md, section 1.3.5).
    let mut sets = match run.hooks {
        Hooks::Call => {
            PluginSets::per_config(purpose, network.offline, request.upgrade.clone(), run_root)?
        }
        Hooks::Declare => PluginSets::declarative(purpose, request.upgrade.clone())?,
    };
    let shown = |path: &Path| redact::shown_path(path, &request.root);
    sets.prepare(None, &shown);
    for config in &reached {
        sets.prepare(Some(config), &shown);
    }
    Ok((sets, found))
}

/// The one catalogue of a run that selects a plugin reporter: the plugins, `[hooks]` and
/// `[formats]` of `root`, the run's one config, with the reporter preflighted. Its `env`
/// entries grant only when it is the run's root config, whose nearest file is `run_root`.
/// When the load or the reporter's preflight fails, `run` keeps the
/// `plugin-env-nested-ignored` warning for the refusal.
fn reporter_sets(
    request: &LintRequest,
    root: Option<&LoadedConfig>,
    run_root: Option<&Path>,
    purpose: Purpose,
    run: &mut Run,
) -> Result<PluginSets, CliError> {
    // Both `lint` and `lint --explain-config` call hooks: an explanation starts a mapped
    // extractor to read a binary input, so the limit on routed code plugins applies to both.
    let offline = request.offline || root.is_some_and(|c| crate::preflight::Network::of(c).offline);
    let shown = |path: &Path| redact::shown_path(path, &request.root);
    let mut plugins = RunPlugins::of(root, run_root)?;
    if let Some(config) = root {
        plugins = plugins.with_shown_places(config, &shown);
    }
    let ignored: Vec<_> = root
        .and_then(|config| plugin_sets::env_ignored(config, &plugins, &shown))
        .into_iter()
        .collect();
    let plugins = plugins
        .offline(offline)
        .with_reporter(request.reporter.clone())
        .with_upgrade(request.upgrade.clone())
        .calling_hooks();
    let loaded = Catalog::load_with_lock(&plugins, &lint_settings::declared_contexts(), purpose);
    if loaded.is_err() {
        // The run stops here, so the warning goes with the refusal: no set carries it.
        run.env_ignored_of(&ignored);
    }
    let (rules, lock) = loaded?;
    Ok(PluginSets::single(
        rules,
        SetInfo::of(root, &plugins, lock.as_ref()),
        ConfigKey::of(root),
    )
    .with_env_ignored(ignored))
}

/// Each config that loads and that an input or a named directory of the run reaches, once, in
/// the order of its first contributor: standard input, then the files of each target in order,
/// skipping a file that its config excludes or that the diff scope leaves out, then each named
/// directory of `found.dirs`. The directory of a discovered file contributes through that
/// file only, so a config whose files the diff scope leaves out loads no plugin. Under a diff
/// scope a named directory contributes nothing either: a config counts only through the
/// inputs that the scope keeps (config.md, section 1.3.5).
fn reached_configs(
    request: &LintRequest,
    found: &Discovered,
    configs: &Configs<'_>,
) -> Vec<Arc<LoadedConfig>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |config: Arc<LoadedConfig>| {
        if seen.insert(config_file(&config)) {
            out.push(config);
        }
    };
    if request.stdin.is_some()
        && let Ok(Some((config, _))) = stdin_config(configs, request)
    {
        add(config);
    }
    for (_, resolved) in found
        .targets
        .iter()
        .flatten()
        .flat_map(|found| &found.files)
    {
        if let Ok(Some((config, rel))) = config_for_file(configs, &request.root, &resolved.path)
            && !config.is_excluded(&rel)
            && crate::diff_scope::in_scope(request, &resolved.path)
        {
            add(config);
        }
    }
    if request.diff_scope.is_some() {
        return out;
    }
    for (dir, named) in &found.dirs {
        if *named && let Ok(Some(config)) = configs.of(dir) {
            add(config);
        }
    }
    out
}

/// The metadata of `path`, or `None` when no file is there. Only a missing path counts as
/// absence: a path under a regular file or a directory that the user cannot search could
/// still be written or read through another route, so the run cannot tell whether `path`
/// names an input. Each caller maps any other failure to the error of its own code.
pub(crate) fn probe(path: &Path) -> std::io::Result<Option<std::fs::Metadata>> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// The `input-unreadable` error of an input that a probe could not examine.
pub(crate) fn unreadable_probe(shown: &str) -> CliError {
    IoMessage::input_unreadable(&IoMessage::StdinNotReadable { shown: line(shown) })
}

/// The `output-failed` error of an `--out` destination that a probe could not examine.
pub(crate) fn destination_probe(err: &std::io::Error) -> CliError {
    IoMessage::output_failed(&IoMessage::RunOutputFailed {
        kind: err.kind().to_string(),
    })
}

/// `out-names-input` when `--out` names a file that a target reaches, so the report would
/// replace an input. Files compare by device and inode, so every path to the input counts:
/// `./a.md`, a symlink and a hard link. An `--out` that does not exist yet names no input. A
/// probe that fails otherwise refuses the run: `output-failed` for `--out`, `input-unreadable`
/// for a discovered input. The `refused` paths, which failed targets reach, count too.
fn out_names_input(
    request: &LintRequest,
    targets: &[Result<TargetFiles, DiscoverError>],
    refused: &[PathBuf],
) -> Option<CliError> {
    let out = request.out.as_deref()?;
    let shown = redact::shown_path(out, &request.root);
    names_input(request, out, &shown, targets, refused).err()
}

/// `Err` with the refusal when `out` names a file that `targets`, or the `refused` paths,
/// reach.
fn names_input(
    request: &LintRequest,
    out: &Path,
    shown: &str,
    targets: &[Result<TargetFiles, DiscoverError>],
    refused: &[PathBuf],
) -> Result<(), CliError> {
    // The file that delivery would replace, read as discovery reads a path.
    let Some(report) =
        probe(&request.root.join(resolve_target(out))).map_err(|err| destination_probe(&err))?
    else {
        return Ok(());
    };
    let is_report = |path: &Path| -> Result<bool, CliError> {
        let meta = probe(&request.root.join(path))
            .map_err(|_| unreadable_probe(&redact::shown_path(path, &request.root)))?;
        Ok(meta.is_some_and(|m| slopvac_fs::same_file(&m, &report)))
    };
    for found in targets.iter().flatten() {
        let paths = found
            .files
            .iter()
            .map(|(_, resolved)| &resolved.path)
            .chain(found.skipped.iter().map(|(skipped, _)| &skipped.path));
        for path in paths {
            if is_report(path)? {
                return Err(IoMessage::out_names_input(shown.to_owned()));
            }
        }
    }
    for path in refused {
        if is_report(path)? {
            return Err(IoMessage::out_names_input(shown.to_owned()));
        }
    }
    Ok(())
}

/// What discovery listed for one target, with each file resolved once. Config validation and
/// collection both read this, so lint uses only a config that validation checked, even when a
/// link changes between the two phases.
struct TargetFiles {
    /// Each file to lint, with its one resolution.
    files: Vec<(DiscoveredFile, Resolved)>,
    /// Explicit files that no selected kind covers, each with its one resolution: the config
    /// of the file it resolves to takes part in the run, as it would decide its lint.
    skipped: Vec<(Skipped, Resolved)>,
    /// The directory that discovery walked for the target, with its one
    /// resolution. `None` for a file or a glob.
    directory: Option<(PathBuf, Resolved)>,
}

/// For each target of `request`, in order: one discovery, and one resolution of each file.
/// Without `--mode`, each file is kept under the mode of the config of the file it resolves to
/// (config.md, section 1.3). A file of a mapped suffix is kept when that config maps the suffix
/// (section 1.3.4). A file whose config does not load is kept, so its failure is reported with
/// it. The `--config` file of `configs`, when given, governs which built-in directories a walk
/// opens.
///
/// The second list holds the paths that each target whose selection refused a named file
/// reaches otherwise: the operand fails, and the `--out` guard still checks them.
fn discover_targets(
    request: &LintRequest,
    configs: &Configs<'_>,
) -> (Vec<Result<TargetFiles, DiscoverError>>, Vec<PathBuf>) {
    let selection = request.mode.map_or(Selection::Both, selection_of);
    let mut suffixes_of = SuffixCache::new(request.mode);
    let mut reached = Vec::new();
    let targets = request
        .targets
        .iter()
        .map(|target| {
            let mut options = Options::default()
                .with_selection(selection)
                .with_binary(true)
                .with_extracted_any(true);
            if let Some(config) = configs.explicit.as_ref() {
                options = options.with_pruner(WalkPruner::new().with_config(Arc::clone(config)));
            }
            let found = discover(&[target.to_string_lossy().into_owned()], options)?;
            // The path that discovery walked: `absent/../drafts` walks `drafts`.
            let directory = found.directories.into_iter().next().map(|walked| {
                let resolved = resolve(&walked);
                (walked, resolved)
            });
            // Each file resolves once, before the selection: the config of the file it
            // resolves to decides a mapped suffix, as it decides the rest of the lint.
            let files = found
                .files
                .into_iter()
                .map(|file| {
                    let resolved = resolve(&file.path);
                    (file, resolved)
                })
                .collect();
            let mut skipped = found
                .skipped
                .into_iter()
                .map(|skipped| {
                    let resolved = resolve(&skipped.path);
                    (skipped, resolved)
                })
                .collect();
            let files = match suffixes_of.select(files, &mut skipped, configs, &request.root) {
                Ok(files) => files,
                Err(refused) => {
                    reached.extend(refused.reached);
                    return Err(refused.error);
                }
            };
            Ok(TargetFiles {
                files,
                skipped,
                directory,
            })
        })
        .collect();
    (targets, reached)
}

/// A target that the mode of a config refused: the refusal, and every path that the target
/// reached, refused or selected.
struct Refused {
    error: DiscoverError,
    reached: Vec<PathBuf>,
}

/// The discovery selection of `mode`.
const fn selection_of(mode: slopvac_engine::Mode) -> Selection {
    match mode {
        slopvac_engine::Mode::CodeComments => Selection::CodeComments,
        slopvac_engine::Mode::Prose => Selection::Prose,
    }
}

/// What the config of each directory selects, read once for each directory: its
/// `[hooks.extractors]` suffixes and its `mode`.
struct SuffixCache {
    /// `--mode`, which discovery already applied to every file.
    flag: Option<slopvac_engine::Mode>,
    dirs: HashMap<PathBuf, DirSelection>,
}

/// What the config of one directory selects.
struct DirSelection {
    /// `None` when the config or its plugin list does not load: every file that discovery
    /// took for an extractor is then kept, so the failure is reported with it.
    suffixes: Option<Vec<String>>,
    /// `None` when the config does not load: every file of either mode is then kept, so the
    /// failure is reported with it.
    mode: Option<slopvac_engine::Mode>,
}

impl SuffixCache {
    fn new(flag: Option<slopvac_engine::Mode>) -> Self {
        Self {
            flag,
            dirs: HashMap::new(),
        }
    }

    /// Keep each of `files` that the config of the file it resolves to selects. Without
    /// `--mode`, discovery listed every file of either mode ([`Selection::Both`]), and each
    /// listing takes the kind that discovery under that config's mode gives its own name; a
    /// listing of no kind there is not selected. A named file that a code-comments config does
    /// not read fails the operand, as under `--mode code-comments`. A file that discovery took
    /// for an extractor is kept only when the config maps the suffix of its own name. A walked
    /// file that is not selected is dropped, and a named one goes to `skipped` as discovery
    /// skips a named file of no selected kind, unless another name of the same file is kept.
    /// The kept names of one file then merge into one listing ([`DiscoveredFile::merge`]), so
    /// the name that its config selects is the one linted, whichever name came first.
    ///
    /// # Errors
    /// The refusal of the first named file that a code-comments config does not read, with the
    /// paths that the target reached otherwise and every refused file, which the `--out` guard
    /// still checks.
    fn select(
        &mut self,
        files: Vec<(DiscoveredFile, Resolved)>,
        skipped: &mut Vec<(Skipped, Resolved)>,
        configs: &Configs<'_>,
        root: &Path,
    ) -> Result<Vec<(DiscoveredFile, Resolved)>, Refused> {
        let mut kept: Vec<(DiscoveredFile, Resolved)> = Vec::with_capacity(files.len());
        let mut first: HashMap<PathBuf, usize> = HashMap::new();
        let mut unmapped = Vec::new();
        let mut refusal = None;
        let mut refused = Vec::new();
        for (mut file, resolved) in files {
            // The other files of a refused operand are still selected, so the `--out` guard
            // sees each input that the target reaches, in any order. A refused file is not
            // linted, but the guard still sees it.
            let selected = match self.selects(&mut file, &resolved.path, configs, root) {
                Ok(selected) => selected,
                Err(err) => {
                    refusal.get_or_insert(err);
                    refused.push(resolved.path);
                    continue;
                }
            };
            if selected {
                match first.entry(resolved.path.clone()) {
                    hash_map::Entry::Occupied(at) => {
                        kept[*at.get()].0.merge(file);
                    }
                    hash_map::Entry::Vacant(slot) => {
                        slot.insert(kept.len());
                        kept.push((file, resolved));
                    }
                }
            } else if file.named {
                unmapped.push((file.path, resolved));
            }
        }
        let mut seen = HashSet::new();
        for (path, resolved) in unmapped {
            if !first.contains_key(&resolved.path) && seen.insert(resolved.path.clone()) {
                let skip = Skipped {
                    path,
                    reason: slopvac_engine::discover::kind_skipped_reason(),
                };
                skipped.push((skip, resolved));
            }
        }
        match refusal {
            None => Ok(kept),
            Some(error) => Err(Refused {
                error,
                reached: kept
                    .into_iter()
                    .map(|(_, resolved)| resolved.path)
                    .chain(skipped.drain(..).map(|(skipped, _)| skipped.path))
                    .chain(refused)
                    .collect(),
            }),
        }
    }

    /// Whether the config of `target` selects `file`, with the kind of its mode
    /// ([`Self::of_mode`]): a file that discovery took for an extractor only when the config
    /// maps its suffix.
    fn selects(
        &mut self,
        file: &mut DiscoveredFile,
        target: &Path,
        configs: &Configs<'_>,
        root: &Path,
    ) -> Result<bool, DiscoverError> {
        if !self.of_mode(file, target, configs, root)? {
            return Ok(false);
        }
        if file.kind != FileKind::Extracted || self.maps(&file.path, target, configs, root) {
            return Ok(true);
        }
        // A named file that its config excludes is selected whatever its suffix, and with no
        // extractor for it, as a plain file: it gets the `input-excluded` notice alone, not
        // `input-unsupported`.
        let excluded = file.named && self.flag.is_none() && excluded_by_own(configs, root, target);
        if excluded {
            file.kind = FileKind::Text;
        }
        Ok(excluded)
    }

    /// Give `file` the kind that the mode of the config of `target` selects, and say whether
    /// it selects one. Under `--mode`, discovery already gave it. A file whose config does not
    /// load, and a named file that its config excludes, keep the kind that discovery gave them.
    fn of_mode(
        &mut self,
        file: &mut DiscoveredFile,
        target: &Path,
        configs: &Configs<'_>,
        root: &Path,
    ) -> Result<bool, DiscoverError> {
        if self.flag.is_some() {
            return Ok(true);
        }
        // A config that does not load sets no mode: the file keeps the kind that discovery
        // gave it under either mode, so the failure, or the `exclude` of an enclosing config,
        // decides what the run reports for it (config.md, section 2, rule 12).
        let Some(mode) = self.dir(target, configs, root).mode else {
            return Ok(true);
        };
        // The `exclude` of the config applies first: a named file that it covers gets the
        // `input-excluded` notice, not the refusal of its mode.
        if file.named && excluded_by_own(configs, root, target) {
            return Ok(true);
        }
        let options = Options::default()
            .with_selection(selection_of(mode))
            .with_binary(true)
            .with_extracted_any(true);
        if file.named {
            options.check_named(&file.path)?;
        }
        match options.kind_of(&file_name(&file.path), file.named) {
            Some(kind) => {
                file.kind = kind;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// What the config of the directory of `target` selects, read once for the directory.
    fn dir(&mut self, target: &Path, configs: &Configs<'_>, root: &Path) -> &DirSelection {
        self.dirs
            .entry(config_dir(root, target))
            .or_insert_with_key(|dir| match configs.of(dir) {
                Ok(Some(config)) => DirSelection {
                    suffixes: RunPlugins::of(Some(&config), None)
                        .ok()
                        .map(|plugins| plugins.extractor_suffixes()),
                    mode: Some(lint_settings::config_mode(&config)),
                },
                Ok(None) => DirSelection {
                    suffixes: Some(Vec::new()),
                    mode: Some(slopvac_engine::Mode::Prose),
                },
                Err(_) => DirSelection {
                    suffixes: None,
                    mode: None,
                },
            })
    }

    /// Whether the config of `target` maps a suffix that the name of `name` ends with, or does
    /// not load.
    fn maps(&mut self, name: &Path, target: &Path, configs: &Configs<'_>, root: &Path) -> bool {
        let Some(suffixes) = &self.dir(target, configs, root).suffixes else {
            return true;
        };
        let lower = file_name(name).to_ascii_lowercase();
        suffixes
            .iter()
            .any(|suffix| lower.ends_with(suffix.as_str()))
    }
}

/// Check every config the run reaches against the catalogue, even when no input is left to
/// lint: the config of each directory of `dirs`, which the run computed once at discovery.
/// Returns the warning notice of each unknown rule id.
fn validate_configs(
    request: &LintRequest,
    dirs: &ConfigDirs,
    configs: &Configs<'_>,
    sets: &PluginSets,
    run: &mut Run,
) -> Result<Vec<Notice>, CliError> {
    let mut seen = HashSet::new();
    let mut pairs = HashSet::new();
    let mut renamed = lint_settings::ReportedRenames::default();
    let mut notices = Vec::new();
    for (dir, &named) in dirs {
        let found = match configs.of(dir) {
            Ok(found) => found,
            Err(err) => {
                if named {
                    run.config_failed(&err, &request.root);
                }
                continue;
            }
        };
        let Some(config) = found.filter(|config| seen.insert(config.root.clone())) else {
            continue;
        };
        // Each config is checked against its own catalogue. A catalogue that did not build
        // is reported here for a named directory, and with the first input under it otherwise.
        // A config that no input of the run reaches has no catalogue unless it takes the core
        // one; its keys qualified with `core:` are checked against the core catalogue.
        let Some(catalog) = sets.for_validation(&config) else {
            notices.extend(lint_settings::notices_or_record(
                lint_settings::validate_core_keys(&config, sets.first(), &mut renamed),
                run.hooks == Hooks::Declare,
                |err| run.catalogue_failed(err, Some(&config), &request.root),
            )?);
            continue;
        };
        match catalog {
            Ok((_, rules)) => {
                notices.extend(lint_settings::notices_or_record(
                    validate_one(&config, rules, &mut renamed),
                    run.hooks == Hooks::Declare,
                    |err| run.catalogue_failed(err, Some(&config), &request.root),
                )?);
                notices.extend(style_conflicts_once(&config, rules, &mut pairs));
            }
            Err(err) if named => run.catalogue_failed(&err, Some(&config), &request.root),
            Err(_) => {}
        }
    }
    Ok(notices)
}

/// Each directory whose config the run checks, in path order, and whether the run names it:
/// a target directory, the parent of a target file, standard input or the root. A config
/// that fails to load in a named directory is reported at once. The directory of a
/// discovered file is not named, so its failure waits for the file, where an enclosing
/// exclusion can drop it (see `collect_targets`).
fn config_dirs(
    request: &LintRequest,
    targets: &[Result<TargetFiles, DiscoverError>],
) -> ConfigDirs {
    let mut dirs: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut add = |dir: PathBuf, named: bool| {
        *dirs.entry(dir).or_insert(false) |= named;
    };
    if request.stdin.is_some() {
        add(stdin_dir(request), true);
    }
    for (target, found) in request.targets.iter().zip(targets) {
        let path = request.root.join(target);
        // Every file a target reaches, whether it names a file, a directory or a glob, has
        // its own nearest config. All of them are checked, before any exclusion drops a file.
        if let Ok(found) = found {
            for (_, resolved) in &found.files {
                add(config_dir(&request.root, &resolved.path), false);
            }
        }
        // A target that reached files leaves its failures to those files, so an enclosing
        // exclusion drops them whether the target names the directory, the file or `.`.
        let discovered = found.as_ref().is_ok_and(|f| !f.files.is_empty());
        if path.is_dir() {
            add(path, !discovered);
        } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
            add(parent.to_path_buf(), !discovered);
        }
    }
    if dirs.is_empty() {
        dirs.insert(request.root.clone(), true);
    }
    dirs
}

/// The notices of `config` against the catalogue, without its style conflicts, which
/// [`style_conflicts_once`] reports, and without a renamed key that `renamed` holds: configs
/// that extend one fragment each read its keys, and the run reports each key once.
fn validate_one(
    config: &LoadedConfig,
    rules: &Catalog,
    renamed: &mut lint_settings::ReportedRenames,
) -> Result<Vec<Notice>, CliError> {
    Ok(lint_settings::validate_in_run(config, rules, renamed)?
        .into_iter()
        .filter(|notice| notice.code.as_str() != "style-conflict")
        .collect())
}

/// The style-conflict notices of `config` whose ordered pair of styles no earlier config
/// listed, whatever the spelling of the names. `pairs` holds the pairs reported so far.
fn style_conflicts_once(
    config: &LoadedConfig,
    rules: &Catalog,
    pairs: &mut HashSet<(String, String)>,
) -> Vec<Notice> {
    lint_settings::style_conflicts(config, rules)
        .into_iter()
        .filter(|conflict| pairs.insert(conflict.ids.clone()))
        .map(|conflict| conflict.notice())
        .collect()
}

/// The notice that marks a refused run: the error's code, text and data. The text quotes no
/// absolute path, a URL in it keeps only its scheme, host and port, and a URL with no
/// authority keeps only its scheme (config.md, 1.4.1).
fn failure_notice(error: &CliError, root: &Path) -> Notice {
    // The notice keeps the raw text when the error text was escaped for stderr.
    let raw = error.report_message.as_deref().unwrap_or(&error.message);
    let urls = redact::redact_authorityless_urls(&redact::redact_embedded_urls(raw));
    let notice_message = redact::redact_absolute(&urls, root);
    // The fallbacks are out of reach for an error from `CliError::from_text`, but the constructor
    // accepts an empty message, so they stay. The code is the registered `lint-failed` code.
    let fallback_code = EngineMessage::LintFailed {
        shown: String::new(),
        detail: String::new(),
    }
    .code();
    let code = KebabName::new(error.code).unwrap_or_else(|_| {
        #[expect(
            clippy::expect_used,
            reason = "the registry rejects a code that is not kebab-case, so `lint-failed` is"
        )]
        let code = KebabName::new(fallback_code).expect("lint-failed is kebab-case");
        code
    });
    let text = NonEmptyString::new(notice_message).unwrap_or_else(|_| {
        #[expect(
            clippy::expect_used,
            reason = "a registered text template is never empty, so its text is not"
        )]
        let text = NonEmptyString::new(InputPhrase::FailureNoticeFallback.as_static())
            .expect("the fallback phrase is not empty");
        text
    });
    let notice = Notice::from_catalog(NoticeLevel::Warning, NoticeMessage::new(code, text));
    error.notice_with_data(notice)
}

/// The report of a command that was refused before it produced one: no documents, and a
/// notice that carries the error, as a refused lint run reports it.
pub(crate) fn failure_report(error: &CliError) -> Report {
    let cwd = std::env::current_dir().unwrap_or_default();
    assemble(&[], vec![failure_notice(error, &cwd)], false)
}

/// An outcome for a run that could not start.
fn failed(request: &LintRequest, mut run: Run, error: &CliError) -> RunOutcome {
    // The report must not read as a clean run: a notice marks it unsuccessful.
    run.notices.push(failure_notice(error, &request.root));
    run.incomplete.push(error.clone());
    RunOutcome {
        network: run.network,
        incomplete: run.incomplete,
        report: assemble(&[], run.notices, false),
        ..RunOutcome::default()
    }
}

fn collect(
    request: &LintRequest,
    targets: &[Result<TargetFiles, DiscoverError>],
    configs: &Configs<'_>,
    sets: &PluginSets,
    run: &mut Run,
) -> Result<Vec<Item>, CliError> {
    let mut items = Vec::new();
    if let Some(bytes) = &request.stdin {
        collect_stdin(request, bytes, (configs, sets), run, &mut items)?;
    }
    collect_targets(request, targets, configs, sets, run, &mut items);
    unique_identities(&mut items);
    Ok(items)
}

/// Two files outside the project can share a redacted name such as `<external>/a.md`. Each
/// keeps a distinct identity in the report, so one does not replace the other in the source
/// map that column-aware formats read. Every name in use is reserved first, so a number added
/// to one file's name never lands on another file's own name.
fn unique_identities(items: &mut [Item]) {
    let mut labels: Vec<String> = items.iter().map(|i| i.shown.clone()).collect();
    unique_labels(&mut labels);
    for (item, label) in items.iter_mut().zip(labels) {
        item.shown = label;
    }
}

/// `labels` with each one after its first use renamed, as [`unique_identities`] renames them.
fn unique_labels(labels: &mut [String]) {
    let mut taken: HashSet<String> = labels.iter().cloned().collect();
    let mut first_seen: HashSet<String> = HashSet::new();
    for label in labels {
        if first_seen.insert(label.clone()) {
            continue;
        }
        let original = label.clone();
        let mut n = 2;
        let renamed = loop {
            let candidate = match original.strip_prefix("<external>/") {
                Some(rest) => format!("<external>/{n}/{rest}"),
                None => format!("{original}#{n}"),
            };
            if !taken.contains(&candidate) {
                break candidate;
            }
            n += 1;
        };
        taken.insert(renamed.clone());
        *label = renamed;
    }
}

/// A discovery failure as one line, with paths in the form every other message uses.
fn discover_message(err: &DiscoverError, root: &Path) -> String {
    let shown = |path: &Path| redact::shown_path(path, root);
    let message = match err {
        DiscoverError::NoSuchTarget(target) => EngineMessage::DiscoverNotFound {
            path: shown(Path::new(target)),
        },
        DiscoverError::UnsupportedSource { path, message } => {
            EngineMessage::DiscoverSourceUnsupported {
                path: shown(path),
                reason: message.clone(),
            }
        }
        DiscoverError::TooManyAlternatives { pattern, limit } => {
            EngineMessage::DiscoverGlobTooMany {
                pattern: shown(Path::new(pattern)),
                limit: *limit,
            }
        }
        DiscoverError::InvalidGlob { pattern, .. } => EngineMessage::DiscoverGlobInvalid {
            pattern: shown(Path::new(pattern)),
        },
        DiscoverError::Walk { path, .. } => EngineMessage::DiscoverWalkFailed { path: shown(path) },
    };
    slopvac_messages::render(&message)
}

/// The directory where the config walk of the stdin document starts: that of its
/// `--stdin-filename` identity, else `root`.
fn stdin_dir(request: &LintRequest) -> PathBuf {
    request
        .stdin_identity
        .as_ref()
        .map_or_else(|| request.root.clone(), |identity| identity.walk.clone())
}

/// The config of the stdin document and the document's path relative to the config root, as
/// [`config_for_file`] gives them for a file: the identity's path, or a name in `root`.
fn stdin_config(
    configs: &Configs<'_>,
    request: &LintRequest,
) -> Result<Option<(Arc<LoadedConfig>, PathBuf)>, ConfigError> {
    let path = request.stdin_identity.as_ref().map_or_else(
        || request.root.join(redact::STDIN_NAME),
        |identity| identity.path.clone(),
    );
    let found = configs.of(&stdin_dir(request))?;
    Ok(found.map(|config| {
        let rel = path
            .strip_prefix(&config.root)
            .map_or_else(|_| path.clone(), Path::to_path_buf);
        (config, rel)
    }))
}

/// Whether an `exclude` covers the `--stdin-filename` of the request, which is named as a file
/// is: it is not linted and the run records the notice of [`Run::named_excluded`]. Standard
/// input with no filename has no path to match.
fn stdin_excluded(
    request: &LintRequest,
    config: Option<&(Arc<LoadedConfig>, PathBuf)>,
    run: &mut Run,
) -> bool {
    let Some(identity) = &request.stdin_identity else {
        return false;
    };
    let Some(pattern) = excluded_pattern(config, &request.root, &identity.path) else {
        return false;
    };
    let shown = redact::shown_path(&identity.path, &request.root);
    run.named_excluded((&shown, None), false, pattern);
    true
}

fn collect_stdin(
    request: &LintRequest,
    bytes: &[u8],
    (configs, sets): (&Configs<'_>, &PluginSets),
    run: &mut Run,
    items: &mut Vec<Item>,
) -> Result<(), CliError> {
    let shown = redact::STDIN_NAME;
    let kind = match &request.stdin_plan {
        Some(plan) => kind_of_language(plan),
        None => Ok(Kind::Markdown),
    };
    match (kind, String::from_utf8(bytes.to_vec())) {
        (Ok(kind), Ok(text)) => {
            let config =
                stdin_config(configs, request).map_err(|e| config_error(&e, &request.root))?;
            if stdin_excluded(request, config.as_ref(), run) {
                return Ok(());
            }
            let loaded = config.as_ref().map(|(c, _)| c.as_ref());
            if let Err(err) = sets.of(loaded) {
                run.catalogue_failed(&err, loaded, &request.root);
                return Ok(());
            }
            items.push(Item {
                shown: shown.to_owned(),
                text,
                kind,
                config,
                dir: None,
                path: None,
                operand: None,
                container: None,
                extracted: None,
                unrouted: false,
            });
        }
        (Err(why), _) => run.skip_unsupported(shown, why),
        (_, Err(_)) => run.skip_not_utf8(shown),
    }
    Ok(())
}

/// Read a document found on disk. A symlink was resolved by the caller, so `path` names the
/// target. The read refuses a FIFO or device there instead of blocking on it. On a failure the
/// run records a skip and the result is `None`.
fn read_document(path: &Path, shown: &str, run: &mut Run) -> Option<Vec<u8>> {
    read_regular(path)
        .map_err(|e| skip_read_failure(&e, shown, run))
        .ok()
}

/// Check that a binary document found on disk passes the checks of [`read_document`], without
/// holding its bytes, so that a failure records its skip in discovery order. Returns whether
/// the document passed.
fn check_document(path: &Path, shown: &str, run: &mut Run) -> bool {
    // A read of no bytes opens the file and checks it as a full read does, except for size.
    if let Err(e) = slopvac_fs::read_regular_prefix(path, 0, slopvac_fs::ReadOptions::new()) {
        skip_read_failure(&e, shown, run);
        return false;
    }
    let too_large = path
        .metadata()
        .is_ok_and(|meta| meta.len() > slopvac_fs::MAX_DOCUMENT_BYTES);
    if too_large {
        skip_too_large(shown, run);
    }
    !too_large
}

/// Record in `run` the skip of the document `shown` that the read refused with `e`.
fn skip_read_failure(e: &slopvac_fs::Error, shown: &str, run: &mut Run) {
    skip_unread(is_too_large(e), shown, run);
}

fn is_too_large(e: &slopvac_fs::Error) -> bool {
    e.input_kind() == Some(slopvac_fs::InputKind::TooLarge)
}

/// Record in `run` the skip of the document `shown` that a read refused, because the document
/// is over the size cap or for another reason.
fn skip_unread(too_large: bool, shown: &str, run: &mut Run) {
    if too_large {
        skip_too_large(shown, run);
    } else {
        run.skip_unreadable(
            shown,
            IoMessage::StdinNotReadable {
                shown: shown.to_owned(),
            }
            .text(),
        );
    }
}

fn skip_too_large(shown: &str, run: &mut Run) {
    // The sentence is the one of standard input, which has the same wording.
    run.skip(
        slopvac_config::Code::DocumentTooLarge.as_str(),
        shown,
        IoMessage::StdinDocumentTooLarge {
            shown: shown.to_owned(),
        }
        .text(),
    );
}

fn read_regular(path: &Path) -> slopvac_fs::Result<Vec<u8>> {
    #[cfg(test)]
    document_reads::count();
    slopvac_fs::read_capped_regular(
        path,
        slopvac_fs::MAX_DOCUMENT_BYTES,
        slopvac_fs::ReadOptions::new(),
    )
}

/// A binary container's bytes or extraction while one step uses it. The step drops it when
/// it is done, which frees that container's memory before the next container's step begins.
struct Held<T: 'static>(T);

impl<T: 'static> Held<T> {
    fn new(value: T) -> Self {
        #[cfg(test)]
        live_held::acquire::<T>();
        Self(value)
    }
}

#[cfg(test)]
impl<T: 'static> Drop for Held<T> {
    fn drop(&mut self) {
        live_held::release::<T>();
    }
}

/// A test counter, per held type, of the values alive at once on this thread.
#[cfg(test)]
mod live_held {
    use std::any::TypeId;
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        /// The live and the peak count of each type.
        static COUNTS: RefCell<HashMap<TypeId, (usize, usize)>> = RefCell::new(HashMap::new());
    }

    pub(super) fn acquire<T: 'static>() {
        COUNTS.with_borrow_mut(|counts| {
            let (live, peak) = counts.entry(TypeId::of::<T>()).or_default();
            *live += 1;
            *peak = (*peak).max(*live);
        });
    }

    pub(super) fn release<T: 'static>() {
        COUNTS.with_borrow_mut(|counts| {
            if let Some((live, _)) = counts.get_mut(&TypeId::of::<T>()) {
                *live -= 1;
            }
        });
    }

    /// The most values of `T` alive at once since the last call.
    pub(super) fn take_peak<T: 'static>() -> usize {
        COUNTS.with_borrow_mut(|counts| {
            let (live, peak) = counts.entry(TypeId::of::<T>()).or_default();
            std::mem::replace(peak, *live)
        })
    }
}

/// The config of an input and its path relative to the config root, when a config applies.
type ItemConfig = Option<(Arc<LoadedConfig>, PathBuf)>;

/// What collection reads each discovered file with.
struct Collector<'a> {
    request: &'a LintRequest,
    configs: &'a Configs<'a>,
    sets: &'a PluginSets,
    shower: redact::PathShower,
}

/// Collect the items of every target, in target order, each file once.
fn collect_targets(
    request: &LintRequest,
    targets: &[Result<TargetFiles, DiscoverError>],
    configs: &Configs<'_>,
    sets: &PluginSets,
    run: &mut Run,
    items: &mut Vec<Item>,
) {
    let collector = Collector {
        request,
        configs,
        sets,
        shower: redact::PathShower::new(&request.root),
    };
    let mut merged = merge_listings(targets);
    let mut excluded_by = HashMap::new();
    let mut noticed = HashSet::new();
    let mut listing = Listing {
        merged: &mut merged,
        excluded_by: &mut excluded_by,
        noticed: &mut noticed,
    };
    for (target, found) in request.targets.iter().zip(targets) {
        collector.collect_target(target, found, &mut listing, run, items);
    }
}

/// The files of every target that collection has not read yet, the `exclude` pattern of
/// each file it read (`None` for a file that no pattern covers), and each directory, by its
/// resolution, that has its notice.
struct Listing<'a> {
    merged: &'a mut HashMap<PathBuf, DiscoveredFile>,
    excluded_by: &'a mut HashMap<PathBuf, Option<String>>,
    noticed: &'a mut HashSet<PathBuf>,
}

/// What `exclude` did to the files of a named directory: the distinct patterns that decided
/// some, each the last match for a file, and whether any file was not excluded.
#[derive(Default)]
struct DirectoryExcludes {
    patterns: Vec<String>,
    files: usize,
    kept: bool,
}

impl DirectoryExcludes {
    /// Count a file of the directory, excluded by `pattern` or, with `None`, not excluded.
    fn note(&mut self, pattern: Option<&String>) {
        self.files += 1;
        match pattern {
            Some(pattern) if !self.patterns.contains(pattern) => {
                self.patterns.push(pattern.clone());
            }
            Some(_) => {}
            None => self.kept = true,
        }
    }

    /// The patterns that decide every file of the directory between them, or `None` when the
    /// directory has no file or a file that no pattern covers.
    fn covering(self) -> Option<Vec<String>> {
        (self.files > 0 && !self.kept).then_some(self.patterns)
    }
}

/// Every listing of one file merged, before any file is read, so the kind and the name that
/// format detection reads do not depend on which target listed the file first.
fn merge_listings(
    targets: &[Result<TargetFiles, DiscoverError>],
) -> HashMap<PathBuf, DiscoveredFile> {
    let mut merged: HashMap<PathBuf, DiscoveredFile> = HashMap::new();
    for (file, resolved) in targets.iter().flatten().flat_map(|found| &found.files) {
        match merged.entry(resolved.path.clone()) {
            hash_map::Entry::Occupied(mut at) => at.get_mut().merge(file.clone()),
            hash_map::Entry::Vacant(slot) => {
                slot.insert(file.clone());
            }
        }
    }
    merged
}

impl Collector<'_> {
    /// Collect the items of one target: its discovery failure, its skipped files, then each
    /// file that no earlier target listed.
    fn collect_target(
        &self,
        target: &Path,
        found: &Result<TargetFiles, DiscoverError>,
        listing: &mut Listing<'_>,
        run: &mut Run,
        items: &mut Vec<Item>,
    ) {
        let root = &self.request.root;
        let found = match found {
            Ok(found) => found,
            Err(err) => {
                let shown_target = redact::shown_path(target, root);
                run.skip_unreadable(&shown_target, discover_message(err, root));
                return;
            }
        };
        #[cfg(test)]
        after_discovery::run();
        for (skipped, _) in &found.skipped {
            let shown = redact::shown_path(&skipped.path, root);
            run.skip_unsupported(&shown, &skipped.reason);
        }
        let mut directory = DirectoryExcludes::default();
        for (_, resolved) in &found.files {
            // The first listing of a file reads the merged one; a later listing finds it taken,
            // with the pattern that excluded it.
            if let Some(file) = listing.merged.remove(&resolved.path) {
                let mut pattern = None;
                if let Some(item) = self.item_of_file(&file, resolved, &mut pattern, run) {
                    items.push(item);
                }
                listing.excluded_by.insert(resolved.path.clone(), pattern);
            }
            directory.note(
                listing
                    .excluded_by
                    .get(&resolved.path)
                    .and_then(Option::as_ref),
            );
        }
        // A named directory whose files `exclude` all covers says why it checked none, once
        // however many operands name it.
        if let Some((walked, resolved)) = &found.directory
            && let Some(patterns) = directory.covering()
            && listing.noticed.insert(resolved.path.clone())
        {
            run.excluded_directory((&redact::shown_path(walked, root), walked), patterns);
        }
    }

    /// The item of `file`, or `None` when its config fails, a config excludes it, the diff
    /// scope leaves it out, or it cannot be read. `excluded_by` gets the `exclude` pattern
    /// that covers the file.
    fn item_of_file(
        &self,
        file: &DiscoveredFile,
        resolved: &Resolved,
        excluded_by: &mut Option<String>,
        run: &mut Run,
    ) -> Option<Item> {
        let canonical = resolved.path.clone();
        let shown = self.shower.shown(&file.path, resolved.canonical.as_deref());
        let config =
            config_or_skip(self.configs, self.request, &canonical, file, &shown, run).ok()?;
        // Exclusions apply first, whether the config was found or named with `--config`,
        // so an excluded file is never read, parsed or reported.
        *excluded_by = excluded(
            config.as_ref(),
            &self.request.root,
            &canonical,
            file,
            &shown,
            run,
        );
        if excluded_by.is_some() {
            return None;
        }
        if !crate::diff_scope::in_scope(self.request, &canonical) {
            return None;
        }
        // An input whose config's catalogue did not build, or that the catalogue rejected,
        // is not read: the failure is reported once for the config, and the inputs of other
        // configs go on.
        let loaded = config.as_ref().map(|(c, _)| c.as_ref());
        if loaded.is_some_and(|c| run.rejected_configs.contains(&config_file(c))) {
            return None;
        }
        let rules = match self.sets.of(loaded) {
            Ok((_, rules)) => rules,
            Err(err) => {
                run.catalogue_failed(&err, loaded, &self.request.root);
                return None;
            }
        };
        if file.kind == FileKind::Binary {
            return binary_item(file, shown, config, canonical, run);
        }
        text_item(rules, file, shown, config, canonical, run)
    }
}

/// The `exclude` pattern of the config of `file` that excludes it, if any. A named file that
/// `exclude` covers is recorded by [`Run::named_excluded`]. A walked one is dropped silently.
fn excluded(
    config: Option<&(Arc<LoadedConfig>, PathBuf)>,
    root: &Path,
    canonical: &Path,
    file: &DiscoveredFile,
    shown: &str,
    run: &mut Run,
) -> Option<String> {
    let pattern = excluded_pattern(config, root, canonical)?;
    if file.named {
        run.named_excluded(
            (shown, Some(canonical)),
            file.kind == FileKind::Extracted,
            pattern.clone(),
        );
    }
    Some(pattern)
}

/// The `exclude` pattern that covers a file, from its config or, with none, from the built-in
/// list ([`LoadedConfig::default_excluded_by`]).
fn excluded_pattern(
    config: Option<&(Arc<LoadedConfig>, PathBuf)>,
    root: &Path,
    file: &Path,
) -> Option<String> {
    if let Some((loaded, rel)) = config {
        return loaded.excluded_by(rel);
    }
    LoadedConfig::default_excluded_by(root, &root.join(file))
}

/// The item of the binary container `file`, without its bytes. The probe and the lint each
/// read the file again when they need it. This check records a read failure here, in
/// discovery order.
fn binary_item(
    file: &DiscoveredFile,
    shown: String,
    config: ItemConfig,
    canonical: PathBuf,
    run: &mut Run,
) -> Option<Item> {
    if !check_document(&canonical, &shown, run) {
        return None;
    }
    Some(Item {
        shown,
        text: String::new(),
        // Unused: `Engine::lint_binary` detects the format from the name and bytes.
        kind: Kind::Markdown,
        config,
        dir: canonical.parent().map(Path::to_path_buf),
        path: Some(canonical),
        operand: Some(file.path.clone()),
        container: Some(Container {
            name: file_name(&file.path),
            named: file.named,
            slot: Slot {
                notices: run.notices.len(),
                incomplete: run.incomplete.len(),
            },
        }),
        extracted: None,
        unrouted: false,
    })
}

/// The item of the text file `file`, read as UTF-8. A file of a mapped suffix takes its
/// extractor route, and one that no route claims is dropped before its bytes are read.
fn text_item(
    rules: &Catalog,
    file: &DiscoveredFile,
    shown: String,
    config: ItemConfig,
    canonical: PathBuf,
    run: &mut Run,
) -> Option<Item> {
    let extracted = match file.kind {
        FileKind::Extracted if run.hooks == Hooks::Declare => {
            return unrouted_item(file, shown, config, canonical, run);
        }
        FileKind::Extracted => Some(rules.extractor_for(&file_name(&file.path))?.clone()),
        _ => None,
    };
    let kind = match kind_of_path(&file.kind, &file.path) {
        Ok(kind) => kind,
        Err(why) => {
            run.skip_unsupported(&shown, why);
            return None;
        }
    };
    let bytes = read_document(&canonical, &shown, run)?;
    let Ok(text) = String::from_utf8(bytes) else {
        run.skip_not_utf8(&shown);
        return None;
    };
    Some(Item {
        shown,
        text,
        kind,
        config,
        dir: canonical.parent().map(Path::to_path_buf),
        path: Some(canonical),
        operand: Some(file.path.clone()),
        container: None,
        extracted,
        unrouted: false,
    })
}

/// The item of a mapped-suffix file in a [`Hooks::Declare`] run: checked as `lint` checks a
/// document before it reads one, and not read.
fn unrouted_item(
    file: &DiscoveredFile,
    shown: String,
    config: ItemConfig,
    canonical: PathBuf,
    run: &mut Run,
) -> Option<Item> {
    if !check_document(&canonical, &shown, run) {
        return None;
    }
    Some(Item {
        shown,
        text: String::new(),
        // Unused: the file is not read.
        kind: Kind::Markdown,
        config,
        dir: canonical.parent().map(Path::to_path_buf),
        path: Some(canonical),
        operand: Some(file.path.clone()),
        container: None,
        extracted: None,
        unrouted: true,
    })
}

/// The file a document resolves to. The shown path, the config and the read all take it
/// from one canonicalization, so a link that changes during the run cannot make them name
/// different files.
struct Resolved {
    /// The canonical path, when canonicalization succeeds.
    canonical: Option<PathBuf>,
    /// The canonical path, or else the path as found.
    path: PathBuf,
}

/// Resolve `path`. Each discovered file resolves once, and validation and lint share it.
fn resolve(path: &Path) -> Resolved {
    resolve_with(path, |p| std::fs::canonicalize(p))
}

/// Resolve `path` with `canonicalize`, which a test can replace.
fn resolve_with(
    path: &Path,
    mut canonicalize: impl FnMut(&Path) -> std::io::Result<PathBuf>,
) -> Resolved {
    let canonical = canonicalize(path).ok();
    let path = canonical.clone().unwrap_or_else(|| path.to_path_buf());
    Resolved { canonical, path }
}

/// The directory whose nearest config governs `file`.
fn config_dir(root: &Path, file: &Path) -> PathBuf {
    let absolute = root.join(file);
    match absolute.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// The config of `path`, the canonical path of `file`, or `Err` when its config does not load:
/// that failure stops the documents under the config, not the run. The enclosing configs'
/// `exclude` still drops them first, as it drops them when the config loads: a dropped file
/// reports no failure, and a named one gets the notice of [`Run::named_excluded`].
fn config_or_skip(
    configs: &Configs<'_>,
    request: &LintRequest,
    path: &Path,
    file: &DiscoveredFile,
    shown: &str,
    run: &mut Run,
) -> Result<Option<(Arc<LoadedConfig>, PathBuf)>, ()> {
    match config_for_file(configs, &request.root, path) {
        Ok(config) => Ok(config),
        Err(err) => {
            match excluded_by_enclosing(configs, &request.root, path) {
                Some(pattern) if file.named => {
                    run.named_excluded(
                        (shown, Some(path)),
                        file.kind == FileKind::Extracted,
                        pattern,
                    );
                }
                // A file the diff scope leaves out reports no config failure either: its
                // unchanged config is no part of the changed lines.
                None if crate::diff_scope::in_scope(request, path) => {
                    run.config_failed(&err, &request.root);
                }
                _ => {}
            }
            Err(())
        }
    }
}

/// The config that applies to `file` and its path relative to the config root, or `Err` when
/// the config does not load. A file outside that root comes back absolute, so the config's
/// root-relative matching rejects it. The path is for matching only; reports show the separate
/// `shown` path.
fn config_for_file(
    configs: &Configs<'_>,
    root: &Path,
    file: &Path,
) -> Result<Option<(Arc<LoadedConfig>, PathBuf)>, ConfigError> {
    let absolute = if file.is_absolute() {
        file.to_path_buf()
    } else {
        root.join(file)
    };
    let dir = config_dir(root, file);
    let found = configs.of(&dir)?;
    Ok(found.map(|config| {
        let rel = absolute
            .strip_prefix(&config.root)
            .map_or_else(|_| absolute.clone(), Path::to_path_buf);
        (config, rel)
    }))
}

/// Whether the config of `file`, which loads, excludes it.
fn excluded_by_own(configs: &Configs<'_>, root: &Path, file: &Path) -> bool {
    config_for_file(configs, root, file)
        .is_ok_and(|config| excluded_pattern(config.as_ref(), root, file).is_some())
}

/// The `exclude` pattern of a config that encloses the nearest config of `file` and covers
/// `file`, or `None` when none does. It is the fallback for a nearest config that fails to
/// load: that config's own `exclude` is unknown, so only the enclosing ones can drop the file.
/// The lookup stops at the ceiling of the walk (config.md, section 2, rule 3): a failed config
/// at a repository root or at the home directory has no enclosing config, so its failure is
/// reported.
fn excluded_by_enclosing(configs: &Configs<'_>, root: &Path, file: &Path) -> Option<String> {
    let absolute = if file.is_absolute() {
        file.to_path_buf()
    } else {
        root.join(file)
    };
    // A 2.x config met on the way is the nearest one: the refusal names its file.
    let nearest = match configs.discovery.nearest_path(&config_dir(root, file)) {
        Ok(Some(nearest)) => nearest,
        Err(err) => err.source_file()?.to_path_buf(),
        Ok(None) => return None,
    };
    configs.enclosing_excluded_by(&nearest, &absolute)
}

/// One problem in a document's `slopvac:` block, worded without the document's values.
pub(crate) struct BlockError {
    /// The diagnostic's stable code.
    pub(crate) code: &'static str,
    /// `<shown>:<line>:<column>: <key pointer>`, as the document gave the names.
    pub(crate) raw: String,
    /// The same with the file name and the key names escaped for a terminal.
    pub(crate) escaped: String,
}

/// Key paths of the `slopvac:` block that the schema itself names. A key under a map
/// (`rules`, `categories`), an unknown key and an array index come from the document, so a
/// path is shown only up to the last prefix listed here.
const SCHEMA_PATHS: &[&[&str]] = &[
    &["slopvac"],
    &["slopvac", "v"],
    &["slopvac", "genre"],
    &["slopvac", "profile"],
    &["slopvac", "profile", "name"],
    &["slopvac", "profile", "severity_shift"],
    &["slopvac", "locale"],
    &["slopvac", "thresholds"],
    &["slopvac", "thresholds", "max_total_per_100_words"],
    &["slopvac", "thresholds", "max_errors"],
    &["slopvac", "thresholds", "max_warnings"],
    &["slopvac", "thresholds", "min_score"],
    &["slopvac", "thresholds", "max_unicode_dashes"],
    &["slopvac", "categories"],
    &["slopvac", "rules"],
    &["slopvac", "rule_thresholds"],
    &["slopvac", "terms"],
    &["slopvac", "terms", "allow"],
];

/// The JSON pointer of `path` cut at the first segment the schema does not own, `/` when no
/// segment is owned.
fn schema_pointer(path: &[String]) -> String {
    let owned = (1..=path.len())
        .take_while(|&n| {
            SCHEMA_PATHS.iter().any(|known| {
                // A directive names the same fields as the block, under its own root.
                let root = if path[0] == "directive" {
                    "directive"
                } else {
                    known[0]
                };
                std::iter::once(root)
                    .chain(known[1..].iter().copied())
                    .eq(path[..n].iter().map(String::as_str))
            })
        })
        .count();
    if owned == 0 {
        return "/".to_owned();
    }
    path[..owned].iter().fold(String::new(), |mut acc, seg| {
        acc.push('/');
        acc.push_str(seg);
        acc
    })
}

/// The problems that `read` found in the block of the document `text`, shown as `shown`. Only
/// the code, the position and the key path are reported: a diagnostic's own message quotes
/// the offending value, and front matter values stay out of error output (policies 1.7).
pub(crate) fn block_errors(shown: &str, text: &str, blocks: &DocumentBlocks) -> Vec<BlockError> {
    let lines = slopvac_config::tree::LineIndex::new(text);
    [&blocks.front_matter, &blocks.directives]
        .into_iter()
        .flat_map(|read| &read.diagnostics)
        .map(|d| {
            let (line, column) = d.location_in(&lines);
            let pointer = schema_pointer(&d.path);
            // The limit refusal says only how many entries fit, so its message is safe to
            // show. Every other message may quote a value of the document.
            let limit = slopvac_config::directives::is_over_cap(d).then_some(&d.message);
            BlockError {
                code: d.code.as_str(),
                raw: block_message(shown, line, column, &pointer, limit.map(String::as_str)),
                escaped: block_message(
                    &slopvac_sanitize::line(shown),
                    line,
                    column,
                    &slopvac_sanitize::line(&pointer),
                    limit.map(|m| slopvac_sanitize::line(m)).as_deref(),
                ),
            }
        })
        .collect()
}

/// The text of one problem in a `slopvac:` block. `limit` is the message of a cap refusal.
fn block_message(
    shown: &str,
    line: usize,
    column: usize,
    pointer: &str,
    limit: Option<&str>,
) -> String {
    let (shown, pointer) = (shown.to_owned(), pointer.to_owned());
    match limit {
        Some(limit) => slopvac_messages::render(&EngineMessage::BlockErrorLimit {
            shown,
            line,
            column,
            pointer,
            limit: limit.to_owned(),
        }),
        None => slopvac_messages::render(&EngineMessage::BlockError {
            shown,
            line,
            column,
            pointer,
        }),
    }
}

/// The `slopvac:` block and the inline directives of the item, read under the project's front
/// matter policy. A top-level `genre` key is ordinary data and never counts.
fn read_block(item: &Item) -> DocumentBlocks {
    // The text of a file read through an extractor is no Markdown: its front matter is the
    // format's own business.
    if item.extracted.is_some() {
        return DocumentBlocks::default();
    }
    let config = item.config.as_ref().map(|(config, _)| &**config);
    read_block_under(&item.text, &item.shown, item.kind, config)
}

/// Read the `slopvac:` block and the inline directives of `text`, a document of the engine
/// kind `kind`, under the policy of `config`, or the core defaults when `config` is `None`.
pub(crate) fn read_block_under(
    text: &str,
    shown: &str,
    kind: Kind,
    config: Option<&LoadedConfig>,
) -> DocumentBlocks {
    DocumentBlocks::read(text, shown, kind, config)
}

/// The genre that a document sets, when the policy allows it and the block is valid.
pub(crate) fn declared_genre(blocks: &DocumentBlocks) -> Option<String> {
    blocks.declared_genre()
}

/// A config-relative path as the forward-slash text that `files` patterns match against.
pub(crate) fn rel_text(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Settings and term inputs, and the indexes of the items that share them.
/// The settings groups of a run, by settings key and then by the index of their catalogue in
/// the run's [`PluginSets`]: a run with one catalogue walks the groups in settings-key order.
type Groups = BTreeMap<(String, usize), (slopvac_engine::Settings, TermInputs, Vec<usize>)>;

/// The engine settings of the file at `rel`, relative to the root of `config`, and the
/// resolved config they came from. `slopvac lint` and the before and after sides of
/// `slopvac migrate` share it.
///
/// # Errors
/// As [`lint_settings::build`].
pub(crate) fn file_settings(
    rules: &Catalog,
    config: &LoadedConfig,
    rel: &Path,
    overrides: &Overrides,
    layers: &DocumentLayers,
) -> Result<(slopvac_engine::Settings, slopvac_config::Resolved), CliError> {
    let resolved = lint_settings::resolve(config, rel, layers, rules.presets());
    settings_of(rules, config, resolved, overrides, layers)
}

/// [`file_settings`] from the config that `config` and `layers` already resolved to.
fn settings_of(
    rules: &Catalog,
    config: &LoadedConfig,
    resolved: slopvac_config::Resolved,
    overrides: &Overrides,
    layers: &DocumentLayers,
) -> Result<(slopvac_engine::Settings, slopvac_config::Resolved), CliError> {
    let files = lint_settings::config_files(config);
    let (mut settings, _) = lint_settings::build_with_origins(
        rules,
        &resolved,
        layers.detected_genre(),
        lint_settings::config_sources(&files),
        overrides,
    )?;
    settings.genre_assignments = Some(lint_settings::genre_assignments(config));
    Ok((settings, resolved))
}

/// The settings of the probe engine for the documents of `config`, from the config that `rel`
/// resolves to without document layers. The genre that a layer names for `rel` is left out,
/// so a file whose genre is refused does not take the probe from the files beside it.
///
/// # Errors
/// As [`lint_settings::build`].
pub(crate) fn probe_settings(
    rules: &Catalog,
    config: &LoadedConfig,
    rel: &Path,
    overrides: &Overrides,
) -> Result<slopvac_engine::Settings, CliError> {
    let resolved = lint_settings::resolve(config, rel, &DocumentLayers::default(), rules.presets());
    let files = lint_settings::config_files(config);
    let mut settings = lint_settings::build_probe(
        rules,
        &resolved,
        lint_settings::config_sources(&files),
        overrides,
    )?;
    settings.genre_assignments = Some(lint_settings::genre_assignments(config));
    Ok(settings)
}

/// The engine input of `item`, as the lint of the item builds it.
fn input_of<'a>(item: &'a Item, rel: Option<&'a str>, declared: Option<&'a str>) -> Input<'a> {
    let mut input = Input::new(&item.shown, &item.text).with_kind(item.kind);
    if let Some(rel) = rel {
        input = input.with_relative_path(rel);
    }
    if let Some(genre) = declared {
        input = input.with_declared_genre(genre);
    }
    input
}

/// What a probe extracts from a binary container, or the error of that probe.
type Extraction = Result<BinaryRead, EngineError>;

/// What the probe of a binary container's config gave for it.
enum Probed {
    /// The probe at this index of [`Reads::probes`] read the container and chose its genre.
    /// The lint asks that probe to read the container again.
    Read(usize, Fingerprint),
    /// The probe failed with this error. The lint reports it without extracting again.
    Failed(EngineError, Fingerprint),
    /// The probe's read ended the container without segments, as a failure of its extractor
    /// does. The lint reports this read without extracting again, so a later request cannot
    /// replace the failure.
    Ended(Box<Extraction>, Fingerprint),
    /// The probe could not read the file, which the run skips without linting it. The flag
    /// says whether the file is over the size cap.
    Unreadable { too_large: bool },
}

/// What reading one item gives: its read, and the genre the engine chooses for it. Both are
/// `None` for a document that cannot be read. A binary container has what its probe gave
/// instead of a text read.
#[derive(Default)]
struct ItemRead {
    preparsed: Option<Preparsed>,
    binary: Option<Probed>,
    detected: Option<slopvac_model::GenreResult>,
}

/// What reading the items of one set once gives, for each of them by its index. An item
/// outside the set has no slot, so a set holds only what its own inputs need. The probe keeps
/// no extraction: each one would hold up to the extractor's output cap until the lint of its
/// group.
struct Reads {
    of: BTreeMap<usize, ItemRead>,
    /// The probe engine of each config that has a binary container.
    probes: Vec<Engine>,
}

impl Reads {
    /// Whether the probe could not read item `i`.
    fn unreadable(&self, i: usize) -> bool {
        matches!(self.binary(i), Some(Probed::Unreadable { .. }))
    }

    /// What the probe gave for the binary container `i`.
    fn binary(&self, i: usize) -> Option<&Probed> {
        self.of.get(&i).and_then(|read| read.binary.as_ref())
    }

    /// The text read of item `i`.
    fn preparsed(&self, i: usize) -> Option<&Preparsed> {
        self.of.get(&i).and_then(|read| read.preparsed.as_ref())
    }

    /// Take the genre that the engine chose for item `i`.
    fn take_detected(&mut self, i: usize) -> Option<slopvac_model::GenreResult> {
        self.of.get_mut(&i).and_then(|read| read.detected.take())
    }

    /// The slot of item `i`, a member of the set.
    fn at(&mut self, i: usize) -> &mut ItemRead {
        self.of.entry(i).or_default()
    }

    /// Record the skip of each container that the probe could not read, at the place where
    /// discovery reached it, so that the notices keep discovery order.
    fn skip_unreadable(&self, items: &[Item], run: &mut Run) {
        let mut added = Vec::new();
        // From the last item back, so that each insertion leaves the earlier places valid.
        for (&i, read) in self.of.iter().rev() {
            let item = &items[i];
            let (Some(Probed::Unreadable { too_large }), Some(container)) =
                (&read.binary, &item.container)
            else {
                continue;
            };
            let mut skipped = Run::default();
            skip_unread(*too_large, &item.shown, &mut skipped);
            let Slot {
                notices,
                incomplete,
            } = container.slot;
            // A splice of an earlier set at or before this slot moved it.
            let (notice_at, incomplete_at) = run.spliced.iter().fold(
                (notices, incomplete),
                |(n, i), &(slot, count, islot, icount)| {
                    (
                        n + if slot <= notices { count } else { 0 },
                        i + if islot <= incomplete { icount } else { 0 },
                    )
                },
            );
            added.push((
                notices,
                skipped.notices.len(),
                incomplete,
                skipped.incomplete.len(),
            ));
            run.notices.splice(notice_at..notice_at, skipped.notices);
            run.incomplete
                .splice(incomplete_at..incomplete_at, skipped.incomplete);
        }
        run.spliced.extend(added);
    }
}

/// Read each item, and ask the engine of its config for the genre of each.
///
/// The settings of an item follow its genre, and the engine needs the settings, so a probe
/// engine per config reads and detects first. It is built from the settings of the config
/// before any genre layer, which decide neither the genres nor the parse. The run parses each
/// text document once, here, and the engines of the groups take these reads. The lint reads
/// each binary container from disk again and asks its probe to extract it again.
///
/// `roots` are the project roots of the run, which [`project_roots`] enumerates once for
/// every set.
fn preparse(
    (request, roots): (&LintRequest, &[PathBuf]),
    items: &[Item],
    part: Option<&[usize]>,
    sets: &PluginSets,
) -> Reads {
    #[cfg(test)]
    around_probe::run(around_probe::Point::Before);
    let none = LoadedConfig::without_files(request.root.clone());
    let mut reads = Reads {
        of: BTreeMap::new(),
        probes: Vec::new(),
    };
    let overrides = sets.overrides(&request.overrides);
    let mut by_config: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
    for &index in members(part, items.len()).iter() {
        reads.at(index);
        let item = &items[index];
        let key = item.config.as_ref().map(|(c, _)| Arc::as_ptr(c) as usize);
        by_config.entry(key).or_default().push(index);
    }
    for indexes in by_config.into_values() {
        let first = &items[indexes[0]];
        let Ok((_, rules)) = sets.of(first.config.as_ref().map(|(c, _)| c.as_ref())) else {
            continue;
        };
        let (config, rel) = match &first.config {
            Some((config, rel)) => (config.as_ref(), rel.clone()),
            None => (&none, PathBuf::from(&first.shown)),
        };
        // The probe shares the catalogue of its config, as the engines of the groups do.
        let probe = probe_settings(rules, config, &rel, &overrides)
            .ok()
            .and_then(|settings| {
                crate::rule_catalog::engine(rules.context(), rules.shared_sets(), settings)
                    .ok()
                    .map(|engine| engine.with_project_roots(roots.to_vec()))
            });
        let Some(probe) = probe else {
            continue;
        };
        // A binary container has no text to read: the probe extracts its segments and
        // chooses its genre from them, and the lint of its group asks the probe again.
        let (containers, indexes): (Vec<usize>, Vec<usize>) = indexes
            .into_iter()
            .partition(|&i| items[i].container.is_some());
        read_containers(&probe, items, &containers, request.binary_clock, &mut reads);
        // A file read through an extractor is not parsed as a whole: its segments are.
        let indexes: Vec<usize> = indexes
            .into_iter()
            .filter(|&i| items[i].extracted.is_none())
            .collect();
        let relatives: Vec<Option<String>> = indexes
            .iter()
            .map(|&i| items[i].config.as_ref().map(|(_, rel)| rel_text(rel)))
            .collect();
        let declared: Vec<Option<String>> = indexes
            .iter()
            .map(|&i| {
                let blocks = read_block(&items[i]);
                // A block that the run refuses declares no genre.
                lint_settings::validate_front_matter(&blocks, rules, &request.root)
                    .ok()
                    .and_then(|_| declared_genre(&blocks))
            })
            .collect();
        let inputs: Vec<Input<'_>> = indexes
            .iter()
            .zip(relatives.iter().zip(&declared))
            .map(|(&i, (rel, genre))| input_of(&items[i], rel.as_deref(), genre.as_deref()))
            .collect();
        for ((&i, input), read) in indexes.iter().zip(&inputs).zip(probe.preparse_all(&inputs)) {
            if let Ok(pre) = read {
                let read = reads.at(i);
                read.detected = probe.detect_genre(input, &pre).ok().flatten();
                read.preparsed = Some(pre);
            }
        }
        if !containers.is_empty() {
            reads.probes.push(probe);
        }
    }
    #[cfg(test)]
    probe_tally::slots(reads.of.len());
    #[cfg(test)]
    around_probe::run(around_probe::Point::After);
    reads
}

/// Extract the segments of each binary container of `containers` with `probe`, and ask it for
/// the genre of the container. A format no extractor reads gets a genre too, that of a
/// container without segments. When the probe fails to choose a genre, the container keeps
/// that error, and its lint reports it without reading the container again. The loop drops
/// each extraction and file before it reads the next container. `clock`, when given, replaces
/// the system clock of each extraction deadline.
fn read_containers(
    probe: &Engine,
    items: &[Item],
    containers: &[usize],
    clock: Option<&'static dyn slopvac_extract::Clock>,
    reads: &mut Reads,
) {
    let index = reads.probes.len();
    for &i in containers {
        let item = &items[i];
        let Some(container) = &item.container else {
            continue;
        };
        let Some(path) = item.path.as_deref() else {
            continue;
        };
        let held = match read_regular(path) {
            Ok(bytes) => Held::new(bytes),
            Err(e) => {
                reads.at(i).binary = Some(Probed::Unreadable {
                    too_large: is_too_large(&e),
                });
                continue;
            }
        };
        let fingerprint = Fingerprint::of(&held.0);
        reads.at(i).binary = Some(Probed::Read(index, fingerprint));
        let rel = item.config.as_ref().map(|(_, rel)| rel_text(rel));
        let input = binary_input(item, container, &held.0, rel.as_deref(), clock);
        let extraction = probe.read_binary(&input);
        if let Ok(read) = &extraction {
            reads.at(i).detected = probe.detect_binary_genre(&input, read).ok();
        }
        // A read without segments holds no extraction, so the probe keeps it for the lint.
        if extraction.as_ref().is_ok_and(BinaryRead::ended) {
            reads.at(i).binary = Some(Probed::Ended(Box::new(extraction), fingerprint));
            continue;
        }
        let extraction = Held::new(extraction);
        if let Err(err) = &extraction.0 {
            reads.at(i).binary = Some(Probed::Failed(err.clone(), fingerprint));
        }
    }
}

/// The engine input of the binary container `item`, whose file is `container`. `clock`,
/// when given, replaces the system clock of its extraction deadline.
fn binary_input<'a>(
    item: &'a Item,
    container: &'a Container,
    bytes: &'a [u8],
    rel: Option<&'a str>,
    clock: Option<&'static dyn slopvac_extract::Clock>,
) -> BinaryInput<'a> {
    let mut input = BinaryInput::new(&item.shown, bytes).with_name(&container.name);
    if let Some(rel) = rel {
        input = input.with_relative_path(rel);
    }
    if let Some(clock) = clock {
        input = input.with_clock(clock);
    }
    input
}

/// Group the items by their settings: one engine per distinct settings. The probe reads each
/// item to choose the genre its settings follow, and the reads come back for the engines.
fn group_by_settings(
    (request, roots): (&LintRequest, &[PathBuf]),
    items: &[Item],
    part: Option<&[usize]>,
    sets: &PluginSets,
    run: &mut Run,
) -> Result<(Groups, Reads), CliError> {
    let mut groups = Groups::new();
    let none = LoadedConfig::without_files(request.root.clone());
    let mut reads = preparse((request, roots), items, part, sets);
    reads.skip_unreadable(items, run);
    let overrides = sets.overrides(&request.overrides);
    for &index in members(part, items.len()).iter() {
        let item = &items[index];
        if reads.unreadable(index) {
            continue;
        }
        let Ok((catalog, rules)) = sets.of(item.config.as_ref().map(|(c, _)| c.as_ref())) else {
            continue;
        };
        let (config, rel) = match &item.config {
            Some((config, rel)) => (config.as_ref(), rel.clone()),
            None => (&none, PathBuf::from(&item.shown)),
        };
        let blocks = read_block(item);
        match lint_settings::validate_front_matter(&blocks, rules, &request.root) {
            Ok(notices) => run.notices.extend(notices),
            Err(err) => {
                // The other block errors are still reported, as the genre refusal does.
                run.front_matter_errors(item, &blocks);
                run.refuse(&item.shown, err);
                continue;
            }
        }
        let layers =
            DocumentLayers::from_blocks(&blocks).with_detected_genre(reads.take_detected(index));
        let resolved = lint_settings::resolve(config, &rel, &layers, rules.presets());
        // A document whose genre no registry holds is not linted, and the run goes on. Its
        // other block errors are still reported, as a linted document's are.
        if let Err(err) = lint_settings::check_genre(&resolved, rules) {
            run.front_matter_errors(item, &blocks);
            run.refuse(&item.shown, err);
            continue;
        }
        let (settings, terms, key) =
            settings_for_resolved(rules, config, resolved, &overrides, &layers)?;
        groups
            .entry((key, catalog))
            .or_insert_with(|| (settings, terms, Vec::new()))
            .2
            .push(index);
    }
    Ok((groups, reads))
}

/// The engine settings and term inputs for the file at `rel` under `config`,
/// and the key that two files share exactly when one engine serves both. `slopvac lint` and
/// the language server both resolve a file's settings here.
pub(crate) fn settings_for(
    rules: &Catalog,
    config: &LoadedConfig,
    rel: &Path,
    cli: &Overrides,
    layers: &DocumentLayers,
) -> Result<(slopvac_engine::Settings, TermInputs, String), CliError> {
    let resolved = lint_settings::resolve(config, rel, layers, rules.presets());
    settings_for_resolved(rules, config, resolved, cli, layers)
}

/// [`settings_for`] from the config that `config` and `layers` already resolved to.
fn settings_for_resolved(
    rules: &Catalog,
    config: &LoadedConfig,
    resolved: slopvac_config::Resolved,
    cli: &Overrides,
    layers: &DocumentLayers,
) -> Result<(slopvac_engine::Settings, TermInputs, String), CliError> {
    let (settings, resolved) = settings_of(rules, config, resolved, cli, layers)?;
    let terms = lint_terms::inputs(&resolved, config.project_root())
        .with_plugins(rules.plugin_terms().clone());
    let key = format!("{settings:?}{terms:?}");
    Ok((settings, terms, key))
}

/// The directories an RST interpreter is never taken from: the working directory, the
/// directory of every input and of every named directory, and the repository root of each.
/// A repository outside the working directory is untrusted code, and a `python` it ships on
/// `PATH` must not run.
fn project_roots(request: &LintRequest, items: &[Item]) -> Vec<PathBuf> {
    #[cfg(test)]
    probe_tally::roots();
    let mut starts: Vec<PathBuf> = items.iter().filter_map(|i| i.dir.clone()).collect();
    for target in &request.targets {
        let absolute = request.root.join(target);
        if let Ok(dir) = std::fs::canonicalize(&absolute)
            && dir.is_dir()
        {
            starts.push(dir);
        }
    }
    rst_roots(&request.root, starts)
}

/// The directories an RST interpreter is never taken from, for a run in `cwd` that reads files
/// in the directories `starts`: `cwd`, each start, and the repository root above each start,
/// sorted and without duplicates.
pub(crate) fn rst_roots(cwd: &Path, starts: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![cwd.to_path_buf()];
    for start in starts {
        if let Some(repo) = start.ancestors().find(|d| d.join(".git").exists()) {
            roots.push(repo.to_path_buf());
        }
        roots.push(start);
    }
    roots.sort();
    roots.dedup();
    roots
}

/// What a fix run needs besides the items: the engine of the group and, for each input of
/// the group, the lint context `lint_items` gives the engine.
struct FixContext<'a> {
    /// `--dry-run`: write nothing, and collect the diffs.
    dry_run: bool,
    /// The working directory, whose relative path the protected-path table falls back to for a
    /// file outside the directory of its config.
    base: &'a Path,
    /// The fixers of `[[hooks.fixers]]`, when the run has any.
    fixers: Option<&'a Fixers>,
    /// The root handle opened before the files were collected.
    root: &'a std::io::Result<Root>,
    engine: &'a Engine,
    relatives: &'a [Option<String>],
    declared: &'a [Option<String>],
    changed: &'a crate::diff_scope::ItemRanges,
}

impl FixContext<'_> {
    /// Whether fixer plugins may not edit `path`: a protected target (design section 4).
    fn withholds(&self, path: &Path) -> bool {
        let relative = path.strip_prefix(self.base).unwrap_or(path);
        self.fixers
            .is_some_and(|f| f.withholds(&relative.to_string_lossy(), &self.base.join(relative)))
    }

    /// The plugin fixes for one snapshot: none when the run has no fixer, a notice and no fix for
    /// a withheld file, else what the fixers propose. The codes of failed requests go to
    /// `failures`.
    fn plugin_fixes(
        &self,
        withheld: bool,
        shown: &str,
        input: &Input<'_>,
        doc: &Document,
        failures: &mut Vec<(&'static str, String)>,
    ) -> PluginFixes {
        match self.fixers {
            Some(fixers) if !fixers.is_empty() && withheld => PluginFixes {
                fixes: Vec::new(),
                notices: vec![slopvac_engine::fix_plugin_protected(shown)],
            },
            Some(fixers) if !fixers.is_empty() => fixers.propose(input, doc, failures),
            _ => PluginFixes::default(),
        }
    }
}

/// The entries of `values` whose flag in `keep` is set.
fn retain<T: Clone>(values: &[T], keep: &[bool]) -> Vec<T> {
    values
        .iter()
        .zip(keep)
        .filter(|(_, keep)| **keep)
        .map(|(value, _)| value.clone())
        .collect()
}

/// The reason for an I/O error: the typed causes the engine raises get their catalog text,
/// anything else the name of its kind, never the error's own text, which can hold an engine
/// literal or a path.
fn io_reason(source: &std::io::Error) -> LintFixReason {
    let cause = source.get_ref();
    if cause.is_some_and(<dyn std::error::Error + Send + Sync>::is::<AclCheckFailed>) {
        LintFixReason::AclCheck
    } else if cause.is_some_and(<dyn std::error::Error + Send + Sync>::is::<RootChanged>) {
        LintFixReason::RootChanged
    } else {
        LintFixReason::Io {
            detail: source.kind().to_string(),
        }
    }
}

/// The reason text for a fix that failed for a cause other than a refusal or a lint error.
fn fix_failure_reason(err: FixError) -> String {
    let reason = match err {
        FixError::NotUtf8(_) => LintFixReason::NotUtf8,
        FixError::Io { source, .. } => io_reason(&source),
        FixError::Engine(_) => LintFixReason::Lint,
        FixError::Parse(_) => LintFixReason::Parse,
        FixError::Rst(_) => LintFixReason::Rst,
        FixError::Edit(_) => LintFixReason::Edit,
        // `FixError` is non-exhaustive: a cause added later has no reason text of its own.
        _ => LintFixReason::Other,
    };
    slopvac_messages::render(&reason)
}

/// Write the safe replacements of each file in `indexes` and swap the text of the item for
/// the fixed text, so the report that follows describes the file as it is now.
///
/// Returns, for each index, whether the file is still to be reported: a file the engine
/// refused to write is recorded as not checked (exit 2) and left out. Standard input has no
/// file and is never written.
fn fix_group(
    context: &FixContext<'_>,
    indexes: &[usize],
    items: &mut [Item],
    run: &mut Run,
) -> Vec<bool> {
    let mut keep = Vec::with_capacity(indexes.len());
    for (position, &index) in indexes.iter().enumerate() {
        let item = &mut items[index];
        // `--fix` leaves a binary container as it is (`SkipReason::BinaryHost`).
        let (Some(path), None) = (item.path.clone(), &item.container) else {
            keep.push(true);
            continue;
        };
        // A finding in an extracted file has no fix, so the file is left as it is.
        if item.extracted.is_some() {
            run.notices
                .push(slopvac_engine::fix_extracted_unavailable(&item.shown));
            keep.push(true);
            continue;
        }
        let file_context = FileContext::new(item.kind)
            .with_shown(&item.shown)
            .with_relative_path(context.relatives[position].as_deref())
            .with_declared_genre(context.declared[position].as_deref());
        let root = match context.root {
            Ok(root) => root,
            Err(err) => {
                let shown = item.shown.clone();
                let failed = LintFixMessage::Failed {
                    shown: shown.clone(),
                    reason: slopvac_messages::render(&io_reason(err)),
                };
                run.skip(failed.code(), &shown, slopvac_messages::render(&failed));
                keep.push(false);
                continue;
            }
        };
        let withheld = context.withholds(&path);
        let mut failures: Vec<(&'static str, String)> = Vec::new();
        let shown = item.shown.clone();
        let mut ask = |input: &Input<'_>, doc: &Document| {
            context.plugin_fixes(withheld, &shown, input, doc, &mut failures)
        };
        let fixed = fix_file_with(
            context.engine,
            root,
            &path,
            &file_context,
            context.dry_run,
            context.changed.fix_lines(index),
            &mut |_| Ok(()),
            &mut ask,
        );
        for (code, hook) in failures {
            run.skip(code, &item.shown, slopvac_engine::hook_failed_text(&hook));
        }
        match fixed {
            Ok(FileFix::Done(result)) => {
                // The fix read the file again, so its text is the one to report even when
                // nothing was written. A dry run reports the file as it is.
                let result = *result;
                if context.dry_run {
                    run.diff.push_str(&result.diff);
                } else {
                    item.text = result.report.text;
                }
                // Notices of the fix run, such as a fix that a standalone HTML file does not
                // get: shown, never a failure.
                run.notices.extend(result.notices);
                keep.push(true);
            }
            Ok(FileFix::Refused(refusal)) => {
                let shown = item.shown.clone();
                let message = slopvac_messages::render(&LintFixMessage::Refused {
                    shown: shown.clone(),
                    reason: refusal.code().to_owned(),
                });
                run.skip(refusal.code(), &shown, message);
                keep.push(false);
            }
            Err(FixError::Engine(err)) => {
                run.skip_engine_error(&item.shown, &err);
                keep.push(false);
            }
            Err(err) => {
                let shown = item.shown.clone();
                let failed = LintFixMessage::Failed {
                    shown: shown.clone(),
                    reason: fix_failure_reason(err),
                };
                run.skip(failed.code(), &shown, slopvac_messages::render(&failed));
                keep.push(false);
            }
        }
    }
    keep
}

fn lint_items(
    request: &LintRequest,
    root: Option<&std::io::Result<Root>>,
    mut items: Vec<Item>,
    sets: &PluginSets,
    mut run: Run,
) -> RunOutcome {
    let changed = crate::diff_scope::ItemRanges::narrow(
        request,
        &mut items,
        |item| (item.path.as_deref(), item.shown.as_str()),
        |code, shown, message| run.skip(code, shown, message),
    );
    let mut documents: Vec<Option<Document>> = vec![None; items.len()];
    // The term spellings that exempt nothing, joined over the groups for one run notice, and
    // the slow terms patterns of every group, one warning each per run.
    let mut refused_terms = std::collections::BTreeSet::new();
    let mut slow_patterns = std::collections::BTreeMap::new();
    let roots = project_roots(request, &items);
    // The plugin sets run one after another, in the order of their first input, and the hosts
    // of a set end before the next set reads its first input (config.md, section 1.3.5).
    for (catalog, part) in set_parts(&items, sets) {
        let mut lint = SetLint {
            request,
            roots: &roots,
            root,
            changed: &changed,
            sets,
            refused: std::collections::BTreeSet::new(),
            slow: std::collections::BTreeMap::new(),
        };
        if let Err(err) = lint.run(&mut items, part.as_deref(), &mut documents, &mut run) {
            return failed(request, run, &err);
        }
        refused_terms.extend(lint.refused);
        slow_patterns.extend(lint.slow);
        // One set ends with the run, whose final drain the outcome reads.
        if part.is_some() {
            run.incomplete.extend(sets.reap(catalog));
        }
    }
    run.notices
        .extend(slopvac_engine::Engine::term_exemption_notice(
            &refused_terms,
        ));
    run.notices.extend(
        slow_patterns
            .values()
            .map(slopvac_engine::SlowTermPattern::notice),
    );

    outcome_of(documents, items, request, run)
}

/// The catalogue of each plugin set of the run with the indexes of the inputs that take it, in
/// input order, and the sets in the order of each one's first input. One pass partitions the
/// inputs. A run with one set gets `None`, every input.
fn set_parts(items: &[Item], sets: &PluginSets) -> Vec<(usize, Option<Vec<usize>>)> {
    let mut parts: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut at: HashMap<usize, usize> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        let Ok((catalog, _)) = sets.of(item.config.as_ref().map(|(c, _)| c.as_ref())) else {
            continue;
        };
        let slot = *at.entry(catalog).or_insert_with(|| {
            parts.push((catalog, Vec::new()));
            parts.len() - 1
        });
        parts[slot].1.push(index);
    }
    if parts.len() <= 1 {
        return vec![(parts.first().map_or(0, |(catalog, _)| *catalog), None)];
    }
    parts
        .into_iter()
        .map(|(catalog, members)| (catalog, Some(members)))
        .collect()
}

/// The indexes of the inputs of `part`, or of each of `len` inputs for `None`.
fn members(part: Option<&[usize]>, len: usize) -> std::borrow::Cow<'_, [usize]> {
    part.map_or_else(|| (0..len).collect::<Vec<_>>().into(), Into::into)
}

/// The lint of the inputs of one plugin set.
struct SetLint<'a> {
    request: &'a LintRequest,
    /// The project roots of the run, enumerated once for every set.
    roots: &'a [PathBuf],
    root: Option<&'a std::io::Result<Root>>,
    changed: &'a crate::diff_scope::ItemRanges,
    sets: &'a PluginSets,
    refused: std::collections::BTreeSet<String>,
    /// The slow terms patterns of the groups, by terms file and place, so each is reported
    /// once however many groups read its file.
    slow: std::collections::BTreeMap<
        slopvac_engine::TermPatternPlace,
        slopvac_engine::SlowTermPattern,
    >,
}

impl SetLint<'_> {
    /// Read, group, fix and lint the inputs of `part` (every input for `None`) into their slots
    /// of `documents`.
    fn run(
        &mut self,
        items: &mut [Item],
        part: Option<&[usize]>,
        documents: &mut [Option<Document>],
        run: &mut Run,
    ) -> Result<(), CliError> {
        let (groups, mut parsed) =
            group_by_settings((self.request, self.roots), items, part, self.sets, run)?;
        // A fix changes the text, so what was read of it no longer holds. A fix leaves a binary
        // container as it is, so what its probe chose still holds.
        if self.root.is_some() {
            for read in parsed.of.values_mut() {
                read.preparsed = None;
            }
        }
        let pass = LintPass {
            request: self.request,
            roots: self.roots,
            root: self.root,
            changed: self.changed,
            parsed: &parsed,
        };
        for ((_, catalog), (settings, terms, indexes)) in groups {
            let rules = self.sets.get(catalog);
            let engine =
                pass.engine_of_group(rules, settings, terms, &mut run.term_pattern_bytes)?;
            self.refused.extend(engine.refused_terms().iter().cloned());
            let slow = engine.slow_term_patterns().iter();
            self.slow
                .extend(slow.map(|pattern| (pattern.place.clone(), pattern.clone())));
            pass.lint_set(rules, &engine, indexes, items, documents, run);
        }
        Ok(())
    }
}

/// What the lint of every settings group reads.
struct LintPass<'a> {
    request: &'a LintRequest,
    /// The project roots of the run.
    roots: &'a [PathBuf],
    /// The root handle of a `--fix` run.
    root: Option<&'a std::io::Result<Root>>,
    changed: &'a crate::diff_scope::ItemRanges,
    parsed: &'a Reads,
}

impl LintPass<'_> {
    /// The engine of one settings group. Every group's engine shares the run's one
    /// catalogue, with the genres and taggers of its plugins, and the run's byte budget of
    /// compiled terms patterns, of which the groups before it took `spent`.
    fn engine_of_group(
        &self,
        rules: &Catalog,
        settings: slopvac_engine::Settings,
        terms: TermInputs,
        spent: &mut usize,
    ) -> Result<Engine, CliError> {
        let terms = terms.with_upgrade(self.request.upgrade.clone());
        let engine = rules.engine_for(settings, &terms, &self.request.root, spent)?;
        Ok(engine.with_project_roots(self.roots.to_vec()))
    }

    /// Fix, when the run fixes, and lint the items `indexes` of one settings group with
    /// `engine`, each into its slot of `documents`.
    fn lint_set(
        &self,
        rules: &Catalog,
        engine: &Engine,
        indexes: Vec<usize>,
        items: &mut [Item],
        documents: &mut [Option<Document>],
        run: &mut Run,
    ) {
        let relatives: Vec<Option<String>> = indexes
            .iter()
            .map(|&i| items[i].config.as_ref().map(|(_, rel)| rel_text(rel)))
            .collect();
        let (indexes, relatives) = match self.root {
            Some(root) => self.fix_step(root, (rules, engine), (&indexes, &relatives), items, run),
            None => (indexes, relatives),
        };
        let items: &[Item] = items;
        let reads: Vec<DocumentBlocks> = indexes.iter().map(|&i| read_block(&items[i])).collect();
        for (&i, read) in indexes.iter().zip(&reads) {
            run.front_matter_errors(&items[i], read);
        }
        let declared: Vec<Option<String>> =
            reads.iter().map(DocumentBlocks::declared_genre).collect();
        let set = GroupSet {
            indexes: &indexes,
            relatives: &relatives,
            declared: &declared,
        };
        let (texts, inputs) = self.group_inputs(engine, items, &set, documents, run);
        // A set that routes a code hook lints one input at a time, so the plugin sees its calls
        // in one order at every thread count (config.md, section 1.3.5).
        let outcomes = if rules.calls_hooks() {
            inputs.iter().map(|i| engine.lint_with_notices(i)).collect()
        } else {
            engine.lint_all_with_notices(&inputs)
        };
        record_results(&texts, outcomes, items, documents, run);
    }

    /// Fix the items `indexes` of one group, and keep those whose fix left them to lint,
    /// with their relative paths.
    fn fix_step(
        &self,
        root: &std::io::Result<Root>,
        (rules, engine): (&Catalog, &Engine),
        (indexes, relatives): (&[usize], &[Option<String>]),
        items: &mut [Item],
        run: &mut Run,
    ) -> (Vec<usize>, Vec<Option<String>>) {
        // The fix needs the genre each file declares before it is fixed. The report below
        // reads the front matter again from the text that is left.
        let declared: Vec<Option<String>> = indexes
            .iter()
            .map(|&i| declared_genre(&read_block(&items[i])))
            .collect();
        let fixers = rules.context().map(crate::rule_catalog::RunContext::fixers);
        let context = FixContext {
            dry_run: self.request.dry_run,
            base: &self.request.root,
            fixers: fixers.as_deref(),
            root,
            engine,
            relatives,
            declared: &declared,
            changed: self.changed,
        };
        let keep = fix_group(&context, indexes, items, run);
        (retain(indexes, &keep), retain(relatives, &keep))
    }

    /// Lint each binary container and each extracted file of a group into `documents`, and
    /// return the text items left, with the engine input of each.
    fn group_inputs<'a>(
        &'a self,
        engine: &Engine,
        items: &'a [Item],
        set: &GroupSet<'a>,
        documents: &mut [Option<Document>],
        run: &mut Run,
    ) -> (Vec<usize>, Vec<Input<'a>>) {
        let mut texts = Vec::with_capacity(set.indexes.len());
        let mut inputs: Vec<Input<'a>> = Vec::with_capacity(set.indexes.len());
        for (&i, (rel, genre)) in set
            .indexes
            .iter()
            .zip(set.relatives.iter().zip(set.declared))
        {
            let item = &items[i];
            if item.container.is_some() {
                let clock = self.request.binary_clock;
                documents[i] =
                    lint_container(engine, (items, i), self.parsed, rel.as_deref(), clock, run);
                continue;
            }
            if let Some(route) = &item.extracted {
                let ranges = self.changed.scoped(i, Input::new("", "")).changed_lines;
                documents[i] =
                    lint_extracted_item(engine, item, route, (rel.as_deref(), ranges), run);
                continue;
            }
            let input = self
                .changed
                .scoped(i, input_of(item, rel.as_deref(), genre.as_deref()));
            inputs.push(match self.parsed.preparsed(i) {
                Some(pre) => input.with_preparsed(pre),
                None => input,
            });
            texts.push(i);
        }
        (texts, inputs)
    }
}

/// The items of one settings group that are left to lint, with the relative path and the
/// declared genre of each.
struct GroupSet<'a> {
    indexes: &'a [usize],
    relatives: &'a [Option<String>],
    declared: &'a [Option<String>],
}

/// Put the result of linting the text item `texts[n]` into its slot of `documents`, or
/// record its failure.
fn record_results(
    texts: &[usize],
    results: Vec<Result<(Document, Vec<Notice>), EngineError>>,
    items: &[Item],
    documents: &mut [Option<Document>],
    run: &mut Run,
) {
    for (&index, result) in texts.iter().zip(results) {
        match result {
            Ok((document, notices)) => {
                // Extraction notices of unsupported content: shown, never a failure.
                run.notices.extend(notices);
                documents[index] = Some(document);
            }
            Err(err) => {
                run.skip_engine_error(&items[index].shown, &err);
            }
        }
    }
}

/// The outcome of a run that linted `items` into `documents`, one slot per item.
fn outcome_of(
    documents: Vec<Option<Document>>,
    items: Vec<Item>,
    request: &LintRequest,
    mut run: Run,
) -> RunOutcome {
    let documents: Vec<Document> = documents.into_iter().flatten().collect();
    push_incomplete(&documents, request, &mut run);
    // A binary container has no text for the column-aware formats: its findings carry the
    // segment-local positions of their origin.
    let sources = items
        .into_iter()
        .filter(|item| item.container.is_none())
        .map(|item| (item.shown, item.text))
        .collect();
    let complete = run.incomplete.is_empty();
    RunOutcome {
        documents: documents.len(),
        gate_failed: documents.iter().any(|d| !d.gate.is_passed()),
        incomplete: run.incomplete,
        report: assemble(&documents, run.notices, complete),
        sources,
        refusal: None,
        reporter: None,
        diff: run.diff,
        network: run.network,
    }
}

/// Record a `check-incomplete` error in `run` for each warning in the `unchecked` list of
/// `documents`.
fn push_incomplete(documents: &[Document], request: &LintRequest, run: &mut Run) {
    for document in documents {
        for notice in &document.unchecked {
            if notice.level == NoticeLevel::Warning {
                // Part of the check did not run, so the result cannot establish a pass.
                // The notice keeps raw text for the report formats. The error reaches stderr, so
                // it gets the project root redacted and the whole text escaped once.
                let heading = EngineMessage::CheckIncomplete {
                    path: document.path.to_string(),
                    notice: notice.code.as_str().to_owned(),
                };
                // The notice message follows the heading, after a space, and is never an
                // argument: it can quote the document.
                let mut raw = slopvac_messages::render(&heading);
                raw.push(' ');
                raw.push_str(&notice.message.to_string());
                run.incomplete.push(CliError::from_text(
                    heading.code(),
                    line(&redact::redact_root(&raw, &request.root)),
                ));
            }
        }
    }
}

/// Send the file `item` to its extractor hook and lint the segments it returns, and return the
/// document. A failed request leaves the file unchecked under the failure's code. `rel` is the
/// path under the config root, and `changed` the lines `--diff` keeps.
fn lint_extracted_item(
    engine: &Engine,
    item: &Item,
    route: &ExtractorRoute,
    (rel, changed): (Option<&str>, Option<&[std::ops::RangeInclusive<u32>]>),
    run: &mut Run,
) -> Option<Document> {
    let read = route
        .host
        .extract_text(
            &route.hook,
            slopvac_plugins::hooks::Document {
                id: "d1".to_owned(),
                media_type: None,
                path: item.path.is_some().then(|| item.shown.clone()),
                text: item.text.clone(),
            },
        )
        .map(|segments| {
            segments
                .into_iter()
                .filter_map(|s| {
                    Some(ExtractedSegment {
                        span: usize::try_from(s.span.start).ok()?
                            ..usize::try_from(s.span.end).ok()?,
                        context: s.context,
                        text: s.text,
                    })
                })
                .collect::<Vec<_>>()
        });
    let input = ExtractedInput::new(&item.shown, &item.text, &route.label)
        .with_relative_path(rel)
        .with_changed_lines(changed);
    match engine.lint_extracted(&input, read) {
        Ok((document, notices)) => {
            run.notices.extend(notices);
            Some(document)
        }
        Err(err) => {
            run.skip_engine_error(&item.shown, &err);
            None
        }
    }
}

/// Read the binary container `items[i]` again and lint it with `engine`, and return its
/// document. Its probe extracts it again when the probe read it before, and the lint drops
/// the bytes and the extraction before it returns.
fn lint_container(
    engine: &Engine,
    (items, i): (&[Item], usize),
    parsed: &Reads,
    rel: Option<&str>,
    clock: Option<&'static dyn slopvac_extract::Clock>,
    run: &mut Run,
) -> Option<Document> {
    let item = &items[i];
    let container = item.container.as_ref()?;
    let held = Held::new(read_document(item.path.as_deref()?, &item.shown, run)?);
    // The settings follow what the probe read, so a file that changed since then is skipped.
    if let Some(Probed::Read(_, probed) | Probed::Failed(_, probed) | Probed::Ended(_, probed)) =
        parsed.binary(i)
        && *probed != Fingerprint::of(&held.0)
    {
        let changed = IoMessage::InputChanged {
            shown: item.shown.clone(),
        };
        run.skip_unreadable(&item.shown, changed.text());
        return None;
    }
    let extraction: Option<Held<Extraction>> = match parsed.binary(i) {
        Some(Probed::Read(probe, _)) => {
            let input = binary_input(item, container, &held.0, rel, clock);
            Some(Held::new(parsed.probes[*probe].read_binary(&input)))
        }
        Some(Probed::Failed(err, _)) => Some(Held::new(Err(err.clone()))),
        Some(Probed::Ended(..) | Probed::Unreadable { .. }) | None => None,
    };
    let read = match parsed.binary(i) {
        Some(Probed::Ended(read, _)) => Some(&**read),
        _ => extraction.as_ref().map(|held| &held.0),
    };
    lint_binary_item(engine, item, (container, &held.0), rel, read, clock, run)
}

/// Lint the binary container `item`, whose file is `container`, and return its document.
/// `read` is what the probe of its config extracted from it, which the lint reuses, or the
/// error of that probe, which the lint reports. The lint reads the container itself only when
/// no probe tried.
///
/// A named file in a format that no extractor of `engine` reads, or that slopvac does not
/// read, such as EPUB or PDF, is a document whose one `unchecked` entry is
/// `input-unsupported` with `data.format`. A walked file in such a format is passed over as
/// discovery passes over an EPUB, so it leaves the run complete (plugin-protocol.md section
/// 5.5.1). Any other failure leaves the file out of the report and the run incomplete, as
/// for a text document.
fn lint_binary_item(
    engine: &Engine,
    item: &Item,
    (container, bytes): (&Container, &[u8]),
    rel: Option<&str>,
    read: Option<&Result<BinaryRead, EngineError>>,
    clock: Option<&'static dyn slopvac_extract::Clock>,
    run: &mut Run,
) -> Option<Document> {
    let input = binary_input(item, container, bytes, rel, clock);
    let linted = match read {
        Some(Ok(read)) => engine.lint_binary_read(&input, read),
        Some(Err(err)) => Err(err.clone()),
        None => engine.lint_binary(&input),
    };
    let read = read.and_then(|read| read.as_ref().ok());
    let outcome = match linted {
        Err(EngineError::Unsupported { format: Some(_) }) if !container.named => return None,
        Err(err @ EngineError::Unsupported { format: Some(id) }) => {
            match InputFormat::from_id(id) {
                Some(format) => match unsupported_entry(item, &err, format) {
                    Some(entry) => engine.binary_unchecked(&input, read, entry),
                    None => Err(err),
                },
                None => Err(err),
            }
        }
        other => other,
    };
    match outcome {
        Ok((document, notices)) => {
            run.notices.extend(notices);
            Some(document)
        }
        Err(err) => {
            run.skip_engine_error(&item.shown, &err);
            None
        }
    }
}

/// The `unchecked` entry `input-unsupported` of a binary container in `format`, whose text
/// is the engine's reason after the shown path. `None` when the catalog entry does not
/// yield a valid notice message.
fn unsupported_entry(item: &Item, err: &EngineError, format: InputFormat) -> Option<Notice> {
    let unsupported = EngineMessage::InputUnsupported {
        shown: item.shown.clone(),
        reason: err.raw_message(),
    };
    let Ok(message) = NoticeMessage::try_from_catalog(&unsupported) else {
        return None;
    };
    Some(Notice::from_catalog_data(
        NoticeLevel::Warning,
        message,
        NoticeData::input_unsupported(format),
    ))
}

/// The count of document reads this thread made, for the tests that a document is not read.
#[cfg(test)]
pub(crate) mod document_reads {
    use std::cell::Cell;

    thread_local! {
        static READS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn count() {
        READS.with(|c| c.set(c.get() + 1));
    }

    /// The reads since the last take, which resets the count.
    pub(crate) fn take() -> usize {
        READS.take()
    }
}

/// A test seam: code that runs after discovery lists and resolves the files and validation
/// checks their configs, before collection reads them, so a test can change a file in that
/// window deterministically.
#[cfg(test)]
mod after_discovery {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(super) fn set(hook: Hook) {
        HOOK.with(|h| *h.borrow_mut() = Some(hook));
    }

    pub(super) fn run() {
        if let Some(hook) = HOOK.with(|h| h.borrow_mut().take()) {
            hook();
        }
    }
}

/// A test seam: code that runs after discovery computed the run's config directories and the
/// plugin sets loaded, before validation checks the configs, so a test can rename an operand in
/// that window deterministically.
#[cfg(test)]
mod before_validation {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(super) fn set(hook: Hook) {
        HOOK.with(|h| *h.borrow_mut() = Some(hook));
    }

    pub(super) fn run() {
        if let Some(hook) = HOOK.with(|h| h.borrow_mut().take()) {
            hook();
        }
    }
}

/// A test hook that runs on this thread before or after the probe reads the items.
/// The tally of the whole-run work of the probe, for the tests: the project-root
/// enumerations, and the read slots each set's probe holds.
#[cfg(test)]
mod probe_tally {
    use std::cell::Cell;

    thread_local! {
        static ROOTS: Cell<usize> = const { Cell::new(0) };
        static SLOTS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn roots() {
        ROOTS.with(|c| c.set(c.get() + 1));
    }

    pub(super) fn slots(count: usize) {
        SLOTS.with(|c| c.set(c.get() + count));
    }

    /// The enumerations and the slots since the last take, which resets both.
    pub(super) fn take() -> (usize, usize) {
        (ROOTS.take(), SLOTS.take())
    }
}

#[cfg(test)]
mod around_probe {
    use std::cell::RefCell;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Point {
        Before,
        After,
    }

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static HOOK: RefCell<Option<(Point, Hook)>> = const { RefCell::new(None) };
    }

    pub(super) fn set(point: Point, hook: Hook) {
        HOOK.with(|h| *h.borrow_mut() = Some((point, hook)));
    }

    pub(super) fn run(point: Point) {
        let hook = HOOK.with(|h| {
            let mut h = h.borrow_mut();
            if h.as_ref().is_some_and(|(at, _)| *at == point) {
                h.take()
            } else {
                None
            }
        });
        if let Some((_, hook)) = hook {
            hook();
        }
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    /// A link that changes between two canonicalization passes would make the shown path name one
    /// file while the config and the read use another. The stand-in canonicalizer names a
    /// different file on each call, as such a link would, so the two paths agree only when
    /// they come from one call.
    #[test]
    fn the_shown_and_the_linted_path_come_from_one_canonicalization() {
        let mut answers = ["/r/a.md", "/r/b.md"].into_iter().map(PathBuf::from);
        let resolved = resolve_with(Path::new("link.md"), |_| {
            answers
                .next()
                .ok_or_else(|| std::io::Error::other("no more answers"))
        });
        assert_eq!(resolved.canonical.as_deref(), Some(Path::new("/r/a.md")));
        assert_eq!(resolved.path, Path::new("/r/a.md"));
    }

    /// A path without a canonical form keeps the form that discovery found.
    #[test]
    fn a_path_that_does_not_resolve_is_kept_as_found() {
        let resolved = resolve_with(Path::new("gone.md"), |_| {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        assert_eq!(resolved.canonical, None);
        assert_eq!(resolved.path, Path::new("gone.md"));
    }
}

#[cfg(test)]
mod catalogue_tests {
    use super::*;

    #[test]
    fn one_catalogue_serves_every_settings_group() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let write = |rel: &str, text: &str| std::fs::write(root.join(rel), text).expect("write");
        // Both documents miscase the built-in term GitHub. The root config leaves the casing
        // rule on, and the config of `sub` turns it off, so the two land in different groups.
        let doc = "# Title\n\nThe team uses Github for the code.\n";
        write("slopvac.toml", "schema_version = 3\n");
        write("a.md", doc);
        std::fs::create_dir(root.join("sub")).expect("sub");
        write(
            "sub/slopvac.toml",
            "schema_version = 3\n\n[rules]\n\"core:terms.casing\" = \"off\"\n",
        );
        write("sub/b.md", doc);
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("a.md"), root.join("sub/b.md")],
            ..LintRequest::default()
        };
        crate::rule_catalog::loads::take();

        let outcome = EngineLinter.lint(&request);

        assert_eq!(
            crate::rule_catalog::loads::take(),
            1,
            "the run loads the catalogue once"
        );
        let mut casing: Vec<(String, usize)> = outcome
            .report
            .documents
            .iter()
            .map(|d| {
                let hits = d
                    .findings
                    .iter()
                    .filter(|f| f.rule_id().as_str() == "core:terms.casing")
                    .count();
                (d.path.as_str().to_owned(), hits)
            })
            .collect();
        casing.sort();
        assert_eq!(
            casing,
            [("a.md".to_owned(), 1), ("sub/b.md".to_owned(), 0)],
            "each group applies its own config: {:?}",
            outcome.incomplete
        );
    }
}

#[cfg(test)]
mod binary_read_tests {
    use super::*;

    /// An Excalidraw PNG with one embedded text element.
    const EXCALIDRAW: &[u8] = include_bytes!(
        "../../slopvac-diagrams/tests/fixtures/png/excalidraw-smiley_embedded_v2.png"
    );

    /// A container under `reference/` gets the `strict` profile of that genre. The run
    /// extracts its segments twice: once for its probe to choose the genre, and once for its
    /// lint, so that no extraction waits in memory for the lint of its group.
    #[test]
    fn a_container_is_extracted_to_probe_and_to_lint_and_gets_its_genre_settings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        std::fs::create_dir(root.join("reference")).expect("reference");
        let file = root.join("reference/smiley.excalidraw.png");
        std::fs::write(&file, EXCALIDRAW).expect("fixture");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![file],
            ..LintRequest::default()
        };
        let before = slopvac_engine::binary_extractions();

        let outcome = EngineLinter.lint(&request);

        assert_eq!(slopvac_engine::binary_extractions() - before, 2);
        let [document] = outcome.report.documents.as_slice() else {
            panic!("one document: {:?}", outcome.incomplete);
        };
        assert_eq!(document.genre.id.as_str(), "reference");
        assert_eq!(document.profile.as_str(), "strict");
    }

    /// Linting many containers holds one file's bytes and one extraction at a time, whether
    /// the targets name each file or the directory that holds them: the probe and the lint
    /// each read and extract a container when they need it and drop it after.
    #[rstest::rstest]
    #[case::named_files(false, 1, 1)]
    #[case::directory(true, 1, 1)]
    fn containers_are_held_one_at_a_time(
        #[case] directory: bool,
        #[case] peak_bytes: usize,
        #[case] peak_extractions: usize,
    ) {
        const INPUTS: usize = 6;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        let files: Vec<PathBuf> = (0..INPUTS)
            .map(|n| {
                let file = root.join(format!("smiley-{n}.excalidraw.png"));
                std::fs::write(&file, EXCALIDRAW).expect("fixture");
                file
            })
            .collect();
        let targets = if directory { vec![root.clone()] } else { files };
        let request = LintRequest {
            root,
            targets,
            ..LintRequest::default()
        };
        live_held::take_peak::<Vec<u8>>();
        live_held::take_peak::<Extraction>();

        let outcome = EngineLinter.lint(&request);

        assert_eq!(outcome.report.documents.len(), INPUTS);
        assert_eq!(live_held::take_peak::<Vec<u8>>(), peak_bytes);
        assert_eq!(live_held::take_peak::<Extraction>(), peak_extractions);
    }

    /// A named file slopvac does not read, under `reference/`, still gets that genre's
    /// `strict` profile with its `input-unsupported` entry.
    #[test]
    fn an_unsupported_container_gets_its_genre_settings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        std::fs::create_dir(root.join("reference")).expect("reference");
        let file = root.join("reference/report.pdf");
        std::fs::write(&file, b"%PDF-1.7\n").expect("fixture");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![file],
            ..LintRequest::default()
        };

        let outcome = EngineLinter.lint(&request);

        let [document] = outcome.report.documents.as_slice() else {
            panic!("one document: {:?}", outcome.incomplete);
        };
        assert_eq!(document.unchecked.len(), 1, "{:?}", document.unchecked);
        assert_eq!(document.genre.id.as_str(), "reference");
        assert_eq!(document.profile.as_str(), "strict");
    }

    /// A container that changes after the probe chose its settings is skipped, so the lint
    /// never applies one read's settings to another read's text.
    #[test]
    fn a_container_that_changes_after_its_probe_is_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        let file = root.join("a.docx");
        std::fs::write(&file, docx("Hello there.")).expect("fixture");
        let edit = file.clone();
        around_probe::set(
            around_probe::Point::After,
            Box::new(move || std::fs::write(&edit, docx("Hello where.")).expect("edit")),
        );
        let request = LintRequest {
            root,
            targets: vec![file],
            ..LintRequest::default()
        };

        let outcome = EngineLinter.lint(&request);

        let errors: Vec<(&str, &str)> = outcome
            .incomplete
            .iter()
            .map(|e| (e.code, e.message.as_str()))
            .collect();
        assert_eq!(
            errors,
            [(
                "input-unreadable",
                "a.docx: the file changed during the run"
            )]
        );
        assert_eq!(outcome.documents, 0);
    }

    /// Make `file` grow past the document cap when the probe is about to read it, after
    /// discovery opened it and checked its size.
    fn grow_before_probe(file: &Path) {
        let file = file.to_path_buf();
        around_probe::set(
            around_probe::Point::Before,
            Box::new(move || {
                std::fs::File::options()
                    .write(true)
                    .open(&file)
                    .and_then(|f| f.set_len(slopvac_fs::MAX_DOCUMENT_BYTES + 1))
                    .expect("grow");
            }),
        );
    }

    /// A container that discovery checked but the probe cannot read leaves the explanation
    /// out and the run incomplete.
    #[test]
    fn explain_reports_a_container_the_probe_cannot_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        let file = root.join("a.docx");
        std::fs::write(&file, docx("Hello there.")).expect("fixture");
        grow_before_probe(&file);
        let request = LintRequest {
            root,
            targets: vec![file],
            ..LintRequest::default()
        };

        let outcome = EngineLinter.explain_config(&request);

        let codes: Vec<&str> = outcome.incomplete.iter().map(|e| e.code).collect();
        assert_eq!(codes, ["document-too-large"]);
        assert!(outcome.inputs.is_empty(), "explained an unread input");
    }

    /// The skip of a container that the probe cannot read keeps its place in discovery
    /// order, ahead of the skip of a later target, and the run still lints the good file.
    #[test]
    fn a_container_the_probe_cannot_read_is_reported_in_discovery_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        let file = root.join("a.docx");
        std::fs::write(&file, docx("Hello there.")).expect("fixture");
        std::fs::write(root.join("good.md"), "Hello there.\n").expect("good");
        grow_before_probe(&file);
        let request = LintRequest {
            root: root.clone(),
            targets: vec![file, root.join("missing.md"), root.join("good.md")],
            ..LintRequest::default()
        };

        let outcome = EngineLinter.lint(&request);

        let codes: Vec<&str> = outcome.incomplete.iter().map(|e| e.code).collect();
        assert_eq!(codes, ["document-too-large", "input-unreadable"]);
        let paths: Vec<Option<&str>> = outcome
            .report
            .notices
            .iter()
            .map(|n| n.path.as_deref())
            .collect();
        assert_eq!(paths, [Some("a.docx"), Some("missing.md")]);
        assert_eq!(outcome.documents, 1);
    }

    /// A Word document whose one paragraph says `text`.
    fn docx(text: &str) -> Vec<u8> {
        use std::io::Write as _;
        let types = "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>";
        let rels = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>";
        let document = format!(
            "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
        );
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in [
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("word/document.xml", document.as_bytes()),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .expect("zip entry");
            zip.write_all(body).expect("zip write");
        }
        zip.finish().expect("zip").into_inner()
    }

    /// Put data plugin `acme` in `root`, locked by its tree hash and listed in the config.
    /// Its one genre has a text signal that backtracks past the PCRE2 match limit on a run of
    /// `a`s followed by another character.
    fn install_backtracking_genre(root: &Path) {
        let dir = root.join("plugins/acme");
        std::fs::create_dir_all(dir.join("genres")).expect("plugin dir");
        std::fs::write(
            dir.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ngenres = [\"genres/g.yaml\"]\n",
        )
        .expect("manifest");
        std::fs::write(
            dir.join("genres/g.yaml"),
            "schema_version: 3\nid: slow\ndetect:\n  min_score: 1\n  signals:\n    - {kind: text, pattern: '^(a|aa)+$', weight: 5}\n",
        )
        .expect("genre");
        let digest = slopvac_plugins::extract::tree_hash(&dir).expect("digest");
        std::fs::write(
            root.join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
        )
        .expect("config");
        std::fs::create_dir_all(root.join(".slopvac")).expect("state dir");
        std::fs::write(
            root.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .expect("lock");
    }

    /// The `SLOPVAC_TRUST` value that trusts the data plugin [`install_backtracking_genre`]
    /// wrote under `root`.
    fn trust_of_installed_genre(_root: &Path) -> String {
        let stand_in = slopvac_plugins::lock::Digest::of_path_source("plugins/acme");
        slopvac_plugins::trust::data_trust_hash("acme", stand_in.as_str()).to_string()
    }

    /// When genre detection fails after extraction, the run reports the probe's error once
    /// and does not extract the container again to retry.
    #[test]
    fn a_failed_genre_is_reported_without_a_second_extraction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        install_backtracking_genre(&root);
        let file = root.join("notes.docx");
        std::fs::write(&file, docx(&format!("{}b", "a".repeat(64)))).expect("fixture");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![file],
            ..LintRequest::default()
        };
        let before = slopvac_engine::binary_extractions();

        // The data plugin is trusted, as a user trusts the plugins they list.
        let outcome =
            crate::rule_catalog::test_trust::with(&trust_of_installed_genre(&root), || {
                EngineLinter.lint(&request)
            });

        assert_eq!(slopvac_engine::binary_extractions() - before, 1);
        assert!(outcome.report.documents.is_empty(), "{:?}", outcome.report);
        let limit = format!("match limit of {} exceeded", slopvac_pcre2::Limits::MATCH);
        let failed: Vec<String> = outcome
            .incomplete
            .iter()
            .map(ToString::to_string)
            .filter(|e| e.contains("notes.docx"))
            .collect();
        assert_eq!(failed.len(), 1, "{:?}", outcome.incomplete);
        assert!(failed[0].contains(&limit), "{failed:?}");
    }
}

#[cfg(test)]
mod jit_parity_tests {
    use super::*;

    // Prose that trips several rules, repeated so the document is long enough to
    // exercise many patterns.
    const SECTION: &str = "## Section\n\nIn order to utilize the tool, we leverage Github. It is very easy and \
simply works. The flag was added by the team \u{2014} it is newly-added.\n\n- First item\n- Second item\n\n\
```sh\n$ npm install\n```\n\nSee [here](https://example.com) for more.\n\n";

    /// One lint of `request` over the core rules built for `purpose`.
    fn outcome(request: &LintRequest, purpose: Purpose) -> RunOutcome {
        let mut run = Run::default();
        let (rules, items) = prepare(request, &mut run, purpose).expect("the run prepares");
        lint_items(request, None, items, &rules, run)
    }

    #[test]
    fn a_lint_on_the_jit_and_one_on_the_interpreter_give_the_same_outcome() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let readme = format!("# Guide\n\n{}", SECTION.repeat(20));
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        std::fs::write(root.join("readme.md"), readme).expect("readme");
        std::fs::write(
            root.join("doc.md"),
            "# Title\n\nWe leverage Github to utilize a newly-added flag \u{2014} fast.\n\nIt is done by us.\n",
        )
        .expect("doc");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("readme.md"), root.join("doc.md")],
            ..LintRequest::default()
        };

        // `Match` compiles the core patterns for the JIT and `Describe` does not.
        let jit = outcome(&request, Purpose::Match);
        let interpreted = outcome(&request, Purpose::Describe);

        let findings: usize = jit.report.documents.iter().map(|d| d.findings.len()).sum();
        assert!(findings > 0, "the fixtures must produce findings");
        assert_eq!(jit.documents, interpreted.documents);
        assert_eq!(jit.gate_failed, interpreted.gate_failed, "the exit code");
        assert_eq!(
            format!("{:?}", jit.incomplete),
            format!("{:?}", interpreted.incomplete)
        );
        // Debug output holds every finding in report order, so equal text is equal bytes.
        assert_eq!(
            format!("{:?}", jit.report),
            format!("{:?}", interpreted.report)
        );
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    use crate::lint_settings::Overrides;
    use slopvac_fs::fork_fence::FencedCommand as _;

    fn request(root: &Path, target: &Path) -> LintRequest {
        LintRequest {
            root: root.to_path_buf(),
            targets: vec![target.to_path_buf()],
            stdin: None,
            stdin_plan: None,
            stdin_identity: None,
            config: None,
            mode: None,
            overrides: Overrides::default(),
            fix: false,
            dry_run: false,
            out: None,
            offline: false,
            binary_clock: None,
            diff_scope: None,
            upgrade: slopvac_config::UpgradeHelp::default(),
            reporter: None,
            run_mode: None,
        }
    }

    /// Run the public linter on a worker thread, with `hook` installed on that thread. When it
    /// blocks, the FIFO at `fifo` is opened without blocking to wake it, and the test fails.
    fn lint_within_timeout(
        fifo: &Path,
        request: LintRequest,
        hook: Option<Box<dyn FnOnce() + Send>>,
    ) -> RunOutcome {
        let probe = fifo.to_path_buf();
        within_timeout(&probe, move || {
            if let Some(hook) = hook {
                after_discovery::set(hook);
            }
            EngineLinter.lint(&request)
        })
    }

    /// Run `f` on a worker thread and return its result. A panic re-raises at once; a worker
    /// that has not finished after thirty seconds gets the FIFO's write end opened without
    /// blocking, so a reader stuck in `open` wakes, and the test then fails.
    fn within_timeout<T: Send + 'static>(fifo: &Path, f: impl FnOnce() -> T + Send + 'static) -> T {
        use std::os::unix::fs::OpenOptionsExt;
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        const O_NONBLOCK: i32 = if cfg!(target_os = "linux") {
            0o4000
        } else {
            0x4
        };
        // A reader stuck on a FIFO never finishes, so any finite limit catches it. Thirty
        // seconds gives a saturated macOS runner margin over the 5.3 s a healthy read took.
        const LIMIT: Duration = Duration::from_secs(30);

        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(LIMIT) {
            Ok(value) => {
                worker.join().expect("the worker finished");
                value
            }
            Err(RecvTimeoutError::Disconnected) => match worker.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => panic!("the worker ended without a result"),
            },
            Err(RecvTimeoutError::Timeout) => {
                // ENXIO means no reader is waiting, so there is nothing to wake.
                let _writer = std::fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(O_NONBLOCK)
                    .open(fifo);
                match rx.recv_timeout(LIMIT) {
                    Ok(_) | Err(RecvTimeoutError::Disconnected) => {
                        let _ = worker.join();
                        panic!("the read blocked on a FIFO until it was woken");
                    }
                    Err(RecvTimeoutError::Timeout) => panic!("the read blocked on a FIFO"),
                }
            }
        }
    }

    /// The read refusal escapes the file name: the name shows as `\u{..}` text, never raw.
    #[rstest::rstest]
    #[case::esc("a\u{1b}]0;x\u{7}b.md", "a\\u{1b}]0;x\\u{7}b.md")]
    #[case::newline("a\nb.md", "a\\u{a}b.md")]
    #[case::bidi("a\u{202e}b.md", "a\\u{202e}b.md")]
    fn an_unreadable_file_is_reported_with_an_escaped_name(
        #[case] name: &str,
        #[case] escaped: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let doc = root.join(name);
        std::fs::write(&doc, "Hello there.\n").unwrap();
        let swap = doc.clone();
        let outcome = lint_within_timeout(
            &doc,
            request(&root, &doc),
            Some(Box::new(move || {
                std::fs::remove_file(&swap).unwrap();
                assert!(
                    std::process::Command::new("mkfifo")
                        .arg(&swap)
                        .status_fenced()
                        .unwrap()
                        .success()
                );
            })),
        );
        let messages: Vec<&str> = outcome
            .incomplete
            .iter()
            .map(|e| e.message.as_str())
            .collect();
        assert_eq!(messages, [format!("{escaped}: cannot read")]);
    }

    /// Discovery lists a regular file; the file becomes a FIFO before the read. The run must
    /// report it as unreadable and finish.
    #[test]
    fn a_file_that_becomes_a_fifo_after_discovery_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let doc = root.join("a.md");
        std::fs::write(&doc, "Hello there.\n").unwrap();
        let swap = doc.clone();
        let outcome = lint_within_timeout(
            &doc,
            request(&root, &doc),
            Some(Box::new(move || {
                std::fs::remove_file(&swap).unwrap();
                assert!(
                    std::process::Command::new("mkfifo")
                        .arg(&swap)
                        .status_fenced()
                        .unwrap()
                        .success()
                );
            })),
        );
        let codes: Vec<&str> = outcome.incomplete.iter().map(|e| e.code).collect();
        assert_eq!(codes, ["input-unreadable"]);
        assert_eq!(outcome.documents, 0);
    }

    #[test]
    fn a_regular_file_is_linted() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let doc = root.join("a.md");
        std::fs::write(&doc, "Hello there.\n").unwrap();
        let outcome = lint_within_timeout(&doc, request(&root, &doc), None);
        assert_eq!(outcome.incomplete.len(), 0);
        assert_eq!(outcome.documents, 1);
    }

    /// A target that is a symlink to a regular file is still linted.
    #[test]
    fn a_symlink_to_a_regular_file_is_linted() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let real = root.join("real.md");
        std::fs::write(&real, "Hello there.\n").unwrap();
        let link = root.join("link.md");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let outcome = lint_within_timeout(&link, request(&root, &link), None);
        assert_eq!(outcome.incomplete.len(), 0);
        assert_eq!(outcome.documents, 1);
    }

    /// Validation and collection share one resolution of each file. The `after_discovery`
    /// seam runs after validation and before collection reads the files, so a link retargeted
    /// there stands in for one that changes between the two phases. Lint must keep the config
    /// that validation checked, not load the new target's config that it never checked.
    #[test]
    fn lint_uses_the_config_that_validation_checked() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let checked = root.join("checked");
        let unchecked = root.join("unchecked");
        for (dir, config) in [
            (&checked, "schema_version = 3\n"),
            (
                &unchecked,
                "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
            ),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("a.md"), "Hello there.\n").unwrap();
            std::fs::write(dir.join("slopvac.toml"), config).unwrap();
        }
        let link = root.join("link.md");
        std::os::unix::fs::symlink(checked.join("a.md"), &link).unwrap();
        let retarget = link.clone();
        let elsewhere = unchecked.join("a.md");
        after_discovery::set(Box::new(move || {
            std::fs::remove_file(&retarget).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &retarget).unwrap();
        }));
        let mut run = Run::default();
        let (_, items) = prepare(&request(&root, &link), &mut run, Purpose::Match)
            .unwrap_or_else(|e| panic!("the run was refused: {}", e.message));
        let roots: Vec<&Path> = items
            .iter()
            .filter_map(|i| i.config.as_ref().map(|(c, _)| c.root.as_path()))
            .collect();
        assert_eq!(roots, [checked.as_path()]);
    }

    /// A target reached through a symlink to an external directory, which vanishes after
    /// discovery, cannot be canonicalized. Its notice must not show the external directory.
    #[test]
    fn a_vanished_file_behind_an_external_symlink_hides_the_external_directory() {
        let dir = tempfile::tempdir().unwrap();
        let top = std::fs::canonicalize(dir.path()).unwrap();
        let root = top.join("proj");
        let external = top.join("elsewhere").join("sentinel-private");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        std::fs::write(external.join("a.md"), "Hello there.\n").unwrap();
        std::os::unix::fs::symlink(top.join("elsewhere"), root.join("link")).unwrap();
        let target = root.join("link").join("sentinel-private").join("a.md");
        let gone = external.join("a.md");
        let outcome = lint_within_timeout(
            &root.join("probe-fifo"),
            request(&root, &target),
            Some(Box::new(move || std::fs::remove_file(&gone).unwrap())),
        );
        let text = format!("{:?}", outcome.incomplete);
        assert!(text.contains("<external>/a.md"), "{text}");
        assert!(!text.contains("sentinel-private"), "{text}");
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::rust(FileKind::Source("rust"), "a.rs", Some(Language::Rust))]
    #[case::python(FileKind::Source("python"), "a.py", Some(Language::Python))]
    #[case::typescript(FileKind::Source("typescript"), "a.ts", Some(Language::TypeScript))]
    #[case::tsx(FileKind::Source("typescript"), "a.tsx", Some(Language::Tsx))]
    #[case::toml(FileKind::Toml, "a.toml", Some(Language::Toml))]
    #[case::unknown(FileKind::Source("no-such-language"), "a.xyz", None)]
    fn a_file_reads_as_comments_in_its_language(
        #[case] kind: FileKind,
        #[case] file_name: &str,
        #[case] language: Option<Language>,
    ) {
        let got = kind_of_file(&kind, file_name);
        match language {
            Some(language) => assert_eq!(got, Ok(Kind::Comments(language))),
            None => assert!(got.is_err()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_tsx_file_with_a_non_utf8_stem_is_still_tsx() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"src/\xff.tsx"));
        assert_eq!(
            kind_of_path(&FileKind::Source("typescript"), path),
            Ok(Kind::Comments(Language::Tsx))
        );
    }

    #[rstest]
    #[case::html(FileKind::Html, Kind::Html)]
    #[case::text(FileKind::Text, Kind::Markdown)]
    fn html_reads_as_html_and_text_as_markdown(#[case] kind: FileKind, #[case] want: Kind) {
        assert_eq!(kind_of_file(&kind, "a"), Ok(want));
    }

    #[rstest]
    #[case::python("code-comments", "python", Some(Kind::Comments(Language::Python)))]
    #[case::typescript(
        "code-comments",
        "typescript",
        Some(Kind::Comments(Language::TypeScript))
    )]
    #[case::unknown("code-comments", "no-such-language", None)]
    #[case::markdown("prose", "markdown", Some(Kind::Markdown))]
    #[case::html("prose", "html", Some(Kind::Html))]
    #[case::text("prose", "text", Some(Kind::Markdown))]
    #[case::prose_python("prose", "python", None)]
    fn stdin_kind_follows_mode_and_language(
        #[case] mode: &'static str,
        #[case] language: &str,
        #[case] want: Option<Kind>,
    ) {
        let plan = StdinPlan {
            mode,
            language: language.to_owned(),
        };
        assert_eq!(kind_of_language(&plan).ok(), want);
    }
}
#[cfg(test)]
mod skip_tests {
    use super::*;
    use rstest::rstest;
    use slopvac_model::PositionError;
    use slopvac_parse::ParseError;
    use slopvac_pcre2::MatchError;
    use slopvac_text::TextError;

    /// Every `EngineError` variant. The enum is `#[non_exhaustive]` across crates, so the
    /// compiler cannot force this list to grow: add a case when the engine adds a variant.
    #[rstest]
    #[case::parse(EngineError::from(ParseError::Mdx("x".into())), "lint-failed")]
    #[case::text(
        EngineError::from(TextError::from(MatchError::MatchLimit { limit: 1 })),
        "lint-failed"
    )]
    #[case::rule_match(
        EngineError::RuleMatch {
            rule: slopvac_model::RuleId::new("core:cat.bomb").expect("a valid rule id"),
            source: TextError::from(MatchError::MatchLimit { limit: 1 }),
        },
        "lint-failed"
    )]
    #[case::context(EngineError::Context("x".into()), "lint-failed")]
    #[case::position(EngineError::from(PositionError::PastEnd(9)), "lint-failed")]
    #[case::bad_range(EngineError::BadRange("x".into()), "lint-failed")]
    #[case::tag_lookup_budget(
        EngineError::TagLookupBudget { limit: 16_384 },
        "context-budget-exceeded"
    )]
    #[case::tag_build_budget(
        EngineError::TagBuildBudget { limit: 65_536 },
        "context-budget-exceeded"
    )]
    #[case::sentence_budget(
        EngineError::SentenceBudget { limit: 65_536 },
        "context-budget-exceeded"
    )]
    #[case::cell_budget(
        EngineError::CellBudget { limit: 65_536 },
        "context-budget-exceeded"
    )]
    #[case::terms(EngineError::Terms("x".into()), "lint-failed")]
    #[case::internal(EngineError::Internal("x".into()), "lint-failed")]
    fn an_engine_error_leaves_the_file_unchecked_and_the_run_incomplete(
        #[case] err: EngineError,
        #[case] code: &str,
    ) {
        let mut run = Run::default();
        run.skip_engine_error("docs/a.md", &err);

        let codes: Vec<&str> = run.incomplete.iter().map(|e| e.code).collect();
        assert_eq!(codes, [code]);
        assert_eq!(run.notices.len(), 1);
        assert_eq!(run.notices[0].code.as_str(), code);
        assert_eq!(run.notices[0].level, NoticeLevel::Warning);
        assert_eq!(run.notices[0].path.as_deref(), Some("docs/a.md"));
    }

    #[rstest]
    #[case::tags(EngineError::TagBuildBudget { limit: 70_000 }, "tags", 70_000)]
    #[case::sentences(EngineError::SentenceBudget { limit: 71_000 }, "sentences", 71_000)]
    #[case::table_cells(EngineError::CellBudget { limit: 72_000 }, "table-cells", 72_000)]
    #[case::tag_lookups(EngineError::TagLookupBudget { limit: 17_000 }, "tag-lookups", 17_000)]
    fn a_budget_refusal_names_its_budget_limit_and_file_in_the_notice_data(
        #[case] err: EngineError,
        #[case] budget: &str,
        #[case] limit: u64,
    ) {
        let mut run = Run::default();
        run.skip_engine_error("docs/a.md", &err);

        let data = &run.notices[0].data;
        assert_eq!(data["budget"], budget);
        assert_eq!(data["limit"], limit);
        assert_eq!(data["path"], "docs/a.md");
        // The error the run returns carries the same detail as the notice.
        let bare = run.notices[0].clone().with_data(serde_json::Map::new());
        let carried = run.incomplete[0].notice_with_data(bare).data;
        assert_eq!(
            serde_json::Value::Object(carried),
            serde_json::json!({"budget": budget, "limit": limit, "path": "docs/a.md"})
        );
    }

    /// A context failure holds a pattern with a backslash and a newline. The engine error keeps
    /// the raw text: the notice carries it as it is, and stderr gets it escaped once.
    #[test]
    fn a_context_failure_is_raw_in_the_notice_and_escaped_once_on_stderr() {
        let err = EngineError::Context("pattern `\\d+\n` failed while matching".into());
        let mut run = Run::default();
        run.skip_engine_error("docs/a.md", &err);

        assert_eq!(
            run.notices[0].message.as_str(),
            "docs/a.md: context tagger failed: pattern `\\d+\n` failed while matching"
        );
        assert_eq!(
            run.incomplete[0].message,
            "docs/a.md: context tagger failed: pattern `\\\\d+\\u{a}` failed while matching"
        );
    }
}

#[cfg(test)]
mod fix_tests {
    use super::*;
    use slopvac_engine::Settings;
    use slopvac_model::{GenreRef, GenreResult, GenreSource};

    #[test]
    fn the_report_uses_the_text_the_fix_read_even_when_it_wrote_nothing() {
        // The file changed after the run read it. The fix read the new text and found
        // nothing to write, so the report must still describe the new text.
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical root");
        let path = root.join("a.md");
        std::fs::write(&path, "# New\n").expect("write");
        let mut items = vec![Item {
            shown: "a.md".to_owned(),
            text: "# Old\n".to_owned(),
            kind: Kind::Markdown,
            config: None,
            dir: Some(root.clone()),
            path: Some(path),
            operand: None,
            container: None,
            extracted: None,
            unrouted: false,
        }];
        let request = LintRequest {
            root,
            targets: Vec::new(),
            stdin: None,
            stdin_plan: None,
            stdin_identity: None,
            config: None,
            mode: None,
            overrides: crate::lint_settings::Overrides::default(),
            fix: true,
            dry_run: false,
            out: None,
            offline: false,
            binary_clock: None,
            diff_scope: None,
            upgrade: slopvac_config::UpgradeHelp::default(),
            reporter: None,
            run_mode: None,
        };
        let engine = Engine::new(
            Vec::new(),
            Settings::new(
                NonEmptyString::new("normal").expect("profile"),
                GenreResult {
                    id: GenreRef::new("reference").expect("genre"),
                    source: GenreSource::Default,
                    reasons: Vec::new(),
                },
            ),
        )
        .expect("engine");
        let held = Root::open(&request.root);
        let context = FixContext {
            dry_run: false,
            base: &request.root,
            fixers: None,
            root: &held,
            engine: &engine,
            relatives: &[None],
            declared: &[None],
            changed: &crate::diff_scope::ItemRanges::default(),
        };
        let mut run = Run::default();

        let keep = fix_group(&context, &[0], &mut items, &mut run);

        assert_eq!(keep, [true]);
        assert_eq!(items[0].text, "# New\n");
    }
    #[test]
    fn a_fix_that_failed_gives_a_reason_for_each_kind_of_failure() {
        let io = |source| FixError::Io {
            path: "a.md".to_owned(),
            source,
        };
        assert_eq!(
            fix_failure_reason(FixError::NotUtf8("a.md".to_owned())),
            "not valid UTF-8"
        );
        assert_eq!(
            fix_failure_reason(io(std::io::Error::other(AclCheckFailed))),
            "the access control list check failed"
        );
        assert_eq!(
            fix_failure_reason(io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied
            ))),
            "permission denied"
        );
    }

    #[test]
    fn a_fix_failure_that_is_not_io_gives_a_fixed_reason_with_no_engine_text() {
        let rst = FixError::Rst(slopvac_engine::rst::RstError::ConverterMissing {
            detail: "/secret/python".to_owned(),
        });
        assert_eq!(
            fix_failure_reason(rst),
            "the reStructuredText converter could not read the file"
        );
        let parse = FixError::Parse(slopvac_parse::ParseError::Parser);
        assert_eq!(fix_failure_reason(parse), "the file did not parse");
    }

    #[test]
    fn an_unrecognised_io_error_gives_its_kind_and_none_of_its_text() {
        let reason = fix_failure_reason(FixError::Io {
            path: "a.md".to_owned(),
            source: std::io::Error::other("no free temporary name for /secret/dir"),
        });
        assert_eq!(reason, "other error");
    }
}

#[cfg(test)]
mod input_phrase_tests {
    use super::*;

    /// A discovered source language with no engine parser is not reachable from the command
    /// line, because discovery and the engine share one list. The sentence is the one main
    /// holds at `kind_of_file`.
    #[test]
    fn a_language_without_a_parser_is_refused_with_its_sentence() {
        assert_eq!(
            kind_of_file(&FileKind::Source("nonesuch"), "a.nonesuch").err(),
            Some("this language has no engine parser yet")
        );
    }

    #[test]
    fn a_failure_notice_with_an_empty_message_reads_lint_failed() {
        let notice = failure_notice(&CliError::from_text("input-unreadable", ""), Path::new("."));
        assert_eq!(notice.message.to_string(), "lint failed");
        assert_eq!(notice.code.to_string(), "input-unreadable");
    }

    #[test]
    fn a_failure_notice_with_a_code_that_is_not_kebab_case_takes_the_lint_failed_code() {
        let notice = failure_notice(&CliError::from_text("Not Kebab", "refused"), Path::new("."));
        assert_eq!(notice.code.to_string(), "lint-failed");
        assert_eq!(notice.message.to_string(), "refused");
    }
}

#[cfg(test)]
mod parser_failure_tests {
    use super::*;

    /// A refused config whose first diagnostic is a failure of the parser: the diagnostic of
    /// malformed TOML, marked as caused by no position.
    fn parser_failure() -> ConfigError {
        let mut err = slopvac_config::check_text("slopvac.toml", "a = \n".to_owned())
            .expect_err("malformed TOML is refused");
        if let ConfigError::Rejected(rejected) = &mut err {
            rejected.diagnostics[0].located = false;
        }
        err
    }

    /// A failure of the parser keeps `config-parse` and names the file with no line or column,
    /// where malformed TOML names both.
    #[test]
    fn a_parser_failure_is_config_parse_with_no_invented_position() {
        let located = config_error(
            &slopvac_config::check_text("slopvac.toml", "a = \n".to_owned()).unwrap_err(),
            Path::new("."),
        );
        let unplaced = config_error(&parser_failure(), Path::new("."));
        assert_eq!(unplaced.code, "config-parse");
        assert_eq!(located.code, "config-parse");
        let pointer = |m: &str| {
            m.lines()
                .find(|l| l.contains("slopvac.toml"))
                .map(str::to_owned)
        };
        let located_pointer = pointer(&located.message).expect("a pointer line");
        let unplaced_pointer = pointer(&unplaced.message).expect("a pointer line");
        assert!(
            located_pointer.matches(':').count() >= 2,
            "{located_pointer}"
        );
        assert!(!unplaced_pointer.contains(':'), "{unplaced_pointer}");
    }
}

#[cfg(test)]
mod config_dirs_tests {
    use super::*;

    /// How many `code` notices the run reported, with a path or without.
    fn notice_count(run: &Run, code: &str) -> usize {
        run.notices
            .iter()
            .filter(|notice| notice.code.as_str() == code)
            .count()
    }

    /// `outer/` warns on an unknown rule; the named operand `outer/child/` has its own config,
    /// which does not extend it. Returns the root and the request that lints `outer/child`.
    fn tree(dir: &Path) -> (PathBuf, LintRequest) {
        let root = std::fs::canonicalize(dir).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        std::fs::create_dir_all(root.join("outer/child")).expect("dirs");
        std::fs::write(
            root.join("outer/slopvac.toml"),
            "schema_version = 3\n[rules]\n\"core:nope.outer\" = \"off\"\n",
        )
        .expect("outer config");
        std::fs::write(
            root.join("outer/child/slopvac.toml"),
            "schema_version = 3\n",
        )
        .expect("child config");
        std::fs::write(root.join("outer/child/x.md"), "# Title\n").expect("doc");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("outer/child")],
            ..LintRequest::default()
        };
        (root, request)
    }

    /// Review r4, P1 #1: the directories are computed once. A named child directory renamed
    /// after the plugin sets loaded and before validation does not make validation check its
    /// parent, whose warning would then reach a report the parent never took part in.
    #[test]
    fn validation_checks_the_directories_that_discovery_froze() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (root, request) = tree(dir.path());
        let mut run = Run::default();
        let (from, to) = (root.join("outer/child"), root.join("outer/moved"));
        let renamed = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = std::rc::Rc::clone(&renamed);
        before_validation::set(Box::new(move || {
            std::fs::rename(&from, &to).expect("rename the operand");
            seen.set(true);
        }));

        let _ = prepare(&request, &mut run, Purpose::Match);

        assert!(renamed.get(), "preparation reached validation");
        assert_eq!(
            notice_count(&run, "config-unknown-rule"),
            0,
            "{:?}",
            run.notices
        );
    }

    /// The control: without the rename, `outer/`'s config is not checked either, so the test
    /// above tells the frozen map from a recomputed one.
    #[test]
    fn a_named_child_directory_does_not_check_its_parent_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (_root, request) = tree(dir.path());
        let mut run = Run::default();

        let (_, items) = prepare(&request, &mut run, Purpose::Match).expect("the run prepares");

        assert_eq!(items.len(), 1);
        assert_eq!(notice_count(&run, "config-unknown-rule"), 0);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    /// Review r2, P2: aliases merge after the suffix selection. One glob matches `c/a.aaa` and
    /// `c/b.adoc`, a link to it; the config of `c/` maps `.adoc` only. The file is linted once,
    /// by the alias whose suffix its config maps, and no alias is skipped.
    #[cfg(unix)]
    #[test]
    fn a_glob_keeps_the_alias_that_the_config_of_its_target_maps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        std::fs::create_dir_all(root.join("c")).expect("dir");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("root config");
        std::fs::write(
            root.join("c/slopvac.toml"),
            "schema_version = 3\n\n[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n",
        )
        .expect("child config");
        std::fs::write(root.join("c/a.aaa"), "text\n").expect("file");
        std::os::unix::fs::symlink("a.aaa", root.join("c/b.adoc")).expect("link");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("c/[ab].*")],
            ..LintRequest::default()
        };
        let configs = configs_of(&request).expect("configs");

        let (targets, _) = discover_targets(&request, &configs);

        let found = targets[0].as_ref().expect("discovery");
        let files: Vec<&Path> = found.files.iter().map(|(f, _)| f.path.as_path()).collect();
        assert_eq!(files, [root.join("c/b.adoc")]);
        let skipped: Vec<&Path> = found
            .skipped
            .iter()
            .map(|(s, _)| s.path.as_path())
            .collect();
        assert!(skipped.is_empty(), "{skipped:?}");
    }

    /// A named link is selected by the config of the file it resolves to: only `c/` maps
    /// `.adoc`, so `link.adoc` at the root, which points into `c/`, is kept, and `c/back.adoc`,
    /// which points to the root, is skipped.
    #[cfg(unix)]
    #[test]
    fn a_named_link_is_selected_by_the_config_of_its_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        std::fs::create_dir_all(root.join("c")).expect("dir");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("root config");
        std::fs::write(
            root.join("c/slopvac.toml"),
            "schema_version = 3\n\n[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n",
        )
        .expect("child config");
        std::fs::write(root.join("page.adoc"), "text\n").expect("root file");
        std::fs::write(root.join("c/page.adoc"), "text\n").expect("child file");
        std::os::unix::fs::symlink("c/page.adoc", root.join("link.adoc")).expect("link");
        std::os::unix::fs::symlink("../page.adoc", root.join("c/back.adoc")).expect("back");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("link.adoc"), root.join("c/back.adoc")],
            ..LintRequest::default()
        };
        let configs = configs_of(&request).expect("configs");

        let (targets, _) = discover_targets(&request, &configs);

        let kept: Vec<Vec<&Path>> = targets
            .iter()
            .map(|t| {
                let found = t.as_ref().expect("discovery");
                found.files.iter().map(|(f, _)| f.path.as_path()).collect()
            })
            .collect();
        assert_eq!(kept, [vec![root.join("link.adoc")], vec![]]);
        let skipped: Vec<&Path> = targets[1]
            .as_ref()
            .expect("discovery")
            .skipped
            .iter()
            .map(|(_, r)| r.path.as_path())
            .collect();
        assert_eq!(skipped, [root.join("page.adoc")]);
    }

    /// Two names of one file that no config maps are skipped once, by the first name.
    #[cfg(unix)]
    #[test]
    fn two_unmapped_names_of_one_file_are_skipped_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        std::fs::create_dir_all(root.join("c")).expect("dir");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("root config");
        std::fs::write(root.join("c/a.aaa"), "text\n").expect("file");
        std::os::unix::fs::symlink("a.aaa", root.join("c/b.adoc")).expect("link");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("c/[ab].*")],
            ..LintRequest::default()
        };
        let configs = configs_of(&request).expect("configs");

        let (targets, _) = discover_targets(&request, &configs);

        let found = targets[0].as_ref().expect("discovery");
        assert!(found.files.is_empty());
        let skipped: Vec<&Path> = found
            .skipped
            .iter()
            .map(|(s, _)| s.path.as_path())
            .collect();
        assert_eq!(skipped, [root.join("c/a.aaa")]);
    }
}

#[cfg(test)]
mod explain_budget_tests {
    use super::*;

    /// `lint --explain-config` checks the plugin-hosts limit for a binary input that `[formats]`
    /// maps to an extractor: 9 routed code plugins make the input incomplete with the
    /// `{budget, limit, path}` of the limit, and explain nothing, before any plugin is read.
    #[test]
    fn explain_config_reports_the_plugin_hosts_limit_with_its_data() {
        use std::fmt::Write as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        let mut config = String::from("schema_version = 3\n");
        let mut routes = Vec::new();
        for i in 0..9 {
            write!(
                config,
                "[[plugins]]\nid = \"p{i}\"\nsource = \"plugins/p{i}\"\n"
            )
            .expect("write");
            routes.push(format!("\"p{i}:t\""));
        }
        let routes = routes.join(", ");
        write!(
            config,
            "[hooks]\ntaggers = [{routes}]\n\n[formats]\ndocx = \"p0:office\"\n"
        )
        .expect("write");
        std::fs::write(root.join("slopvac.toml"), config).expect("config");
        std::fs::write(root.join("a.docx"), "PK not a real archive").expect("input");
        let request = LintRequest {
            root: root.clone(),
            targets: vec![root.join("a.docx")],
            ..LintRequest::default()
        };

        let outcome = EngineLinter.explain_config(&request);

        let budgets: Vec<Option<&slopvac_model::NoticeData>> = outcome
            .incomplete
            .iter()
            .filter(|e| e.code == "config-budget-exceeded")
            .map(|e| e.data.as_deref())
            .collect();
        let want =
            slopvac_model::NoticeData::config_budget_exceeded("plugin-hosts", 8, "slopvac.toml");
        assert_eq!(budgets, [Some(&want)], "{:?}", outcome.incomplete);
        assert!(outcome.inputs.is_empty());
    }

    /// Review r3, P1: per-set execution reads only the inputs of the set. `N` inputs under `N`
    /// configs whose `[formats]` maps a built-in extractor make `N` sets, which the plugin-set
    /// limit does not cap, as no plugin loads. The run enumerates the project roots once and
    /// holds `N` probe slots over all its sets, for `lint --explain-config` and for `lint`; a
    /// rescan of the whole run per set gives `N` enumerations and `N * N` slots.
    #[test]
    fn per_set_execution_reads_only_the_inputs_of_each_set() {
        const N: usize = 8;
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("ceiling");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("root config");
        let mut targets = Vec::new();
        for i in 0..N {
            let sub = root.join(format!("d{i:02}"));
            std::fs::create_dir_all(&sub).expect("dir");
            std::fs::write(
                sub.join("slopvac.toml"),
                "schema_version = 3\n\n[formats]\ndocx = \"core:office\"\n",
            )
            .expect("config");
            std::fs::write(sub.join("a.md"), "Plain text.\n").expect("input");
            targets.push(sub.join("a.md"));
        }
        let request = LintRequest {
            root: root.clone(),
            targets,
            ..LintRequest::default()
        };
        probe_tally::take();
        reporter::key_tally::take();

        let explained = EngineLinter.explain_config(&request);
        let explain_tally = probe_tally::take();
        let explain_keys = reporter::key_tally::take();
        let linted = EngineLinter.lint(&request);
        let lint_tally = probe_tally::take();
        let lint_keys = reporter::key_tally::take();

        assert!(explained.refusal.is_none(), "{:?}", explained.incomplete);
        assert_eq!(explained.inputs.len(), N, "{:?}", explained.incomplete);
        assert_eq!(explain_tally, (1, N));
        assert_eq!(linted.documents, N, "{:?}", linted.incomplete);
        assert_eq!(lint_tally, (1, N));
        // Each participant's key is built a constant number of times, not once per earlier
        // participant: N files under N configs build at most 2N keys in each command.
        assert!(explain_keys <= 2 * N, "explain built {explain_keys} keys");
        assert!(lint_keys <= 2 * N, "lint built {lint_keys} keys");
    }
}
