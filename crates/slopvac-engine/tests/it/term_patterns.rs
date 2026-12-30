//! The `patterns` of the terms files: a match exempts its span from the lexical rules, as an
//! occurrence of a term does, a pattern the engine cannot compile is refused at load, and the
//! searches of one document share one work budget.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{engine, matched, rule};
use rstest::rstest;
use serde_json::json;
use slopvac_engine::{
    CompiledTermPatterns, Engine, EngineError, Input, TermPatternPlace, TermPatternRefusal,
    check_term_pattern, last_term_pattern_work, term_pattern_work_budget,
};
use slopvac_terms::{EntryProblem, TermPattern};

fn pattern(source: &str) -> TermPattern {
    TermPattern {
        pattern: source.to_owned(),
        description: None,
    }
}

/// A lexical rule that flags `ACME` and `now`, with `patterns` as the terms patterns.
fn with_patterns(patterns: &[&str]) -> Engine {
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": r"\bACME\b|\bnow\b", "match_all_caps": true}),
        &json!({}),
    );
    let patterns: Vec<TermPattern> = patterns.iter().map(|p| pattern(p)).collect();
    engine(&[flags])
        .with_term_patterns(TERMS, &patterns)
        .unwrap()
}

/// The file the patterns of [`with_patterns`] come from.
const TERMS: &str = "terms.toml";

/// The place of pattern `entry` of [`TERMS`].
fn place(entry: usize) -> TermPatternPlace {
    TermPatternPlace {
        file: TERMS.to_owned(),
        entry,
    }
}

fn found(engine: &Engine, text: &str) -> Vec<String> {
    let doc = engine.lint(&Input::markdown("a.md", text)).unwrap();
    matched(&doc).into_iter().map(str::to_owned).collect()
}

#[test]
fn a_pattern_match_exempts_a_finding_inside_it_and_not_one_beside_it() {
    let text = "Ünïcode **text** cites ACME-STD-12 now, and ACME alone.\n";
    assert_eq!(found(&with_patterns(&[]), text), ["ACME", "now", "ACME"]);
    assert_eq!(
        found(&with_patterns(&[r"\bACME-STD-\d+\b"]), text),
        ["now", "ACME"]
    );
}

#[test]
fn a_match_that_consumes_no_text_exempts_nothing() {
    // `\K` ends the match where it starts, so the pattern passes the load check but its
    // matches are empty.
    let text = "It cites ACME-STD-12.\n";
    assert_eq!(found(&with_patterns(&[r"ACME-STD-\d+\K"]), text), ["ACME"]);
}

#[rstest]
#[case::too_long(&"a".repeat(8193), EntryProblem::PatternTooLong)]
#[case::invalid("ACME-(", EntryProblem::PatternInvalid)]
#[case::optional(r"(?:ACME-\d+)?", EntryProblem::PatternEmptyMatch)]
#[case::lookahead_only(r"(?=ACME)", EntryProblem::PatternEmptyMatch)]
#[case::empty_alternative(r"ACME-\d+|", EntryProblem::PatternEmptyMatch)]
#[case::recursion(r"\((?:[^()]|(?R))+\)", EntryProblem::PatternCallsGroup)]
#[case::subroutine(r"(ACME)-\d+ (?1)", EntryProblem::PatternCallsGroup)]
#[case::named_subroutine(
    r"(?(DEFINE)(?<A>a(?&B)(?&A)?)(?<B>b?))(?&A)",
    EntryProblem::PatternCallsGroup
)]
#[case::oniguruma_subroutine(r"(?<id>ACME)-\g<id>", EntryProblem::PatternCallsGroup)]
#[case::script_run(r"\b(*sr:\w+)\b", EntryProblem::PatternScriptRun)]
#[case::script_run_long(r"ACME-(*script_run:\d+)", EntryProblem::PatternScriptRun)]
#[case::atomic_script_run(r"(*asr:\w+)", EntryProblem::PatternScriptRun)]
#[case::atomic_script_run_long(r"(*atomic_script_run:\w+)", EntryProblem::PatternScriptRun)]
#[case::script_run_that_matches_empty(r"(*sr:\w*)", EntryProblem::PatternScriptRun)]
#[case::grapheme_cluster(r"\bACME\X", EntryProblem::PatternGraphemeCluster)]
#[case::counted_grapheme_cluster(r"\X{2}", EntryProblem::PatternGraphemeCluster)]
#[case::quoted_grapheme_cluster(r"ACME\Q\X\E", EntryProblem::PatternGraphemeCluster)]
#[case::grapheme_cluster_that_matches_empty(r"\X*", EntryProblem::PatternGraphemeCluster)]
fn a_pattern_the_engine_cannot_compile_that_matches_empty_or_holds_a_refused_construct_is_refused(
    #[case] source: &str,
    #[case] problem: EntryProblem,
) {
    assert_eq!(check_term_pattern(source).err(), Some(problem));
}

