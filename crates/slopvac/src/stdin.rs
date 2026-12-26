//! `lint --stdin`: option checks, language choice and the UTF-8 gate
//! (docs/contract/policies.md, 1.7; compat rows `behavior:stdin-*`).

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use clap::ArgMatches;

use crate::cli_messages::IoMessage;
use crate::errors::{Cause, CliError};
use crate::lint_settings::ModeOrigin;
use crate::redact::STDIN_NAME;

/// Languages `--language` accepts in prose mode.
pub const PROSE_LANGUAGES: [&str; 5] = ["html", "markdown", "mdx", "rst", "text"];

/// Languages `--language` accepts in `code-comments` mode.
pub const COMMENT_LANGUAGES: [&str; 30] = [
    "c",
    "clojure",
    "cpp",
    "csharp",
    "css",
    "dart",
    "elixir",
    "fsharp",
    "go",
    "haskell",
    "java",
    "javascript",
    "julia",
    "kotlin",
    "less",
    "lua",
    "perl",
    "php",
    "powershell",
    "proto",
    "python",
    "r",
    "ruby",
    "rust",
    "scala",
    "scss",
    "shell",
    "swift",
    "toml",
    "typescript",
];

/// Options that make no sense without a file on disk.
const REJECTED: [&str; 4] = ["diff-base", "diff-working-tree", "fix", "open"];

/// What `--stdin` resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdinPlan {
    /// `code-comments` or `prose`.
    pub mode: &'static str,
    /// The parser name.
    pub language: String,
}

/// Validate the options given with `--stdin` that need no mode, and the language. With
/// `--mode` the language must fit that mode. Without it the mode comes from the root config,
/// which is not read yet, so a language that fits neither mode is refused here, before any
/// report can be delivered, and [`plan`] checks it against the mode later.
///
/// # Errors
/// A `usage` error for targets or file-only options, or for a language that does not fit.
pub fn check(m: &ArgMatches) -> Result<(), CliError> {
    options(m)?;
    if let Ok(cwd) = std::env::current_dir() {
        identity(m, &cwd)?;
    }
    if let Some(mode) = crate::run::flag_mode(m) {
        return plan(m, mode, ModeOrigin::Flag).map(drop);
    }
    if let Some(language) = m.get_one::<String>("language")
        && !COMMENT_LANGUAGES.contains(&language.as_str())
        && !PROSE_LANGUAGES.contains(&language.as_str())
    {
        let mut valid: Vec<&str> = COMMENT_LANGUAGES
            .iter()
            .chain(PROSE_LANGUAGES.iter())
            .copied()
            .collect();
        valid.sort_unstable();
        valid.dedup();
        return Err(IoMessage::usage(&IoMessage::StdinLanguageUnknown {
            language: format!("{language:?}"),
            valid: valid.join(", "),
        }));
    }
    Ok(())
}

/// Validate the options given with `--stdin` and the language against the run's `mode`, which
/// `origin` says where it came from.
///
/// # Errors
/// A `usage` error for targets, file-only options, or a language that does not fit the mode.
pub fn plan(
    m: &ArgMatches,
    mode: slopvac_engine::Mode,
    origin: ModeOrigin,
) -> Result<StdinPlan, CliError> {
    options(m)?;
    let code_comments = mode == slopvac_engine::Mode::CodeComments;
    plan_for(m, code_comments, origin)
}

/// The path whose config standard input takes: `--stdin-filename` joined to `cwd`
/// (config.md, section 2, rule 7). An existing path resolves to its canonical path, through
/// symlinks. A path that does not exist resolves its deepest existing ancestor and keeps the
/// rest. `None` without the flag. The identity picks the config only: the report still names
/// `<stdin>`, and nothing is written to it.
///
/// # Errors
/// A `usage` error when a `..` is left in the part of the path that does not exist.
pub fn identity(m: &ArgMatches, cwd: &Path) -> Result<Option<PathBuf>, CliError> {
    let Some(given) = m.try_get_one::<PathBuf>("stdin-filename").ok().flatten() else {
        return Ok(None);
    };
    resolve_identity(&cwd.join(given)).map(Some).ok_or_else(|| {
        IoMessage::usage(&IoMessage::StdinFilenameParent {
            path: crate::redact::shown_path(given, cwd),
        })
    })
}

/// The directory where the config walk for `identity` starts: its parent, or the deepest
/// ancestor of it that exists, since a directory that does not exist holds no config.
#[must_use]
pub fn walk_start(identity: &Path) -> PathBuf {
    identity
        .ancestors()
        .skip(1)
        .find(|dir| dir.is_dir())
        .unwrap_or(identity)
        .to_path_buf()
}

/// The canonical form of `path`, or of its deepest existing ancestor with the rest of `path`
/// kept. `None` when the rest holds a `..`.
fn resolve_identity(path: &Path) -> Option<PathBuf> {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(canonical) = at.canonicalize() {
            let mut out = canonical;
            for part in rest.iter().rev() {
                match part {
                    Component::Normal(name) => out.push(name),
                    Component::CurDir => {}
                    _ => return None,
                }
            }
            return Some(out);
        }
        rest.push(at.components().next_back()?);
        at = at.parent()?;
    }
}

