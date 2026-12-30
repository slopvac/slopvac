//! The `slopvac terms` command: list, search, add, remove, check and import.
//!
//! `command()` returns the clap tree and `run()` executes a parsed match. The
//! CLI crate mounts them; nothing here owns `main`.

use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use clap::builder::PossibleValuesParser;
use clap::{Arg, ArgAction, ArgMatches, Command};
use pulldown_cmark::{Event, Options, Parser, Tag};
use slopvac_model::{BomMode, SourceIndex};

use crate::edit::{Ambient, Save, TermsDoc, infer_ignore_case};
use crate::import::{self, Source};
use crate::messages::{TermsPhrase, TermsText};
use crate::shape::KNOWN_KINDS;
use crate::suggest::SuggestInput;
use crate::{EntryProblem, TermEntry, TermSet, TermsError, TermsFile};

/// The project terms file, relative to the directory of the project config.
pub const DEFAULT_FILE: &str = ".slopvac/terms.toml";

fn files_arg() -> Arg {
    files_arg_help(TermsPhrase::FilesHelp)
}

/// `--files` with the help of `phrase`.
fn files_arg_help(phrase: TermsPhrase) -> Arg {
    Arg::new("files")
        .long("files")
        .value_name("PATH")
        .action(ArgAction::Append)
        .help(phrase.as_static())
}

/// The `terms` command tree.
#[must_use]
pub fn command() -> Command {
    Command::new("terms")
        .about(TermsPhrase::About.as_static())
        .subcommand_required(true)
        .subcommand(list_command())
        .subcommand(search_command())
        .subcommand(add_command())
        .subcommand(remove_command())
        .subcommand(check_command())
        .subcommand(suggest_command())
        .subcommand(import_command())
}

/// `terms list`.
fn list_command() -> Command {
    Command::new("list")
        .about(TermsPhrase::ListAbout.as_static())
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_name("KIND")
                .help(TermsPhrase::ListKindHelp.as_static()),
        )
        .arg(
            Arg::new("builtin")
                .long("builtin")
                .action(ArgAction::SetTrue)
                .help(TermsPhrase::BuiltinHelp.as_static()),
        )
        .arg(
            Arg::new("patterns")
                .long("patterns")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["kind", "builtin"])
                .help(TermsPhrase::PatternsHelp.as_static()),
        )
        .arg(files_arg_help(TermsPhrase::FilesReadHelp))
}

/// `terms search`.
fn search_command() -> Command {
    Command::new("search")
        .about(TermsPhrase::SearchAbout.as_static())
        .arg(
            Arg::new("query")
                .required(true)
                .help(TermsPhrase::QueryHelp.as_static()),
        )
        .arg(files_arg_help(TermsPhrase::FilesReadHelp))
}

/// `terms remove`.
fn remove_command() -> Command {
    Command::new("remove")
        .about(TermsPhrase::RemoveAbout.as_static())
        .arg(
            Arg::new("term")
                .required(true)
                .help(TermsPhrase::RemoveTermHelp.as_static()),
        )
        .arg(files_arg())
}

/// `terms check`.
fn check_command() -> Command {
    Command::new("check")
        .about(TermsPhrase::CheckAbout.as_static())
        .arg(
            Arg::new("paths")
                .required(true)
                .num_args(1..)
                .help(TermsPhrase::CheckPathsHelp.as_static()),
        )
        .arg(files_arg())
}

/// `terms suggest`.
fn suggest_command() -> Command {
    Command::new("suggest")
        .about(TermsPhrase::SuggestAbout.as_static())
        .arg(
            Arg::new("paths")
                .required(true)
                .num_args(1..)
                .help(TermsPhrase::SuggestPathsHelp.as_static()),
        )
        .arg(
            Arg::new("min")
                .long("min")
                .value_name("N")
                .default_value("2")
                .value_parser(clap::value_parser!(usize))
                .help(TermsPhrase::MinHelp.as_static()),
        )
        .arg(
            Arg::new("accept")
                .long("accept")
                .value_name("TERM")
                .action(ArgAction::Append)
                .help(TermsPhrase::AcceptHelp.as_static()),
        )
        .arg(files_arg())
}

/// `terms import`.
fn import_command() -> Command {
    Command::new("import")
        .about(TermsPhrase::ImportAbout.as_static())
        .arg(
            Arg::new("from")
                .long("from")
                .required(true)
                .value_parser(["vale", "cspell", "codespell"])
                .help(TermsPhrase::FromHelp.as_static()),
        )
        .arg(
            Arg::new("file")
                .required(true)
                .help(TermsPhrase::ImportFileHelp.as_static()),
        )
        .arg(files_arg())
}

