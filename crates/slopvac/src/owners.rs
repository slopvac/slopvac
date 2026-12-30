//! Commands whose logic lives in an owner crate: `terms`, `genre`, `validate`, `setup`,
//! `prime`, `review` and `claims`. Each owner exposes `command()` and a run function; this module maps their
//! results and errors onto the CLI's exit codes and error codes (policies.md, 3.5) and
//! keeps absolute paths out of every message (policies.md, 1.7).

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use slopvac_agents::claims;
use slopvac_agents::review::{self, ReviewEnv};
use slopvac_agents::{AgentsError, prime, setup};
use slopvac_config::{Discovery, LoadedConfig, UpgradeHelp};
use slopvac_engine::Input;
use slopvac_messages::Catalog as _;
use slopvac_terms::TermsError;

use crate::cli_messages::IoMessage;
use crate::engine::plugin_sets::PluginSets;
use crate::errors::CliError;
use crate::lint_settings::{DocumentLayers, Overrides};
use crate::report::unattended::Channel;
use crate::rule_catalog::RunPlugins;
use crate::severity::messages::SeverityMessage;
use crate::{cli, engine, exit, redact};

mod messages;
mod terms_paths;
mod terms_write;
use messages::OwnersMessage;
pub use messages::message_entries;

/// An error with the code and the text of one entry.
fn owned(message: &OwnersMessage) -> CliError {
    CliError::from_catalog(message)
}

/// The `output-failed` error of a write that failed, with the sentence that says what.
fn output_failed(err: &std::io::Error) -> CliError {
    let sentence = OwnersMessage::OutputFailed {
        kind: err.kind().to_string(),
    };
    let refusal = IoMessage::OutputFailed {
        detail: slopvac_messages::render(&sentence),
    };
    CliError::from_catalog(&refusal)
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

pub(crate) fn write(out: &mut dyn Write, text: &str) -> Result<(), CliError> {
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|err| output_failed(&err))
}

/// A byte code from an owner crate's exit status.
fn exit_code(code: i32) -> u8 {
    u8::try_from(code).unwrap_or(exit::INCOMPLETE)
}

/// `path` as it shows: a URL redacted and kept out of the path form that would fold its `://`
/// to `:/`, as `lint` shows it, and any other path relative to the working directory.
fn shown(path: &str) -> String {
    crate::lint_terms::url_label(Path::new(path))
        .unwrap_or_else(|| redact::shown_path(Path::new(path), &cwd()))
}

/// [`shown`], escaped once for the terminal, for a message that is not escaped after it is built.
fn shown_escaped(path: &str) -> String {
    slopvac_sanitize::line(&shown(path))
}

/// The code of a terms file that cannot be read, from its catalog entry.
pub(crate) fn terms_io_code() -> &'static str {
    OwnersMessage::TermsIo {
        detail: String::new(),
    }
    .code()
}

/// The refusal of `err` under the code that `slopvac terms` gives it, with its path shown
/// relative to the working directory. A file newer than this build has `upgrade` as its help.
pub(crate) fn terms_error(err: &TermsError, upgrade: &UpgradeHelp) -> CliError {
    let (TermsError::Io { path, .. }
    | TermsError::TooLarge { path, .. }
    | TermsError::Parse { path, .. }
    | TermsError::MissingSchemaVersion { path }
    | TermsError::SchemaVersion { path, .. }
    | TermsError::UnknownKey { path, .. }
    | TermsError::Entry { path, .. }
    | TermsError::Write { path, .. }) = err;
    // The owner's own wording, with its path (carried as data) replaced whole.
    let message = err.to_string().replace(path.as_str(), &shown_escaped(path));
    let mut detail = redact::redact_root(&message, &cwd());
    if err.is_newer_version() {
        detail.push('\n');
        detail.push_str(&slopvac_messages::render(&SeverityMessage::Help));
        detail.push(' ');
        detail.push_str(upgrade.text());
    }
    match err {
        // The terms crate owns the code of an oversized file.
        TermsError::TooLarge { code, .. } => CliError::from_text(code, detail),
        TermsError::Io { .. } => owned(&OwnersMessage::TermsIo { detail }),
        TermsError::Parse { .. } => owned(&OwnersMessage::TermsParse { detail }),
        TermsError::MissingSchemaVersion { .. } => {
            owned(&OwnersMessage::TermsMissingSchemaVersion { detail })
        }
        TermsError::SchemaVersion { .. } => owned(&OwnersMessage::TermsSchemaVersion { detail }),
        TermsError::UnknownKey { .. } => owned(&OwnersMessage::TermsUnknownKey { detail }),
        TermsError::Entry { .. } => owned(&OwnersMessage::TermsEntry { detail }),
        TermsError::Write {
            problem: slopvac_terms::WriteProblem::Conflict,
            ..
        } => owned(&OwnersMessage::TermsWriteConflict { detail }),
        TermsError::Write { .. } => owned(&OwnersMessage::TermsWriteUnsafe { detail }),
    }
}

/// Name an owner's error from its fields. Every path the owner reports is relative to the
/// project `root`; it is joined to `root` and shown through `shown_path`, so it reads relative
/// to the run root or as `<external>/<file name>` outside it (policies.md, 1.7).
pub(crate) fn agents_error(err: &AgentsError, root: &Path) -> CliError {
    let mut error = CliError::from_text(err.code(), agents_message(err, root));
    // The report notice of a budget refusal names the input as it is: each report format
    // escapes the notice for its own output, and only stderr shows the escaped name.
    if let AgentsError::InputBudget { shown, source } = err {
        error = error.with_report_message(&slopvac_messages::render(&OwnersMessage::InputBudget {
            shown: shown.clone(),
            detail: source.to_string(),
        }));
    }
    if let AgentsError::WorkBudget {
        shown: Some(shown), ..
    } = err
    {
        error = error.with_report_message(&slopvac_messages::render(&OwnersMessage::InputBudget {
            shown: shown.clone(),
            detail: err.to_string(),
        }));
    }
    // A budget refusal carries its data only with the input it names: the data of
    // `context-budget-exceeded` is the budget, the limit and the path together, or none.
    // Without a path the message still names the budget and the limit.
    match (err.budget(), err.input_path()) {
        (Some((budget, limit)), Some(path)) => error.with_data(
            slopvac_model::NoticeData::context_budget_exceeded(budget, limit as u64, path),
        ),
        _ => error,
    }
}

fn agents_message(err: &AgentsError, root: &Path) -> String {
    let cwd = cwd();
    // Every path in an `AgentsError` is relative to the root the caller passed. An absolute
    // path (a file the user named on the command line) replaces the root in `join`.
    let path = |p: &Path| slopvac_sanitize::line(&redact::shown_path(&root.join(p), &cwd));
    let say = |message: OwnersMessage| slopvac_messages::render(&message);
    match err {
        AgentsError::UnsafeTarget(target) => say(OwnersMessage::UnsafeTarget {
            path: path(Path::new(target)),
        }),
        AgentsError::MalformedMarkers(p) => say(OwnersMessage::MalformedMarkers { path: path(p) }),
        AgentsError::UnclosedFence(p) => say(OwnersMessage::UnclosedFence { path: path(p) }),
        AgentsError::Partial { changed, source } => say(OwnersMessage::Partial {
            message: agents_message(source, root),
            changed: changed
                .iter()
                .map(|c| path(Path::new(c)))
                .collect::<Vec<_>>()
                .join(", "),
        }),
        AgentsError::Text(e) => say(OwnersMessage::TextFailed {
            detail: e.to_string(),
        }),
        AgentsError::Context(e) => e.to_string(),
        AgentsError::InputBudget { shown, source } => say(OwnersMessage::InputBudget {
            shown: slopvac_sanitize::line(shown),
            detail: source.to_string(),
        }),
        AgentsError::WorkBudget {
            shown: Some(shown), ..
        } => say(OwnersMessage::InputBudget {
            shown: slopvac_sanitize::line(shown),
            detail: err.to_string(),
        }),
        AgentsError::WorkBudget { shown: None, .. } => err.to_string(),
        AgentsError::NotUtf8(p) => say(OwnersMessage::NotUtf8 { path: path(p) }),
        AgentsError::Conflict(p) => say(OwnersMessage::Conflict { path: path(p) }),
        AgentsError::NotManaged(p) => say(OwnersMessage::NotManaged { path: path(p) }),
        AgentsError::Io { path: p, source } => say(OwnersMessage::Io {
            path: path(p),
            detail: source.to_string(),
        }),
        // The label was classified when the error was made: show it, never resolve it again.
        AgentsError::IoNamed { label, source } => say(OwnersMessage::Io {
            path: slopvac_sanitize::line(label),
            detail: source.to_string(),
        }),
        AgentsError::Usage(m) | AgentsError::Coded { message: m, .. } => m.clone(),
        // The config crate's rendered text, which leads with its own `error[code]:` and names
        // paths as the user typed them.
        AgentsError::Config { code, source } => {
            let rendered = source.diagnostics();
            // The config crate's text leads with `error[<code>]: `. The same entry gives the
            // prefix, and the space is layout.
            let prefix = format!(
                "{} ",
                slopvac_messages::render(&SeverityMessage::LaterCode {
                    code: code.to_string(),
                })
            );
            let body = rendered.strip_prefix(&prefix).unwrap_or(&rendered);
            // Replace each path the owner named, whole, and redact the raw text, then escape
            // the rendered diagnostic once, keeping its layout newlines.
            let mut body = body.to_owned();
            for named in source.paths() {
                body = body.replace(named.as_str(), &shown(&named));
            }
            slopvac_sanitize::terminal(&redact::redact_absolute(&body, &cwd))
        }
    }
}

