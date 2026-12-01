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
use slopvac_model::{ApiVersion, PackId, RESERVED_ID};
use slopvac_packs::{Limits, LoadedPack, PackError, PackSource, Packs, SourceError, SyncedError};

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
        Some(("new", m)) => new(m, &cwd, out),
        Some(("validate", m)) => validate(&plugin_dir(m), &cwd, out),
        Some(("test", m)) => test(&plugin_dir(m), &cwd, out),
        Some(("build", m)) => build::build(m, &plugin_dir(m), &cwd, out),
        _ => Ok(exit::INCOMPLETE),
    }
}

/// Run `plugins publish`. `offline` is the `--offline` flag; `SLOPVAC_OFFLINE` counts too.
///
/// # Errors
/// A [`CliError`], which exits 2.
pub(crate) fn run_publish(
    m: &ArgMatches,
    offline: bool,
    env: &dyn crate::env::Env,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let cwd = std::env::current_dir().unwrap_or_default();
    match m.subcommand() {
        Some(("publish", m)) => publish::publish(m, &plugin_dir(m), &cwd, offline, env, out),
        _ => Ok(exit::INCOMPLETE),
    }
}

fn plugin_dir(m: &ArgMatches) -> PathBuf {
    m.get_one::<String>("path")
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn shown(path: &Path, cwd: &Path) -> String {
    crate::redact::shown_path(path, cwd)
}

fn refusal(message: &AuthorText) -> CliError {
    CliError::new(message.code(), slopvac_messages::render(message))
}

/// The `output-failed` error of a write to the output that failed.
fn output_failed(e: &std::io::Error) -> CliError {
    let sentence = AuthorText::OutputFailed {
        kind: e.kind().to_string(),
    };
    let refusal = IoMessage::OutputFailed {
        detail: slopvac_messages::render(&sentence),
    };
    CliError::new(refusal.code(), refusal.text())
}

fn say(out: &mut dyn Write, message: &AuthorText) -> Result<(), CliError> {
    writeln!(out, "{}", slopvac_messages::render(message)).map_err(|e| output_failed(&e))
}

/// `plugins new <name> [--kind data|code] [--dir <path>]`.
fn new(m: &ArgMatches, cwd: &Path, out: &mut dyn Write) -> Result<u8, CliError> {
    let name = m.get_one::<String>("name").map_or("", String::as_str);
    let kind = m.get_one::<String>("kind").map_or("data", String::as_str);
    if kind != "data" {
        return Err(refusal(&AuthorText::KindUnsupported {
            kind: kind.to_owned(),
        }));
    }
    if name == RESERVED_ID || PackId::new(name).is_err() {
        return Err(refusal(&AuthorText::IdInvalid {
            id: slopvac_sanitize::line(name),
        }));
    }
    let dir = m
        .get_one::<PathBuf>("dir")
        .cloned()
        .unwrap_or_else(|| PathBuf::from(name));
    let occupied = match std::fs::read_dir(&dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // A file, or a directory that cannot be listed, is not an empty directory.
        Err(_) => true,
    };
    if occupied {
        return Err(refusal(&AuthorText::DirExists {
            path: shown(&dir, cwd),
        }));
    }
    let api = format!("slopvac_api = {}\n", ApiVersion::highest_supported().get());
    let files = [
        (
            PathBuf::from(slopvac_packs::MANIFEST_FILE),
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
    for (rel, text) in &files {
        let path = dir.join(rel);
        let written = crate::init::publish(&path, text, false).map_err(|e| {
            refusal(&AuthorText::WriteFailed {
                path: shown(&path, cwd),
                kind: e.kind().to_string(),
            })
        })?;
        // The directory was empty when the command started, so a file that is there now was
        // put there by another process meanwhile, and it is kept.
        if written == crate::init::Published::Kept {
            return Err(refusal(&AuthorText::DirExists {
                path: shown(&dir, cwd),
            }));
        }
        say(
            out,
            &AuthorText::Wrote {
                path: shown(&path, cwd),
            },
        )?;
    }
    say(
        out,
        &AuthorText::NewNext {
            path: shown(&dir, cwd),
        },
    )?;
    Ok(exit::PASS)
}

/// What loading a plugin directory gave: the plugin, a problem in its files, or a refusal
/// because the directory cannot be read.
enum Loaded {
    Plugin(Box<Packs>),
    Invalid(CliError),
}

/// Load the plugin in `dir` together with the core and the other built-in rules, under the
/// checks of a lint run.
fn load(dir: &Path, cwd: &Path) -> Result<Loaded, CliError> {
    let unreadable = |kind: String| {
        refusal(&AuthorText::DirUnreadable {
            path: shown(dir, cwd),
            kind,
        })
    };
    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(unreadable(std::io::ErrorKind::NotADirectory.to_string())),
        Err(e) => return Err(unreadable(e.kind().to_string())),
    }
    let built_in = RuleCatalog::load()?;
    let invalid = |reason: String, code: Option<&'static str>| {
        let raw = AuthorText::Invalid {
            path: shown(dir, cwd),
            reason,
        };
        let code = code.unwrap_or_else(|| raw.code());
        Loaded::Invalid(CliError::escaping(code, &slopvac_messages::render(&raw)))
    };
    let packs = match Packs::with_dir_within(dir, Limits::default(), &[], &built_in.built_in()) {
        Ok(packs) => packs,
        // A file that exists and cannot be read is a failure to run, not a problem of the
        // plugin.
        Err(SyncedError::Pack(PackError::Source(SourceError::Read(e)))) => {
            return Err(unreadable(e.to_string()));
        }
        Err(e) => return Ok(invalid(e.to_string(), e.code())),
    };
    match deferred(dir, &packs) {
        Ok(()) => Ok(Loaded::Plugin(Box::new(packs))),
        Err(Deferred::Unreadable(e)) => Err(unreadable(e)),
        Err(Deferred::Invalid { reason, code }) => Ok(invalid(reason, code)),
    }
}

/// Why a file that a load reads only when a run needs it did not check.
enum Deferred {
    /// The file exists and cannot be read.
    Unreadable(String),
    /// The file breaks its schema.
    Invalid {
        reason: String,
        code: Option<&'static str>,
    },
}

/// Check the files that a load reads only when a run needs them: the plugin's styles, configs,
/// terms and blocklists, each with the parser that a run uses for it.
fn deferred(dir: &Path, packs: &Packs) -> Result<(), Deferred> {
    let Some(pack) = plugin(packs) else {
        return Ok(());
    };
    let manifest = pack.manifest();
    let id = manifest.id.as_str();
    let provides = &manifest.provides;
    let source = slopvac_packs::DirSource::new(dir);
    let read = |path: &slopvac_packs::PackPath| match source.read(path) {
        Ok(text) => Ok(text),
        Err(SourceError::Read(e)) => Err(Deferred::Unreadable(e.to_string())),
        Err(e) => Err(Deferred::Invalid {
            reason: e.to_string(),
            code: e.code(),
        }),
    };
    let invalid = |e: &dyn std::fmt::Display| Deferred::Invalid {
        reason: e.to_string(),
        code: None,
    };
    let stem = |path: &slopvac_packs::PackPath| {
        Path::new(path.as_str())
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned()
    };
    for path in &provides.styles {
        slopvac_styles::Style::parse_plugin(&stem(path), &read(path)?).map_err(|e| invalid(&e))?;
    }
    for path in &provides.terms {
        slopvac_terms::TermsFile::parse(path.as_str(), &read(path)?).map_err(|e| invalid(&e))?;
    }
    for path in &provides.blocklists {
        let format = Path::new(path.as_str())
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        slopvac_terms::Blocklist::parse(path.as_str(), &format, &read(path)?)
            .map_err(|e| invalid(&e))?;
    }
    // A config of a plugin is checked against the config schema on its own. What it names, a
    // config it extends or a style it lists, depends on the project that extends it and is not
    // resolved. Two configs that lint gives one name would share it, and a project would reach
    // only the first.
    let mut names = std::collections::BTreeMap::new();
    for path in &provides.configs {
        let name = slopvac_packs::stem(path);
        if let Some(first) = names.insert(name, path) {
            return Err(Deferred::Invalid {
                reason: slopvac_messages::render(&AuthorText::ConfigNameTaken {
                    first: first.as_str().to_owned(),
                    second: path.as_str().to_owned(),
                    name: format!("{id}:{name}"),
                }),
                code: None,
            });
        }
        slopvac_config::check_text(path.as_str(), read(path)?).map_err(|e| Deferred::Invalid {
            reason: e.to_string(),
            code: Some(e.code().as_str()),
        })?;
    }
    Ok(())
}

/// The plugin of a loaded pair: the second pack, after the core.
fn plugin(packs: &Packs) -> Option<&LoadedPack> {
    packs.packs().get(1)
}

/// `plugins validate [path]`. Exits 0 when the plugin is valid, 1 when its files have a
/// problem, and 2 when the directory cannot be read.
fn validate(dir: &Path, cwd: &Path, out: &mut dyn Write) -> Result<u8, CliError> {
    let packs = match load(dir, cwd)? {
        Loaded::Plugin(packs) => packs,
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
    if let Some(pack) = plugin(&packs) {
        let manifest = pack.manifest();
        let rules = pack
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
                    slopvac_packs::PackKind::Data => "data",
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
/// case runner does. A plugin that does not load cannot be tested, so it exits 2.
fn test(dir: &Path, cwd: &Path, out: &mut dyn Write) -> Result<u8, CliError> {
    let packs = match load(dir, cwd)? {
        Loaded::Plugin(packs) => packs,
        Loaded::Invalid(problem) => return Err(problem),
    };
    let Some(set) = packs.into_rule_sets().into_iter().nth(1) else {
        return Ok(exit::INCOMPLETE);
    };
    let case_error = |e: &dyn std::fmt::Display| {
        let raw = AuthorText::TestNotRun {
            path: shown(dir, cwd),
            reason: e.to_string(),
        };
        CliError::escaping(raw.code(), &slopvac_messages::render(&raw))
    };
    let settings = slopvac_engine::cases::cli::default_settings().map_err(|e| case_error(&e))?;
    let engine = slopvac_engine::Engine::new(vec![set], settings).map_err(|e| case_error(&e))?;
    let report = slopvac_engine::cases::run_cases(&engine, None).map_err(|e| case_error(&e))?;
    let write_failed = |e: std::io::Error| output_failed(&e);
    writeln!(out, "{report}").map_err(write_failed)?;
    if let Some(notice) = report.unchecked_notice() {
        writeln!(out, "{}", slopvac_report::render_notice(&notice)).map_err(write_failed)?;
    }
    Ok(u8::try_from(report.exit_code()).unwrap_or(exit::INCOMPLETE))
}