/// `terms add`: one entry, with its kind, variants and casing.
fn add_command() -> Command {
    Command::new("add")
        .about(TermsPhrase::AddAbout.as_static())
        .arg(
            Arg::new("term")
                .required(true)
                .help(TermsPhrase::TermHelp.as_static()),
        )
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_name("KIND")
                .value_parser(PossibleValuesParser::new(KNOWN_KINDS))
                .hide_possible_values(true)
                .help(TermsPhrase::KindHelp.as_static()),
        )
        .arg(
            Arg::new("variant")
                .long("variant")
                .value_name("SPELLING")
                .action(ArgAction::Append)
                .help(TermsPhrase::VariantHelp.as_static()),
        )
        .arg(
            Arg::new("ignore-case")
                .long("ignore-case")
                .action(ArgAction::SetTrue)
                .conflicts_with("case-sensitive")
                .help(TermsPhrase::IgnoreCaseHelp.as_static()),
        )
        .arg(
            Arg::new("case-sensitive")
                .long("case-sensitive")
                .action(ArgAction::SetTrue)
                .help(TermsPhrase::CaseSensitiveHelp.as_static()),
        )
        .arg(files_arg())
}

/// The terms files of the command, and whether each must exist: the default file, and a file
/// that `--files` names for a change, is skipped when it is missing; a file that `--files` names
/// for a read, and a file the config lists, is not.
fn term_files(name: &str, m: &ArgMatches, cwd: &Path, project: &Project) -> (Vec<PathBuf>, bool) {
    let given: Vec<PathBuf> = m
        .get_many::<String>("files")
        .map_or_default(|v| v.map(|s| cwd.join(s)).collect());
    if !given.is_empty() {
        // A change creates the file it names; a read refuses a file that is not there.
        (given, !writes(name, m))
    } else if writes(name, m) {
        (project.write.iter().cloned().collect(), false)
    } else {
        (project.read.clone(), project.listed)
    }
}

/// Whether the `terms` subcommand `name`, with its matches `m`, changes a terms file: `add`,
/// `remove`, `import`, and `suggest` with `--accept`. It changes the first `--files` file, or the
/// write file of its [`Project`].
#[must_use]
pub fn writes(name: &str, m: &ArgMatches) -> bool {
    matches!(name, "add" | "remove" | "import")
        || (name == "suggest" && m.get_many::<String>("accept").is_some())
}

/// The terms files of a `terms` command given without `--files`: the files a listing reads, and
/// the one file a change writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    read: Vec<PathBuf>,
    /// Whether `read` is a list the config states, whose files must exist, rather than the
    /// default file, which is skipped when it is missing.
    listed: bool,
    write: Option<PathBuf>,
}

impl Project {
    /// The file `.slopvac/terms.toml` under `dir`, for reads and for writes.
    #[must_use]
    pub fn in_dir(dir: &Path) -> Self {
        let file = dir.join(DEFAULT_FILE);
        Self {
            read: vec![file.clone()],
            listed: false,
            write: Some(file),
        }
    }

    /// The project of the command in `matches`, the `terms` matches: `read` for a command that
    /// only reads, and `write` for one that changes a file. With `listed`, `read` is the
    /// `terms.files` list of the config and a missing file of it fails the command as `lint`
    /// fails it; without, `read` is the default file, skipped when it is missing.
    ///
    /// # Errors
    /// The error of `write`, when the command changes a file without `--files` and `write` is
    /// an error: no file is its target.
    pub fn new<E>(
        matches: &ArgMatches,
        (read, listed): (Vec<PathBuf>, bool),
        write: Result<PathBuf, E>,
    ) -> Result<Self, E> {
        let changes = matches
            .subcommand()
            .is_some_and(|(name, m)| writes(name, m) && m.get_many::<String>("files").is_none());
        match write {
            Ok(file) => Ok(Self {
                read,
                listed,
                write: Some(file),
            }),
            Err(err) if changes => Err(err),
            Err(_) => Ok(Self {
                read,
                listed,
                write: None,
            }),
        }
    }
}

/// The name of `path` in messages: relative to `cwd`, the project root, or `<external>/<name>`.
/// A URL that a config named as a terms file shows as `<scheme>://<host>/...`, so no user-info,
/// path, query or fragment of it reaches a message.
fn label(cwd: &Path, path: &Path) -> String {
    url_label(path).unwrap_or_else(|| slopvac_fs::display_under_root(path, cwd))
}

/// `path` as `<scheme>://<host>/...` when it holds a `<scheme>://`, else `None`. The host is
/// what follows the last `@` of the authority; an `@` after a `?` or `#` there leaves no host,
/// since the user-info may hold them.
fn url_label(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let at = raw.find("://")?;
    let start = raw[..at]
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
        .map_or(0, |i| i + 1);
    let scheme = &raw[start..at];
    let rest = &raw[at + 3..];
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    let host = match authority.rsplit_once('@') {
        Some((user, _)) if user.contains(['?', '#']) => "",
        Some((_, host)) => host,
        None => authority,
    };
    let host = &host[..host.find(['?', '#']).unwrap_or(host.len())];
    Some(format!("{scheme}://{host}/..."))
}

