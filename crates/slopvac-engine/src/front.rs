//! How the engine reads a document's front matter block.
//!
//! A block that does not parse declares nothing, and the body is linted without it. A block on
//! which the parser itself failed (a contained panic in a third-party parser) is different: the
//! engine cannot tell what the block declares, so the run is incomplete, as for a body that
//! panicked the Markdown parser.

use frontmatter_spans::{Block, FrontMatter, ParseError as FrontError};
use slopvac_parse::ParseError;

use crate::EngineError;

#[cfg(test)]
thread_local! {
    static FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make every front-matter parse on this thread fail as a contained parser failure, until the
/// returned guard drops. Compiled for tests only.
#[cfg(test)]
pub(crate) fn inject_parser_failure() -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            FAIL.with(|f| f.set(false));
        }
    }
    FAIL.with(|f| f.set(true));
    Reset
}

/// Parse `block`, a block found in `source`.
pub(crate) fn parse(source: &str, block: Block) -> Result<FrontMatter<'_>, FrontError> {
    #[cfg(test)]
    if FAIL.with(std::cell::Cell::get) {
        return Err(FrontError::parser_failure(block.format));
    }
    FrontMatter::parse_block(source, block)
}

/// Refuse a block whose parser failed. Malformed front matter passes: the lint reads it as no
/// front matter.
///
/// # Errors
/// [`EngineError::Parse`] with [`ParseError::Parser`] when the parser failed on the block.
pub(crate) fn check(source: &str, block: &Block) -> Result<(), EngineError> {
    match parse(source, block.clone()) {
        Err(e) if e.is_parser_failure() => Err(ParseError::Parser.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use std::path::{Path, PathBuf};

    use serde_json::json;
    use slopvac_model::{GenreRef, GenreResult, GenreSource, NonEmptyString, PackId};
    use slopvac_rules::{CompileOptions, RuleSet};

    use super::*;
    use crate::{Engine, FileFix, Input, Kind, Settings, fix_file};

    const DOC: &str = "---\ntitle: x\n---\nUse delta here.\n";
    const MALFORMED: &str = "+++\nkey = \n+++\nUse delta here.\n";

    fn engine() -> Engine {
        let rule = json!({
            "id": "swap", "name": "n", "message": "Found {match}.", "severity": "warning",
            "match": {"kind": "substitution", "substitutions": {"delta": "d"}},
            "citation": {"source": "s"}
        });
        let category = json!({
            "schema_version": 3, "id": "cat", "title": "t", "description": "d",
            "rules": [rule]
        });
        let set = RuleSet::from_sources(
            &PackId::new("core").unwrap(),
            vec![(PathBuf::from("cat.json"), category.to_string())],
            &CompileOptions::default(),
        )
        .unwrap();
        let settings = Settings::new(
            NonEmptyString::new("normal").unwrap(),
            GenreResult {
                id: GenreRef::new("reference").unwrap(),
                source: GenreSource::Default,
                reasons: Vec::new(),
            },
        );
        Engine::new(vec![set], settings).unwrap()
    }

    fn fix(root: &Path) -> Result<FileFix, crate::FixError> {
        fix_file(
            &engine(),
            root,
            Path::new("doc.md"),
            Kind::Markdown,
            false,
            None,
        )
    }

    #[test]
    fn a_parser_failure_makes_the_lint_incomplete() {
        let _fail = inject_parser_failure();
        let error = engine().lint(&Input::markdown("doc.md", DOC)).unwrap_err();
        assert_eq!(error, EngineError::Parse(ParseError::Parser));
    }

    #[test]
    fn a_parser_failure_makes_the_preparse_incomplete() {
        let _fail = inject_parser_failure();
        let error = engine()
            .preparse(&Input::markdown("doc.md", DOC))
            .unwrap_err();
        assert_eq!(error, EngineError::Parse(ParseError::Parser));
    }

    #[test]
    fn a_parser_failure_leaves_the_file_unwritten() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("doc.md");
        std::fs::write(&path, DOC).unwrap();
        {
            let _fail = inject_parser_failure();
            assert!(fix(root.path()).is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DOC);
        // Without the failure the same file is fixed, so the test above pins the refusal.
        assert!(matches!(fix(root.path()).unwrap(), FileFix::Done(r) if r.written));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            DOC.replace("delta", "d")
        );
    }

    #[test]
    fn malformed_front_matter_still_lints_the_body() {
        let document = engine()
            .lint(&Input::markdown("doc.md", MALFORMED))
            .unwrap();
        assert_eq!(document.findings.len(), 1);
    }

    #[test]
    fn malformed_front_matter_is_still_fixed() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("doc.md");
        std::fs::write(&path, MALFORMED).unwrap();
        assert!(matches!(fix(root.path()).unwrap(), FileFix::Done(r) if r.written));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            MALFORMED.replace("delta", "d")
        );
    }
}
