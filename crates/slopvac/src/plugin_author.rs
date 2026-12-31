//! `slopvac plugins new`, `validate`, `test`, `build` and `publish`: create the files of a
//! plugin, check them as a lint run would load them, run the test cases of its rules, pack it
//! for a registry and push it.
//!
//! `new`, `validate`, `test` and `build` read a plugin in place, from the directory its author
//! works in. They read no lock, store or trust store and use no network, so they run before
//! the plugin is built or published. `publish` reads the trust store and the cached
//! revocation list to check the signature, and is the one command here that uses the network.

mod build;
mod messages;
mod publish;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use slopvac_messages::Catalog;
use slopvac_model::{ApiVersion, PluginId, RESERVED_ID};
use slopvac_plugin_loader::{
    Limits, LoadedPlugin, PluginLoadError, PluginSource, Plugins, SourceError, SyncedError,
};

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::exit;
use crate::rule_catalog::Catalog as RuleCatalog;
use messages::AuthorText;

/// The entries of the authoring message catalog, for the registry.
#[must_use]
pub(crate) fn message_entries() -> &'static [slopvac_messages::Entry] {
    <AuthorText as Catalog>::entries()
}

/// The manifest of a new plugin, with `{id}` to fill in. Its `slopvac_api` line is replaced with
/// the highest API this build implements.
const MANIFEST_TEMPLATE: &str = include_str!("../templates/plugin/slopvac-plugin.toml");
/// The `slopvac_api` line of [`MANIFEST_TEMPLATE`].
const TEMPLATE_API_LINE: &str = "slopvac_api = 1\n";
/// The one category file of a new plugin: one rule with its test cases and an example.
const CATEGORY_TEMPLATE: &str = include_str!("../templates/plugin/category.json");
/// The change log of a new plugin.
const CHANGELOG_TEMPLATE: &str = include_str!("../templates/plugin/CHANGELOG.md");

/// Whether `m` selects a command this module runs.
pub(crate) fn handles(m: &ArgMatches) -> bool {
    matches!(
        m.subcommand_name(),
        Some("new" | "validate" | "test" | "build")
    )
}

/// Run `plugins new`, `validate`, `test` or `build`, whichever `m` selects. Returns the exit code.
///
/// # Errors
/// A [`CliError`], which exits 2.
pub(crate) fn run(m: &ArgMatches, out: &mut dyn Write) -> Result<u8, CliError> {
    let cwd = std::env::current_dir().unwrap_or_default();
    match m.subcommand() {
        Some(("new", m)) => new(m, &cwd, out, new_file_mode),
        Some(("validate", m)) => validate(&plugin_dir(m), &cwd, out),
        Some(("test", m)) => test(&plugin_dir(m), &cwd, out),
        Some(("build", m)) => build::build(m, &plugin_dir(m), &cwd, out),
        _ => Ok(exit::INCOMPLETE),
    }
}

/// How `plugins publish` runs: `offline` is the resolved offline mode, from the `--offline`
/// flag, `SLOPVAC_OFFLINE` and the project's `[network] offline`. `json` is set for
/// `--format json`, and publish sets it once it has printed the document.
pub(crate) struct Publish<'a> {
    /// The resolved offline mode.
    pub(crate) offline: bool,
    /// Set for `--format json`: whether the document is printed.
    pub(crate) json: Option<&'a mut bool>,
}

/// Run `plugins publish` in `cwd` as `how` says. `config` is the project config that the
/// preflight read. Notices of the push go to `err_out`, or into the document with `--format
/// json`.
///
/// # Errors
/// A [`CliError`], which exits 2.
pub(crate) fn run_publish(
    m: &ArgMatches,
    how: Publish<'_>,
    env: &dyn crate::env::Env,
    cwd: &Path,
    config: Option<&slopvac_config::LoadedConfig>,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    match m.subcommand() {
        Some(("publish", m)) => {
            let at = publish::Place { cwd, config };
            publish::publish(m, &plugin_dir(m), &at, how, env, out, err_out)
        }
        _ => Ok(exit::INCOMPLETE),
    }
}