/// Read a file named on the command line, labelled relative to `cwd` in errors.
fn read_input(cwd: &Path, given: &str, cap: u64) -> Result<String, TermsError> {
    let path = cwd.join(given);
    crate::read::read_existing(&path, &label(cwd, &path), cap)
}

/// The entries of the terms files `paths`. With `must_exist`, a missing file fails as `lint`
/// fails it; without, it is skipped. Each file's patterns pass the check of `source`, once per
/// file of `checked`.
fn load_project(
    read: (&[PathBuf], bool),
    cwd: &Path,
    source: &SuggestSource<'_>,
    checked: &mut CheckedFiles,
) -> Result<Vec<TermEntry>, TermsError> {
    let mut out = Vec::new();
    each_file(read, cwd, source, checked, |file| {
        out.extend(file.file.terms.iter().cloned());
        Ok(())
    })?;
    Ok(out)
}

/// Give each terms file of `paths` that exists, from `checked`, to `each`, which keeps what it
/// needs of it. With `must_exist`, a missing file fails as `lint` fails it; without, it is
/// skipped.
fn each_file(
    (paths, must_exist): (&[PathBuf], bool),
    cwd: &Path,
    source: &SuggestSource<'_>,
    checked: &mut CheckedFiles,
    mut each: impl FnMut(&CheckedFile) -> Result<(), TermsError>,
) -> Result<(), TermsError> {
    for p in paths {
        if let Some(file) = checked.get(p, must_exist, cwd, source)? {
            each(file)?;
        }
    }
    Ok(())
}

/// A terms file that a command read, and whose patterns passed the check of its source.
struct CheckedFile {
    path: PathBuf,
    /// The file as messages name it.
    shown: String,
    /// The text of the read: the snapshot that an edit of the file starts from.
    text: String,
    file: TermsFile,
}

/// The terms files that one command has read, so each is read and checked once, and every
/// dictionary that names it, and an edit of it, take the same snapshot.
#[derive(Default)]
struct CheckedFiles(Vec<CheckedFile>);

impl CheckedFiles {
    /// The file at `p`, read and checked with `source` the first time it is asked for, or `None`
    /// when it is missing and not `must_exist`.
    fn get(
        &mut self,
        p: &Path,
        must_exist: bool,
        cwd: &Path,
        source: &SuggestSource<'_>,
    ) -> Result<Option<&CheckedFile>, TermsError> {
        if let Some(at) = self.0.iter().position(|f| f.path == p) {
            return Ok(Some(&self.0[at]));
        }
        // Only a missing default file is skipped: a directory on the way that denies access
        // fails the read, as it fails `lint`.
        let missing = std::fs::metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if missing && !must_exist {
            return Ok(None);
        }
        let shown = label(cwd, p);
        let text = crate::read::read_existing(p, &shown, crate::MAX_TERMS_FILE_BYTES)?;
        let file = TermsFile::parse(&shown, &text)?;
        if let Some(check) = source.patterns {
            check(p, &shown, &file)?;
        }
        self.0.push(CheckedFile {
            path: p.to_owned(),
            shown,
            text,
            file,
        });
        Ok(self.0.last())
    }
}

/// Open the terms file `file`, the first a change names, for the change to edit, refusing it
/// when a read of it would refuse its patterns, so a change never rewrites a file that `lint`
/// cannot load. The change edits the snapshot that the check passed, so a change made since
/// then fails the save as a conflict. A missing file starts a new document.
fn open_checked(
    file: &Path,
    cwd: &Path,
    source: &SuggestSource<'_>,
) -> Result<TermsDoc, TermsError> {
    let shown = label(cwd, file);
    let text = match crate::read::read(file, &shown, crate::MAX_TERMS_FILE_BYTES) {
        Ok(text) => text,
        Err(crate::read::ReadFailure::Missing(_)) => return Ok(TermsDoc::default()),
        Err(crate::read::ReadFailure::Error(e)) => return Err(e),
    };
    if let Some(check) = source.patterns {
        check(file, &shown, &TermsFile::parse(&shown, &text)?)?;
    }
    TermsDoc::from_snapshot(&shown, text)
}

fn io_err(e: &std::io::Error) -> TermsError {
    TermsError::Io {
        path: "output".to_owned(),
        message: e.to_string(),
    }
}

/// One-based line and code-point column of byte `at`, or `(1, 1)` when `at` is
/// not a valid position (a casing match always starts on a character boundary).
fn line_col(index: &SourceIndex<'_>, at: usize) -> (usize, usize) {
    index
        .line_col(at)
        .map_or((1, 1), |pos| (pos.line(), pos.column()))
}