/// `slopvac terms`. A file newer than this build is refused with `upgrade` as the help.
///
/// Without `--files`, `check` and `suggest` read, for each document, the terms files that `lint`
/// reads for it (config.md, section 1.2): those of its nearest config, or of the `--config` file
/// for every document, with the `[[overrides]]` blocks that match it. `list` and `search` read
/// the files of the config of the working directory, or of the `--config` file, outside every
/// override. A command that changes a file needs one default file, `.slopvac/terms.toml` at the
/// root of that config, so it stops with a usage error under a config that lists files, in a
/// working directory under no config, and, for `add`, `remove` and `import`, under a config
/// whose override scopes `terms.files`; it writes nothing. `suggest --accept` without `--files`
/// also stops when a file it reads does not read that default file, before it takes the lock.
/// Every write goes through `terms_write::Confined`.
pub fn terms(
    m: &ArgMatches,
    upgrade: &UpgradeHelp,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let root = cwd();
    let explicit = terms_config_flag(m);
    let discovery = Discovery::new(crate::lint_settings::presets()).with_upgrade(upgrade.clone());
    let config = match explicit.as_deref() {
        Some(given) => discovery.explicit_in(&root, given).map(Some),
        None => discovery.nearest(&root),
    }
    .map_err(|e| engine::config_error(&e, &root))?;
    let target = terms_project(m, &root, config.as_deref())?;
    // Under `--config`, every walked file takes that config, as in `lint --config`.
    let mut walk = terms_paths::Walk::new(&root, discovery, config.filter(|_| explicit.is_some()));
    // An implicit accept writes the default file, so every file it reads must read that file.
    if let Some(file) = implicit_accept(m, &target) {
        walk = walk.accepting_into(file);
        accept_check(m, &walk, upgrade)?;
    }
    run_walked(m, &root, &target, walk, upgrade, out, err_out)
}

/// Whether the `terms` command `m` may change a file.
fn writes(m: &ArgMatches) -> bool {
    m.subcommand()
        .is_some_and(|(name, sub)| slopvac_terms::cli::writes(name, sub))
}

/// The terms files whose slow patterns the `terms` command `m` warns of on stderr: the
/// `--files` it names, else the files that `lint` reads under `config` outside every override.
/// A command that may change a file warns from the text it wrote instead
/// ([`warn_slow_written`]), so nothing reads its target before the lock and the containment
/// check: it has none.
fn slow_warning_files(m: &ArgMatches, root: &Path, config: Option<&LoadedConfig>) -> Vec<PathBuf> {
    if writes(m) {
        return Vec::new();
    }
    let named: Option<Vec<PathBuf>> = m
        .subcommand()
        .and_then(|(_, sub)| sub.try_get_many::<String>("files").ok().flatten())
        .map(|files| files.map(|f| root.join(f)).collect());
    named
        .or_else(|| config.map(crate::lint_terms::config_terms_files))
        .unwrap_or_default()
}

/// Write the `term-pattern-slow` warning of each slow pattern of `files`, once each, to
/// `err_out`. A file that the command read and checked, as `checked` records it, warns from
/// that read; another file is read here.
fn warn_slow_read(
    files: &[PathBuf],
    checked: &[(PathBuf, Vec<String>)],
    root: &Path,
    err_out: &mut dyn Write,
) {
    for line in crate::lint_terms::slow_pattern_warnings(files, checked, root) {
        // A warning that cannot be written leaves the command's own output and exit code alone.
        let _ = writeln!(err_out, "{line}");
    }
}

/// Write the `term-pattern-slow` warning of each slow pattern of the text that `saver` wrote,
/// once each, to `err_out`. That text is what the command checked against its read of the file,
/// confined to its root and under its lock.
fn warn_slow_written(saver: &terms_write::Confined, root: &Path, err_out: &mut dyn Write) {
    let mut seen = std::collections::BTreeSet::new();
    for (path, text) in saver.written() {
        let shown = crate::lint_terms::shown_terms_file(&path, root);
        let Ok(set) = slopvac_terms::TermsFile::parse(&shown, &text)
            .and_then(|file| crate::lint_terms::check_patterns(&shown, &file))
        else {
            continue;
        };
        for pattern in set.slow().iter().filter(|p| seen.insert(p.place.clone())) {
            let notice = pattern.notice();
            // A warning that cannot be written leaves the command's output and exit code alone.
            let _ = writeln!(err_out, "warning[{}]: {}", notice.code, notice.message);
        }
    }
}

/// Run the `terms` command `m` in `root` on the files of `walk`, after an implicit accept has
/// checked them: the run reads the files of that check. A command that wrote a file warns of
/// its slow patterns on `err_out`.
fn run_walked(
    m: &ArgMatches,
    root: &Path,
    target: &TermsTarget,
    walk: terms_paths::Walk<'_>,
    upgrade: &UpgradeHelp,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let named = m
        .subcommand()
        .is_some_and(|(_, sub)| sub.try_get_many::<String>("files").ok().flatten().is_some());
    let saver = terms_write::Confined::new(match &target.default {
        _ if named => terms_write::WriteTarget::Named,
        Some((file, config_root)) => {
            terms_write::WriteTarget::default_in(file.clone(), config_root)
        }
        None => terms_write::WriteTarget::None,
    });
    hold_target(m, root, target, &saver).map_err(|e| terms_error(&e, upgrade))?;
    // The warnings of each terms file that the command read and checked, by path: none for a
    // file whose patterns it refused.
    let checked: std::cell::RefCell<Vec<(PathBuf, Vec<String>)>> = std::cell::RefCell::default();
    let result = {
        let expand = |path: &str| walk.expand(path);
        let dictionary = |path: &Path| walk.dictionary_of(path);
        // Each terms file that the command reads has its patterns compiled as `lint` compiles
        // them, so a pattern that `lint` refuses fails the command too. The slow patterns of
        // that read are the ones the command warns of.
        let patterns = |path: &Path, shown: &str, file: &slopvac_terms::TermsFile| {
            let set = crate::lint_terms::check_patterns(shown, file);
            let mut checked = checked.borrow_mut();
            if !checked.iter().any(|(read, _)| read == path) {
                let lines = set
                    .as_ref()
                    .map_or_else(|_| Vec::new(), crate::lint_terms::slow_warnings);
                checked.push((path.to_owned(), lines));
            }
            set.map(|_| ())
        };
        let source = slopvac_terms::cli::SuggestSource::new(
            &expand,
            slopvac_terms::cli::SUGGEST_INPUT_BYTES,
        )
        .with_dictionary(&dictionary)
        .with_pattern_check(&patterns);
        slopvac_terms::cli::run_in_project(m, root, &target.project, &saver, out, &source)
    };
    warn_slow_read(&target.slow_from, &checked.into_inner(), root, err_out);
    warn_slow_written(&saver, root, err_out);
    // A config that stopped the walk, or a file of another dictionary, is reported in place of
    // the terms error that stopped the run.
    if let Some(failure) = walk.failure() {
        return Err(failure);
    }
    result.map(exit_code).map_err(|e| terms_error(&e, upgrade))
}

