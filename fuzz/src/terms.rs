//! The `terms_import` target: how it reads its input, and what it asserts.
//!
//! The input is two selector bytes and then the file text (the longest valid UTF-8 prefix of
//! the rest):
//!
//! | First byte modulo 16 | Entry point |
//! | --- | --- |
//! | 0 | `Blocklist::load_labeled` on a scratch file |
//! | 1 to 7 | `Blocklist::parse` |
//! | 8 to 15 | `import::parse` |
//!
//! The second byte picks the format or the source. See [`Mode`] and [`format`].

use slopvac_terms::import::{self, Imported, Source};
use slopvac_terms::{Blocklist, Pos, TermsError};

/// The most bytes of a terms or blocklist file: 1 MiB, `docs/contract/policies.md` section
/// 1.9 and `docs/design/0003-release-validation.md` part 3 ("Budgets and timeouts hold").
pub const TERMS_FILE_CAP: usize = 1_048_576;
/// The code of a file over the cap, `crates/slopvac-terms/src/messages.rs:24`.
pub const TOO_LARGE_CODE: &str = "terms-file-too-large";
/// The characters that make an imported entry a pattern, not a word:
/// `crates/slopvac-terms/src/import.rs:48`.
pub const PATTERN_CHARS: &str = "[](){}*+?|^$\\";

/// How a terms input is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `Blocklist::load_labeled` on a file in the scratch directory, at the cap, one byte
    /// over it or as it is.
    Load(Fill),
    /// `Blocklist::parse` with this format suffix.
    Blocklist(&'static str),
    /// `import::parse` of this source, under this path.
    Import(Source, &'static str),
}

/// How a scratch file is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// As it is.
    None,
    /// With spaces to exactly the cap.
    AtCap,
    /// With spaces to one byte over the cap.
    OverCap,
}

/// The suffixes `Blocklist::parse` reads, and one it refuses: `blocklist.rs:149` and `:166`.
const FORMATS: [&str; 5] = ["toml", "json", "yml", "yaml", "txt"];
/// A path for each source: a `.yml` name makes `cspell` refuse, `import.rs:131`.
const PATHS: [&str; 3] = ["words.txt", "words.json", "words.yml"];

/// The format suffix that the second byte of a blocklist input picks.
#[must_use]
pub fn format(byte: u8) -> &'static str {
    FORMATS[usize::from(byte) % FORMATS.len()]
}

impl Mode {
    /// The mode for the two selector bytes.
    #[must_use]
    pub fn from_bytes(first: u8, second: u8) -> Self {
        match first % 16 {
            0 => Self::Load(match second / 8 % 3 {
                0 => Fill::AtCap,
                1 => Fill::OverCap,
                _ => Fill::None,
            }),
            1..=7 => Self::Blocklist(format(second)),
            _ => {
                let source = match second % 3 {
                    0 => Source::Vale,
                    1 => Source::Cspell,
                    _ => Source::Codespell,
                };
                Self::Import(source, PATHS[usize::from(second / 3) % PATHS.len()])
            }
        }
    }
}

/// What the entries of a blocklist must hold, whatever the file said.
///
/// # Panics
/// On the first entry that breaks the rules of `blocklist.rs:1-10`: a word is lower case and
/// trimmed and not empty, a reason is not blank, a lookup finds the entry, and the entries
/// come in ascending order of word and part of speech with no pair twice.
pub fn assert_blocklist_sound(list: &Blocklist) {
    let mut last: Option<(String, Pos)> = None;
    let mut count = 0;
    for entry in list.iter() {
        count += 1;
        assert!(!entry.word.is_empty(), "{entry:?}");
        assert_eq!(entry.word, entry.word.trim().to_lowercase(), "{entry:?}");
        assert!(!entry.reason.trim().is_empty(), "{entry:?}");
        assert_eq!(list.lookup(&entry.word, entry.pos), Some(entry));
        let key = (entry.word.clone(), entry.pos);
        assert!(
            last.as_ref().is_none_or(|l| *l < key),
            "{key:?} after {last:?}"
        );
        last = Some(key);
    }
    assert_eq!(count, list.len());
}

/// Whether `error` is one that reading blocklist text can give: never a read error.
#[must_use]
pub fn is_parse_refusal(error: &TermsError) -> bool {
    matches!(
        error,
        TermsError::Parse { .. }
            | TermsError::MissingSchemaVersion { .. }
            | TermsError::SchemaVersion { .. }
            | TermsError::UnknownKey { .. }
            | TermsError::Entry { .. }
    )
}

/// The result `import::parse` must give for Vale text, written out again from
/// `import.rs:119-125`: every line but a `# ` comment or a lone `#`, trimmed, is a pattern
/// when it holds a pattern character and a word otherwise, and a word is kept once.
#[must_use]
pub fn vale_oracle(text: &str) -> Imported {
    let mut out = Imported::default();
    for line in text.lines() {
        if line.starts_with("# ") || line.trim_end() == "#" {
            continue;
        }
        let word = line.trim();
        if word.is_empty() {
            continue;
        }
        if word.chars().any(|c| PATTERN_CHARS.contains(c)) {
            out.skipped.push(word.to_owned());
        } else if !out.words.iter().any(|w| w == word) {
            out.words.push(word.to_owned());
        }
    }
    out
}