/// Byte ranges of fenced and indented code blocks and inline code spans in
/// Markdown.
///
/// Block containers (quotes, lists) are resolved by the `CommonMark` parser.
#[must_use]
pub fn markdown_code_ranges(text: &str) -> Vec<Range<usize>> {
    markdown_ranges(text, false)
}

/// Parser-confirmed HTML ranges, which `terms suggest` never suggests from.
fn markdown_html_ranges(text: &str) -> Vec<Range<usize>> {
    markdown_ranges(text, true)
}

fn markdown_ranges(text: &str, html: bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for (event, range) in Parser::new_ext(text, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) if !html => out.push(range),
            Event::Html(_) | Event::InlineHtml(_) if html => out.push(range),
            _ => {}
        }
    }
    out
}

fn rows(project: &[TermEntry], builtin: bool) -> Vec<(TermEntry, &'static str)> {
    let mut rows: Vec<(TermEntry, &'static str)> =
        project.iter().cloned().map(|t| (t, "project")).collect();
    if builtin {
        rows.extend(
            TermsFile::builtin()
                .terms
                .into_iter()
                .map(|t| (t, "builtin")),
        );
    }
    rows
}

fn print_row(out: &mut dyn Write, t: &TermEntry, src: &str) -> Result<(), TermsError> {
    writeln!(
        out,
        "{}\t{}\t{}",
        t.term,
        t.kind.as_deref().unwrap_or("-"),
        src
    )
    .map_err(|e| io_err(&e))
}

fn cmd_list(
    m: &ArgMatches,
    cwd: &Path,
    (paths, must_exist): (&[PathBuf], bool),
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    if m.get_flag("patterns") {
        // Each field is escaped as one line, so a row holds three fields. The rows are written
        // once every file has passed, so a refused file leaves stdout empty, and they are
        // staged up to a cap.
        let mut rows = Vec::new();
        let mut staged: u64 = 0;
        let cap = slopvac_fs::MAX_DOCUMENT_BYTES;
        let mut checked = CheckedFiles::default();
        each_file((paths, must_exist), cwd, source, &mut checked, |file| {
            let shown = slopvac_sanitize::line(&file.shown);
            for p in &file.file.patterns {
                let description = p
                    .description
                    .as_deref()
                    .map_or_else(|| "-".into(), slopvac_sanitize::line);
                let pattern = slopvac_sanitize::line(&p.pattern);
                let row = format!("{pattern}\t{description}\t{shown}\n");
                staged = staged.saturating_add(row.len() as u64);
                if staged > cap {
                    return Err(TermsError::TooLarge {
                        code: crate::messages::patterns_too_large_code(),
                        path: file.shown.clone(),
                        cap,
                    });
                }
                rows.push(row);
            }
            Ok(())
        })?;
        for row in rows {
            out.write_all(row.as_bytes()).map_err(|e| io_err(&e))?;
        }
        return Ok(0);
    }
    let kind = m.get_one::<String>("kind");
    for (t, src) in rows(
        &load_project(
            (paths, must_exist),
            cwd,
            source,
            &mut CheckedFiles::default(),
        )?,
        m.get_flag("builtin"),
    ) {
        if kind.is_none_or(|k| t.kind.as_deref() == Some(k.as_str())) {
            print_row(out, &t, src)?;
        }
    }
    Ok(0)
}

/// A required string argument; clap rejects the command line before this runs
/// when it is missing.
#[expect(clippy::expect_used, reason = "clap enforces `required(true)` first")]
fn required<'a>(m: &'a ArgMatches, name: &str) -> &'a String {
    m.get_one::<String>(name).expect("required")
}

/// The values of a required multi-value argument.
#[expect(clippy::expect_used, reason = "clap enforces `required(true)` first")]
fn required_many<'a>(m: &'a ArgMatches, name: &str) -> clap::parser::ValuesRef<'a, String> {
    m.get_many::<String>(name).expect("required")
}