#[test]
fn an_engine_refuses_a_refused_pattern_by_its_place() {
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": "x"}),
        &json!({}),
    );
    let refused =
        engine(&[flags]).with_term_patterns(TERMS, &[pattern(r"\bOK-\d+\b"), pattern("(")]);
    assert!(matches!(refused, Err(EngineError::Terms(_))));
}

/// The source range and text of each finding.
fn ranges(engine: &Engine, text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let doc = engine.lint(&Input::markdown("a.md", text)).unwrap();
    doc.findings
        .iter()
        .filter_map(slopvac_model::Finding::extent)
        .map(|e| {
            let range = e.span.start()..e.span.end();
            (range.clone(), text[range].to_owned())
        })
        .collect()
}

#[test]
fn a_pattern_match_after_multibyte_text_and_crlf_exempts_exactly_its_span() {
    let text = "Ünïcode café text\r\ncites ACME-STD-12 now,\r\nand ACME-STD-7 or ACME é now.\r\n";
    let at = |needle: &str, from: usize| {
        let start = from + text[from..].find(needle).unwrap();
        start..start + needle.len()
    };
    let second_line = text.find("cites").unwrap();
    let third_line = text.find("and ").unwrap();
    let engine = with_patterns(&[r"\bACME-STD-\d+\b"]);
    assert_eq!(
        ranges(&engine, text),
        [
            (at("now", second_line), "now".to_owned()),
            (
                at("ACME é", third_line).start..at("ACME é", third_line).start + 4,
                "ACME".to_owned()
            ),
            (at("now", third_line), "now".to_owned()),
        ]
    );
}

/// A document's pattern matches share one budget: four fit a budget of four, and a fifth, from
/// a second pattern, stops the lint with the budget error before it is kept.
#[rstest]
#[case::at_the_budget("ACME x a a b b.\n", None)]
#[case::one_past_it_across_two_patterns("ACME x a a b b b.\n", Some(4))]
#[case::one_past_it_across_two_blocks("ACME a a.\n\nACME b b b.\n", Some(4))]
fn the_pattern_matches_of_a_document_share_one_budget(
    #[case] text: &str,
    #[case] refused: Option<usize>,
) {
    let engine = with_patterns(&[r"\ba\b", r"\bb\b"]).with_term_pattern_span_budget(4);
    let result = engine.lint(&Input::markdown("a.md", text));
    match refused {
        None => assert_eq!(
            matched(&result.unwrap()),
            ["ACME"],
            "four matches fit the budget, and the run completes"
        ),
        Some(limit) => {
            let err = result.unwrap_err();
            assert_eq!(err, EngineError::TermPatternBudget { limit });
            assert_eq!(err.budget(), Some(("term-pattern-spans", limit)));
        }
    }
}

/// The prose and document scopes read the same block text, so its pattern matches count once
/// for both: four fit a budget of four, and a budget of three stops the document. A `raw` rule
/// reads the source, whose matches count against a budget of their own.
#[rstest]
#[case::prose_and_document("document", 4, None)]
#[case::prose_and_document_past_it("document", 3, Some(3))]
#[case::prose_and_raw("raw", 4, None)]
#[case::prose_and_raw_past_it("raw", 3, Some(3))]
fn two_scopes_charge_each_text_of_a_document_once(
    #[case] scope: &str,
    #[case] budget: usize,
    #[case] refused: Option<usize>,
) {
    let prose = rule(
        "prose",
        &json!({"kind": "pattern", "pattern": r"\bACME\b", "match_all_caps": true}),
        &json!({}),
    );
    let other = rule(
        "other",
        &json!({"kind": "pattern", "pattern": r"\bACME\b", "match_all_caps": true}),
        &json!({ "scope": scope }),
    );
    let patterns = [pattern(r"\ba\b"), pattern(r"\bb\b")];
    let engine = engine(&[prose, other])
        .with_term_patterns(TERMS, &patterns)
        .unwrap()
        .with_term_pattern_span_budget(budget);
    let result = engine.lint(&Input::markdown("a.md", "ACME a a b b.\n"));
    match refused {
        None => assert_eq!(matched(&result.unwrap()), ["ACME", "ACME"]),
        Some(limit) => assert_eq!(
            result.unwrap_err(),
            EngineError::TermPatternBudget { limit }
        ),
    }
}

