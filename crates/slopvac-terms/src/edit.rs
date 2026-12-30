//! Comment-preserving edits to a terms file.
//!
//! Both TOML spellings of the `terms` list work: `[[terms]]` tables and an
//! inline `terms = [{ term = "..." }, ...]` array. Saves are atomic: the
//! document is written to a temporary file in the same directory and renamed
//! over the target, so a failed save leaves the original untouched.

use std::io::Write;
use std::path::Path;

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};

use crate::messages::TermsText;
use crate::shape::TERMS_SCHEMA_VERSION;
use crate::{EntryProblem, TermEntry, TermsError};

/// A terms file open for editing. Comments and layout survive an edit.
#[derive(Debug)]
pub struct TermsDoc {
    doc: DocumentMut,
    /// The text the document was opened from, or `None` for a file that did not exist: the
    /// snapshot a [`Save`] compares the file with before it replaces it.
    original: Option<String>,
}

/// How a changed terms file reaches the disk.
///
/// The `terms` commands of the binary write through a root-confined, compare-and-swap writer
/// of `slopvac-fs`. [`TermsDoc::save`] is the ambient writer of this crate.
pub trait Save {
    /// Replace `path` with `text`, but only while it still holds `before`, the text the edit
    /// started from (`None`: the file did not exist). `shown` names the file in errors.
    ///
    /// # Errors
    /// [`TermsError::Write`] when the file changed since it was read, or its path is not one
    /// the writer follows; another [`TermsError`] when the write fails. The file is as it was.
    fn save(
        &self,
        path: &Path,
        shown: &str,
        before: Option<&str>,
        text: &str,
    ) -> Result<(), TermsError>;
}

fn err(path: &str, message: impl Into<String>) -> TermsError {
    TermsError::Entry {
        path: path.to_owned(),
        message: message.into(),
        number: None,
        problem: EntryProblem::Duplicate,
    }
}

impl Default for TermsDoc {
    fn default() -> Self {
        let mut doc = DocumentMut::new();
        doc["schema_version"] = value(i64::from(TERMS_SCHEMA_VERSION));
        Self {
            doc,
            original: None,
        }
    }
}

fn fields(entry: &TermEntry) -> Vec<(&'static str, Value)> {
    let mut out = vec![("term", Value::from(entry.term.as_str()))];
    if let Some(k) = &entry.kind {
        out.push(("kind", Value::from(k.as_str())));
    }
    if !entry.variants.is_empty() {
        let mut a = Array::new();
        for v in &entry.variants {
            a.push(v.as_str());
        }
        out.push(("variants", Value::from(a)));
    }
    if entry.ignore_case {
        out.push(("ignore_case", Value::from(true)));
    }
    if entry.case_sensitive {
        out.push(("case_sensitive", Value::from(true)));
    }
    out
}

fn inline_term(t: &InlineTable) -> Option<&str> {
    t.get("term").and_then(Value::as_str)
}

impl TermsDoc {
    /// Open a file, or start a new document when the file does not exist.
    ///
    /// # Errors
    /// Read or parse failures.
    pub fn open(path: &Path) -> Result<Self, TermsError> {
        Self::open_labeled(path, &path.display().to_string())
    }

    /// Like [`TermsDoc::open`], naming the file `shown` in errors. Pass a label that is
    /// relative to the project root, so an error never carries an absolute path.
    ///
    /// # Errors
    /// As [`TermsDoc::open`].
    pub fn open_labeled(path: &Path, shown: &str) -> Result<Self, TermsError> {
        let shown = shown.to_owned();
        match crate::read::read(path, &shown, crate::MAX_TERMS_FILE_BYTES) {
            Ok(text) => Self::from_snapshot(&shown, text),
            Err(crate::read::ReadFailure::Missing(_)) => Ok(Self::default()),
            Err(crate::read::ReadFailure::Error(e)) => Err(e),
        }
    }