/// An argument that has a clap default, so it is always present.
#[expect(clippy::expect_used, reason = "clap fills the default")]
fn defaulted<'a, T: Clone + Send + Sync + 'static>(m: &'a ArgMatches, name: &str) -> &'a T {
    m.get_one::<T>(name).expect("has a default")
}

fn cmd_search(
    m: &ArgMatches,
    cwd: &Path,
    (paths, must_exist): (&[PathBuf], bool),
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    let q = required(m, "query").to_lowercase();
    let mut hits = 0;
    for (t, src) in rows(
        &load_project(
            (paths, must_exist),
            cwd,
            source,
            &mut CheckedFiles::default(),
        )?,
        true,
    ) {
        let hit = std::iter::once(&t.term)
            .chain(&t.variants)
            .any(|s| s.to_lowercase().contains(&q));
        if hit {
            hits += 1;
            print_row(out, &t, src)?;
        }
    }
    Ok(i32::from(hits == 0))
}

fn cmd_add(
    m: &ArgMatches,
    cwd: &Path,
    file: &Path,
    mut doc: TermsDoc,
    saver: &dyn Save,
    out: &mut dyn Write,
) -> Result<i32, TermsError> {
    let term = required(m, "term").clone();
    let case_sensitive = m.get_flag("case-sensitive");
    let ignore_case = if m.get_flag("ignore-case") {
        true
    } else if case_sensitive {
        false
    } else {
        infer_ignore_case(&term)
    };
    let entry = TermEntry {
        term: term.clone(),
        variants: m
            .get_many::<String>("variant")
            .map_or_default(|v| v.cloned().collect()),
        kind: m.get_one::<String>("kind").cloned(),
        ignore_case,
        case_sensitive,
    };
    doc.add(&entry)?;
    doc.save_through(saver, file, &label(cwd, file))?;
    let mode = if ignore_case {
        TermsPhrase::ModeIgnoreCase
    } else if case_sensitive {
        TermsPhrase::ModeExact
    } else {
        TermsPhrase::ModeFlagsWrongCase
    };
    let added = TermsText::AddedWithMode {
        term,
        mode: mode.as_static().to_owned(),
    };
    writeln!(out, "{added}").map_err(|e| io_err(&e))?;
    Ok(0)
}

fn cmd_remove(
    m: &ArgMatches,
    cwd: &Path,
    file: &Path,
    mut doc: TermsDoc,
    saver: &dyn Save,
    out: &mut dyn Write,
) -> Result<i32, TermsError> {
    let term = required(m, "term");
    if doc.remove(term) {
        doc.save_through(saver, file, &label(cwd, file))?;
        let removed = TermsText::Removed { term: term.clone() };
        writeln!(out, "{removed}").map_err(|e| io_err(&e))?;
        Ok(0)
    } else {
        let missing = TermsText::RemoveMissing {
            term: term.clone(),
            file: label(cwd, file),
        };
        writeln!(out, "{missing}").map_err(|e| io_err(&e))?;
        Ok(1)
    }
}

fn cmd_check(
    m: &ArgMatches,
    cwd: &Path,
    read: (&[PathBuf], bool),
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    // One set per dictionary: documents that read the same files share it, and dictionaries
    // that share a file share its one read.
    let mut sets: Vec<(Dictionary, TermSet)> = Vec::new();
    let mut checked = CheckedFiles::default();
    let mut found = 0;
    for p in required_many(m, "paths") {
        // One resolution: the dictionary and the read take the same file.
        let path = resolve_document(cwd, Path::new(p))?;
        let dictionary = dictionary_of(m, source, &path, read)?;
        let at = cached(&mut sets, dictionary, |(files, must_exist)| {
            let mut entries = TermsFile::builtin().terms;
            let project = load_project((files, *must_exist), cwd, source, &mut checked)?;
            entries.retain(|b| !project.iter().any(|p| p.term == b.term));
            entries.extend(project);
            Ok(TermSet::new(entries))
        })?;
        let set = &sets[at].1;
        let text = crate::read::read_document(
            &path,
            &label(cwd, &cwd.join(p)),
            slopvac_fs::MAX_DOCUMENT_BYTES,
        )?;
        let index = SourceIndex::new(&text, BomMode::Disk);
        for f in set.check_casing(&text, &markdown_code_ranges(&text)) {
            let (line, col) = line_col(&index, f.span.start);
            let finding = TermsText::CheckFinding {
                file: p.clone(),
                line,
                column: col,
                found: f.found,
                expected: f.expected,
            };
            writeln!(out, "{finding}").map_err(|e| io_err(&e))?;
            found += 1;
        }
    }
    Ok(i32::from(found > 0))
}

/// Terms files, and whether each must exist.
type Dictionary = (Vec<PathBuf>, bool);

/// The index in `sets` of the value of `key`, made by `make` and added when it is not there.
fn cached<T>(
    sets: &mut Vec<(Dictionary, T)>,
    key: Dictionary,
    make: impl FnOnce(&Dictionary) -> Result<T, TermsError>,
) -> Result<usize, TermsError> {
    if let Some(at) = sets.iter().position(|(k, _)| *k == key) {
        return Ok(at);
    }
    let value = make(&key)?;
    sets.push((key, value));
    Ok(sets.len() - 1)
}

/// The terms files that the document at `path` reads, and whether each must exist: those of
/// the dictionary of `source`, when it has one and `--files` is not given, else `read`, the
/// files of the command.
fn dictionary_of(
    m: &ArgMatches,
    source: &SuggestSource<'_>,
    path: &Path,
    (paths, must_exist): (&[PathBuf], bool),
) -> Result<Dictionary, TermsError> {
    match source.dictionary {
        Some(of) if m.get_many::<String>("files").is_none() => of(path),
        _ => Ok((paths.to_vec(), must_exist)),
    }
}

/// Read the document at `path` with `left` bytes of the `budget` still free. A file over what
/// is left fails with the budget's code; one over the document cap with the document's.
fn read_within(path: &Path, shown: &str, left: u64, budget: u64) -> Result<String, TermsError> {
    let cap = left.min(slopvac_fs::MAX_DOCUMENT_BYTES);
    crate::read::read_document(path, shown, cap).map_err(|e| match e {
        TermsError::TooLarge { .. } if cap < slopvac_fs::MAX_DOCUMENT_BYTES => {
            TermsError::TooLarge {
                code: crate::messages::inputs_too_large_code(),
                path: shown.to_owned(),
                cap: budget,
            }
        }
        other => other,
    })
}

/// The files that the `PATHS` of `terms suggest` reach, each read once, as the path, the shown
/// name and the text, within the input budget of `source`.
fn read_suggest_inputs(
    m: &ArgMatches,
    cwd: &Path,
    source: &SuggestSource<'_>,
) -> Result<Vec<(PathBuf, String, String)>, TermsError> {
    let mut texts = Vec::new();
    // Overlapping operands reach one file more than once; it is read and counted once.
    let mut seen = std::collections::HashSet::new();
    // What is left of the input budget. Each read is capped at it, so the text kept stays
    // within the budget whatever the operands reach.
    let mut left = source.budget;
    for given in required_many(m, "paths") {
        for file in (source.expand)(given)? {
            let path = cwd.join(&file.resolved);
            if !seen.insert(path.clone()) {
                continue;
            }
            let text = read_within(
                &path,
                &label(cwd, &cwd.join(&file.path)),
                left,
                source.budget,
            )?;
            left = left.saturating_sub(text.len() as u64);
            texts.push((file.resolved, file.shown, text));
        }
    }
    Ok(texts)
}

fn cmd_suggest(
    m: &ArgMatches,
    cwd: &Path,
    (paths, must_exist): (&[PathBuf], bool),
    saver: &dyn Save,
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    let texts = read_suggest_inputs(m, cwd, source)?;
    // Each terms file is read and checked once: every dictionary that names it, and the edit
    // of an accept, take that one read.
    let mut checked = CheckedFiles::default();
    // A named dictionary is read whatever the documents are: with none, the loop below never
    // loads it, and a malformed file would pass.
    if texts.is_empty() && m.get_many::<String>("files").is_some() {
        load_project((paths, must_exist), cwd, source, &mut checked)?;
    }
    // The spellings each file's own dictionary already knows, one set per dictionary.
    let mut sets: Vec<(Dictionary, std::collections::BTreeSet<String>)> = Vec::new();
    let mut known_at = Vec::with_capacity(texts.len());
    for (path, _, _) in &texts {
        let dictionary = dictionary_of(m, source, path, (paths, must_exist))?;
        let at = cached(&mut sets, dictionary, |(files, must_exist)| {
            let project = load_project((files, *must_exist), cwd, source, &mut checked)?;
            Ok(TermsFile::builtin()
                .terms
                .iter()
                .chain(&project)
                .flat_map(|t| std::iter::once(&t.term).chain(&t.variants))
                .map(|s| s.to_lowercase())
                .collect())
        })?;
        known_at.push(at);
    }
    let known: Vec<&std::collections::BTreeSet<String>> =
        known_at.iter().map(|&at| &sets[at].1).collect();
    let inputs: Vec<_> = texts
        .iter()
        .map(|(_, n, t)| {
            SuggestInput::new(
                n.as_str(),
                t.as_str(),
                markdown_code_ranges(t),
                markdown_html_ranges(t),
            )
        })
        .collect();
    let min = *defaulted::<usize>(m, "min");
    let found = crate::suggest::suggest_each(&inputs, &known, min);
    let accept: Vec<&String> = m
        .get_many::<String>("accept")
        .map_or_default(Iterator::collect);
    if accept.is_empty() {
        for s in &found {
            writeln!(out, "{}\t{}\t{}\t{}", s.term, s.count, s.files, s.first)
                .map_err(|e| io_err(&e))?;
        }
        return Ok(0);
    }
    if let Some(bad) = accept
        .iter()
        .find(|a| !found.iter().any(|s| &s.term == **a))
    {
        return Err(TermsError::Entry {
            path: "suggest".to_owned(),
            message: TermsText::AcceptUnknown {
                term: (*bad).clone(),
            }
            .to_string(),
            number: None,
            problem: EntryProblem::NotASuggestion,
        });
    }
    let target = &paths[0];
    // The edit starts from the read that the check passed, so a change made since then fails
    // the save as a conflict, and no pattern the check did not see is kept.
    let mut doc = match checked.get(target, false, cwd, source)? {
        Some(file) => TermsDoc::from_snapshot(&file.shown, file.text.clone())?,
        None => TermsDoc::default(),
    };
    for term in &accept {
        doc.add(&TermEntry {
            term: (*term).clone(),
            variants: vec![],
            kind: None,
            ignore_case: infer_ignore_case(term),
            case_sensitive: false,
        })?;
    }
    doc.save_through(saver, target, &label(cwd, target))?;
    for term in accept {
        writeln!(out, "{}", TermsText::Added { term: term.clone() }).map_err(|e| io_err(&e))?;
    }
    Ok(0)
}

#[expect(
    clippy::expect_used,
    reason = "the clap value_parser restricts `--from`"
)]
fn cmd_import(
    m: &ArgMatches,
    cwd: &Path,
    target: &Path,
    mut doc: TermsDoc,
    saver: &dyn Save,
    out: &mut dyn Write,
) -> Result<i32, TermsError> {
    let from = required(m, "from");
    let source = Source::parse(from).expect("clap value_parser restricts values");
    let file = required(m, "file");
    let text = read_input(cwd, file, crate::MAX_TERMS_FILE_BYTES)?;
    let imported = import::parse(&label(cwd, &cwd.join(file)), source, &text)?;
    let (mut added, mut existing) = (0, 0);
    for w in &imported.words {
        if doc.contains(w) {
            existing += 1;
            continue;
        }
        doc.add(&TermEntry {
            term: w.clone(),
            variants: vec![],
            kind: None,
            ignore_case: infer_ignore_case(w),
            case_sensitive: false,
        })?;
        added += 1;
    }
    doc.save_through(saver, target, &label(cwd, target))?;
    let summary = TermsText::ImportSummary {
        added,
        existing,
        skipped: imported.skipped.len(),
    };
    writeln!(out, "{summary}").map_err(|e| io_err(&e))?;
    for s in &imported.skipped {
        let skipped = TermsText::ImportSkipped { pattern: s.clone() };
        writeln!(out, "{skipped}").map_err(|e| io_err(&e))?;
    }
    Ok(0)
}