fn plugin_dir(m: &ArgMatches) -> PathBuf {
    m.get_one::<String>("path")
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// A path as a message shows it, raw: for a message that is escaped whole after it is built.
fn shown(path: &Path, cwd: &Path) -> String {
    crate::redact::shown_path(path, cwd)
}

/// [`shown`], escaped once, for a message that is not escaped after it is built.
fn shown_escaped(path: &Path, cwd: &Path) -> String {
    slopvac_sanitize::line(&shown(path, cwd))
}

/// What went wrong in a failed write, as [`AuthorText::WriteFailed`] shows it: the kind of a
/// failed I/O operation, such as `permission denied`, and the path-free text of any other
/// refusal. The text of an I/O error is the phrase of its step, which reads only before a path.
fn write_failure_kind(e: &slopvac_fs::Error) -> String {
    match e {
        slopvac_fs::Error::Io { source, .. } => source.kind().to_string(),
        other => other.to_string(),
    }
}

fn refusal(message: &AuthorText) -> CliError {
    CliError::from_catalog(message)
}

/// The `output-failed` error of a write to the output that failed.
fn output_failed(e: &std::io::Error) -> CliError {
    let sentence = AuthorText::OutputFailed {
        kind: e.kind().to_string(),
    };
    let refusal = IoMessage::OutputFailed {
        detail: slopvac_messages::render(&sentence),
    };
    CliError::from_catalog(&refusal)
}

fn say(out: &mut dyn Write, message: &AuthorText) -> Result<(), CliError> {
    writeln!(out, "{}", slopvac_messages::render(message)).map_err(|e| output_failed(&e))
}

/// `plugins new <name> [--kind data|code] [--dir <path>]`. `mode` gives the mode of each
/// scaffolded file; its error refuses the command before anything is created.
fn new(
    m: &ArgMatches,
    cwd: &Path,
    out: &mut dyn Write,
    mode: impl FnOnce() -> std::io::Result<u32>,
) -> Result<u8, CliError> {
    let name = m.get_one::<String>("name").map_or("", String::as_str);
    let kind = m.get_one::<String>("kind").map_or("data", String::as_str);
    if kind != "data" {
        return Err(refusal(&AuthorText::KindUnsupported {
            kind: kind.to_owned(),
        }));
    }
    if name == RESERVED_ID || PluginId::new(name).is_err() {
        return Err(refusal(&AuthorText::IdInvalid {
            id: slopvac_sanitize::line(name),
        }));
    }
    let dir = m
        .get_one::<PathBuf>("dir")
        .cloned()
        .unwrap_or_else(|| PathBuf::from(name));
    let (base, leaf) = split_destination(&dir);
    if occupied(base, &leaf) {
        return Err(refusal(&AuthorText::DirExists {
            path: shown_escaped(&dir, cwd),
        }));
    }
    let api = format!("slopvac_api = {}\n", ApiVersion::highest_supported().get());
    let files = [
        (
            PathBuf::from(slopvac_plugin_loader::MANIFEST_FILE),
            MANIFEST_TEMPLATE
                .replace("{id}", name)
                .replace(TEMPLATE_API_LINE, &api),
        ),
        (
            PathBuf::from("categories/words.json"),
            CATEGORY_TEMPLATE.to_owned(),
        ),
        (PathBuf::from("CHANGELOG.md"), CHANGELOG_TEMPLATE.to_owned()),
    ];
    let write_failed = |path: &Path, kind: String| {
        refusal(&AuthorText::WriteFailed {
            path: shown_escaped(path, cwd),
            kind,
        })
    };
    let file_mode = mode().map_err(|e| write_failed(&dir, e.kind().to_string()))?;
    std::fs::create_dir_all(base).map_err(|e| write_failed(&dir, e.kind().to_string()))?;
    let handle = cap_std::fs::Dir::open_ambient_dir(base, cap_std::ambient_authority())
        .map_err(|e| write_failed(&dir, e.kind().to_string()))?;
    let opts = slopvac_fs::WriteOptions::new()
        .create_parents(true)
        .new_file_mode(file_mode);
    for (rel, text) in &files {
        let path = dir.join(rel);
        // The directory was empty when the command started, so a file that is there now was
        // put there by another process meanwhile, and it is kept.
        match slopvac_fs::write_atomic_if(&handle, &leaf.join(rel), text.as_bytes(), opts, absent) {
            Ok(()) => {}
            Err(slopvac_fs::Error::Precondition { .. }) => {
                return Err(refusal(&AuthorText::DirExists {
                    path: shown_escaped(&dir, cwd),
                }));
            }
            Err(e) => return Err(write_failed(&path, write_failure_kind(&e))),
        }
        say(
            out,
            &AuthorText::Wrote {
                path: shown_escaped(&path, cwd),
            },
        )?;
    }
    say(
        out,
        &AuthorText::NewNext {
            path: shown_escaped(&dir, cwd),
        },
    )?;
    Ok(exit::PASS)
}

/// The directory that `new` holds a handle on, and the destination's path under it. `new`
/// writes through that handle, and no step under it follows a link (threat-model.md, CWE-59).
/// A destination with no file name, such as `.`, is the handle's directory itself.
fn split_destination(dir: &Path) -> (&Path, PathBuf) {
    match dir.file_name() {
        Some(leaf) => (
            dir.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(".")),
            PathBuf::from(leaf),
        ),
        None => (dir, PathBuf::new()),
    }
}

