//! Fixing a file on disk without trusting the path it was found under.
//!
//! [`fix_file`] takes the project root the caller trusts and a path inside it. It never
//! hands the path to the system whole. The root is opened once, as a [`Root`] directory
//! handle, and never again by name, so replacing the root path with a link later changes
//! nothing. It walks to the file one component at a time relative to that handle, never following a link, so a
//! symbolic link or other reparse point in any component ends the walk with
//! [`Refusal::Symlink`]. It checks the open file (regular, one link, size, and on unix an
//! owner that is the current user) and reads through that handle only. Nothing that is
//! refused is read. The platform layer is `commit.rs`, built on `cap-std`, the crate the
//! plugin host also uses.
//!
//! To write, it stages the fixed text in a temporary file created with `O_EXCL` semantics in
//! the same directory, gives it the original's mode and group (a group it cannot give is
//! refused rather than widened), flushes it, and checks again that the file is the one it
//! read and that the temporary name still holds the staged file. It then renames over the
//! target within the directory handle. It never changes the owner. Any failure removes the
//! temporary file and leaves the original as it was. On unix the parent directory must also
//! refuse writes from group and others, with a sticky directory owned by the current user
//! as the exception.
//!
//! The re-check and the rename cannot be one system call, so a change inside that gap is
//! not caught. Only the directory's owner or root can make one, because a write needs a
//! directory that group and others cannot change.
//!
//! A file with an access ACL, or in a directory whose ACL new files would inherit, is
//! refused with [`Refusal::AclPresent`]. On macOS a directory with any `allow` entry is
//! refused too, since it can let another user change the directory while the mode bits
//! look safe; only `deny` entries that new files do not inherit pass. Linux reads the ACL
//! attributes. macOS hides its ACL from the attribute calls, so the shared lookup in
//! `slopvac_fs::acl` reads the entries through the held descriptor with `acl_get_fd_np`.
//! A failure of that check fails the write, and no path is looked up again.
//!
//! In-place writes exist on unix only. Elsewhere a dry run and a diff work, and a write is
//! refused with [`Refusal::UnsupportedPlatform`] (bead slopvac-8l4.3.35 tracks a safe
//! implementation).

use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};

use slopvac_model::{Document, Notice, NoticeLevel};

use crate::commit::{Refusal, Root, Step, open, read};
use crate::fix::{FixError, FixReport, PluginFix, fix_document_with, unified_diff};
use crate::lint::{Engine, Input, Kind};
use crate::messages::EngineNotice;

/// What [`fix_file`] did.
#[derive(Debug, Clone)]
pub enum FileFix {
    /// The file was not read or not changed, and why.
    Refused(Refusal),
    /// The file was linted and fixed.
    Done(Box<FileResult>),
}

/// The outcome for a file that was not refused.
///
/// Only the engine constructs it. A caller reads it from [`FileFix::Done`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FileResult {
    /// The lint report: of the fixed text when the file was written, else of the file as
    /// it was. With changed lines it keeps only the findings on them, numbered as in the
    /// file as it was read.
    pub document: Document,
    /// The fix result.
    pub report: FixReport,
    /// The unified diff of the change, empty when nothing changed.
    pub diff: String,
    /// Whether the file was written.
    pub written: bool,
    /// The notices of the fix run, for the root `notices` of the report: one
    /// `fix-html-unavailable` at level `info` for a standalone HTML file whose findings would
    /// otherwise carry a fix.
    pub notices: Vec<Notice>,
}

/// What a plugin fixer callback returns for one snapshot: the fixes to merge after the built-in
/// ones, and the notices of the run.
#[derive(Debug, Clone, Default)]
pub struct PluginFixes {
    /// The fixes, in the order they are tried.
    pub fixes: Vec<PluginFix>,
    /// Notices to add to the fix run's notices.
    pub notices: Vec<Notice>,
}

