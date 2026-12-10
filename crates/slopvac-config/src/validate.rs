//! `slopvac validate`: check config, front matter and inline directives without linting.
//!
//! The CLI crate wires `command` and `run` into its tree. The checks are plain functions so the
//! language server and tests call them directly.

use std::fs;
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use clap::{Arg, ArgAction, ArgMatches, Command};
use ignore::WalkBuilder;
use slopvac_messages::Catalog;

use crate::diag::{Code, SourceFile, render};
use crate::directives;
use crate::discover::Discovery;
use crate::error::{ConfigError, error_line};
use crate::frontmatter::{self, Policy};
use crate::load::LoadedConfig;
use crate::messages::{ConfigMessage, ConfigPhrase, ConfigText};
use crate::presets::Presets;
use crate::read::{MAX_DOCUMENT_BYTES, ReadFailure, read_text};

/// The JSON Schema of the `slopvac:` front-matter block, for editors.
pub const FRONTMATTER_SCHEMA: &str = include_str!("../../../schemas/v3/frontmatter.schema.json");

/// The JSON Schema of `slopvac.toml`, for editors.
pub const CONFIG_SCHEMA: &str = include_str!("../../../schemas/v3/config.schema.json");

/// File extensions that `validate` reads when it walks a directory.
const DOCUMENT_EXTENSIONS: &[&str] = &["md", "markdown", "mdx", "rst", "txt", "html", "htm"];

/// One thing wrong, already rendered for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The file it was found in.
    pub file: String,
    /// The error class.
    pub code: Option<Code>,
    /// Plain-text output with the source line and a pointer.
    pub rendered: String,
}

/// What a validation run found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// How many documents and config files were read.
    pub checked: usize,
    /// Every problem, in the order found.
    pub problems: Vec<Problem>,
    incomplete: bool,
}

