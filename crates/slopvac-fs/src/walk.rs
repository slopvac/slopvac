//! The part of a directory walk that `lint` and `validate` share: which entries a walk admits,
//! and which file names count as prose. Gitignore filtering and the refusal of typed roots are
//! caller-specific and live with the engine, not here.

/// Version-control directory names a walk never enters (below the target itself). A walk also
/// skips every symlink it meets below the target. `lint` and `validate` both use this list for
/// entry admission. The other directories a walk leaves out by default (`node_modules`, `build`
/// and the rest) are the built-in `exclude` list, which a config can replace. Gitignore
/// filtering and typed-root refusal are not part of this list: the engine applies them for its
/// own walk.
pub const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", ".jj"];

/// Whether a directory walk admits an entry. `depth` is 0 for the walk root. `file_type` is
/// `None` when the entry could not be typed, which the walk refuses.
///
/// A typed root is always admitted. Below it, the walk skips every symlink and every directory in
/// [`SKIP_DIRS`]. Hidden names are admitted: a dotfile or dot-directory is walked unless it is
/// in [`SKIP_DIRS`]. Both callers turn off the walker's own hidden filter, so this predicate
/// is the whole admission rule. It does not cover gitignore filtering or typed-root refusal,
/// which are caller-specific: the engine applies them and `validate` does not.
#[must_use]
pub fn walk_admits(
    depth: usize,
    file_type: Option<std::fs::FileType>,
    name: &std::ffi::OsStr,
) -> bool {
    let Some(file_type) = file_type else {
        return false;
    };
    depth == 0
        || !(file_type.is_symlink()
            || file_type.is_dir() && SKIP_DIRS.contains(&name.to_string_lossy().as_ref()))
}

/// Note that a walk enters the directory `path`: it is about to list its entries. Both walks call
/// this for every directory they yield, the walk root included. A test hook: with the
/// `test-support` feature, [`record_opens`] collects the paths on its thread. Otherwise it does
/// nothing.
#[inline]
pub fn note_open(path: &std::path::Path) {
    #[cfg(any(test, feature = "test-support"))]
    OPENS.with(|opens| {
        if let Some(list) = opens.borrow_mut().as_mut() {
            list.push(path.to_path_buf());
        }
    });
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = path;
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static OPENS: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` and return, with its result, every directory that a walk on this thread entered
/// meanwhile, in walk order. A test hook: only the `test-support` feature compiles it.
#[cfg(any(test, feature = "test-support"))]
pub fn record_opens<R>(f: impl FnOnce() -> R) -> (R, Vec<std::path::PathBuf>) {
    let previous = OPENS.with(|opens| opens.borrow_mut().replace(Vec::new()));
    let result = f();
    let opened = OPENS.with(|opens| std::mem::replace(&mut *opens.borrow_mut(), previous));
    (result, opened.unwrap_or_default())
}

/// A prose document kind, classified from a file name. `lint` and `validate` share this
/// classification; what else a caller filters on (gitignore, typed roots) is its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProseKind {
    /// `.md` or `.markdown`.
    Markdown,
    /// `.mdx`.
    Mdx,
    /// `.txt`.
    Text,
    /// `.rst`.
    Rst,
    /// `.html`.
    Html,
}

/// Prose suffixes, matched against the end of the lower-cased file name.
const PROSE: &[(&str, ProseKind)] = &[
    (".md", ProseKind::Markdown),
    (".markdown", ProseKind::Markdown),
    (".mdx", ProseKind::Mdx),
    (".txt", ProseKind::Text),
    (".rst", ProseKind::Rst),
    (".html", ProseKind::Html),
];

impl ProseKind {
    /// Classify a file name (not a path) by its suffix, lower-casing with Unicode rules. A bare
    /// `.md` or `.html` counts: it has no extension to `Path::extension`, but it is a document.
    #[must_use]
    pub fn from_file_name(name: &str) -> Option<Self> {
        let lower = name.to_lowercase();
        PROSE
            .iter()
            .find(|(suffix, _)| lower.ends_with(suffix))
            .map(|&(_, kind)| kind)
    }

    /// Every prose suffix, lower-cased and with its dot, such as `.md`, and its kind.
    pub fn suffixes() -> impl Iterator<Item = (&'static str, Self)> {
        PROSE.iter().copied()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use std::ffi::OsStr;
    use std::fs;

    use super::*;

    fn type_of(make: impl FnOnce(&std::path::Path)) -> Option<fs::FileType> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry");
        make(&path);
        fs::symlink_metadata(&path).ok().map(|m| m.file_type())
    }

    #[test]
    fn classifier_matches_every_prose_suffix_case_insensitively() {
        let cases = [
            ("a.md", ProseKind::Markdown),
            ("a.MARKDOWN", ProseKind::Markdown),
            ("a.marKdown", ProseKind::Markdown),
            ("a.mdx", ProseKind::Mdx),
            ("a.txt", ProseKind::Text),
            ("a.RST", ProseKind::Rst),
            ("a.Html", ProseKind::Html),
        ];
        for (name, kind) in cases {
            assert_eq!(ProseKind::from_file_name(name), Some(kind), "{name}");
        }
    }

    #[test]
    fn classifier_accepts_bare_suffix_names() {
        assert_eq!(ProseKind::from_file_name(".md"), Some(ProseKind::Markdown));
        assert_eq!(ProseKind::from_file_name(".html"), Some(ProseKind::Html));
    }

    #[test]
    fn classifier_lowercases_with_unicode_rules() {
        // U+212A KELVIN SIGN lower-cases to ASCII `k`; ASCII-only lowering would miss it.
        assert_eq!(
            ProseKind::from_file_name("a.mar\u{212A}down"),
            Some(ProseKind::Markdown)
        );
    }

    #[test]
    fn classifier_rejects_other_names() {
        for name in ["a.py", "a.md.bak", "md", "html", "a.toml", ""] {
            assert_eq!(ProseKind::from_file_name(name), None, "{name}");
        }
    }

    #[test]
    fn root_is_always_admitted() {
        let dir = type_of(|p| fs::create_dir(p).unwrap());
        assert!(walk_admits(0, dir, OsStr::new("node_modules")));
    }

    #[test]
    fn untyped_entry_is_refused() {
        assert!(!walk_admits(1, None, OsStr::new("a.md")));
        assert!(!walk_admits(0, None, OsStr::new("a.md")));
    }

    #[test]
    fn skip_dirs_are_pruned_only_as_directories() {
        let dir = type_of(|p| fs::create_dir(p).unwrap());
        let file = type_of(|p| fs::write(p, "x").unwrap());
        for name in SKIP_DIRS {
            assert!(!walk_admits(1, dir, OsStr::new(name)), "{name} dir");
            assert!(walk_admits(1, file, OsStr::new(name)), "{name} file");
        }
        assert!(walk_admits(1, dir, OsStr::new("docs")));
    }

    #[test]
    fn hidden_names_are_admitted() {
        let dir = type_of(|p| fs::create_dir(p).unwrap());
        let file = type_of(|p| fs::write(p, "x").unwrap());
        assert!(walk_admits(1, dir, OsStr::new(".github")));
        assert!(walk_admits(1, file, OsStr::new(".hidden.md")));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_refused_below_the_root() {
        let link = type_of(|p| std::os::unix::fs::symlink("target", p).unwrap());
        assert!(!walk_admits(1, link, OsStr::new("link.md")));
        assert!(walk_admits(0, link, OsStr::new("link.md")));
    }
}