/// The default file that `suggest --accept` without `--files` changes, when the command is one.
fn implicit_accept(m: &ArgMatches, target: &TermsTarget) -> Option<PathBuf> {
    match m.subcommand() {
        Some(("suggest", sub))
            if slopvac_terms::cli::writes("suggest", sub)
                && sub.get_many::<String>("files").is_none() =>
        {
            target.default.as_ref().map(|(file, _)| file.clone())
        }
        _ => None,
    }
}

/// Check the files an accept reads before the lock is taken, so a refusal leaves no lock file;
/// the walk keeps them for the run.
fn accept_check(
    m: &ArgMatches,
    walk: &terms_paths::Walk<'_>,
    upgrade: &UpgradeHelp,
) -> Result<(), CliError> {
    let operands = m
        .subcommand()
        .and_then(|(_, sub)| sub.get_many::<String>("paths"));
    for operand in operands.into_iter().flatten() {
        if let Err(e) = walk.expand(operand) {
            return Err(walk
                .take_failure()
                .unwrap_or_else(|| terms_error(&e, upgrade)));
        }
    }
    Ok(())
}

/// Take the lock of the file the command changes before the command reads it: the first
/// `--files` file, else the default file. A default file that leads outside its root is refused
/// here, before it is read, whatever it holds.
fn hold_target(
    m: &ArgMatches,
    root: &Path,
    target: &TermsTarget,
    saver: &terms_write::Confined,
) -> Result<(), TermsError> {
    let Some((name, sub)) = m.subcommand() else {
        return Ok(());
    };
    if !slopvac_terms::cli::writes(name, sub) {
        return Ok(());
    }
    let first = sub
        .try_get_many::<String>("files")
        .ok()
        .flatten()
        .and_then(|mut v| v.next())
        .map(|given| {
            let file = root.join(given);
            // A URL shows as its redacted form, before the path form folds its `://`.
            let shown = crate::lint_terms::url_label(Path::new(given))
                .unwrap_or_else(|| slopvac_fs::display_under_root(&file, root));
            (file, shown)
        });
    let default = || {
        target
            .default
            .as_ref()
            .map(|(f, _)| (f.clone(), slopvac_fs::display_under_root(f, root)))
    };
    match first.or_else(default) {
        Some((file, shown)) => saver.hold(&file, &shown),
        None => Ok(()),
    }
}

/// The `--config` of a `terms` command, given before or after its subcommand.
fn terms_config_flag(m: &ArgMatches) -> Option<PathBuf> {
    m.get_one::<PathBuf>("config")
        .or_else(|| {
            m.subcommand()
                .and_then(|(_, sub)| sub.try_get_one::<PathBuf>("config").ok().flatten())
        })
        .cloned()
}

/// The files of a `terms` command without `--files`, and its default file with the root of
/// the config it belongs to, when the command has one.
struct TermsTarget {
    project: slopvac_terms::cli::Project,
    default: Option<(PathBuf, PathBuf)>,
    /// The terms files whose slow patterns the command warns of ([`slow_warning_files`]).
    slow_from: Vec<PathBuf>,
}

/// The terms files of `terms` without `--files` under `config`, the `--config` file or the
/// config of the working directory `root`: what `lint` reads outside every override, and the
/// default file a change writes.
fn terms_project(
    m: &ArgMatches,
    root: &Path,
    config: Option<&LoadedConfig>,
) -> Result<TermsTarget, CliError> {
    let slow_from = slow_warning_files(m, root, config);
    let Some(config) = config else {
        let refusal = IoMessage::usage(&IoMessage::TermsNoConfig);
        let project = slopvac_terms::cli::Project::new(m, (Vec::new(), true), Err(refusal))?;
        return Ok(TermsTarget {
            project,
            default: None,
            slow_from,
        });
    };
    let shown = |path: &Path| redact::shown_path(path, root);
    // A change without a document has no one dictionary when an override scopes one.
    let documentless = matches!(m.subcommand(), Some(("add" | "remove" | "import", _)));
    let scoped = || {
        terms_paths::scoped_dictionary(config)
            .filter(|_| documentless)
            .map(|(source, block, files)| {
                IoMessage::usage(&IoMessage::TermsFilesScoped {
                    block: block.to_owned(),
                    config: source
                        .map_or_else(|| shown(&config.root.join("slopvac.toml")), |p| shown(&p)),
                    files,
                })
            })
    };
    let resolved = crate::lint_settings::resolve(
        config,
        Path::new("."),
        &DocumentLayers::default(),
        crate::lint_settings::presets(),
    );
    if resolved.get(&["terms", "files"]).is_none() {
        let file = config.root.join(slopvac_terms::cli::DEFAULT_FILE);
        let write = scoped().map_or_else(|| Ok(file.clone()), Err);
        let default = write.is_ok().then(|| (file.clone(), config.root.clone()));
        let project = slopvac_terms::cli::Project::new(m, (vec![file], false), write)?;
        return Ok(TermsTarget {
            project,
            default,
            slow_from,
        });
    }
    let read = crate::lint_terms::inputs(&resolved, config.project_root()).files;
    let file = config
        .dependencies()
        .first()
        .map_or_else(|| config.root.join("slopvac.toml"), Clone::clone);
    let refusal = if read.is_empty() {
        IoMessage::usage(&IoMessage::TermsFilesEmpty {
            config: shown(&file),
        })
    } else {
        IoMessage::usage(&IoMessage::TermsFilesListed {
            config: shown(&file),
            files: read
                .iter()
                .map(|p| crate::lint_terms::url_label(p).unwrap_or_else(|| shown(p)))
                .collect::<Vec<_>>()
                .join(", "),
        })
    };
    // One listed file is the unambiguous target, unless an override scopes another dictionary;
    // none or several have no default.
    let single = match read.as_slice() {
        [only] if crate::lint_terms::url_label(only).is_none() => Some(only.clone()),
        _ => None,
    };
    let (default, write) = match (single, scoped()) {
        (Some(_), Some(scoped)) => (None, Err(scoped)),
        (Some(only), None) => (Some((only.clone(), config.root.clone())), Ok(only)),
        (None, _) => (None, Err(refusal)),
    };
    let project = slopvac_terms::cli::Project::new(m, (read, true), write)?;
    Ok(TermsTarget {
        project,
        default,
        slow_from,
    })
}