/// How the caller linted a file, so the fix run lints it the same way.
///
/// [`fix_file`] knows only the path and the kind. A caller that gave its lint run a display
/// path, a root-relative path for `[[genres]]` matching or a declared genre sets the same
/// here, or the fix could act on findings the lint run did not report.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct FileContext<'a> {
    /// The kind of file.
    pub kind: Kind,
    /// The path to show in the report and in errors. Without it the engine shows the
    /// normalized path relative to the opened root, so an absolute target never appears in
    /// full. A caller-supplied value must already be redacted for display
    /// (`docs/contract/policies.md`, section 1.7); the engine shows it as given.
    pub shown: Option<&'a str>,
    /// The path relative to the project root, for matching `[[genres]]` file patterns.
    pub relative_path: Option<&'a str>,
    /// The genre the document declares, as the config reader validated it.
    pub declared_genre: Option<&'a str>,
}

impl<'a> FileContext<'a> {
    /// A context that knows only the kind of file.
    #[must_use]
    pub const fn new(kind: Kind) -> Self {
        Self {
            kind,
            shown: None,
            relative_path: None,
            declared_genre: None,
        }
    }

    /// Set the path to show in the report and in errors; it must already be redacted.
    #[must_use]
    pub const fn with_shown(mut self, shown: &'a str) -> Self {
        self.shown = Some(shown);
        self
    }

    /// Set the path relative to the project root, for `[[genres]]` file patterns.
    #[must_use]
    pub const fn with_relative_path(mut self, relative_path: Option<&'a str>) -> Self {
        self.relative_path = relative_path;
        self
    }

    /// Set the genre the document declares.
    #[must_use]
    pub const fn with_declared_genre(mut self, declared_genre: Option<&'a str>) -> Self {
        self.declared_genre = declared_genre;
        self
    }
}

/// Lint the file at `path`, fix it and, unless `dry_run`, write the result.
///
/// `root` is the project root the caller trusts, opened here once; `path` is absolute inside it or relative
/// to it, with no `..`. See the module notes for what is refused and how the write is
/// made. The lint report of a written file is rerun on the fixed text. A dry run changes
/// nothing and reports the diff the write would make.
pub fn fix_file(
    engine: &Engine,
    root: &Path,
    path: &Path,
    kind: Kind,
    dry_run: bool,
    changed_lines: Option<&[RangeInclusive<usize>]>,
) -> Result<FileFix, FixError> {
    let root = Root::open(root).map_err(|source| FixError::Io {
        path: slopvac_fs::display_under_root(path, root),
        source,
    })?;
    fix_file_in(
        engine,
        &root,
        path,
        &FileContext::new(kind),
        dry_run,
        changed_lines,
        &mut |_| Ok(()),
    )
}