/// The mode of a scaffolded file: `0644`, less any bit the process umask clears.
///
/// The umask is looked up, never assumed: when it cannot be determined the error is returned and
/// the mode is never widened to `0644`.
fn new_file_mode() -> std::io::Result<u32> {
    const DEFAULT: u32 = 0o644;
    #[cfg(unix)]
    {
        Ok(DEFAULT & !process_umask()?)
    }
    #[cfg(not(unix))]
    {
        Ok(DEFAULT)
    }
}

/// The umask of this process, from the `Umask:` line of `/proc/self/status`. A probe file would
/// not show it: a default ACL on the parent directory makes file creation ignore the umask.
#[cfg(target_os = "linux")]
fn process_umask() -> std::io::Result<u32> {
    use std::io::Read as _;
    // The file is a few kilobytes; the bound keeps a hostile mount from feeding more.
    const LIMIT: u64 = 64 * 1024;
    let mut status = Vec::new();
    std::fs::File::open("/proc/self/status")?
        .take(LIMIT)
        .read_to_end(&mut status)?;
    umask_from_status(&status).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))
}

/// The permission bits of the `Umask:` line in the text of `/proc/self/status`, if it has one.
#[cfg(target_os = "linux")]
fn umask_from_status(status: &[u8]) -> Option<u32> {
    // Only the `Umask:` value is decoded: other lines, such as a `Name:` that the kernel cut
    // inside a multi-byte character, need not be UTF-8.
    status
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.strip_prefix(b"Umask:"))
        .and_then(|digits| std::str::from_utf8(digits).ok())
        .and_then(|digits| u32::from_str_radix(digits.trim(), 8).ok())
        .map(|umask| umask & 0o777)
}

/// The umask of this process, read with `umask(2)`: set a value, then restore the old one at
/// once. The umask is process-wide, so the window is visible to every thread; `plugins new`
/// calls this once on the main thread before it creates any file.
#[cfg(all(unix, not(target_os = "linux")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the Linux lookup, which can fail"
)]
fn process_umask() -> std::io::Result<u32> {
    let old = rustix::process::umask(rustix::fs::Mode::empty());
    rustix::process::umask(old);
    Ok(u32::from(old.bits()) & 0o777)
}

/// Whether something other than an empty directory is at `leaf` under `base`.
/// The destination's own status counts, not that of what a link there points to: a link is
/// not an empty directory, whatever its target is.
fn occupied(base: &Path, leaf: &Path) -> bool {
    let path = base.join(leaf);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() => {
            std::fs::read_dir(&path).map_or(true, |mut entries| entries.next().is_some())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // A link, a file, or a directory that cannot be listed, is not an empty directory.
        _ => true,
    }
}