/// `slopvac genre`: each file's genre as `slopvac lint` chooses it, through the same probe
/// engine, with the scores of every genre.
pub(crate) fn genre(
    m: &ArgMatches,
    network: &std::cell::Cell<Option<crate::preflight::Network>>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let root = cwd();
    let extra: Vec<Assigned> = slopvac_context::assignments(m)
        .map_err(|e| genre_error(m, e))
        .and_then(|blocks| {
            blocks
                .into_iter()
                .enumerate()
                .map(|(index, block)| Assigned::new(index + 1, block))
                .collect::<Result<Vec<_>, _>>()
        })?;
    let files: Vec<PathBuf> = m
        .get_many::<String>("files")
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .collect();
    // The inputs are the ones `lint` selects, through the same discovery, kind table,
    // exclusions and read; an input that `lint` refuses is refused here with lint's error.
    // Each input keeps the config and the catalogue that selection read it under, so the
    // run looks up no config of its own. The catalogues hold the genres of each config only:
    // `genre` preflights and calls no hook.
    let selection = engine::select_inputs(
        &engine::LintRequest {
            root: root.clone(),
            targets: files,
            ..engine::LintRequest::default()
        },
        engine::Hooks::Declare,
    )?;
    let run = GenreRun {
        sets: &selection.sets,
        root: &root,
        extra: &extra,
        roots: selection.roots,
    };
    let mut text = String::new();
    let mut failures = selection.refused;
    let refused_codes: Vec<&str> = failures.iter().map(|f| f.code).collect();
    // The notices `lint` gives with no error of their own, such as a named input that a config
    // excludes, as the text format shows them.
    let notes: Vec<String> = selection
        .notices
        .iter()
        .filter(|n| !refused_codes.contains(&n.code.as_str()))
        .map(slopvac_report::render_notice)
        .collect();
    for input in &selection.inputs {
        // `lint` reads only the comments of an input whose own config sets code-comments mode,
        // which `genre` cannot classify: it would score the code too.
        if input.config.as_ref().is_some_and(|(config, _)| {
            crate::lint_settings::config_mode(config) == slopvac_engine::Mode::CodeComments
        }) {
            failures.push(code_comments_input(&input.shown));
            continue;
        }
        // `genre` classifies plain text only: an input that `lint` reads through an extractor
        // is refused, not classified from text that `lint` does not lint.
        if input.read_by_extractor {
            failures.push(text_only(&input.shown));
            continue;
        }
        // A refused file has no result; the others are still reported, as `lint` does.
        if let Some(result) = genre_of(&run, input, &mut failures)? {
            text.push_str(&slopvac_context::render(&input.shown, &result));
        }
    }
    write(out, &text)?;
    // The network policy of the configs `lint` would take for the same inputs.
    network.set(selection.network);
    for note in &notes {
        let _ = writeln!(err_out, "{note}");
    }
    // A block that fails validation, or a file that is refused, is an error every time, as in
    // `lint`.
    for failure in &failures {
        let _ = writeln!(err_out, "{failure}");
    }
    Ok(if failures.is_empty() {
        exit::PASS
    } else {
        exit::INCOMPLETE
    })
}

/// What every file of one `slopvac genre` run shares.
struct GenreRun<'a> {
    /// The catalogues of the run's selection, one for each config.
    sets: &'a PluginSets,
    /// The working directory.
    root: &'a Path,
    /// The `--assign` blocks, which follow the config's `[[genres]]` blocks.
    extra: &'a [Assigned],
    /// The directories no RST interpreter is taken from, for every input of the run: the
    /// roots that `lint` computes for the same selection.
    roots: Vec<PathBuf>,
}

/// One `--assign` block, compiled once for the run.
struct Assigned {
    files: slopvac_config::FilesMatcher,
    genre: String,
}

impl Assigned {
    /// Compile block `position` (one-based). A pattern that does not compile is refused by its
    /// position and a fixed reason: the glob is a document path and is never echoed.
    fn new(position: usize, block: slopvac_context::GenreAssignment) -> Result<Self, CliError> {
        let files =
            slopvac_config::FilesMatcher::new(&block.files, Path::new("")).map_err(|_| {
                owned(&OwnersMessage::GenreFailed {
                    detail: slopvac_messages::render(&OwnersMessage::AssignGlobInvalid {
                        position,
                    }),
                })
            })?;
        Ok(Self {
            files,
            genre: block.genre,
        })
    }
}

/// The `--assign` blocks for the file at `cli_path` (see [`assign_path`]), as blocks the engine
/// resolves against the one document. A block that selects the file matches every path; one
/// that does not has no pattern and matches none, so each block keeps its place and the reason
/// names the option's own index. The `--assign` patterns match the path that the command line
/// gives, apart from the path that the config's blocks match.
fn assigned_for(extra: &[Assigned], cli_path: &str) -> Vec<slopvac_context::GenreAssignment> {
    extra
        .iter()
        .map(|a| slopvac_context::GenreAssignment {
            files: if a.files.is_match(Path::new(cli_path)) {
                vec!["**".to_owned()]
            } else {
                Vec::new()
            },
            genre: a.genre.clone(),
        })
        .collect()
}

/// The path of `input` that `--assign` patterns match: the path discovery found it by, as the
/// command line gives it, so a named link matches by its own name and not by the file it
/// resolves to. Standard input has none, and matches by its shown name.
fn assigned_name(input: &engine::SelectedInput) -> String {
    input.operand.as_deref().map_or_else(
        || input.shown.clone(),
        |operand| operand.to_string_lossy().into_owned(),
    )
}

/// The path that `--assign` patterns match, as the command line gives the file: relative to the
/// working directory, else the path as typed when it is relative, else the file name.
fn assign_path(path: &str, root: &Path) -> String {
    let path = Path::new(path);
    let relative = path
        .strip_prefix(root)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| path.is_relative().then(|| path.to_path_buf()))
        .or_else(|| path.file_name().map(PathBuf::from))
        .unwrap_or_default();
    engine::rel_text(&relative)
}

/// The genre of `input`, from the probe engine of its config, as `lint` chooses it. The front
/// matter is read under the config and the catalogue that `lint` selected the file under. Its
/// block errors are added to `failures`, and so is the refusal of a block or a genre that `lint`
/// refuses, which gives `None`.
fn genre_of(
    run: &GenreRun<'_>,
    input: &engine::SelectedInput,
    failures: &mut Vec<CliError>,
) -> Result<Option<slopvac_context::GenreResult>, CliError> {
    let GenreRun {
        sets,
        root,
        extra,
        roots,
    } = run;
    let root = *root;
    let (src, kind, shown) = (input.text.as_str(), input.kind, input.shown.clone());
    let config = input.config.as_ref().map(|(config, _)| config.as_ref());
    // Selection reads no input whose config's catalogue failed; one that has none is refused
    // rather than classified under another config's rules.
    let rules = match sets.of(config) {
        Ok((_, rules)) => rules,
        Err(refused) => {
            failures.push(refused);
            return Ok(None);
        }
    };
    let blocks = engine::read_block_under(src, &shown, kind, config);
    failures.extend(
        engine::block_errors(&shown, src, &blocks)
            .iter()
            .map(|e| CliError::from_text(e.code, &e.escaped)),
    );
    let none = LoadedConfig::without_files(root.to_path_buf());
    let (loaded, rel) = match &input.config {
        Some((config, rel)) => (config.as_ref(), rel.clone()),
        None => (&none, PathBuf::from(&shown)),
    };
    // A block that lint refuses is refused first, then a genre that no registry holds, at
    // its key, with lint's codes and wording and in its order.
    // Either refuses this file only, and the run goes on.
    if let Err(refused) = crate::lint_settings::validate_front_matter(&blocks, rules, root) {
        failures.push(refused);
        return Ok(None);
    }
    let layers = DocumentLayers::from_blocks(&blocks);
    if let Err(refused) = crate::lint_settings::check_genre(
        &crate::lint_settings::resolve(loaded, &rel, &layers, rules.presets()),
        rules,
    ) {
        failures.push(refused);
        return Ok(None);
    }
    let declared = engine::declared_genre(&blocks);
    let mut settings = engine::probe_settings(rules, loaded, &rel, &Overrides::default())?;
    settings
        .genre_assignments
        .get_or_insert_default()
        .extend(assigned_for(
            extra,
            &assign_path(&assigned_name(input), root),
        ));
    let fixed = settings.genre.clone();
    // The engine refuses a document it cannot take (a table over the tag build budget, say).
    // That refuses this file only, named by its shown path, and the run goes on, as `lint`
    // marks one file unchecked and reports the others.
    let shown_text = slopvac_sanitize::line(&shown);
    let refuse = |e: &dyn std::fmt::Display| genre_failed(&format!("{shown_text}: {e}"));
    let probe = match crate::rule_catalog::engine(rules.context(), rules.shared_sets(), settings) {
        Ok(probe) => probe.with_project_roots(roots.clone()),
        Err(e) => {
            failures.push(refuse(&e));
            return Ok(None);
        }
    };
    // The engine input is the one `lint` builds: the config's blocks match the path relative
    // to the config root, and without a config the engine reads the shown path.
    let relative = input.config.as_ref().map(|_| engine::rel_text(&rel));
    let mut input = Input::new(&shown, src).with_kind(kind);
    if let Some(relative) = &relative {
        input = input.with_relative_path(relative);
    }
    if let Some(genre) = &declared {
        input = input.with_declared_genre(genre);
    }
    let chosen = probe
        .preparse(&input)
        .and_then(|pre| probe.explain_genre(&input, &pre));
    match chosen {
        // An engine that chooses no genre per document lints it with the genre of its settings.
        Ok(result) => Ok(Some(result.unwrap_or_else(|| unscored(&fixed)))),
        Err(e) => {
            failures.push(refuse(&e));
            Ok(None)
        }
    }
}