impl Report {
    /// Process exit code: 0 when clean, 1 for problems in documents, and 2 when the check is
    /// incomplete: a config did not load, a path did not exist, or a file or directory could not
    /// be read. A run that skipped something never reports clean.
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
/// it) and every document under `paths`.
///
/// A path that is a directory is walked for documents. With no paths the run checks the
/// config alone.
pub fn validate(
    cwd: &Path,
    explicit: Option<&Path>,
    paths: &[PathBuf],
    presets: &dyn Presets,
) -> Report {
    let mut report = Report::default();
    let discovery = Discovery::new(presets);
    let config = match explicit {
        Some(p) => discovery.explicit_in(cwd, p).map(Some),
        None => discovery.nearest(cwd),
    };
    let config = match config {
        Ok(c) => c,
        Err(e) => {
            report.incomplete = true;
            report.problems.push(config_problem(&e));
            return report;
        }
    };
    let mut seen: Vec<*const LoadedConfig> = Vec::new();
    if let Some(c) = &config {
        check_config_once(c, &mut seen, &mut report);
    }
    let files = collect(paths, cwd, &mut report);
    for file in files {
        let config = match (&config, explicit) {
            (Some(c), Some(_)) => Some(Arc::clone(c)),
            _ => match file.parent().map(|d| discovery.nearest(d)) {
                Some(Ok(c)) => c,
                Some(Err(e)) => {
                    report.incomplete = true;
                    report.problems.push(config_problem(&e));
                    continue;
                }
                None => None,
            },
        };
        if let Some(c) = &config {
            check_config_once(c, &mut seen, &mut report);
        }
        check_document(&file, cwd, config.as_deref(), &mut report);
    }
    report
}

/// Count a loaded config and check its referenced files, once per distinct config.
fn check_config_once(
    config: &Arc<LoadedConfig>,
    seen: &mut Vec<*const LoadedConfig>,
    report: &mut Report,
) {
    let id = Arc::as_ptr(config);
    if seen.contains(&id) {
        return;
    }
    seen.push(id);
    report.checked += config.files.len();
    report.problems.extend(missing_term_files(config));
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

fn collect(paths: &[PathBuf], cwd: &Path, report: &mut Report) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        let p = if p.is_absolute() {
            p.clone()
        } else {
            cwd.join(p)
        };
        let shown = shown_path(&p, cwd);
        if p.is_dir() {
            let mut found = Vec::new();
            for entry in WalkBuilder::new(&p)
                .standard_filters(false)
                .hidden(true)
                .build()
            {
                match entry {
                    Ok(e) => {
                        let f = e.into_path();
                        if f.is_file() && has_document_extension(&f) {
                            found.push(f);
                        }
                    }
                    Err(err) => {
                        let reason = err.io_error().map_or(
                            ConfigPhrase::ReasonDirectory.as_static(),
                            crate::error::reason,
                        );
                        unreadable(
                            report,
                            &shown,
                            &ConfigText::UnreadableInside {
                                path: shown.clone(),
                                reason: reason.to_owned(),
                            },
                        );
                    }
                }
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

fn has_document_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| DOCUMENT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn check_document(file: &Path, cwd: &Path, config: Option<&LoadedConfig>, report: &mut Report) {
    let shown = shown_path(file, cwd);
    if let Some(c) = config
        && let Ok(canon) = fs::canonicalize(file)
        && let Ok(rel) = canon.strip_prefix(&c.root)
        && c.is_excluded(rel)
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
    let mut diagnostics = frontmatter::read(&text, &shown, &policy).diagnostics;
    diagnostics.extend(directives::read(&text, &shown, &policy).diagnostics);
    for d in diagnostics {
        report.problems.push(Problem {
            file: shown.clone(),
            code: Some(d.code),
            rendered: render(
                SourceFile {
                    name: &shown,
                    text: &text,
                },
                std::slice::from_ref(&d),
            ),
        });
    }
}

/// `terms.files` and `terms.blocklists` entries that name no file, in the config chain.
fn missing_term_files(config: &LoadedConfig) -> Vec<Problem> {
    let mut out = Vec::new();
    for file in &config.files {
        let dir = Path::new(&file.display)
            .parent()
            .map_or_else(|| config.root.clone(), |p| config.root.join(p));
        for key in ["files", "blocklists"] {
            let Some(s) = file.settings.iter().find(|s| s.path == ["terms", key]) else {
                continue;
            };
            for name in s
                .value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
            {
                if !crate::load::normalise_join(&dir, name).is_file() {
                    let message = ConfigText::TermFileMissing {
                        key: key.to_owned(),
                        name: name.to_owned(),
                        file: file.display.clone(),
                        line: s.source.line.map_or(1, NonZeroUsize::get),
                        column: s.source.column.map_or(1, NonZeroUsize::get),
                    };
                    out.push(Problem {
                        file: file.display.clone(),
                        code: Some(Code::InvalidValue),
                        rendered: error_line(Code::InvalidValue, &message),
                    });
                }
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

/// Run the subcommand, writing to `out`. Returns the exit code.
pub fn run(
    matches: &ArgMatches,
    cwd: &Path,
    presets: &dyn Presets,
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
        .map(|v| v.cloned().collect())
        .unwrap_or_default();
    let config = matches.get_one::<PathBuf>("config");
    let report = validate(cwd, config.map(PathBuf::as_path), &paths, presets);
    for p in &report.problems {
        writeln!(out, "{}\n", p.rendered)?;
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

/// How a document is named in the report: relative to `cwd` when it sits under it, else
/// `<external>/<file name>`, so no run prints the directories above or beside the project
/// (policies.md, 1.7).
fn shown_path(path: &Path, cwd: &Path) -> String {
    match path.strip_prefix(cwd) {
        Ok(rel) => slash_path(rel),
        Err(_) if path.is_absolute() => {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            format!("<external>/{name}")
        }
        Err(_) => slash_path(path),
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