    /// The document of `text`, a read of a file named `shown` in errors. A [`Save`] of it
    /// replaces the file only while the file still holds `text`.
    ///
    /// # Errors
    /// Parse failures.
    pub(crate) fn from_snapshot(shown: &str, text: String) -> Result<Self, TermsError> {
        crate::TermsFile::parse(shown, &text)?;
        let doc = text.parse::<DocumentMut>().map_err(|e| {
            TermsError::invalid_at_offset(shown, &text, e.span().map(|span| span.start))
        })?;
        Ok(Self {
            doc,
            original: Some(text),
        })
    }

    /// Write the document atomically, creating parent directories.
    ///
    /// The bytes go to an exclusively created, uniquely named temporary file
    /// in the target's directory, and `persist` renames it over the target. A
    /// symlinked target is followed, so the link survives. A failed save
    /// leaves the original untouched and removes only its own temporary file.
    ///
    /// # Errors
    /// Write failures; the original file is left as it was.
    pub fn save(&self, path: &Path) -> Result<(), TermsError> {
        self.save_labeled(path, &path.display().to_string())
    }

    /// Like [`TermsDoc::save`], naming the file `shown` in errors. Pass a label that is
    /// relative to the project root, so an error never carries an absolute path. The cause of
    /// a failure is reduced to its OS code or kind, because a library error can embed the
    /// path.
    ///
    /// # Errors
    /// As [`TermsDoc::save`].
    pub fn save_labeled(&self, path: &Path, shown: &str) -> Result<(), TermsError> {
        self.save_inner(path, shown, |f, bytes| f.write_all(bytes))
    }