/// `genre` as the genre registry reports a choice, without scores.
fn unscored(genre: &slopvac_model::GenreResult) -> slopvac_context::GenreResult {
    slopvac_context::GenreResult {
        id: genre.id.as_str().to_owned(),
        source: match genre.source {
            slopvac_model::GenreSource::Explicit => slopvac_context::GenreSource::Explicit,
            slopvac_model::GenreSource::Detected => slopvac_context::GenreSource::Detected,
            slopvac_model::GenreSource::Default => slopvac_context::GenreSource::Default,
        },
        reasons: genre
            .reasons
            .iter()
            .map(|r| slopvac_context::Reason {
                signal: r.signal.as_str().to_owned(),
                detail: r.detail.clone(),
            })
            .collect(),
        scores: Vec::new(),
        assigned: None,
    }
}

/// The `genre-failed` error of an engine failure.
fn genre_failed(detail: &dyn std::fmt::Display) -> CliError {
    owned(&OwnersMessage::GenreFailed {
        detail: detail.to_string(),
    })
}

/// The `genre-code-comments-mode` refusal of one input. The shown name may be hostile, so the
/// message is escaped once, as in [`text_only`].
fn code_comments_input(shown: &str) -> CliError {
    let message = OwnersMessage::GenreCodeCommentsMode {
        shown: shown.to_owned(),
    };
    CliError::escaping(message.code(), &slopvac_messages::render(&message))
}

/// The `input-unsupported` refusal of an input that `lint` reads through an extractor, which
/// `genre` does not run. The shown name may be hostile, so the message is escaped once, as
/// `lint` escapes the inputs it skips.
fn text_only(shown: &str) -> CliError {
    let message = engine::messages::EngineMessage::InputUnsupported {
        shown: shown.to_owned(),
        reason: engine::messages::InputPhrase::TextOnly
            .as_static()
            .to_owned(),
    };
    CliError::escaping(message.code(), &slopvac_messages::render(&message))
}

/// The error of a context failure, with each file argument as `lint` shows it.
fn genre_error(m: &ArgMatches, e: slopvac_context::Error) -> CliError {
    // The owner words a read failure as `<path as typed>: <reason>`. Replace each file
    // argument, exactly as typed, with its shown form.
    let mut message = e.to_string();
    for file in m.get_many::<String>("files").into_iter().flatten() {
        message = message.replace(file.as_str(), &shown(file));
    }
    match e {
        // The same code and wording as the lint path's refusal of an oversized document.
        slopvac_context::Error::TooLarge { path, .. } => {
            IoMessage::stdin_too_large(&slopvac_sanitize::line(&shown(&path)))
        }
        // The lint path's code and wording for a file it refuses to read.
        slopvac_context::Error::Unreadable { path } => {
            let refusal = IoMessage::InputUnreadable {
                detail: IoMessage::StdinNotReadable {
                    shown: slopvac_sanitize::line(&shown(&path)),
                }
                .text(),
            };
            CliError::from_catalog(&refusal)
        }
        _ => owned(&OwnersMessage::GenreFailed { detail: message }),
    }
}

/// `slopvac validate`. A file newer than this build is refused with `upgrade` as the help.
pub fn validate(
    m: &ArgMatches,
    upgrade: &UpgradeHelp,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let presets = crate::lint_settings::presets();
    let checks = crate::validate_checks::RunLoaders::new(cwd(), upgrade.clone());
    slopvac_config::validate::run(m, &cwd(), presets, &checks, out)
        .map_err(|err| output_failed(&err))
}

/// `slopvac setup`.
pub fn setup(
    m: &ArgMatches,
    offline: bool,
    env: &dyn crate::env::Env,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    if let Some(target) = setup::plugin_recipe(m) {
        return crate::setup_recipe::run(m, target, offline, env, out, err_out);
    }
    if let Some(bare) = setup::bare_name(m)
        && let Some(target) = crate::setup_recipe::resolve_bare(m, bare)?
    {
        return crate::setup_recipe::run(m, &target, offline, env, out, err_out);
    }
    crate::setup_recipe::recipe_only(m)?;
    if m.get_flag("list") {
        return crate::setup_recipe::list(m, offline, out);
    }
    let root = m
        .get_one::<PathBuf>("root")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    let outcome = setup::run(m).map_err(|e| agents_error(&e, &root))?;
    if setup::json(m) {
        return crate::setup_recipe::built_in_json(m, &outcome, out, err_out);
    }
    for line in &outcome.lines {
        let line = slopvac_sanitize::line(&redact::redact_root(line, &root));
        write(out, &format!("{line}\n"))?;
    }
    for notice in &outcome.notices {
        let line = slopvac_report::render_notice(notice);
        write(out, &format!("{line}\n"))?;
    }
    Ok(outcome.exit)
}

/// The channel that the `report` topic names for a build of `version`, by the test that
/// `report --unattended` uses.
fn report_channel(version: &str) -> prime::ReportChannel {
    match Channel::of(version) {
        Channel::Stable => prime::ReportChannel::Stable,
        Channel::Candidate => prime::ReportChannel::Candidate,
    }
}

/// `slopvac prime`. The `report` topic follows this build's channel, by the test that
/// `report --unattended` uses, and the consent in the user's record, which prime only reads.
///
/// The base topic shows the `prime` snippets of the synced plugins that `config`, the config
/// the preflight resolved, lists, read by the checked prime load. A named topic shows no
/// snippet and loads no plugin. A plugin that the load
/// refuses leaves the built-in guidance alone, with no snippet and no project notes, and then
/// the refusal stops the command, so it exits 2 under the refusal's code.
pub(crate) fn prime(
    m: &ArgMatches,
    config: Option<&slopvac_config::LoadedConfig>,
    env: &dyn crate::env::Env,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let channel = report_channel(env!("CARGO_PKG_VERSION"));
    let consent = crate::report::consent::for_prime(env);
    let (plugins, refusal) = if m.get_one::<String>("topic").is_some() {
        // A named topic shows no snippet, so it loads no plugin.
        (prime::PluginLoad::Notes(Vec::new()), None)
    } else {
        // `config` is the project config of the command, so it is the run's root config.
        let run_root = config.map(crate::engine::plugin_sets::config_file);
        match RunPlugins::of(config, run_root.as_deref())
            .and_then(|plugins| plugins.prime_notes(&crate::lint_settings::declared_contexts()))
        {
            Ok(notes) => (prime::PluginLoad::Notes(notes), None),
            Err(err) => (prime::PluginLoad::Refused, Some(err)),
        }
    };
    let text = prime::run(m, &cli::command(), &cwd(), channel, consent, plugins)
        .map_err(|e| agents_error(&e, &cwd()))?;
    write(out, &text)?;
    refusal.map_or(Ok(exit::PASS), Err)
}