/// The check before `new` publishes a file: nothing is at `file` in `parent`, not even a link.
fn absent(parent: &cap_std::fs::Dir, file: &std::ffi::OsStr) -> std::io::Result<bool> {
    match parent.symlink_metadata(file) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

/// What loading a plugin directory gave: the plugin, a problem in its files, or a refusal
/// because the directory cannot be read.
pub(crate) enum Loaded {
    Plugin(Box<Plugins>),
    Invalid(CliError),
}

/// Load the plugin in `dir` together with the core and the other built-in rules, under the
/// checks of a lint run.
pub(crate) fn load(dir: &Path, cwd: &Path) -> Result<Loaded, CliError> {
    let unreadable = |kind: String| {
        refusal(&AuthorText::DirUnreadable {
            path: shown_escaped(dir, cwd),
            kind,
        })
    };
    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(unreadable(std::io::ErrorKind::NotADirectory.to_string())),
        Err(e) => return Err(unreadable(e.kind().to_string())),
    }
    let built_in = RuleCatalog::load()?;
    let source = slopvac_plugin_loader::DirSource::new(dir);
    let root = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority()).ok();
    if let Some(problem) = root.and_then(|root| excluded_input(&root, &source)) {
        return Ok(Loaded::Invalid(problem));
    }
    let loaded = Plugins::with_dir_within(dir, Limits::default(), &[], &built_in.built_in());
    match settle(dir, cwd, &source, loaded)? {
        Loaded::Plugin(plugins) => missing_command(plugins, &source, dir, cwd),
        invalid @ Loaded::Invalid(_) => Ok(invalid),
    }
}

/// The refusal of a code plugin whose `command` is not among the files that the listing of
/// `source` gives, the check that `plugins build` makes on the files it captured, through
/// [`require_command`]. A data plugin has no command. A listing that fails is a failure of the
/// run, never a pass.
fn missing_command(
    plugins: Box<Plugins>,
    source: &dyn PluginSource,
    dir: &Path,
    cwd: &Path,
) -> Result<Loaded, CliError> {
    let Some(table) = plugin(&plugins).and_then(|plugin| plugin.manifest().plugin.as_ref()) else {
        return Ok(Loaded::Plugin(plugins));
    };
    let files = match source.files() {
        Ok(files) => files,
        // A listing that finds a file problem is invalid, as `settle` classifies it; only a
        // read failure is a failure to run.
        Err(SourceError::Read(e)) => {
            return Err(refusal(&AuthorText::DirUnreadable {
                path: shown_escaped(dir, cwd),
                kind: e.to_string(),
            }));
        }
        Err(e) => {
            return Ok(Loaded::Invalid(invalid_error(
                dir,
                cwd,
                &e.to_string(),
                e.code(),
            )));
        }
    };
    Ok(match require_command(&table.command, &files) {
        Ok(()) => Loaded::Plugin(plugins),
        Err(problem) => Loaded::Invalid(problem),
    })
}

/// The one membership rule for the `command` of a code plugin, shared by `plugins validate` and
/// `plugins build`: it must be the manifest or one of `files`, the listing of the plugin, which
/// leaves the manifest out. The manifest counts because the build captures it into the layer.
pub(crate) fn require_command(command: &str, files: &[String]) -> Result<(), CliError> {
    if command == slopvac_plugin_loader::MANIFEST_FILE || files.iter().any(|f| f == command) {
        Ok(())
    } else {
        Err(missing_input(command))
    }
}

/// The refusal of a plugin input that the files lack, with the raw `path` escaped once: `plugin-input-excluded` when the build
/// leaves the file out, `plugin-input-missing` otherwise. `plugins validate` and `plugins build`
/// both refuse the command through it.
pub(crate) fn missing_input(path: &str) -> CliError {
    let raw = if slopvac_plugin_loader::is_excluded(path) {
        AuthorText::InputExcluded {
            path: path.to_owned(),
        }
    } else {
        AuthorText::InputMissing {
            path: path.to_owned(),
        }
    };
    CliError::escaping(raw.code(), &slopvac_messages::render(&raw))
}

/// The refusal of the plugin below `root` whose manifest, read from `source`, selects a file
/// that the listing passes over, through [`slopvac_plugin_loader::excluded_input`]. `plugins validate`,
/// `plugins test` and `plugins build` all run it before the load. A manifest that cannot be
/// read or parsed gives none, and the load reports it.
fn excluded_input(root: &cap_std::fs::Dir, source: &dyn PluginSource) -> Option<CliError> {
    let manifest =
        slopvac_plugin_loader::Manifest::from_reader(source.manifest_text().ok()?.as_bytes())
            .ok()?;
    let refused = match slopvac_plugin_loader::excluded_input(root, &manifest)? {
        slopvac_plugin_loader::ExcludedInput::ScanLimit { glob, budget } => {
            AuthorText::InputScanLimit {
                glob,
                budget,
                depth: slopvac_plugin_loader::EXCLUDED_SCAN_DEPTH,
            }
        }
        slopvac_plugin_loader::ExcludedInput::File(path) => AuthorText::InputExcluded { path },
        // The enum is open; a new kind of problem names no file yet.
        _ => return None,
    };
    Some(refusal(&refused))
}