/// Every search of a document spends one work meter, the searches that find nothing included.
/// Two patterns that match nothing search the block of `ACME is here.`: the meter holds both
/// searches at the units they spend, and one unit less stops the document at the second
/// pattern. A `document` rule reads the block's matches again and spends nothing; a `raw`
/// rule's searches of the source spend the same meter.
#[rstest]
#[case::prose(None)]
#[case::document_reads_the_block_matches_again(Some("document"))]
#[case::raw_searches_the_source_too(Some("raw"))]
fn the_pattern_searches_of_a_document_share_one_work_budget(#[case] second: Option<&str>) {
    let flags = |id: &str, scope: &str| {
        rule(
            id,
            &json!({"kind": "pattern", "pattern": r"\bACME\b", "match_all_caps": true}),
            &json!({ "scope": scope }),
        )
    };
    let mut rules = vec![flags("prose", "prose")];
    rules.extend(second.map(|scope| flags("other", scope)));
    let patterns = [pattern(r"\bNONE-\d+\b"), pattern(r"\bNEVER-\d+\b")];
    let base = engine(&rules).with_term_patterns(TERMS, &patterns).unwrap();
    let text = "ACME is here.\n";
    let one = engine(&[flags("prose", "prose")])
        .with_term_patterns(TERMS, &patterns)
        .unwrap();
    one.lint(&Input::markdown("a.md", text)).unwrap();
    let prose_only = last_term_pattern_work();
    let doc = base.lint(&Input::markdown("a.md", text)).unwrap();
    assert_eq!(matched(&doc).len(), rules.len());
    let spent = last_term_pattern_work();
    match second {
        Some("raw") => assert!(spent > prose_only, "{spent} {prose_only}"),
        _ => assert_eq!(spent, prose_only),
    }
    let limit = spent - 1;
    let err = base
        .with_term_pattern_work_budget(limit)
        .lint(&Input::markdown("a.md", text))
        .unwrap_err();
    let EngineError::TermPatternWorkBudget {
        place: at,
        limit: got,
    } = &err
    else {
        panic!("{err:?}");
    };
    assert_eq!(*got, limit);
    assert_eq!(at.file, TERMS);
    assert_eq!(
        err.budget(),
        Some(("term-pattern-work", usize::try_from(limit).unwrap()))
    );
}

/// A document of `ACME `, which the lexical rule flags, then `body`.
fn flagged(body: &str) -> String {
    format!("ACME {body}\n")
}

/// The shapes whose work grows faster than the document stop it at the work budget of its size
/// and their count, naming the pattern and its terms file: a scan retried at every start with
/// the start-of-match skips off, a nested repeat and a backreference. The outcome is asserted,
/// never a time.
#[rstest]
#[case::retried_scan(r"(*NO_JIT)(*NO_START_OPT)[a-z]*[!?]", "a".repeat(65_536))]
#[case::nested_repeat(r"(a+)+$", format!("{}!", "a".repeat(30)))]
#[case::backreference(r"(?i)(a+)\1[!?]", "a".repeat(4_000))]
fn heavy_a_catastrophic_pattern_stops_the_document_at_the_work_budget(
    #[case] source: &str,
    #[case] body: String,
) {
    let engine = with_patterns(&[r"\bOK-\d+\b", source]);
    let text = flagged(&body);
    let err = engine.lint(&Input::markdown("a.md", &text)).unwrap_err();
    assert_eq!(
        err,
        EngineError::TermPatternWorkBudget {
            place: place(2),
            limit: term_pattern_work_budget(text.len(), 2),
        },
        "{source}"
    );
    let message = err.to_string();
    assert!(
        message.contains("terms pattern 2 of terms.toml"),
        "{message}"
    );
    assert!(!message.contains(source), "{message}");
}