/// `slopvac review`.
///
/// `[review] provider`, `model` and `author_model` come from the `--config` file, else from the
/// effective config of `REVISED`, found by the walk from the revised file's directory
/// (config.md, section 2, rules 6 and 15), and the flags win over them. The working directory
/// chooses no config. Offline mode for the provider is that config's too. The provider plugin
/// starts only when the run calls it. A run that stops prints no plan; the notices known before it
/// stopped go to `err_out`.
pub(crate) fn review(
    m: &ArgMatches,
    (offline, upgrade): (bool, &UpgradeHelp),
    env: &dyn crate::env::Env,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let root = cwd();
    let revised = m
        .get_one::<PathBuf>("revised")
        .map(|given| review::resolve_revised(&root, given))
        .transpose()
        .map_err(|e| agents_error(&e, &root))?;
    let config = revised_config(m, &root, revised.as_deref(), upgrade)?;
    let value = |key: &str| {
        config
            .as_ref()
            .and_then(|c| c.project_value(&["review", key]))
            .and_then(|v| v.as_str().map(str::to_owned))
    };
    let provider = value("provider").map(|id| {
        crate::review_provider::PluginProvider::new(id, offline, env, &root, config.as_deref())
    });
    let review_env = ReviewEnv {
        offline: crate::offline::project(offline, env, config.as_deref()),
        provider: provider.as_ref().map(|p| p as &dyn review::ModelProvider),
        author_model: value("author_model"),
        reviewer_model: value("model"),
        revised,
    };
    match review::run(m, &review_env) {
        Ok(text) => {
            write(out, &text)?;
            Ok(exit::PASS)
        }
        Err(stopped) => Err(stopped_error(&stopped, err_out, &root)),
    }
}

/// The config of `review`: the `--config` file, else the effective config of its `REVISED`
/// operand, the nearest config of the directory that holds `resolved`, the revised file as
/// [`review::resolve_revised`] resolved it, or `None` when no `slopvac.toml` is on that path. A
/// revised file that does not exist has stopped the review before this, with its read error.
fn revised_config(
    m: &ArgMatches,
    root: &Path,
    resolved: Option<&Path>,
    upgrade: &UpgradeHelp,
) -> Result<Option<std::sync::Arc<slopvac_config::LoadedConfig>>, CliError> {
    let discovery = Discovery::new(crate::lint_settings::presets()).with_upgrade(upgrade.clone());
    if let Some(given) = m.get_one::<PathBuf>("config") {
        // A file that is not there is `config-not-found`, as `lint` reports it.
        if !root.join(given).is_file() {
            return Err(engine::config_not_found(given, root));
        }
        return discovery
            .explicit_in(root, given)
            .map(Some)
            .map_err(|e| engine::config_error(&e, root));
    }
    let dir = resolved.and_then(Path::parent).unwrap_or(root);
    discovery
        .nearest(dir)
        .map_err(|e| engine::config_error(&e, root))
}

/// The error of a review that stopped, after its notices went to `err_out`. A notice that
/// cannot be written must not hide the error: the error is what the run reports. The first
/// failed write ends the notices, because the stream is broken.
fn stopped_error(stopped: &review::Stopped, err_out: &mut dyn Write, root: &Path) -> CliError {
    for notice in &stopped.notices {
        if writeln!(err_out, "{}", slopvac_report::render_notice(notice)).is_err() {
            // The stream is broken, so the notices after this one cannot reach it either.
            break;
        }
    }
    agents_error(&stopped.error, root)
}

