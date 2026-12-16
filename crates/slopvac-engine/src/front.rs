//! How the engine reads a document's front matter block.
//!
//! A block that does not parse declares nothing, and the body is linted without it. A block on
//! which the parser itself failed (a contained panic in a third-party parser) is different: the
//! engine cannot tell what the block declares, so the run is incomplete, as for a body that
//! panicked the Markdown parser.

use frontmatter_spans::{Block, FrontMatter, Node, ParseError as FrontError};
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
fn parse(source: &str, block: Block) -> Result<FrontMatter<'_>, FrontError> {
    #[cfg(test)]
    if FAIL.with(std::cell::Cell::get) {
        return Err(FrontError::parser_failure(block.format));
    }
    FrontMatter::parse_block(source, block)
}

/// Parse `block` once, for the run to keep. Malformed front matter declares nothing, so it is
/// `None` and the body is linted without it.
///
/// # Errors
/// [`EngineError::Parse`] with [`ParseError::Parser`] when the parser itself failed on the
/// block.
pub(crate) fn read(source: &str, block: &Block) -> Result<Option<Node>, EngineError> {
    match parse(source, block.clone()) {
        Ok(front) => Ok(Some(front.root)),
        Err(e) if e.is_parser_failure() => Err(ParseError::Parser.into()),
        Err(_) => Ok(None),
    }
}

/// The parsed tree `root` of `block` as a [`FrontMatter`] over `source`, with no new parse.
pub(crate) fn tree<'a>(source: &'a str, block: &Block, root: &Node) -> FrontMatter<'a> {
    FrontMatter {
        block: block.clone(),
        raw: &source[block.content.clone()],
        root: root.clone(),
    }
}

/// Refuse a block that the config reader recognises and [`detect`](frontmatter_spans::detect)
/// does not, when its parser fails.
///
/// `slopvac_config::frontmatter::extract` accepts a fence with trailing Unicode whitespace
/// (a 2.x rule that tests pin), `detect` only spaces and tabs. The config reader parses such a
/// block and reports a parser failure on it, so the run must be incomplete for it too. The
/// body is still linted from `detected`: only the failure is shared, not the block.
///
/// # Errors
/// As [`read`].
pub(crate) fn check_recognised(source: &str, detected: Option<&Block>) -> Result<(), EngineError> {
    match slopvac_config::frontmatter::extract(source) {
        Some(block) if detected != Some(&block) => read(source, &block).map(drop),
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

    /// A fence with trailing Unicode whitespace: the config reader takes the block, `detect`
    /// does not.
    fn unicode_fenced(blank: char) -> String {
        format!("---{blank}\ntitle: x\n---{blank}\nUse delta here.\n")
    }

    #[test]
    fn a_parser_failure_on_a_block_only_the_config_reader_recognises_is_incomplete() {
        for blank in ['\u{a0}', '\u{3000}'] {
            let doc = unicode_fenced(blank);
            assert!(frontmatter_spans::detect(&doc).is_none());
            assert!(slopvac_config::frontmatter::extract(&doc).is_some());
            let _fail = inject_parser_failure();
            let error = engine().lint(&Input::markdown("doc.md", &doc)).unwrap_err();
            assert_eq!(error, EngineError::Parse(ParseError::Parser));
        }
    }

    #[test]
    fn a_parser_failure_on_such_a_block_leaves_the_file_unwritten() {
        let doc = unicode_fenced('\u{a0}');
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("doc.md");
        std::fs::write(&path, &doc).unwrap();
        {
            let _fail = inject_parser_failure();
            assert!(fix(root.path()).is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), doc);
        // Without the failure the file is fixed, so the refusal above is the failure's.
        assert!(matches!(fix(root.path()).unwrap(), FileFix::Done(r) if r.written));
    }

    /// Every kind but HTML: the config reader reads front matter from each, the engine only
    /// from Markdown and MDX.
    fn gated_kinds() -> [(Kind, &'static str); 4] {
        [
            (Kind::Mdx, "doc.mdx"),
            (Kind::Rst, "doc.rst"),
            (
                Kind::Diagram(slopvac_diagrams::Format::Mermaid),
                "doc.mmd",
            ),
            (Kind::Comments(slopvac_comments::Language::Python), "doc.py"),
        ]
    }

    #[test]
    fn a_parser_failure_in_any_kind_the_config_reader_reads_is_incomplete() {
        for (kind, name) in gated_kinds() {
            let _fail = inject_parser_failure();
            let input = Input::new(name, DOC).with_kind(kind);
            let error = engine().lint(&input).unwrap_err();
            assert_eq!(error, EngineError::Parse(ParseError::Parser), "{name}");
        }
    }

    #[test]
    fn a_parser_failure_in_any_kind_the_config_reader_reads_leaves_the_file_unwritten() {
        for (kind, name) in gated_kinds() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join(name);
            std::fs::write(&path, DOC).unwrap();
            let _fail = inject_parser_failure();
            let result = fix_file(&engine(), root.path(), Path::new(name), kind, false, None);
            assert!(result.is_err(), "{name}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), DOC, "{name}");
        }
    }

    #[test]
    fn html_front_matter_is_not_read() {
        let _fail = inject_parser_failure();
        let input = Input::new("doc.html", DOC).with_kind(Kind::Html);
        assert!(engine().lint(&input).is_ok());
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