/// Run a parsed `terms` command. Returns the process exit code.
///
/// # Errors
/// File, parse and validation errors.
pub fn run(matches: &ArgMatches, cwd: &Path, out: &mut dyn Write) -> Result<i32, TermsError> {
    let given = |path: &str| Ok(vec![SuggestFile::given(cwd, path)?]);
    run_expanding(
        matches,
        cwd,
        out,
        &SuggestSource::new(&given, SUGGEST_INPUT_BYTES),
    )
}

/// The most bytes that one `terms suggest` run reads, over all its files: two documents at the
/// document cap. A directory operand can reach a whole checkout, and the run keeps every file
/// it reads, so the total needs a bound of its own.
pub const SUGGEST_INPUT_BYTES: u64 = 2 * slopvac_fs::MAX_DOCUMENT_BYTES;

/// Where `terms suggest` finds its files and how many bytes it may read in all, and the
/// dictionary that each document of `terms check` and `terms suggest` reads.
pub struct SuggestSource<'a> {
    expand: Expand<'a>,
    budget: u64,
    dictionary: Option<DictionaryOf<'a>>,
    patterns: Option<CheckPatterns<'a>>,
}

impl<'a> SuggestSource<'a> {
    /// The files that `expand` gives for each operand, at most `budget` bytes of them in all.
    /// A run that would read more fails with `terms-suggest-inputs-too-large` before it writes
    /// any term.
    #[must_use]
    pub fn new(expand: Expand<'a>, budget: u64) -> Self {
        Self {
            expand,
            budget,
            dictionary: None,
            patterns: None,
        }
    }