/// Load the plugin whose files `plugins build` captured from `dir` into `source`, with the
/// checks of [`load`], so the bytes that the checks pass are the bytes that the build plugins.
fn load_captured(
    dir: &Path,
    cwd: &Path,
    source: &slopvac_plugin_loader::MemorySource,
) -> Result<Loaded, CliError> {
    let built_in = RuleCatalog::load()?;
    let loaded = Plugins::with_source_within(source, Limits::default(), &[], &built_in.built_in());
    settle(dir, cwd, source, loaded)
}

/// The error that reports `reason` about the plugin in `dir`, with `code` when it has one. The
/// directory is escaped here, once. The `reason` is already escaped: the loader's error text
/// passes every name from the plugin through `slopvac_sanitize::line`, and [`deferred`] escapes
/// a parser's raw text once, so escaping it again would print `\u{9}` as `\\u{9}`. The report
/// notice keeps the raw directory.
fn invalid_error(dir: &Path, cwd: &Path, reason: &str, code: Option<&'static str>) -> CliError {
    let text = |path: String| AuthorText::Invalid {
        path,
        reason: reason.to_owned(),
    };
    let code = code.unwrap_or_else(|| text(String::new()).code());
    CliError::under_code(code, &text(shown_escaped(dir, cwd)))
        .with_report_message(&slopvac_messages::render(&text(shown(dir, cwd))))
}

/// The outcome of a load of the plugin in `dir` from `source`, with the deferred checks run on
/// the same source.
fn settle(
    dir: &Path,
    cwd: &Path,
    source: &dyn PluginSource,
    loaded: Result<Plugins, SyncedError>,
) -> Result<Loaded, CliError> {
    let unreadable = |kind: String| {
        refusal(&AuthorText::DirUnreadable {
            path: shown_escaped(dir, cwd),
            kind,
        })
    };
    let invalid_error =
        |reason: String, code: Option<&'static str>| invalid_error(dir, cwd, &reason, code);
    let invalid =
        |reason: String, code: Option<&'static str>| Loaded::Invalid(invalid_error(reason, code));
    let plugins = match loaded {
        Ok(plugins) => plugins,
        // A file that exists and cannot be read is a failure to run, not a problem of the
        // plugin.
        Err(SyncedError::Plugin(PluginLoadError::Source(SourceError::Read(e)))) => {
            return Err(unreadable(e.to_string()));
        }
        // A file over its size cap is refused whole: the run is incomplete, with the code of
        // the cap (policies.md, 1.9), not a problem of the plugin.
        Err(SyncedError::Plugin(PluginLoadError::Source(e))) if is_cap(&e) => {
            return Err(invalid_error(e.to_string(), e.code()));
        }
        Err(e) => return Ok(invalid(e.to_string(), e.code())),
    };
    match deferred(source, &plugins) {
        Ok(()) => Ok(Loaded::Plugin(Box::new(plugins))),
        Err(Deferred::Unreadable(e)) => Err(unreadable(e)),
        Err(Deferred::Capped { reason, code }) => Err(invalid_error(reason, code)),
        Err(Deferred::Invalid { reason, code }) => Ok(invalid(reason, code)),
    }
}

/// Whether `e` is a file over its size cap. The run refuses such a file whole (policies.md, 1.9).
const fn is_cap(e: &SourceError) -> bool {
    matches!(
        e,
        SourceError::TooLarge { .. }
            | SourceError::StyleTooLarge { .. }
            | SourceError::ConfigTooLarge { .. }
    )
}