/// [`fix_file`] on an opened [`Root`], with the lint context of the caller and a hook.
///
/// `context` says how the caller linted the file (see [`FileContext`]), so the fix acts on
/// the findings that lint run reported. `root` is the project root the caller trusts;
/// `path` is absolute inside it or relative to it, with no `..`. `dry_run` is as in
/// [`fix_file`]. `changed_lines` limits fixes to edits whose every line is in one of the
/// one-based inclusive ranges, as in [`fix_document`](crate::fix_document).
///
/// `hook` runs before each write step, named by the [`Step`] it receives. An error from it
/// fails that step: it becomes a [`FixError`], except at the group step, where it is a
/// [`Refusal::GroupMismatch`] (see the results below). The steps run in this order, each
/// after the checks that precede it:
///
/// 1. `Create`: before the temporary file is created next to the original.
/// 2. `Write`: before the fixed text is written. It runs right after `Create`, before the
///    temporary file exists.
/// 3. `Group`: before it is given the original's group.
/// 4. `Flush`: before its mode is set and it is flushed.
/// 5. `Verify`: before the original is re-checked for changes since the read.
/// 6. `Rename`: before the temporary file is renamed over the original.
///
/// `Step` is hidden from the generated docs because it exists for tests, which use the hook
/// to inject failures and to change files at the worst moment; a caller with no use for it
/// passes `&mut |_| Ok(())`. A dry run, an unchanged text and a standalone HTML file never
/// reach a write step, so the hook does not run for them.
///
/// # Results
///
/// `Ok(`[`FileFix::Done`]`)` means the file was linted and fixed; check
/// [`FileResult::written`] to learn whether it was written. `Ok(`[`FileFix::Refused`]`)` is
/// not a success: the file was not fixed, and the [`Refusal`] says why. It covers a path
/// outside the root, a file the open refuses (a link, a non-regular file, a hard link,
/// another owner, too large, an unsafe directory), and, at write time, a replacement text
/// over the size cap ([`Refusal::TooLarge`]), a parent directory that fails the trust check
/// again at commit ([`Refusal::UnsafeDirectory`]), a group that cannot be kept, an ACL, an
/// unsupported platform, a file that changed since the read ([`Refusal::Changed`]), and a
/// hook error at the group step. Nothing is written then.
///
/// # Errors
///
/// Returns a [`FixError`] when the file cannot be read, is not UTF-8, fails to lint or fix,
/// or a write step other than the ones above fails with an I/O error (including a hook
/// error at any other step).
///
/// `context.shown`, when set, goes into the report and into errors as given. It must
/// already be redacted for display (`docs/contract/policies.md`, section 1.7).
pub fn fix_file_in(
    engine: &Engine,
    root: &Root,
    path: &Path,
    context: &FileContext<'_>,
    dry_run: bool,
    changed_lines: Option<&[RangeInclusive<usize>]>,
    hook: &mut dyn FnMut(Step) -> std::io::Result<()>,
) -> Result<FileFix, FixError> {
    fix_file_with(
        engine,
        root,
        path,
        context,
        dry_run,
        changed_lines,
        hook,
        &mut |_, _| PluginFixes::default(),
    )
}