    /// The same source, with `check` checking the patterns of each terms file that a command
    /// reads, as `lint` compiles them, once the file loads.
    #[must_use]
    pub fn with_pattern_check(mut self, check: CheckPatterns<'a>) -> Self {
        self.patterns = Some(check);
        self
    }

    /// The same source, with `dictionary` naming the terms files of each document that
    /// `terms check` and `terms suggest` read without `--files`, in place of the files of the
    /// [`Project`].
    #[must_use]
    pub fn with_dictionary(mut self, dictionary: DictionaryOf<'a>) -> Self {
        self.dictionary = Some(dictionary);
        self
    }
}

/// One file that `terms suggest` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestFile {
    /// The file as the operand or the walk names it, relative to the working directory or
    /// absolute. A read failure is labelled with it.
    pub path: PathBuf,
    /// The name that the output rows show. It must stay on one line, so a walked name has its
    /// tabs and newlines escaped.
    pub shown: String,
    /// Where the file is read, and the path whose dictionary it takes: its symlinks resolved
    /// once, by [`resolve_document`]. The read follows no link on it, so a link that moves or
    /// appears after its check is not read. A name that is not UTF-8 reads.
    pub resolved: PathBuf,
}

impl SuggestFile {
    /// The file named by an operand, relative to `cwd` or absolute, shown as given and read
    /// where [`resolve_document`] resolves it.
    ///
    /// # Errors
    /// As [`resolve_document`].
    pub fn given(cwd: &Path, operand: &str) -> Result<Self, TermsError> {
        Ok(Self {
            path: PathBuf::from(operand),
            shown: operand.to_owned(),
            resolved: resolve_document(cwd, Path::new(operand))?,
        })
    }
}