/// A terms pattern that fails at a match limit, here one it sets itself, leaves the document
/// unchecked and is named by its place and terms file, not as a failure of the rule.
#[test]
fn a_pattern_at_its_match_limit_is_named_by_its_place_and_file() {
    let engine = with_patterns(&[
        r"\bOK-\d+\b",
        r"(*NO_JIT)(*LIMIT_MATCH=1)\bACME-(?:\d|x)+\b",
    ]);
    let err = engine
        .lint(&Input::markdown("a.md", "ACME cites ACME-12.\n"))
        .unwrap_err();
    let EngineError::TermPatternMatch { place: at, source } = &err else {
        panic!("{err:?}");
    };
    assert_eq!(*at, place(2));
    assert!(
        source.reason().contains("match limit"),
        "{}",
        source.reason()
    );
    let message = err.to_string();
    assert!(
        message.contains("terms pattern 2 of terms.toml"),
        "{message}"
    );
    assert!(!message.contains("cat.flags"), "{message}");
}

fn terms_file(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("terms.toml");
    std::fs::write(&path, body).unwrap();
    path
}

#[test]
fn term_files_carry_their_patterns_into_the_engine() {
    let dir = common::private_dir("term-patterns");
    let path = terms_file(
        dir.path(),
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '\\bACME-STD-\\d+\\b'\n",
    );
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": r"\bACME\b|\bnow\b", "match_all_caps": true}),
        &json!({}),
    );
    let engine = engine(&[flags]).with_term_files(&[&path]).unwrap();
    assert_eq!(found(&engine, "It cites ACME-STD-12 now.\n"), ["now"]);
    assert_eq!(engine.slow_term_patterns(), []);
}

#[test]
fn term_files_refuse_a_pattern_the_engine_cannot_compile() {
    let dir = common::private_dir("term-patterns");
    let path = terms_file(
        dir.path(),
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '('\n",
    );
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": "x"}),
        &json!({}),
    );
    let Err(EngineError::Terms(message)) = engine(&[flags]).with_term_files(&[&path]) else {
        panic!("a pattern that does not compile must refuse the terms files");
    };
    let expected = slopvac_terms::TermsError::pattern(
        &path.display().to_string(),
        1,
        EntryProblem::PatternInvalid,
    );
    assert_eq!(
        message,
        expected.to_string(),
        "the refusal names the file and the entry"
    );
}

/// A terms file of one pattern for each of `sources`, in `dir`, in that order.
fn one_pattern_files(dir: &std::path::Path, sources: &[&str]) -> Vec<std::path::PathBuf> {
    sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let path = dir.join(format!("terms-{i}.toml"));
            let body =
                format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{source}'\n");
            std::fs::write(&path, body).unwrap();
            path
        })
        .collect()
}

/// The compiled patterns of every terms file share one byte budget. Two files of one pattern
/// each load when the budget holds both compiled patterns exactly; one byte less refuses the
/// second pattern before the engine keeps it, though neither pattern matches anything.
#[rstest]
#[case::exactly_at_the_budget(0, None)]
#[case::one_byte_short(1, Some(2))]
fn the_patterns_of_every_terms_file_share_one_byte_budget(
    #[case] short: usize,
    #[case] refused: Option<usize>,
) {
    let dir = common::private_dir("term-patterns");
    let sources = [r"\bACME-STD-\d+\b", r"\bACME-RFC-\d+\b"];
    let paths = one_pattern_files(dir.path(), &sources);
    let compiled: usize = sources
        .iter()
        .map(|s| check_term_pattern(s).unwrap().compiled_size())
        .sum();
    let limit = compiled - short;
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": "x"}),
        &json!({}),
    );
    let loaded = engine(&[flags])
        .with_term_pattern_byte_budget(limit)
        .with_term_files(&paths);
    match refused {
        None => assert!(loaded.is_ok(), "both compiled patterns fit the budget"),
        Some(pattern) => {
            let Err(err) = loaded else {
                panic!("a pattern past the byte budget must refuse the terms files");
            };
            assert_eq!(err, EngineError::TermPatternBytes { limit, pattern });
        }
    }
}

/// A pattern is refused before it compiles only when the budget has no byte left, which no
/// compiled pattern fits. With the budget spent on the first file, the second file's pattern is
/// refused for the budget, not compiled and refused for its syntax.
#[test]
fn a_pattern_past_the_byte_budget_is_refused_before_it_compiles() {
    let dir = common::private_dir("term-patterns");
    let first = r"\bACME-STD-\d+\b";
    let paths = one_pattern_files(dir.path(), &[first, "("]);
    let limit = check_term_pattern(first).unwrap().compiled_size();
    let flags = rule(
        "flags",
        &json!({"kind": "pattern", "pattern": "x"}),
        &json!({}),
    );
    let loaded = engine(&[flags])
        .with_term_pattern_byte_budget(limit)
        .with_term_files(&paths);
    let Err(err) = loaded else {
        panic!("a pattern past the byte budget must refuse the terms files");
    };
    assert_eq!(err, EngineError::TermPatternBytes { limit, pattern: 2 });
}

