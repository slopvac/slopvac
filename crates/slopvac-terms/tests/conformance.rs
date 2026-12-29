//! The terms conformance corpus under `schemas/v3/conformance/`.
//!
//! Every file under `valid/` must load. Every file under `invalid/` other than
//! `cases.toml` must be rejected. Blocklist files also name the reason: the
//! loader must give the diagnostic that matches each file's fault.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod conformance {
    use std::path::{Path, PathBuf};

    use slopvac_terms::TermsFile;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3/conformance");

    fn files(kind: &str, outcome: &str) -> Vec<PathBuf> {
        let dir = Path::new(ROOT).join(kind).join(outcome);
        let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().is_some_and(|n| n != "cases.toml"))
            .collect();
        found.sort();
        assert!(!found.is_empty(), "no corpus files in {}", dir.display());
        found
    }

    /// The published terms schema states each reason a host refuses a pattern at load.
    #[test]
    fn the_terms_schema_states_each_load_refusal_of_a_pattern() {
        let text = std::fs::read_to_string(Path::new(ROOT).join("../terms.schema.json")).unwrap();
        let schema: serde_json::Value = serde_json::from_str(&text).unwrap();
        let description = schema["$defs"]["Pattern"]["description"].as_str().unwrap();
        for refusal in [
            "does not compile",
            "longer than 8192 bytes",
            "match an empty string",
            "calls a group by recursion or as a subroutine",
            "holds a script run",
            "matches an extended grapheme cluster",
        ] {
            assert!(description.contains(refusal), "{refusal}: {description}");
        }
    }

    /// Conformance: V1
    #[test]
    fn valid_terms_files_load() {
        for path in files("terms", "valid") {
            TermsFile::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }

    use slopvac_terms::{Blocklist, EntryProblem, ParseProblem, TermsError};

    /// The fault a refusal names, read from its fields. The text of a refusal quotes nothing
    /// the file holds (policies section 1.7), so the table pins the fields instead.
    #[derive(Debug, PartialEq, Eq)]
    enum Fault<'a> {
        /// The parser refused the file at this one-based line and column.
        ParseAt(usize, usize),
        /// A required array is missing, at no position.
        MissingArray(ParseProblem),
        /// A blocklist has no `schema_version`.
        NoVersion,
        /// The key at this path is not in the schema.
        UnknownKey(&'a str),
        /// The entry at this one-based position has this problem.
        Entry(usize, EntryProblem),
    }

    fn fault(error: &TermsError) -> Option<Fault<'_>> {
        Some(match error {
            TermsError::Parse {
                at: Some((line, column)),
                ..
            } => Fault::ParseAt(*line, *column),
            TermsError::Parse {
                at: None, problem, ..
            } => Fault::MissingArray(*problem),
            TermsError::MissingSchemaVersion { .. } => Fault::NoVersion,
            TermsError::UnknownKey { key, .. } => Fault::UnknownKey(key),
            TermsError::Entry {
                number: Some(number),
                problem,
                ..
            } => Fault::Entry(*number, *problem),
            _ => return None,
        })
    }

    /// Each invalid terms file and the fault its refusal names, pinned to the shape
    /// `TermsFile` has today (`schemas/v3/terms.schema.json`; update this table with the type).
    /// `invalid/cases.toml` gives a JSON pointer per file.
    ///
    /// Files the loader turns away while parsing, before its own checks, carry the parser's
    /// position. That includes `no-version.toml`: unlike a blocklist, a terms file with no
    /// `schema_version` gets a generic parse error, not a "missing `schema_version`" refusal.
    const TERMS_REASONS: [(&str, Fault<'static>); 12] = [
        (
            "blank-term.toml",
            Fault::Entry(1, EntryProblem::MissingTerm),
        ),
        (
            "both-casing-modes.toml",
            Fault::Entry(1, EntryProblem::ConflictingCasing),
        ),
        ("case-sensitive-not-bool.toml", Fault::ParseAt(5, 18)),
        (
            "empty-term.toml",
            Fault::Entry(1, EntryProblem::MissingTerm),
        ),
        (
            "kind-not-kebab.toml",
            Fault::Entry(1, EntryProblem::BadKind),
        ),
        (
            "kind-trailing-newline.toml",
            Fault::Entry(1, EntryProblem::BadKind),
        ),
        ("no-version.toml", Fault::ParseAt(1, 1)),
        (
            "pattern-blank.toml",
            Fault::Entry(1, EntryProblem::PatternEmpty),
        ),
        ("pattern-missing.toml", Fault::ParseAt(4, 1)),
        (
            "pattern-unknown-key.toml",
            Fault::UnknownKey("patterns[1].ignore_case"),
        ),
        ("term-missing.toml", Fault::ParseAt(3, 1)),
        ("unknown-key.toml", Fault::UnknownKey("terms[1].case")),
    ];

    /// Conformance: V1
    #[test]
    fn invalid_terms_files_are_rejected_for_their_reason() {
        let found = files("terms", "invalid");
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        let mut expected: Vec<_> = TERMS_REASONS.iter().map(|(n, _)| (*n).to_owned()).collect();
        expected.sort();
        assert_eq!(names, expected, "corpus files and reason table differ");
        for (name, reasons) in TERMS_REASONS {
            let path = Path::new(ROOT).join("terms/invalid").join(name);
            let error = TermsFile::load(&path).expect_err(name);
            assert_eq!(fault(&error), Some(reasons), "{name}: {error:?}");
        }
    }

    #[test]
    fn terms_cases_file_lists_exactly_the_invalid_files() {
        let text =
            std::fs::read_to_string(Path::new(ROOT).join("terms/invalid/cases.toml")).unwrap();
        let cases: toml::Table = text.parse().unwrap();
        let mut listed: Vec<_> = cases.keys().cloned().collect();
        listed.sort();
        let mut expected: Vec<_> = TERMS_REASONS.iter().map(|(n, _)| (*n).to_owned()).collect();
        expected.sort();
        assert_eq!(listed, expected);
    }

    #[test]
    fn valid_terms_files_load_with_the_terms_they_declare() {
        let load =
            |name: &str| TermsFile::load(&Path::new(ROOT).join("terms/valid").join(name)).unwrap();
        assert_eq!(load("empty.toml").terms, []);
        assert!(load("full.toml").terms.len() > 1);
        let casing = load("casing.toml");
        assert!(casing.terms.iter().any(|t| t.ignore_case));
        assert!(casing.terms.iter().any(|t| t.case_sensitive));
        assert_eq!(load("patterns.toml").patterns.len(), 2);
        // The schema and the reader both accept an empty description.
        assert_eq!(
            load("pattern-empty-description.toml").patterns[0]
                .description
                .as_deref(),
            Some("")
        );
    }

    /// Each invalid blocklist file and the fault its refusal names. `invalid/cases.toml`
    /// gives a JSON pointer per file; the loader reports the entry number and the kind of
    /// problem, so the table pins those.
    const BLOCKLIST_REASONS: [(&str, Fault<'static>); 13] = [
        ("no-version.toml", Fault::NoVersion),
        (
            "wrong-table.toml",
            Fault::MissingArray(ParseProblem::MissingEntriesArray),
        ),
        ("unknown-key.toml", Fault::UnknownKey("entries[1].severity")),
        ("no-word.toml", Fault::Entry(1, EntryProblem::MissingWord)),
        (
            "whitespace-word.toml",
            Fault::Entry(1, EntryProblem::MissingWord),
        ),
        ("no-pos.toml", Fault::Entry(1, EntryProblem::UnknownPos)),
        ("bad-pos.toml", Fault::Entry(1, EntryProblem::UnknownPos)),
        (
            "pos-capitalised.toml",
            Fault::Entry(1, EntryProblem::UnknownPos),
        ),
        (
            "pos-leading-space.toml",
            Fault::Entry(1, EntryProblem::UnknownPos),
        ),
        (
            "pos-lowercase-adp.toml",
            Fault::Entry(1, EntryProblem::UnknownPos),
        ),
        (
            "pos-trailing-newline.toml",
            Fault::Entry(1, EntryProblem::UnknownPos),
        ),
        (
            "no-reason.toml",
            Fault::Entry(1, EntryProblem::MissingReason),
        ),
        (
            "blank-reason.toml",
            Fault::Entry(1, EntryProblem::MissingReason),
        ),
    ];

    /// Conformance: V1
    #[test]
    fn valid_blocklist_files_load() {
        for path in files("blocklist", "valid") {
            let list = Blocklist::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(!list.is_empty(), "{} loaded no entries", path.display());
        }
    }

    /// Conformance: V1
    #[test]
    fn invalid_blocklist_files_are_rejected_for_their_reason() {
        let found = files("blocklist", "invalid");
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        let mut expected: Vec<_> = BLOCKLIST_REASONS
            .iter()
            .map(|(n, _)| (*n).to_owned())
            .collect();
        expected.sort();
        assert_eq!(names, expected, "corpus files and reason table differ");
        for (name, reason) in BLOCKLIST_REASONS {
            let path = Path::new(ROOT).join("blocklist/invalid").join(name);
            let error: TermsError = Blocklist::load(&path).expect_err(name);
            assert_eq!(fault(&error), Some(reason), "{name}: {error:?}");
        }
    }

    #[test]
    fn blocklist_cases_file_lists_exactly_the_invalid_files() {
        let text =
            std::fs::read_to_string(Path::new(ROOT).join("blocklist/invalid/cases.toml")).unwrap();
        let cases: toml::Table = text.parse().unwrap();
        let mut listed: Vec<_> = cases.keys().cloned().collect();
        listed.sort();
        let mut expected: Vec<_> = BLOCKLIST_REASONS
            .iter()
            .map(|(n, _)| (*n).to_owned())
            .collect();
        expected.sort();
        assert_eq!(listed, expected);
    }
}