/// [`fix_file_in`] with a callback for plugin fixers.
///
/// After the snapshot lint, `plugins` receives the snapshot's [`Input`] and [`Document`] and
/// returns the plugin fixes. Everything is selected, checked and merged against that one
/// snapshot, and the commit passes the snapshot's bytes as the expected original, so a file
/// that changed since the read is [`Refusal::Changed`]. The callback runs for a dry run, which
/// needs the edits for its diff, and never for a standalone HTML file or a source file, which
/// get no plugin fix. The [`Step`] hook keeps its type and its steps.
///
/// # Errors
/// As [`fix_file_in`].
#[expect(
    clippy::too_many_arguments,
    reason = "fix_file_in's parameters and one callback"
)]
pub fn fix_file_with(
    engine: &Engine,
    root: &Root,
    path: &Path,
    context: &FileContext<'_>,
    dry_run: bool,
    changed_lines: Option<&[RangeInclusive<usize>]>,
    hook: &mut dyn FnMut(Step) -> std::io::Result<()>,
    plugins: &mut dyn FnMut(&Input<'_>, &Document) -> PluginFixes,
) -> Result<FileFix, FixError> {
    let kind = context.kind;
    let Some(relative) = relative_to(root, path) else {
        return Ok(FileFix::Refused(Refusal::OutsideRoot));
    };
    // With no label from the caller, the file is named by the path under the root that the
    // open uses, so no absolute path reaches a notice or an error (policies.md, section 1.7).
    let shown = context
        .shown
        .map_or_else(|| relative.to_string_lossy().into_owned(), str::to_owned);
    let io = |source| FixError::Io {
        path: shown.clone(),
        source,
    };
    // A standalone HTML file is never written (see `fix_document`), so it is only read, and
    // the write checks, such as the one that refuses a hard link, do not drop its findings.
    let opened = if kind == Kind::Html {
        read(root, &relative)
            .map_err(io)?
            .map(|bytes| (None, bytes))
    } else {
        open(root, &relative)
            .map_err(io)?
            .map(|(handle, bytes)| (Some(handle), bytes))
    };
    let (handle, bytes) = match opened {
        Ok(opened) => opened,
        Err(refusal) => return Ok(FileFix::Refused(refusal)),
    };
    let source = String::from_utf8(bytes).map_err(|_| FixError::NotUtf8(shown.clone()))?;
    let mut input = Input::new(&shown, &source).with_kind(kind);
    if let Some(relative) = context.relative_path {
        input = input.with_relative_path(relative);
    }
    if let Some(genre) = context.declared_genre {
        input = input.with_declared_genre(genre);
    }
    // With a scope the lint run keeps only the findings on the changed lines, before it counts
    // the fixes it withholds, so `fix-html-unavailable` never names a finding that the report
    // does not show, and the fix below sees only the findings the report shows.
    let ranges = changed_lines.map(narrow_ranges);
    let scoped = match &ranges {
        Some(ranges) => input.clone().with_changed_lines(ranges),
        None => input.clone(),
    };
    let linted = engine.lint_outcome(&scoped)?;
    let mut notices = fix_notices(&input, linted.withheld_fixes);
    let unverified = linted.unverified_fixes;
    let document = linted.document;
    let proposed = if matches!(kind, Kind::Html | Kind::Comments(_)) {
        PluginFixes::default()
    } else {
        plugins(&scoped, &document)
    };
    notices.extend(proposed.notices);
    let report = fix_document_with(engine, &input, &document, changed_lines, &proposed.fixes)?;
    if unverified + report.unverified > 0 {
        let mut notice = crate::lint::notice(
            NoticeLevel::Info,
            &EngineNotice::FixCommentUnverified {
                path: input.path.to_owned(),
            },
        );
        notice.path = Some(input.path.to_owned());
        notices.push(notice);
    }
    let diff = unified_diff(&shown, &source, &report.text);
    let mut handle = match handle {
        Some(handle) if !dry_run && report.text != source => handle,
        _ => {
            return Ok(FileFix::Done(Box::new(FileResult {
                document,
                report,
                diff,
                written: false,
                notices,
            })));
        }
    };
    if let Some(refusal) = handle
        .commit(&report.text, source.as_bytes(), hook)
        .map_err(io)?
    {
        return Ok(FileFix::Refused(refusal));
    }
    let document = engine.lint(&scoped.with_source(&report.text))?;
    Ok(FileFix::Done(Box::new(FileResult {
        document,
        report,
        diff,
        written: true,
        notices,
    })))
}

/// `ranges` in the `u32` lines that [`Input::with_changed_lines`] takes.
fn narrow_ranges(ranges: &[RangeInclusive<usize>]) -> Vec<RangeInclusive<u32>> {
    let narrow = |line: usize| u32::try_from(line).unwrap_or(u32::MAX);
    ranges
        .iter()
        .map(|range| narrow(*range.start())..=narrow(*range.end()))
        .collect()
}

/// The notices of a fix run of `input`: one `fix-html-unavailable` when the lint run withheld
/// a fix, which it does only in a standalone HTML file. The path is the one the report shows.
fn fix_notices(input: &Input<'_>, withheld: usize) -> Vec<Notice> {
    if withheld == 0 {
        return Vec::new();
    }
    let mut notice = crate::lint::notice(
        NoticeLevel::Info,
        &EngineNotice::FixHtmlUnavailable {
            path: input.path.to_owned(),
        },
    );
    notice.path = Some(input.path.to_owned());
    vec![notice]
}

/// `path` below `root` as plain names, or `None` when it is outside or climbs with `..`.
fn relative_to(root: &Root, path: &Path) -> Option<PathBuf> {
    let relative = if path.is_absolute() {
        root.spellings()
            .find_map(|spelling| path.strip_prefix(spelling).ok())
            .map(Path::to_path_buf)?
    } else {
        path.to_path_buf()
    };
    let mut clean = PathBuf::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (clean.components().count() > 0).then_some(clean)
}
