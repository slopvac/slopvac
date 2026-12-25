//! `slopvac genre <file>...`: print the genre of each file with scores and reasons.
//!
//! The binary resolves each genre through the engine, as `slopvac lint` does, and wires
//! [`command`], [`assignments`], [`read_document`] and [`render`] into the clap tree.

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command};
use slopvac_sanitize::line;

use crate::messages::ContextMessage;
use crate::{Error, GenreAssignment, GenreResult, GenreSource};

/// The `genre` subcommand.
#[must_use]
pub fn command() -> Command {
    Command::new("genre")
        .about(ContextMessage::GenreCommandAbout.to_string())
        .arg(
            Arg::new("files")
                .num_args(1..)
                .required(true)
                .value_name("FILE")
                .help(
                    "Plain-text files. A file that lint reads through an extractor, such as a \
                     DOCX or a mapped suffix, is refused with input-unsupported",
                ),
        )
        .arg(
            Arg::new("assign")
                .long("assign")
                .value_name("GLOB=GENRE")
                .action(ArgAction::Append)
                .help(ContextMessage::GenreAssignHelp.to_string()),
        )
}

/// Render one result as text. Paths, genre ids and reason details come from the document or
/// the config, so each is escaped for a terminal.
#[must_use]
pub fn render(path: &str, r: &GenreResult) -> String {
    let origin = match r.source {
        GenreSource::Explicit => ContextMessage::GenreSourceExplicit,
        GenreSource::Detected => ContextMessage::GenreSourceDetected,
        GenreSource::Default => ContextMessage::GenreSourceDefault,
    };
    let mut out = format!(
        "{}\n",
        ContextMessage::GenreResultHeader {
            path: line(path),
            id: line(&r.id),
            origin: origin.to_string(),
        }
    );
    for reason in &r.reasons {
        let text = ContextMessage::GenreResultReason {
            signal: line(&reason.signal),
            detail: line(&reason.detail),
        };
        let _ = writeln!(out, "  {text}");
    }
    let scores: Vec<String> = r
        .scores
        .iter()
        .map(|(id, s)| format!("{} {s}", line(id)))
        .collect();
    let text = ContextMessage::GenreResultScores {
        scores: scores.join(", "),
    };
    let _ = writeln!(out, "  {text}");
    out
}

/// The `--assign GLOB=GENRE` options, as `[[genres]]` blocks in the order given.
///
/// # Errors
/// [`Error::Parse`] for an option without `=`.
pub fn assignments(matches: &ArgMatches) -> Result<Vec<GenreAssignment>, Error> {
    matches
        .get_many::<String>("assign")
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, raw)| {
            // The refusal names the position, never the text: a typed path is a document path.
            let (glob, genre) = raw.split_once('=').ok_or_else(|| {
                Error::Parse(
                    crate::messages::ContextMessage::AssignMissingEquals {
                        position: index + 1,
                    }
                    .to_string(),
                )
            })?;
            Ok(GenreAssignment {
                files: vec![glob.to_string()],
                genre: genre.to_string(),
            })
        })
        .collect()
}

/// Read `path` as UTF-8 under the document cap. The read refuses a FIFO, a device or another
/// file that is not regular without blocking on it. A symlink is resolved first, as the lint
/// path does.
///
/// # Errors
/// [`Error::TooLarge`] over the cap, [`Error::Read`] for a missing or non-UTF-8 file or an OS
/// failure, and [`Error::Unreadable`] for a file refused without a read.
pub fn read_document(path: &str) -> Result<String, Error> {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    let read_failed = |source: std::io::Error| Error::Read {
        path: path.to_string(),
        source,
    };
    slopvac_fs::read_capped_regular_to_string(
        &resolved,
        slopvac_fs::MAX_DOCUMENT_BYTES,
        slopvac_fs::ReadOptions::new(),
    )
    .map_err(|e| match e {
        slopvac_fs::Error::Input {
            kind: slopvac_fs::InputKind::TooLarge,
            ..
        } => Error::TooLarge {
            path: path.to_string(),
            cap: slopvac_fs::MAX_DOCUMENT_BYTES,
        },
        slopvac_fs::Error::Input {
            kind: slopvac_fs::InputKind::NotFound,
            ..
        } => read_failed(std::io::ErrorKind::NotFound.into()),
        slopvac_fs::Error::Input {
            kind: slopvac_fs::InputKind::NotUtf8,
            ..
        } => read_failed(std::io::ErrorKind::InvalidData.into()),
        slopvac_fs::Error::Input {
            source: Some(source),
            ..
        } => read_failed(source),
        _ => Error::Unreadable {
            path: path.to_string(),
        },
    })
}