/// The document at `path`, relative to `cwd` or absolute, after its symlinks resolve: the one
/// path whose dictionary `terms check` and `terms suggest` choose and that they read, following
/// no link. A path that fails to resolve for any reason but a missing file keeps its lexical
/// form, so its read reports the failure.
///
/// # Errors
/// [`TermsError::Io`], naming `path`, when it names nothing, such as a link whose target is
/// missing: no dictionary is chosen for it, so a file that appears there later is not read
/// under the dictionary of the link's own directory.
pub fn resolve_document(cwd: &Path, path: &Path) -> Result<PathBuf, TermsError> {
    let joined = cwd.join(path);
    match std::fs::canonicalize(&joined) {
        Ok(resolved) => Ok(resolved),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TermsError::Io {
            path: label(cwd, &joined),
            message: crate::read::scrub(&e),
        }),
        Err(_) => Ok(joined),
    }
}

/// How `terms suggest` turns one `PATHS` operand into the files to read. [`run`] reads each
/// operand as one file; the CLI passes the walk that `lint` uses, so a directory works.
pub type Expand<'a> = &'a dyn Fn(&str) -> Result<Vec<SuggestFile>, TermsError>;

/// The terms files that the document at a path, relative to the working directory or
/// absolute, reads, and whether each must exist, as `lint` reads them for that document.
pub type DictionaryOf<'a> = &'a dyn Fn(&Path) -> Result<(Vec<PathBuf>, bool), TermsError>;

/// How a command checks the patterns of a terms file it read: its path, its label and what it
/// holds. The CLI compiles them as `lint` does, and refuses the first pattern that `lint`
/// refuses.
pub type CheckPatterns<'a> = &'a dyn Fn(&Path, &str, &TermsFile) -> Result<(), TermsError>;

/// Like [`run`], with `source` choosing the files of each `terms suggest` operand and the
/// input budget.
///
/// # Errors
/// As [`run`], whatever the expand of `source` returns, and
/// [`TermsError::TooLarge`] when the files go over its budget.
pub fn run_expanding(
    matches: &ArgMatches,
    cwd: &Path,
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    run_in_project(matches, cwd, &Project::in_dir(cwd), &Ambient, out, source)
}

/// Like [`run_expanding`], with `project` naming the files that a command without `--files`
/// reads and writes, in place of `.slopvac/terms.toml` under `cwd`, and `saver` writing each
/// file a command changes.
///
/// # Errors
/// As [`run_expanding`].
pub fn run_in_project(
    matches: &ArgMatches,
    cwd: &Path,
    project: &Project,
    saver: &dyn Save,
    out: &mut dyn Write,
    source: &SuggestSource<'_>,
) -> Result<i32, TermsError> {
    let Some((name, m)) = matches.subcommand() else {
        return Ok(2);
    };
    let (paths, required) = term_files(name, m, cwd, project);
    let read = (paths.as_slice(), required);
    match name {
        "list" => cmd_list(m, cwd, read, out, source),
        "search" => cmd_search(m, cwd, read, out, source),
        "add" => cmd_add(
            m,
            cwd,
            &paths[0],
            open_checked(&paths[0], cwd, source)?,
            saver,
            out,
        ),
        "remove" => cmd_remove(
            m,
            cwd,
            &paths[0],
            open_checked(&paths[0], cwd, source)?,
            saver,
            out,
        ),
        "check" => cmd_check(m, cwd, read, out, source),
        "import" => cmd_import(
            m,
            cwd,
            &paths[0],
            open_checked(&paths[0], cwd, source)?,
            saver,
            out,
        ),
        "suggest" => cmd_suggest(m, cwd, read, saver, out, source),
        _ => Ok(2),
    }
}

#[cfg(test)]
mod tests {
    use super::url_label;
    use std::path::Path;

    /// A URL named as a terms file keeps only its scheme and host, and a path keeps no label.
    #[rstest::rstest]
    #[case::plain("/p/https://host/SECRET?q=SECRET#SECRET", Some("https://host/..."))]
    #[case::user_info("/p/https://SECRET:SECRET@host:8/x", Some("https://host:8/..."))]
    #[case::query_at("/p/https://host?SECRET@x/y", Some("https:///..."))]
    #[case::hash_in_user("/p/https://u:SE#CRET@host/y", Some("https:///..."))]
    #[case::bare("https://host", Some("https://host/..."))]
    #[case::path("/p/.slopvac/terms.toml", None)]
    fn a_url_label_keeps_no_secret(#[case] given: &str, #[case] want: Option<&str>) {
        assert_eq!(url_label(Path::new(given)).as_deref(), want);
    }
}