/// `slopvac claims`. Reads the two named files and nothing else, so it needs no network.
pub fn claims(m: &ArgMatches, out: &mut dyn Write) -> Result<u8, CliError> {
    let text = match claims::run(m) {
        Ok(text) => text,
        Err(e) => {
            let error = agents_error(&e, &cwd());
            // The JSON report is the default format. A refused budget reports as a lint run
            // does, so a program reads the budget and its limit from the notice data. The
            // text error still goes to stderr, and the exit code is the same.
            let json = crate::output::format_value(m).is_none_or(|f| f != "text");
            if json && e.budget().is_some() {
                let report = IoMessage::render_failure_json(&error)?;
                write(out, &report)?;
            }
            return Err(error);
        }
    };
    write(out, &text)?;
    Ok(exit::PASS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[test]
    fn the_io_code_is_the_catalog_code_of_an_unreadable_terms_file() {
        assert_eq!(terms_io_code(), "terms-io");
    }

    /// A term the user wrote, which no refusal quotes (policies section 1.7).
    const SENTINEL: &str = "Sentinelco";

    /// Each refusal of a terms file names where the problem is, never the term or the text the
    /// file holds there.
    #[rstest]
    #[case::entry(
        "schema_version = 3\nterms = [{ term = \"Sentinelco\" }, { term = \"Sentinelco\" }]\n",
        "terms-entry"
    )]
    #[case::top_level_key(
        "schema_version = 3\nSentinelco = 1\nterms = []\n",
        "terms-unknown-key"
    )]
    #[case::entry_key(
        "schema_version = 3\nterms = [{ term = \"a\", Sentinelco = 1 }]\n",
        "terms-unknown-key"
    )]
    #[case::syntax(
        "schema_version = 3\nterms = [{ term = \"Sentinelco\" \n",
        "terms-parse"
    )]
    #[case::value(
        "schema_version = 3\nterms = [{ term = \"a\", variants = \"Sentinelco\" }]\n",
        "terms-parse"
    )]
    fn a_terms_refusal_quotes_no_term(#[case] text: &str, #[case] code: &str) {
        let err = slopvac_terms::TermsFile::parse("terms.toml", text).unwrap_err();
        let refused = terms_error(&err, &UpgradeHelp::default());
        assert_eq!(refused.code, code);
        assert!(
            !refused.message.contains(SENTINEL),
            "the {code} refusal quotes the file"
        );
        assert!(
            !err.to_string().contains(SENTINEL),
            "the source error quotes the file"
        );
    }

    /// The `genre-failed` refusal of a document that does not parse quotes none of its text.
    #[test]
    fn a_genre_refusal_quotes_no_document_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.mdx");
        let src = "# T\n\n<Sentinelco>\n\nhi </Other>\n";
        std::fs::write(&file, src).unwrap();
        let selection = engine::select_inputs(
            &engine::LintRequest {
                root: dir.path().to_path_buf(),
                targets: vec![file],
                ..engine::LintRequest::default()
            },
            engine::Hooks::Declare,
        )
        .unwrap();
        let [input] = selection.inputs.as_slice() else {
            panic!("one input is selected");
        };
        assert_eq!(input.text, src);
        let run = GenreRun {
            sets: &selection.sets,
            root: dir.path(),
            extra: &[],
            roots: selection.roots.clone(),
        };
        let mut failures = Vec::new();
        let chosen = genre_of(&run, input, &mut failures).unwrap();
        assert!(chosen.is_none());
        let codes: Vec<_> = failures.iter().map(|f| f.code).collect();
        assert_eq!(codes, ["genre-failed"]);
        assert!(
            !failures[0].message.contains(SENTINEL),
            "the refusal quotes the document"
        );
    }

    /// A config that parses but that the catalogue rejects stops its documents before any
    /// read: only the document under the healthy config is read.
    #[test]
    fn a_rejected_config_has_its_documents_skipped_before_any_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("bad")).unwrap();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::write(
            root.join("bad/slopvac.toml"),
            "schema_version = 3\nstyles = [\"no-such-style\"]\n",
        )
        .unwrap();
        let src = "# Title\n\nPlain words.\n";
        std::fs::write(root.join("x.md"), src).unwrap();
        for name in ["a.md", "b.md"] {
            std::fs::write(root.join("bad").join(name), src).unwrap();
        }
        let _ = engine::document_reads::take();
        let selection = engine::select_inputs(
            &engine::LintRequest {
                root: root.clone(),
                targets: vec![
                    root.join("bad/a.md"),
                    root.join("bad/b.md"),
                    root.join("x.md"),
                ],
                ..engine::LintRequest::default()
            },
            engine::Hooks::Declare,
        )
        .unwrap();
        let shown: Vec<_> = selection.inputs.iter().map(|i| i.shown.as_str()).collect();
        assert_eq!(shown, ["x.md"]);
        assert_eq!(engine::document_reads::take(), 1);
        assert_eq!(selection.refused.len(), 1);
    }

    /// Review r3, P2: a file under a config that does not parse is refused alone, and that
    /// config folds into the run's network policy as one that does not load: offline, with no
    /// update check. A file under a config that loads, read after it, still gets its genre.
    #[test]
    fn a_config_that_does_not_parse_refuses_its_file_and_makes_the_run_offline() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("bad")).unwrap();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::write(
            root.join("bad/slopvac.toml"),
            "schema_version = 3\nbogus = [\n",
        )
        .unwrap();
        let src = "# Title\n\nPlain words.\n";
        std::fs::write(root.join("x.md"), src).unwrap();
        std::fs::write(root.join("bad/y.md"), src).unwrap();
        let selection = engine::select_inputs(
            &engine::LintRequest {
                root: root.clone(),
                targets: vec![root.join("bad/y.md"), root.join("x.md")],
                ..engine::LintRequest::default()
            },
            engine::Hooks::Declare,
        )
        .unwrap();
        let run = GenreRun {
            sets: &selection.sets,
            root: &root,
            extra: &[],
            roots: selection.roots.clone(),
        };
        let mut failures = Vec::new();
        let chosen: Vec<_> = selection
            .inputs
            .iter()
            .map(|input| genre_of(&run, input, &mut failures).unwrap())
            .collect();

        let shown: Vec<_> = selection.inputs.iter().map(|i| i.shown.as_str()).collect();
        assert_eq!(shown, ["x.md"]);
        assert!(chosen.iter().all(Option::is_some));
        assert!(failures.is_empty(), "{failures:?}");
        let codes: Vec<_> = selection.refused.iter().map(|f| f.code).collect();
        assert_eq!(codes, ["config-parse"]);
        let network = selection.network.unwrap();
        assert!(network.offline);
        assert_eq!(network.update_check, Some(false));
    }

    /// Every probe of a run excludes the directory of every input and every named directory,
    /// as `lint` does, not only the directory of the file it reads.
    #[test]
    fn the_rst_roots_of_a_run_cover_every_input() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let three = tempfile::tempdir().unwrap();
        let a = one.path().join("a.rst");
        let b = two.path().join("b.rst");
        std::fs::write(&a, "T\n").unwrap();
        std::fs::write(&b, "T\n").unwrap();
        // A named directory whose only RST file sits in a folder below it: `lint` excludes the
        // named directory itself as well as the folder.
        let nested = three.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("a.rst"), "T\n").unwrap();
        let cwd = std::env::temp_dir();
        let selection = engine::select_inputs(
            &engine::LintRequest {
                root: cwd.clone(),
                targets: vec![a, b, three.path().to_path_buf()],
                ..engine::LintRequest::default()
            },
            engine::Hooks::Declare,
        )
        .unwrap();
        assert_eq!(selection.inputs.len(), 3);
        let roots = &selection.roots;
        for dir in [one.path(), two.path(), three.path(), &nested] {
            let dir = std::fs::canonicalize(dir).unwrap();
            assert!(roots.contains(&dir), "{dir:?} not in {roots:?}");
        }
        assert!(roots.contains(&cwd), "{roots:?}");
    }

    /// A writer that counts its write calls and refuses every write and flush.
    #[derive(Default)]
    struct Counting(usize);

    impl Write for Counting {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            self.0 += 1;
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
    }

    fn warning(code: &str) -> slopvac_model::Notice {
        slopvac_model::Notice::from_catalog(
            slopvac_model::NoticeLevel::Warning,
            slopvac_model::NoticeMessage::new(
                slopvac_model::KebabName::new(code).unwrap(),
                slopvac_model::NonEmptyString::new("a notice").unwrap(),
            ),
        )
    }

    /// The first notice that cannot be written ends the notices: the stream is broken, and the
    /// review error is still the result.
    #[test]
    fn a_failed_notice_write_ends_the_notices_and_keeps_the_error() {
        let stopped = review::Stopped::new(
            AgentsError::new_coded("review-provider-missing", "no provider"),
            vec![
                warning("review-model-unchecked"),
                warning("review-model-same"),
            ],
        );
        let mut err_out = Counting::default();

        let error = stopped_error(&stopped, &mut err_out, Path::new("proj"));

        assert_eq!(error.code, "review-provider-missing");
        assert_eq!(err_out.0, 1, "writes after the first failed one");
    }

    /// `slopvac prime report` for a build of `version` whose user turned consent on shows the
    /// unattended steps only on a release candidate. The record sits in a state directory of
    /// its own, read through the same path as the command's.
    #[rstest]
    #[case::candidate("3.0.0-rc.1", true)]
    #[case::stable("3.0.0", false)]
    #[case::development("0.0.0", false)]
    #[case::build_metadata("3.0.0+abc", false)]
    fn prime_report_files_unattended_only_for_a_candidate_version(
        #[case] version: &str,
        #[case] unattended: bool,
    ) {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("slopvac");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("reporting.json"),
            br#"{"schema":1,"consent":"on","recorded":1700000000,"unattended":[]}"#,
        )
        .unwrap();
        let env =
            crate::env::MapEnv::new(&[("XDG_STATE_HOME", state.path().to_str().unwrap())], false);
        let settings = prime::Settings {
            report_channel: report_channel(version),
            report_consent: crate::report::consent::for_prime(&env),
            ..prime::Settings::default()
        };
        let text = prime::render(
            Some("report"),
            &settings,
            &cli::command(),
            Path::new("/nonexistent"),
        )
        .unwrap();
        assert_eq!(
            text.contains("--gh --unattended`. It files the issue and prints its URL."),
            unattended,
            "{text}"
        );
        assert_eq!(
            text.contains("Unattended filing runs only on a release candidate."),
            !unattended,
            "{text}"
        );
    }

    // Owners report paths relative to the project. With a relative root, each variant shows
    // the root once.
    #[rstest]
    #[case::io(AgentsError::Io {
        path: PathBuf::from("AGENTS.md"),
        source: std::io::Error::from(std::io::ErrorKind::NotFound),
    }, "setup-io", "proj/AGENTS.md: ")]
    #[case::unsafe_target(
        AgentsError::UnsafeTarget("AGENTS.md".to_owned()),
        "steering-unsafe-target",
        "unsafe steering target: proj/AGENTS.md"
    )]
    #[case::conflict(
        AgentsError::Conflict(PathBuf::from("AGENTS.md")),
        "steering-conflict",
        "retry: proj/AGENTS.md"
    )]
    #[case::relative_to_the_project(
        AgentsError::NotUtf8(PathBuf::from("AGENTS.md")),
        "steering-not-utf8",
        "UTF-8: proj/AGENTS.md"
    )]
    fn a_relative_root_is_shown_once(
        #[case] err: AgentsError,
        #[case] code: &str,
        #[case] expected: &str,
    ) {
        let shown = agents_error(&err, Path::new("proj"));
        let text = shown.to_string();
        assert!(text.starts_with(&format!("error[{code}]: ")), "{text}");
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("proj/proj"), "{text}");
    }

    /// The `data` of the notice that a budget refusal reports in the JSON form: exactly the
    /// budget, its limit and the shown input with an input path, and no `data` key without one.
    /// Either way the message names the budget and its limit.
    #[rstest]
    #[case::with_an_input_path(
        AgentsError::InputBudget {
            shown: "new.md".to_owned(),
            source: Box::new(slopvac_context::Error::SentenceLimit { limit: 4321 }),
        },
        Some(serde_json::json!({"budget": "sentences", "limit": 4321, "path": "new.md"}))
    )]
    #[case::without_an_input_path(
        AgentsError::Context(slopvac_context::Error::SentenceLimit { limit: 4321 }),
        None
    )]
    fn a_budget_refusal_carries_the_path_budget_data_or_none(
        #[case] err: AgentsError,
        #[case] expected: Option<serde_json::Value>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let error = agents_error(&err, Path::new("proj"));
        let json = slopvac_report::render(
            slopvac_report::Format::Json,
            &engine::failure_report(&error),
            &slopvac_report::NoSources,
        )?;
        let report: serde_json::Value = serde_json::from_str(&json)?;
        let notice = &report["notices"][0];
        assert_eq!(notice["code"], "context-budget-exceeded", "{report}");
        assert_eq!(notice.get("data").cloned(), expected, "{report}");
        // The catalog text of the sentence budget, with the limit of the case.
        let names = "the text has more than 4321 sentences";
        let message = notice["message"].as_str().unwrap_or_default();
        assert!(message.contains(names), "{report}");
        assert!(error.to_string().contains(names), "{error}");
        Ok(())
    }

    /// The alignment work budget of `claims` reports under the budget code, with the revised file
    /// as its path, and names the budget and the limit in the data.
    #[test]
    fn a_work_budget_refusal_carries_the_budget_data_with_the_revised_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let err = AgentsError::WorkBudget {
            limit: 77,
            shown: Some("new.md".to_owned()),
        };
        let error = agents_error(&err, Path::new("proj"));
        let json = slopvac_report::render(
            slopvac_report::Format::Json,
            &engine::failure_report(&error),
            &slopvac_report::NoSources,
        )?;
        let report: serde_json::Value = serde_json::from_str(&json)?;
        let notice = &report["notices"][0];
        assert_eq!(notice["code"], "context-budget-exceeded", "{report}");
        assert_eq!(
            notice.get("data"),
            Some(
                &serde_json::json!({"budget": "claims-alignment-work", "limit": 77, "path": "new.md"})
            ),
            "{report}"
        );
        let message = notice["message"].as_str().unwrap_or_default();
        assert!(message.contains("more than 77 steps to align"), "{report}");
        assert!(message.contains("new.md"), "{report}");
        Ok(())
    }

    /// The message of the error that `Guidance::load` gives for a refused config at `path`.
    fn refused_config_message(path: &Path) -> String {
        let err =
            slopvac_agents::guidance::Guidance::load(path.parent().expect("a parent"), Some(path))
                .map(drop)
                .expect_err("the config is refused");
        agents_error(&err, Path::new(".")).message
    }

    /// A refused config that quotes an absolute path shows it redacted first and escaped once
    /// (a backslash in its name stays one escaped backslash, and the mislabel `<external>` is
    /// the redaction's own), the file name escaped, and the diagnostic's layout newlines kept.
    #[test]
    fn a_refused_config_path_is_redacted_then_escaped_once() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("a\\b\u{1b}.toml");
        let quoted = dir.path().join("x\\y");
        std::fs::write(
            &path,
            format!(
                "schema_version = 3\n\n[categories]\n'{}' = \"off\"\n",
                quoted.display()
            ),
        )
        .expect("write");
        let message = refused_config_message(&path);
        assert!(
            message.starts_with("`<external>/x\\\\y` is not a valid rule or category name\n"),
            "{message}"
        );
        assert!(
            message.contains("\n --> a\\\\b\\u{1b}.toml:4:1\n  |\n"),
            "{message}"
        );
        let tmp = dir.path().to_string_lossy().into_owned();
        assert!(!message.contains(&tmp), "{message}");
        assert!(!message.contains('\u{1b}'), "{message:?}");
    }

    /// Review r1, P1: `suggest --accept` reads each file from the path that its acceptance
    /// check approved. A link that moves to a file of another dictionary after the check, and
    /// before the read, cannot get a term found only in that file into the approved dictionary.
    #[cfg(unix)]
    #[test]
    fn an_accept_reads_the_file_it_approved_when_a_link_moves_after_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::write(root.join("a.md"), "Plain words here.\n").unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::write(root.join("b/slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::write(
            root.join("b/notes.md"),
            "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n",
        )
        .unwrap();
        let link = root.join("alias.md");
        std::os::unix::fs::symlink("a.md", &link).unwrap();
        let matches = crate::cli::command()
            .try_get_matches_from([
                "slopvac", "terms", "suggest", "alias.md", "--accept", "Zorblax",
            ])
            .unwrap();
        let m = matches.subcommand_matches("terms").unwrap();
        let upgrade = UpgradeHelp::default();
        let discovery = Discovery::new(crate::lint_settings::presets());
        let config = discovery.nearest(&root).unwrap();
        let target = terms_project(m, &root, config.as_deref()).unwrap();
        let approved = implicit_accept(m, &target).unwrap();
        let walk = terms_paths::Walk::new(&root, discovery, None).accepting_into(approved.clone());
        accept_check(m, &walk, &upgrade).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("b/notes.md", &link).unwrap();

        let mut out = Vec::new();
        let refused = run_walked(
            m,
            &root,
            &target,
            walk,
            &upgrade,
            &mut out,
            &mut std::io::sink(),
        )
        .unwrap_err();

        assert_eq!(refused.code, "terms-entry", "{}", refused.message);
        assert!(
            !approved.exists(),
            "{}",
            std::fs::read_to_string(&approved).unwrap()
        );
    }

    /// `slopvac terms suggest <operand> --accept Zorblax` in `root`, as [`terms`] runs it: the
    /// acceptance check, then `between`, then the run. The check approves files for the default
    /// file of the config of `root`, which the result returns beside the run's outcome.
    fn accept_across(
        root: &Path,
        operand: &str,
        between: impl FnOnce(),
    ) -> (Result<u8, CliError>, PathBuf) {
        let matches = crate::cli::command()
            .try_get_matches_from([
                "slopvac", "terms", "suggest", operand, "--accept", "Zorblax",
            ])
            .unwrap();
        let m = matches.subcommand_matches("terms").unwrap();
        let upgrade = UpgradeHelp::default();
        let discovery = Discovery::new(crate::lint_settings::presets());
        let config = discovery.nearest(root).unwrap();
        let target = terms_project(m, root, config.as_deref()).unwrap();
        let approved = implicit_accept(m, &target).unwrap();
        let walk = terms_paths::Walk::new(root, discovery, None).accepting_into(approved.clone());
        let checked = accept_check(m, &walk, &upgrade);
        between();
        let mut out = Vec::new();
        let result = checked.and_then(|()| {
            run_walked(
                m,
                root,
                &target,
                walk,
                &upgrade,
                &mut out,
                &mut std::io::sink(),
            )
        });
        (result, approved)
    }

    /// The text of a file under another config: a term that `suggest` finds, three times.
    const CHILD_NOTES: &str = "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n";

    /// Review r2, P1: `suggest --accept` refuses a link whose target is missing at its check,
    /// naming the link, before it takes the lock. A sync that then creates the target under
    /// another config cannot get that file's term into the approved dictionary.
    #[cfg(unix)]
    #[test]
    fn an_accept_refuses_a_link_to_a_missing_file_at_its_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::write(root.join("b/slopvac.toml"), "schema_version = 3\n").unwrap();
        std::os::unix::fs::symlink("b/notes.md", root.join("alias.md")).unwrap();
        // The lock is taken only for a dictionary that is there, so one is there.
        std::fs::create_dir(root.join(".slopvac")).unwrap();
        std::fs::write(root.join(".slopvac/terms.toml"), "").unwrap();
        let lock = root.join(".slopvac/.terms.toml.lock");

        let (result, approved) = accept_across(&root, "alias.md", || {
            std::fs::write(root.join("b/notes.md"), CHILD_NOTES).unwrap();
        });

        let refused = result.unwrap_err();
        assert_eq!(refused.code, "terms-io", "{}", refused.message);
        assert!(refused.message.contains("alias.md"), "{}", refused.message);
        assert!(!lock.exists(), "the lock was taken before the refusal");
        assert_eq!(std::fs::read_to_string(&approved).unwrap(), "");
    }

    /// Review r2, P1: `suggest --accept` reads each file at exactly the path its check approved.
    /// A directory on that path that becomes a link to another config's directory after the
    /// check is refused at the read, so that config's term cannot reach the approved dictionary.
    #[cfg(unix)]
    #[test]
    fn an_accept_refuses_a_file_whose_directory_becomes_a_link_after_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/notes.md"), "Plain words here.\n").unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::write(root.join("b/slopvac.toml"), "schema_version = 3\n").unwrap();
        std::fs::write(root.join("b/notes.md"), CHILD_NOTES).unwrap();

        let (result, approved) = accept_across(&root, "docs/notes.md", || {
            std::fs::rename(root.join("docs"), root.join("docs-old")).unwrap();
            std::os::unix::fs::symlink("b", root.join("docs")).unwrap();
        });

        let refused = result.unwrap_err();
        assert_eq!(refused.code, "terms-io", "{}", refused.message);
        assert!(
            refused.message.contains("docs/notes.md"),
            "{}",
            refused.message
        );
        assert!(
            !approved.exists(),
            "{}",
            std::fs::read_to_string(&approved).unwrap()
        );
    }
}