/// Why a file that a load reads only when a run needs it did not check. Every reason is escaped
/// once: the loader's text and the source caps' text arrive escaped, and the raw text of a
/// style, terms, blocklist or config parser goes through [`raw`].
enum Deferred {
    /// The file exists and cannot be read.
    Unreadable(String),
    /// The file is over its size cap: the run is incomplete, with the code of the cap.
    Capped {
        reason: String,
        code: Option<&'static str>,
    },
    /// The file breaks its schema.
    Invalid {
        reason: String,
        code: Option<&'static str>,
    },
}

/// The display of a parser error, which holds the plugin's names raw, escaped once.
fn raw(e: &dyn std::fmt::Display) -> String {
    slopvac_sanitize::line(&e.to_string())
}

/// Check the files that a run reads only when it needs them: the plugin's styles, configs,
/// terms and blocklists, each with the parser that a run uses for it, read from `source`. The
/// authoring load read and charged the terms and blocklists already.
fn deferred(source: &dyn PluginSource, plugins: &Plugins) -> Result<(), Deferred> {
    let Some(plugin) = plugin(plugins) else {
        return Ok(());
    };
    let manifest = plugin.manifest();
    let id = manifest.id.as_str();
    let provides = &manifest.provides;
    // One cap per file kind: `cap` bounds the read, and `wrap` maps a size refusal to the
    // error of the file's kind.
    let read = |path: &slopvac_plugin_loader::PluginPath,
                cap: u64,
                wrap: fn(&slopvac_plugin_loader::PluginPath, u64) -> SourceError| {
        match source.read_capped(path, cap) {
            Ok(text) => Ok(text),
            Err(SourceError::Read(e)) => Err(Deferred::Unreadable(e.to_string())),
            Err(SourceError::TooLarge { cap }) => {
                let e = wrap(path, cap);
                Err(Deferred::Capped {
                    reason: e.to_string(),
                    code: e.code(),
                })
            }
            Err(e) => Err(Deferred::Invalid {
                reason: e.to_string(),
                code: e.code(),
            }),
        }
    };
    let invalid = |e: &dyn std::fmt::Display| Deferred::Invalid {
        reason: raw(e),
        code: None,
    };
    for path in &provides.styles {
        let file = slopvac_styles::StyleFile::new(id, path.as_str());
        slopvac_styles::Style::parse_plugin(
            slopvac_plugin_loader::stem(path),
            file,
            &read(path, slopvac_styles::MAX_STYLE_BYTES, |p, cap| {
                SourceError::StyleTooLarge {
                    style: slopvac_plugin_loader::stem(p).to_owned(),
                    cap,
                }
            })?,
        )
        .map_err(|e| match e {
            // A file over its cap makes the run incomplete: it exits 2 (policies.md §1.9).
            slopvac_styles::StyleError::TooLarge { .. } => Deferred::Capped {
                reason: raw(&e),
                code: Some(slopvac_config::Code::StyleTooLarge.as_str()),
            },
            e => invalid(&e),
        })?;
    }
    for (path, text) in plugin.terms() {
        // A pattern is compiled as `lint` compiles it, so a plugin that passes loads. Its slow
        // shapes are not printed here: they warn in the `lint` of a project that lists the
        // plugin (plugins.md, section 6).
        let file = slopvac_terms::TermsFile::parse(path.as_str(), text).map_err(|e| invalid(&e))?;
        crate::lint_terms::check_patterns(path.as_str(), &file).map_err(|e| invalid(&e))?;
    }
    for (path, text) in plugin.blocklists() {
        let format = Path::new(path.as_str())
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        slopvac_terms::Blocklist::parse(path.as_str(), &format, text).map_err(|e| invalid(&e))?;
    }
    // A config of a plugin is checked against the config schema on its own. What it names, a
    // config it extends or a style it lists, depends on the project that extends it and is not
    // resolved. Two configs that lint gives one name would share it, and a project would reach
    // only the first.
    let mut names = std::collections::BTreeMap::new();
    for path in &provides.configs {
        let name = slopvac_plugin_loader::stem(path);
        if let Some(first) = names.insert(name, path) {
            return Err(Deferred::Invalid {
                // The reason reaches `invalid_error` already escaped, like the loader's text.
                reason: slopvac_messages::render(&AuthorText::ConfigNameTaken {
                    first: slopvac_sanitize::line(first.as_str()),
                    second: slopvac_sanitize::line(path.as_str()),
                    name: slopvac_sanitize::line(&format!("{id}:{name}")),
                }),
                code: None,
            });
        }
        slopvac_config::check_text(
            path.as_str(),
            read(path, slopvac_config::MAX_CONFIG_BYTES, |p, cap| {
                SourceError::ConfigTooLarge {
                    path: p.as_str().to_owned(),
                    cap,
                }
            })?,
        )
        .map_err(|e| {
            let code = Some(e.code().as_str());
            let reason = raw(&e);
            if e.code() == slopvac_config::Code::TooLarge {
                Deferred::Capped { reason, code }
            } else {
                Deferred::Invalid { reason, code }
            }
        })?;
    }
    Ok(())
}