/// What every successful import holds, from any source.
///
/// # Panics
/// On a word that is untrimmed, empty, a pattern or a repeat, and on a skipped entry that is
/// untrimmed, empty or holds no pattern character.
pub fn assert_import_sound(imported: &Imported) {
    for (n, word) in imported.words.iter().enumerate() {
        assert_eq!(word, word.trim(), "{word:?}");
        assert!(!word.is_empty());
        assert!(!word.chars().any(|c| PATTERN_CHARS.contains(c)), "{word:?}");
        assert!(!imported.words[..n].contains(word), "{word:?} twice");
    }
    for entry in &imported.skipped {
        assert_eq!(entry, entry.trim(), "{entry:?}");
        assert!(
            entry.chars().any(|c| PATTERN_CHARS.contains(c)),
            "{entry:?}"
        );
    }
}

/// Run one `import::parse` and check what it must give.
///
/// # Panics
/// When a property of the crate fails.
pub fn check_import(source: Source, path: &str, text: &str) {
    let result = import::parse(path, source, text);
    match (source, result) {
        (Source::Vale, result) => {
            let imported = result.expect("a Vale list always imports");
            assert_import_sound(&imported);
            assert_eq!(imported, vale_oracle(text));
            // The words alone, one for each line, import to themselves, unless a word starts
            // with `# `: a leading-whitespace line `\t# a` imports as the word `# a`, which
            // is a comment as a line of its own (`import.rs:109`).
            if !imported
                .words
                .iter()
                .any(|w| w.starts_with("# ") || w == "#")
            {
                let again = import::parse(path, Source::Vale, &imported.words.join("\n"))
                    .expect("a Vale list always imports");
                assert_eq!(again.words, imported.words);
                assert!(again.skipped.is_empty());
            }
        }
        (Source::Cspell, result) => {
            let yaml = path.ends_with(".yml") || path.ends_with(".yaml");
            match result {
                Ok(imported) => {
                    assert!(!yaml, "a YAML cspell file is refused (import.rs:131)");
                    assert_import_sound(&imported);
                }
                Err(error) => assert!(matches!(error, TermsError::Parse { .. }), "{error:?}"),
            }
        }
        (_, result) => match result {
            Ok(imported) => assert_import_sound(&imported),
            Err(error) => assert!(matches!(error, TermsError::Parse { .. }), "{error:?}"),
        },
    }
}

/// Run one `Blocklist::parse` and check what it must give.
///
/// # Panics
/// When a property of the crate fails.
pub fn check_blocklist(format: &str, text: &str) {
    let label = format!("fuzz.{format}");
    match Blocklist::parse(&label, format, text) {
        Ok(list) => {
            assert_ne!(format, "txt", "a suffix with no reader must be refused");
            assert_blocklist_sound(&list);
        }
        Err(error) => {
            assert!(is_parse_refusal(&error), "{error:?}");
            if format == "txt" {
                assert!(matches!(error, TermsError::Parse { .. }), "{error:?}");
            }
        }
    }
}

/// A private directory for one case, under the temp directory (`$TMPDIR`).
///
/// `tempfile` makes the directory with mode 0700 in the same call, so a permissive umask
/// cannot widen it. The guard removes the directory and its files when it is dropped, so each
/// input's directory is gone when its case ends, and a long run leaves nothing behind.
///
/// # Panics
/// When the directory cannot be made or is not owner-only.
#[must_use]
pub fn case_dir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("slopvac-fuzz-terms-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let dir = builder.tempdir().expect("create the case directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path())
            .expect("stat the case directory")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "the case directory is not owner-only");
    }
    dir
}