/// The budget counts compiled bytes, not source bytes. A pattern whose comment makes its source
/// longer than the budget is kept when its compiled size fits.
#[test]
fn a_pattern_whose_compiled_size_fits_is_kept_however_long_its_source() {
    let source = format!(r"\bACME-STD-\d+(?#{})\b", "x".repeat(4000));
    let limit = check_term_pattern(&source).unwrap().compiled_size();
    assert!(limit < source.len(), "the comment compiles to nothing");
    let mut set = CompiledTermPatterns::with_byte_budget(limit);
    assert_eq!(set.add_file(TERMS, &[pattern(&source)]), Ok(()));
    assert_eq!(set.len(), 1);
}

/// `count` distinct patterns that match nothing in prose.
fn unmatched(count: usize) -> Vec<TermPattern> {
    (0..count)
        .map(|i| pattern(&format!(r"\bNONE-{i}-\d+\b")))
        .collect()
}

/// The patterns of every terms file of an engine share one cap of 256. Four full files fit it;
/// one more pattern is refused by its place, before it compiles.
#[test]
fn the_patterns_of_every_terms_file_share_one_count_cap() {
    let files: Vec<Vec<TermPattern>> = unmatched(257).chunks(64).map(<[_]>::to_vec).collect();
    let mut set = CompiledTermPatterns::default();
    for file in &files[..4] {
        assert_eq!(set.add_file(TERMS, file), Ok(()));
    }
    assert_eq!(set.len(), 256);
    let before = slopvac_engine::term_pattern_compiles();
    assert_eq!(
        set.add_file(TERMS, &files[4]),
        Err(TermPatternRefusal::Count {
            limit: 256,
            pattern: 257
        })
    );
    assert_eq!(slopvac_engine::term_pattern_compiles(), before);
}

/// The largest document of the evals corpus.
const LARGEST_CORPUS_DOCUMENT: &str = include_str!(
    "../../../../evals/corpus/readmes/readmes.astral-sh-ruff.readme-md-1.2e9d64.corpus"
);

/// An engine whose `prose` and `raw` rules match in most blocks and lines, so each terms
/// pattern searches the block text and the source of nearly the whole document.
fn searching_everything() -> Engine {
    let flags = |id: &str, scope: &str| {
        rule(
            id,
            &json!({"kind": "pattern", "pattern": r"\b(?:the|a|to|and|is)\b"}),
            &json!({ "scope": scope }),
        )
    };
    engine(&[flags("prose", "prose"), flags("raw", "raw")])
}

/// The default work budget holds the largest accepted set of patterns, 256 that match
/// nothing, on the largest document of the evals corpus.
#[test]
fn heavy_the_largest_corpus_document_with_the_cap_of_patterns_completes() {
    let engine = searching_everything()
        .with_term_patterns(TERMS, &unmatched(256))
        .unwrap();
    let doc = engine
        .lint(&Input::markdown("README.md", LARGEST_CORPUS_DOCUMENT))
        .unwrap();
    assert!(doc.findings.len() > 100, "{}", doc.findings.len());
    let budget = term_pattern_work_budget(LARGEST_CORPUS_DOCUMENT.len(), 256);
    let spent = last_term_pattern_work();
    assert!(spent * 4 < budget, "{spent} of {budget} units");
}

/// The realistic set of the work-bound spike, 25 lookbehind and word-boundary patterns of the
/// 2.x rules, searches the largest corpus document well inside its work budget, under half of
/// it, with a `prose` and a `raw` rule that send every pattern over the block text and the
/// source. The test prints the units spent and the budget.
#[test]
fn heavy_the_realistic_pattern_set_stays_well_inside_the_work_budget() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/term-patterns/realistic.toml");
    let engine = searching_everything().with_term_files(&[&path]).unwrap();
    let doc = engine
        .lint(&Input::markdown("README.md", LARGEST_CORPUS_DOCUMENT))
        .unwrap();
    assert!(doc.findings.len() > 100, "{}", doc.findings.len());
    let budget = term_pattern_work_budget(LARGEST_CORPUS_DOCUMENT.len(), 25);
    let spent = last_term_pattern_work();
    println!(
        "realistic set: {spent} of {budget} units on {} bytes",
        LARGEST_CORPUS_DOCUMENT.len()
    );
    assert!(spent * 2 < budget, "{spent} of {budget} units");
}