/// The plugin of a loaded pair: the second plugin, after the core.
fn plugin(plugins: &Plugins) -> Option<&LoadedPlugin> {
    plugins.plugins().get(1)
}

/// `plugins validate [path]`. Exits 0 when the plugin is valid, 1 when its files have a
/// problem, and 2 when the directory cannot be read.
fn validate(dir: &Path, cwd: &Path, out: &mut dyn Write) -> Result<u8, CliError> {
    let plugins = match load(dir, cwd)? {
        Loaded::Plugin(plugins) => plugins,
        Loaded::Invalid(problem) => {
            say(
                out,
                &AuthorText::Problem {
                    code: problem.code.to_owned(),
                    message: problem.message,
                },
            )?;
            return Ok(exit::GATE_FAILED);
        }
    };
    if let Some(plugin) = plugin(&plugins) {
        let manifest = plugin.manifest();
        let rules = plugin
            .rules()
            .categories()
            .iter()
            .flat_map(slopvac_rules::LoadedCategory::rules)
            .count();
        say(
            out,
            &AuthorText::Valid {
                id: manifest.id.as_str().to_owned(),
                version: manifest.version.to_string(),
                kind: match manifest.kind {
                    slopvac_plugin_loader::PluginKind::Data => "data",
                    // The enum is open; every kind but data runs code.
                    _ => "code",
                }
                .to_owned(),
                rules,
            },
        )?;
    }
    Ok(exit::PASS)
}