/// Write `text`, filled as `fill` says, to a file in `dir` and load it as a blocklist. The
/// file is removed again.
///
/// A file over the cap must give `terms-file-too-large` with the cap and the label as shown.
/// A file at the cap, or under it, must not.
///
/// # Panics
/// When the file cannot be written, or a property of the crate fails.
pub fn check_load(dir: &std::path::Path, format: &str, fill: Fill, text: &str) {
    let mut bytes = text.as_bytes().to_vec();
    let size = match fill {
        Fill::None => bytes.len(),
        Fill::AtCap => TERMS_FILE_CAP,
        Fill::OverCap => TERMS_FILE_CAP + 1,
    };
    if bytes.len() < size {
        bytes.resize(size, b' ');
    }
    let path = dir.join(format!("blocklist.{format}"));
    std::fs::write(&path, &bytes).expect("write the scratch file");
    let label = format!("fuzz.{format}");
    let result = Blocklist::load_labeled(&path, &label);
    std::fs::remove_file(&path).expect("remove the scratch file");
    if bytes.len() > TERMS_FILE_CAP {
        assert_eq!(
            result.map(drop),
            Err(TermsError::TooLarge {
                code: TOO_LARGE_CODE,
                path: label,
                cap: TERMS_FILE_CAP as u64,
            })
        );
    } else if let Err(error) = result {
        assert!(
            !matches!(error, TermsError::TooLarge { .. } | TermsError::Io { .. }),
            "a file within the cap is read: {error:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCKLIST_TOML: &str = "schema_version = 3\n[[entries]]\nword = \"Leverage\"\npos = \"verb\"\nreason = \"Say use.\"\n";

    #[test]
    fn the_first_byte_picks_the_entry_point() {
        assert!(matches!(Mode::from_bytes(0, 0), Mode::Load(Fill::AtCap)));
        assert!(matches!(Mode::from_bytes(16, 8), Mode::Load(Fill::OverCap)));
        assert!(matches!(Mode::from_bytes(32, 16), Mode::Load(Fill::None)));
        assert!(matches!(Mode::from_bytes(1, 1), Mode::Blocklist("json")));
        assert!(matches!(Mode::from_bytes(7, 4), Mode::Blocklist("txt")));
        assert!(matches!(
            Mode::from_bytes(8, 0),
            Mode::Import(Source::Vale, "words.txt")
        ));
        assert!(matches!(
            Mode::from_bytes(15, 5),
            Mode::Import(Source::Codespell, "words.json")
        ));
    }

    // A valid blocklist must reach the entry checks, past the format, version and key checks.
    #[test]
    fn a_valid_blocklist_is_read_in_every_format_it_can_be_written_in() {
        let list = Blocklist::parse("b.toml", "toml", BLOCKLIST_TOML).expect("valid");
        assert_eq!(list.len(), 1);
        assert_blocklist_sound(&list);
        let json = r#"{"schema_version":3,"entries":[{"word":"Leverage","pos":"verb","reason":"Say use."}]}"#;
        assert_eq!(
            Blocklist::parse("b.json", "json", json).expect("valid"),
            list
        );
        let yaml = "schema_version: 3\nentries:\n  - word: Leverage\n    pos: verb\n    reason: Say use.\n";
        assert_eq!(Blocklist::parse("b.yml", "yml", yaml).expect("valid"), list);
        for format in FORMATS {
            check_blocklist(format, BLOCKLIST_TOML);
        }
    }

    #[test]
    fn imports_of_each_source_reach_their_reader() {
        let vale = import::parse(
            "a.txt",
            Source::Vale,
            "# note\nKubernetes\n[Kk]ubectl\nKubernetes\n",
        )
        .expect("imports");
        assert_eq!(vale.words, ["Kubernetes"]);
        assert_eq!(vale.skipped, ["[Kk]ubectl"]);
        let cspell = import::parse(
            "a.json",
            Source::Cspell,
            "{/* c */\"words\":[\"acme\"],\"ignoreWords\":[\"b*\"]}",
        )
        .expect("imports");
        assert_eq!(
            (cspell.words, cspell.skipped),
            (vec!["acme".to_owned()], vec!["b*".to_owned()])
        );
        let codespell = import::parse(
            "a.txt",
            Source::Codespell,
            "[codespell]\nignore-words-list = alpha,beta\n",
        )
        .expect("imports");
        assert_eq!(codespell.words, ["alpha", "beta"]);
        for (source, path, text) in [
            (Source::Vale, "a.txt", "x\n"),
            (Source::Cspell, "a.json", "{\"words\":[\"x\"]}"),
            (Source::Cspell, "a.yml", "{}"),
            (Source::Codespell, "a.txt", "x\n"),
        ] {
            check_import(source, path, text);
        }
    }

    // Found by the first 120-second run: the leading tab keeps `# a` from being a comment, and
    // the imported word `# a` is a comment as a line of its own.
    #[test]
    fn an_indented_comment_imports_as_a_word_that_does_not_round_trip() {
        let imported = import::parse("a.txt", Source::Vale, "\t# a\n").expect("imports");
        assert_eq!(imported.words, ["# a"]);
        check_import(Source::Vale, "a.txt", "\t# a\n");
    }

    #[test]
    fn a_blocklist_file_over_one_mib_is_refused_by_size_and_one_at_the_cap_is_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        for fill in [Fill::AtCap, Fill::OverCap, Fill::None] {
            check_load(dir.path(), "toml", fill, BLOCKLIST_TOML);
        }
        // At the cap the padded file is still the valid blocklist.
        let path = dir.path().join("b.toml");
        let mut bytes = BLOCKLIST_TOML.as_bytes().to_vec();
        bytes.resize(TERMS_FILE_CAP, b' ');
        std::fs::write(&path, bytes).expect("write");
        assert_eq!(
            Blocklist::load_labeled(&path, "b.toml")
                .expect("read")
                .len(),
            1
        );
    }

    #[test]
    fn each_case_has_its_own_owner_only_directory_that_is_removed_with_its_guard() {
        let (first, second) = (case_dir(), case_dir());
        assert_ne!(first.path(), second.path());
        let path = first.path().to_owned();
        check_load(first.path(), "toml", Fill::None, BLOCKLIST_TOML);
        std::fs::write(path.join("left-behind"), b"x").expect("write");
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        drop(first);
        assert!(!path.exists(), "the case directory outlived its guard");
        assert!(second.path().is_dir());
    }
}