    /// [`TermsDoc::save`] with the byte writer supplied by the caller, so a
    /// test can fail the write part-way.
    ///
    /// # Errors
    /// As [`TermsDoc::save`].
    #[doc(hidden)]
    pub fn save_with(
        &self,
        path: &Path,
        write: impl FnOnce(&mut dyn Write, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), TermsError> {
        self.save_inner(path, &path.display().to_string(), write)
    }

    /// Write the document through `saver`, which replaces the file only while it still holds
    /// the text this document was opened from. `shown` names the file in errors.
    ///
    /// # Errors
    /// An edit that breaks the file, before anything is written, and the errors of `saver`.
    pub fn save_through(
        &self,
        saver: &dyn Save,
        path: &Path,
        shown: &str,
    ) -> Result<(), TermsError> {
        let rendered = self.checked_render(shown)?;
        saver.save(path, shown, self.original.as_deref(), &rendered)
    }

    /// The rendered document, loaded as a reader would before anything touches the disk, so
    /// an edit that breaks the file fails and leaves the file as it was.
    fn checked_render(&self, shown: &str) -> Result<String, TermsError> {
        let rendered = self.render();
        if crate::TermsFile::parse(shown, &rendered).is_err() {
            return Err(TermsError::malformed(
                shown,
                TermsText::EditInvalid.to_string(),
            ));
        }
        Ok(rendered)
    }

    fn save_inner(
        &self,
        path: &Path,
        shown: &str,
        write: impl FnOnce(&mut dyn Write, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), TermsError> {
        let rendered = self.checked_render(shown)?;
        ambient_write(path, shown, &rendered, write)
    }

    /// Render the document.
    #[must_use]
    pub fn render(&self) -> String {
        // The schema requires a `terms` array. TOML omits an empty array of
        // tables, and a new document has none, so write `terms = []`.
        let mut doc = self.doc.clone();
        let empty = match doc.get("terms") {
            None => true,
            Some(Item::ArrayOfTables(t)) => t.is_empty(),
            Some(_) => false,
        };
        if empty {
            doc["terms"] = value(Array::new());
        }
        doc.to_string()
    }

    /// Canonical spellings in file order.
    #[must_use]
    pub fn terms(&self) -> Vec<String> {
        match self.doc.get("terms") {
            Some(Item::ArrayOfTables(t)) => t
                .iter()
                .filter_map(|x| x.get("term").and_then(Item::as_str).map(str::to_owned))
                .collect(),
            Some(Item::Value(Value::Array(a))) => a
                .iter()
                .filter_map(|v| v.as_inline_table().and_then(inline_term).map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether a term with this canonical spelling exists.
    #[must_use]
    pub fn contains(&self, term: &str) -> bool {
        self.terms().iter().any(|t| t == term)
    }

    /// Add a term in whichever form the file already uses.
    ///
    /// # Errors
    /// If the entry breaks the terms schema (see [`TermEntry`]) or the term is
    /// already present. The document is unchanged on error.
    pub fn add(&mut self, entry: &TermEntry) -> Result<(), TermsError> {
        entry.validate("terms")?;
        if self.contains(&entry.term) {
            return Err(err(
                "terms",
                TermsText::TermExists {
                    term: entry.term.clone(),
                }
                .to_string(),
            ));
        }
        match self.doc.get_mut("terms") {
            Some(Item::Value(Value::Array(a))) => push_inline(a, entry),
            Some(Item::ArrayOfTables(tables)) => tables.push(Self::table(entry)),
            _ => {
                let mut tables = ArrayOfTables::new();
                tables.push(Self::table(entry));
                self.doc["terms"] = Item::ArrayOfTables(tables);
            }
        }
        Ok(())
    }

    fn table(entry: &TermEntry) -> Table {
        let mut t = Table::new();
        for (k, v) in fields(entry) {
            t[k] = Item::Value(v);
        }
        t
    }

    /// Remove a term by canonical spelling. Returns whether one was removed.
    pub fn remove(&mut self, term: &str) -> bool {
        match self.doc.get_mut("terms") {
            Some(Item::ArrayOfTables(tables)) => {
                let at = tables
                    .iter()
                    .position(|x| x.get("term").and_then(Item::as_str) == Some(term));
                at.is_some_and(|i| {
                    tables.remove(i);
                    true
                })
            }
            Some(Item::Value(Value::Array(a))) => {
                let at = a
                    .iter()
                    .position(|v| v.as_inline_table().and_then(inline_term) == Some(term));
                at.is_some_and(|i| {
                    let multiline = multiline_indent(a).is_some();
                    let removed = a.remove(i);
                    keep_line_end(a, i, &removed);
                    if a.is_empty() {
                        empty(a);
                    } else if !multiline {
                        tidy(a);
                    }
                    true
                })
            }
            _ => false,
        }
    }
}

/// Push `entry` to an inline `terms` array on a line of its own. An array that is already one
/// entry per line keeps its layout and the new line copies the last entry's indent; a one-line
/// array is laid out one entry per line. A comment that ends the last entry's line stays there.
fn push_inline(a: &mut Array, entry: &TermEntry) {
    let mut t = InlineTable::new();
    for (k, v) in fields(entry) {
        t.insert(k, v);
    }
    let indent = multiline_indent(a);
    if !a.trailing_comma() {
        end_after_last(a);
    }
    let carried = take_line_end(a);
    a.push(t);
    let at = a.len() - 1;
    if let Some(indent) = indent {
        if let Some(v) = a.get_mut(at) {
            v.decor_mut().set_prefix(format!("{carried}\n{indent}"));
            v.decor_mut().set_suffix("");
        }
    } else {
        if let Some(v) = a.get_mut(at)
            && !carried.is_empty()
        {
            v.decor_mut().set_prefix(format!("{carried}\n  "));
        }
        tidy(a);
    }
}

/// The text of a decoration; an unset one, or one that points into the source, reads empty.
fn text(s: Option<&toml_edit::RawString>) -> &str {
    s.and_then(toml_edit::RawString::as_str).unwrap_or_default()
}

/// Whether a decoration holds only white space; an unset one counts, so a new entry gets an
/// explicit layout rather than the `toml_edit` default.
fn plain(s: Option<&toml_edit::RawString>) -> bool {
    s.is_none_or(|r| r.as_str().is_some_and(|t| !t.contains('#')))
}

/// The indent of the last entry when the array already has one entry per line, so an edit
/// can leave the other lines as they are; `None` for a one-line or empty array.
fn multiline_indent(a: &Array) -> Option<String> {
    let last = a.iter().last()?;
    let (_, indent) = text(last.decor().prefix()).rsplit_once('\n')?;
    Some(if indent.trim().is_empty() {
        indent.to_owned()
    } else {
        "  ".to_owned()
    })
}

/// The text of `s` before its first line break, without the break, and the text from the
/// break on; `None` when `s` has no line break.
fn split_line(s: &str) -> Option<(&str, &str)> {
    let at = s.find('\n')?;
    let at = if s[..at].ends_with('\r') { at - 1 } else { at };
    Some(s.split_at(at))
}

/// The end of a line that holds a comment, such as `  # note` after an entry's comma; `None`
/// when the text is white space only.
fn line_end(s: &str) -> Option<&str> {
    split_line(s)
        .map(|(head, _)| head)
        .filter(|head| !head.trim().is_empty())
}

/// Move the text after the last entry of an array with no trailing comma, such as the newline
/// before `]`, to the array's trailing text, so the comma that a push adds follows the entry
/// and not that newline.
fn end_after_last(a: &mut Array) {
    let len = a.len();
    let Some(last) = a.get_mut(len.saturating_sub(1)) else {
        return;
    };
    let tail = text(last.decor().suffix()).to_owned();
    last.decor_mut().set_suffix("");
    let joined = format!("{tail}{}", text(Some(a.trailing())));
    a.set_trailing(joined);
}

/// Take a comment that ends the last entry's line out of the array's trailing text and return
/// it, so an entry pushed next starts its prefix with it and the comment stays on the line of
/// the entry it follows. The line break and what comes after stay before `]`.
fn take_line_end(a: &mut Array) -> String {
    let trailing = text(Some(a.trailing())).to_owned();
    let Some(head) = line_end(&trailing) else {
        return String::new();
    };
    let head = head.to_owned();
    a.set_trailing(trailing[head.len()..].to_owned());
    head
}

/// `head`, the end of a line, and then `rest`. When `head` holds a comment and `rest` does
/// not start on a new line, a line break goes between them, so the comment cannot swallow
/// `rest`.
fn join_line(head: &str, rest: &str) -> String {
    let comment = !head.trim().is_empty();
    let new_line = rest.starts_with('\n') || rest.starts_with("\r\n");
    if comment && !new_line {
        format!("{head}\n{rest}")
    } else {
        format!("{head}{rest}")
    }
}

/// `s` from its first line break on, or all of `s` when it has none.
fn from_break(s: &str) -> &str {
    split_line(s).map_or(s, |(_, rest)| rest)
}

/// Keep the end of the line before a removed entry, and drop the end of the removed entry's
/// own line.
///
/// The removed entry's prefix up to its first line break is the white space or comment after
/// the comma on the line before. It replaces the end of the removed entry's line, which starts
/// the next entry's prefix, or the array's trailing text when the removed entry was the last.
///
/// A last entry with no trailing comma after it also held the line break before `]`. The
/// break moves to the entry now last; when a comment ends that entry's line, the comma before
/// the comment stays as a trailing comma, so the comment, its line break and `]` keep their
/// order.
fn keep_line_end(a: &mut Array, at: usize, removed: &Value) {
    let prefix = text(removed.decor().prefix());
    let Some((head, _)) = split_line(prefix) else {
        // The removed entry shared a line with the entry before it.
        if at == a.len() && !a.trailing_comma() {
            close_last(a, removed, None);
        }
        return;
    };
    if let Some(next) = a.get_mut(at) {
        let joined = join_line(head, from_break(text(next.decor().prefix())));
        next.decor_mut().set_prefix(joined);
    } else if a.trailing_comma() {
        let joined = join_line(head, from_break(text(Some(a.trailing()))));
        a.set_trailing(joined);
    } else {
        close_last(
            a,
            removed,
            Some(head).filter(|head| !head.trim().is_empty()),
        );
    }
}

/// Give the line break before `]`, which a removed last entry with no trailing comma held, to
/// the entry now last. With `comment`, the end of that entry's line and its line break, the
/// comma before the comment stays as a trailing comma and the comment ends the line.
fn close_last(a: &mut Array, removed: &Value, comment: Option<&str>) {
    let closing = split_line(text(removed.decor().suffix())).map(|(_, rest)| rest.to_owned());
    if let Some(head) = comment {
        let closing = closing.unwrap_or_else(|| "\n".to_owned());
        a.set_trailing_comma(true);
        a.set_trailing(join_line(head, &closing));
        return;
    }
    let len = a.len();
    if let (Some(last), Some(closing)) = (a.get_mut(len.wrapping_sub(1)), closing) {
        let joined = format!("{}{closing}", text(last.decor().suffix()));
        last.decor_mut().set_suffix(joined);
    }
}

/// Lay out a one-line inline `terms` array one entry per line with two spaces of indent and a
/// trailing comma. A comment in an entry's own decoration stays.
fn tidy(a: &mut Array) {
    if plain(a.decor().prefix()) {
        a.decor_mut().set_prefix(" ");
    }
    for v in a.iter_mut() {
        if plain(v.decor().prefix()) {
            v.decor_mut().set_prefix("\n  ");
        }
        if plain(v.decor().suffix()) {
            v.decor_mut().set_suffix("");
        }
    }
    if plain(Some(a.trailing())) {
        a.set_trailing("\n");
    }
    a.set_trailing_comma(true);
}

/// Write an emptied inline array as `[]`. A comment that stood after the last entry moves
/// after the array, so removing the entry does not remove the note.
fn empty(a: &mut Array) {
    let note = text(Some(a.trailing())).trim().to_owned();
    a.set_trailing("");
    a.set_trailing_comma(false);
    if !note.is_empty() {
        let kept = text(a.decor().suffix()).trim_end().to_owned();
        a.decor_mut().set_suffix(format!("{kept} {note}"));
    }
}

/// Whether `add` should treat a term as case-insensitive when no flag says so:
/// an all-lowercase term has no canonical capitalisation to enforce.
#[must_use]
pub fn infer_ignore_case(term: &str) -> bool {
    !term.chars().any(char::is_uppercase)
}

/// The writer of [`TermsDoc::save`]: the file at `path`, resolved through its symlinks, without
/// a check that it still holds the text the edit started from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ambient;

impl Save for Ambient {
    fn save(
        &self,
        path: &Path,
        shown: &str,
        _before: Option<&str>,
        text: &str,
    ) -> Result<(), TermsError> {
        ambient_write(path, shown, text, |f, bytes| f.write_all(bytes))
    }
}

fn ambient_write(
    path: &Path,
    shown: &str,
    rendered: &str,
    write: impl FnOnce(&mut dyn Write, &[u8]) -> std::io::Result<()>,
) -> Result<(), TermsError> {
    let io = |e: &std::io::Error| TermsError::Io {
        path: shown.to_owned(),
        message: crate::read::scrub(e),
    };
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io(&e))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".terms-")
        .suffix(".tmp")
        .tempfile_in(dir)
        .map_err(|e| io(&e))?;
    // The writer is the caller's own, so its message cannot hold our path.
    write(&mut tmp, rendered.as_bytes()).map_err(|e| TermsError::Io {
        path: shown.to_owned(),
        message: e.to_string(),
    })?;
    tmp.as_file().sync_all().map_err(|e| io(&e))?;
    if let Ok(meta) = std::fs::metadata(&target) {
        std::fs::set_permissions(tmp.path(), meta.permissions()).map_err(|e| io(&e))?;
    }
    tmp.persist(&target).map_err(|e| io(&e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::*;

    /// A save whose edited text no longer loads fails before it writes, and leaves the file
    /// and its directory as they were.
    #[test]
    fn a_save_that_would_break_the_file_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("terms.toml");
        let before = "schema_version = 3\nterms = []\n";
        std::fs::write(&path, before).unwrap();
        let mut doc = TermsDoc::open(&path).unwrap();
        let mut broken = Array::new();
        broken.push(InlineTable::from_iter([("term", Value::from("Acme"))]));
        // A comment with no line break after it swallows the closing `]`.
        broken.set_trailing(" # no line break");
        doc.doc["terms"] = value(broken);
        let err = doc.save(&path).unwrap_err();
        let TermsError::Parse { message, .. } = &err else {
            panic!("expected the invalid-edit error: {err:?}");
        };
        assert_eq!(message, &TermsText::EditInvalid.to_string());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["terms.toml"]);
    }
}