/// `plugins test [path]`: run the test cases and examples of the plugin's own rules, as the
/// case runner does. A plugin that does not load cannot be tested, so it exits 2. A plugin
/// with no rule, such as a data plugin that provides only terms files, has no case to run: the
/// run is complete and exits 0 with the info notice `plugin-test-no-rules`.
fn test(dir: &Path, cwd: &Path, out: &mut dyn Write) -> Result<u8, CliError> {
    let plugins = match load(dir, cwd)? {
        Loaded::Plugin(plugins) => plugins,
        Loaded::Invalid(problem) => return Err(problem),
    };
    let Some(set) = plugins.shared_rule_sets().into_iter().nth(1) else {
        return Ok(exit::INCOMPLETE);
    };
    let no_rules = set.rules().next().is_none();
    let case_error = |e: &dyn std::fmt::Display| {
        let raw = AuthorText::TestNotRun {
            path: shown(dir, cwd),
            reason: e.to_string(),
        };
        CliError::escaping(raw.code(), &slopvac_messages::render(&raw))
    };
    let settings = slopvac_engine::cases::cli::default_settings().map_err(|e| case_error(&e))?;
    let engine =
        slopvac_engine::Engine::new_shared(vec![set], settings).map_err(|e| case_error(&e))?;
    let report = slopvac_engine::cases::run_cases(&engine, None).map_err(|e| case_error(&e))?;
    let write_failed = |e: std::io::Error| output_failed(&e);
    writeln!(out, "{report}").map_err(write_failed)?;
    if let Some(notice) = report.unchecked_notice() {
        writeln!(out, "{}", slopvac_report::render_notice(&notice)).map_err(write_failed)?;
    }
    if no_rules && let Some(plugin) = plugin(&plugins) {
        let entry = AuthorText::TestNoRules {
            id: slopvac_sanitize::line(plugin.manifest().id.as_str()),
        };
        #[expect(
            clippy::expect_used,
            reason = "the code is a registered kebab-case literal and a rendered template is never empty"
        )]
        let notice =
            slopvac_model::Notice::try_from_catalog(slopvac_model::NoticeLevel::Info, &entry)
                .expect("the registered notice is a valid notice message");
        writeln!(out, "{}", slopvac_report::render_notice(&notice)).map_err(write_failed)?;
    }
    Ok(u8::try_from(report.exit_code()).unwrap_or(exit::INCOMPLETE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write that the file system refuses names the kind of the refusal, not the step phrase
    /// that precedes a path. The parent of the file is a regular file, which refuses the write
    /// for every user, root included.
    #[test]
    fn a_refused_write_names_the_kind_of_the_refusal() {
        let root = tempfile::tempdir().expect("root");
        std::fs::write(root.path().join("w"), b"").expect("file");
        let handle = cap_std::fs::Dir::open_ambient_dir(root.path(), cap_std::ambient_authority())
            .expect("open");
        let opts = slopvac_fs::WriteOptions::new().create_parents(true);
        let written =
            slopvac_fs::write_atomic_if(&handle, Path::new("w/a.toml"), b"x", opts, absent);
        let e = written.expect_err("a file as the parent refuses the write");
        assert_eq!(
            write_failure_kind(&e),
            std::io::ErrorKind::NotADirectory.to_string()
        );
    }

    /// An invalid plugin in a directory with a backslash in its name shows the path escaped
    /// once on the terminal, and raw in the report message.
    #[test]
    fn an_invalid_plugin_path_is_escaped_once() {
        let cwd = tempfile::tempdir().expect("cwd");
        let dir = cwd.path().join("a\\b");
        std::fs::create_dir(&dir).expect("mkdir");
        let Ok(Loaded::Invalid(err)) = load(&dir, cwd.path()) else {
            panic!("the empty directory is an invalid plugin");
        };
        assert!(err.message.contains("a\\\\b"), "{}", err.message);
        assert!(!err.message.contains("a\\\\\\\\b"), "{}", err.message);
        let report = err.report_message.expect("a report message");
        assert!(
            report.contains("a\\b") && !report.contains("a\\\\b"),
            "{report}"
        );
    }

    /// When the umask cannot be read, `plugins new` refuses with `plugin-write-failed` before
    /// it creates a directory or a file (plugins.md, section 8).
    #[test]
    fn new_without_a_readable_umask_creates_no_directory_or_file() {
        let cwd = tempfile::tempdir().expect("cwd");
        let dir = cwd.path().join("parent/p");
        let matches = slopvac_plugins::command()
            .try_get_matches_from([
                "plugins".into(),
                "new".into(),
                "p".into(),
                "--dir".into(),
                dir.into_os_string(),
            ])
            .expect("args");
        let new_matches = matches.subcommand_matches("new").expect("new");

        let err = new(new_matches, cwd.path(), &mut Vec::new(), || {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        })
        .expect_err("refused");

        assert_eq!(err.code, "plugin-write-failed");
        assert_eq!(std::fs::read_dir(cwd.path()).expect("list").count(), 0);
    }

    /// A `Umask:` line gives its octal value; a missing or malformed line gives none; bits
    /// above the permission bits are masked off.
    #[cfg(target_os = "linux")]
    #[rstest::rstest]
    #[case::valid(b"Name:\tx\nUmask:\t0022\nPid:\t1\n", Some(0o022))]
    #[case::restrictive(b"Umask:\t0077\n", Some(0o077))]
    #[case::missing(b"Name:\tx\nPid:\t1\n", None)]
    #[case::malformed(b"Umask:\tzz\n", None)]
    #[case::empty(b"Umask:\t\n", None)]
    #[case::extra_bits_masked(b"Umask:\t7777\n", Some(0o777))]
    #[case::name_cut_inside_a_character(b"Name:\t01234567890123\xc3\nUmask:\t0077\n", Some(0o077))]
    fn umask_from_status_reads_the_umask_line(#[case] status: &[u8], #[case] want: Option<u32>) {
        assert_eq!(umask_from_status(status), want);
    }

    /// The umask of the test process reads from `/proc/self/status` and has only permission bits.
    #[cfg(target_os = "linux")]
    #[test]
    fn process_umask_reads_the_live_status_file() {
        let from_status = process_umask().expect("/proc/self/status has a Umask line");
        assert_eq!(from_status & !0o777, 0);
    }
}