fn options(m: &ArgMatches) -> Result<(), CliError> {
    if m.get_many::<std::path::PathBuf>("targets").is_some() {
        return Err(IoMessage::usage(&IoMessage::StdinPathGiven));
    }
    for name in REJECTED {
        let given = m.try_get_one::<bool>(name).ok().flatten().copied() == Some(true)
            || m.try_get_one::<String>(name).ok().flatten().is_some();
        if given {
            let sentence = if name == "fix" {
                IoMessage::StdinFixUnsupported
            } else {
                IoMessage::StdinOptionUnsupported {
                    option: name.to_owned(),
                }
            };
            return Err(IoMessage::usage(&sentence));
        }
    }
    Ok(())
}

fn plan_for(
    m: &ArgMatches,
    code_comments: bool,
    origin: ModeOrigin,
) -> Result<StdinPlan, CliError> {
    let language = m.get_one::<String>("language");
    if code_comments && language.is_none() {
        return Err(IoMessage::usage(&IoMessage::StdinLanguageRequired {
            origin: origin.describe().to_owned(),
        }));
    }
    let language = language.map_or("markdown", String::as_str);
    let (mode, valid): (&'static str, &[&str]) = if code_comments {
        ("code-comments", &COMMENT_LANGUAGES)
    } else {
        ("prose", &PROSE_LANGUAGES)
    };
    if !valid.contains(&language) {
        return Err(IoMessage::usage(&IoMessage::StdinLanguageInvalid {
            language: format!("{language:?}"),
            mode: mode.to_owned(),
            origin: origin.describe().to_owned(),
            valid: valid.join(", "),
        }));
    }
    Ok(StdinPlan {
        mode,
        language: language.to_owned(),
    })
}

/// Read the whole document under the document size cap and require UTF-8.
///
/// # Errors
/// `document-too-large` when the input is over the cap (nothing is truncated),
/// `input-unreadable` when the read fails, `input-not-utf8` with the offset
/// of the first bad byte otherwise.
pub fn read(source: &mut dyn Read) -> Result<Vec<u8>, CliError> {
    let buf =
        slopvac_fs::read_capped(source, slopvac_fs::MAX_DOCUMENT_BYTES).map_err(
            |err| match err {
                slopvac_fs::Error::CapExceeded { .. } => IoMessage::stdin_too_large(STDIN_NAME),
                other => {
                    let error = IoMessage::input_unreadable(&IoMessage::StdinNotReadable {
                        shown: STDIN_NAME.to_owned(),
                    });
                    match other {
                        slopvac_fs::Error::Read { source, .. } => {
                            error.with_cause(Cause::io(&source))
                        }
                        _ => error,
                    }
                }
            },
        )?;
    if let Err(err) = std::str::from_utf8(&buf) {
        return Err(IoMessage::input_not_utf8(&IoMessage::StdinNotUtf8 {
            shown: STDIN_NAME.to_owned(),
            offset: err.valid_up_to(),
        }));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::{read, resolve_identity};
    use crate::errors::Cause;

    /// An existing symlink resolves to its target, an unsaved path keeps its missing part
    /// after the canonical ancestor, and a `..` in the missing part resolves to nothing.
    #[cfg(unix)]
    #[test]
    fn the_identity_resolves_the_existing_part_of_the_path() {
        let guard = tempfile::tempdir().expect("tempdir");
        let t = guard.path().canonicalize().expect("canonical");
        std::fs::create_dir(t.join("real")).expect("mkdir");
        std::fs::write(t.join("real/a.md"), "").expect("write");
        std::os::unix::fs::symlink(t.join("real/a.md"), t.join("link.md")).expect("symlink");
        assert_eq!(
            resolve_identity(&t.join("link.md")),
            Some(t.join("real/a.md"))
        );
        assert_eq!(
            resolve_identity(&t.join("real/./new/b.md")),
            Some(t.join("real/new/b.md"))
        );
        assert_eq!(
            resolve_identity(&t.join("real/../real/c.md")),
            Some(t.join("real/c.md"))
        );
        assert_eq!(resolve_identity(&t.join("missing/../a.md")), None);
    }

    struct Broken;

    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(5))
        }
    }

    /// An unreadable input keeps the kind and OS code of the failure as its source, and its
    /// text still names only the input.
    #[test]
    fn an_unreadable_input_keeps_a_safe_cause() {
        let err = read(&mut Broken).expect_err("the read fails");
        assert_eq!(err.code, "input-unreadable");
        assert_eq!(err.message, "<stdin>: cannot read");
        let source = std::error::Error::source(&err).expect("a source");
        assert_eq!(
            err.cause,
            Some(Box::new(Cause::Io {
                kind: std::io::Error::from_raw_os_error(5).kind(),
                os_code: Some(5)
            }))
        );
        assert!(!source.to_string().contains("<stdin>"));
    }
}
