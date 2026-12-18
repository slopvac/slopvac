//! Code-comment mode: rules read the prose of comments and findings point at source bytes.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]
#![allow(
    clippy::assert_is_empty,
    reason = "each test lints one document, so a failed `is_empty` check already points at it"
)]

mod common;

use common::{category, engine, id, rule, ruleset, settings, tokens};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::{
    DiagramChecker, DiagramHit, DiagramInput, DiagramRule, Engine, Input, SkipReason, fix_document,
};
use slopvac_model::{Document, Edit, Extent, Fix, NoticeLevel, Span};

/// A directive that allows the `dull` rule. `@` stands for it in the sources below.
const ALLOW: &str = "<!-- slopvac-allow: rule=core:cat.dull reason=dead-metaphor -->";

fn dull() -> Engine {
    engine(&[tokens(
        "dull",
        "leverage",
        &json!({"exceptions": [{"name": "dead-metaphor"}]}),
    )])
}

fn lint_with(engine: &Engine, language: Language, source: &str) -> Document {
    engine
        .lint(&Input::comments("f", &source.replace('@', ALLOW), language))
        .unwrap()
}

fn lint(language: Language, source: &str) -> Document {
    lint_with(&dull(), language, source)
}

/// The source text each finding's span covers.
fn covered<'a>(doc: &Document, source: &'a str) -> Vec<&'a str> {
    doc.findings
        .iter()
        .map(|f| {
            let span = f.extent().unwrap().span;
            &source[span.start()..span.end()]
        })
        .collect()
}

/// The line of each finding.
fn lines(doc: &Document) -> Vec<usize> {
    doc.findings.iter().map(|f| f.start().line()).collect()
}

#[rstest]
#[case::lf("# a\n# leverage it\n")]
#[case::crlf("# a\r\n# leverage it\r\n")]
#[case::cr("# a\r# leverage it\r")]
#[case::bom("\u{feff}# a\n# leverage it\n")]
fn a_finding_covers_its_exact_source_bytes_and_line(#[case] source: &str) {
    let doc = lint(Language::Shell, source);
    assert_eq!(covered(&doc, source), ["leverage"]);
    assert_eq!(lines(&doc), [2]);
}

#[test]
fn the_comment_marker_is_never_matched() {
    let source = "// we\n// leverage\n// it\n";
    let marker = engine(&[tokens("slashes", "//", &json!({}))]);
    let doc = marker
        .lint(&Input::comments("f", source, Language::Rust))
        .unwrap();
    assert!(doc.findings.is_empty());
}

#[rstest]
#[case::string("x = \"leverage\"\n", Language::Python)]
#[case::code("leverage()\n", Language::JavaScript)]
#[case::string_with_marker("x = \"// leverage\"\n", Language::Rust)]
fn code_and_strings_are_not_read(#[case] source: &str, #[case] language: Language) {
    assert!(lint(language, source).findings.is_empty());
}

#[test]
fn a_trailing_comment_is_read_where_it_stands() {
    let source = "x = 1  # leverage\n";
    let doc = lint(Language::Python, source);
    assert_eq!(covered(&doc, source), ["leverage"]);
    assert_eq!(doc.findings[0].start().column(), 10);
}

/// Where a directive reaches, from the 2.x rule: it covers the comment block that starts on
/// its line, else the next block that holds comment text. A line with only directives, a
/// blank comment line and a line of code are not comment text.
#[rstest]
#[case::covers_the_next_block("# @\n# leverage\n\n# leverage\n", &[4])]
#[case::covers_the_block_it_starts("# @ leverage\n# leverage\n\n# leverage\n", &[4])]
#[case::a_line_of_directives_ends_a_block("# leverage\n# @\n# leverage\n", &[1])]
#[case::reaches_past_code("# @\nx = 1\n# leverage\n", &[])]
#[case::reaches_past_a_blank_line("# @\n\n# leverage\n", &[])]
#[case::covers_nothing_when_no_comment_follows("# leverage\n\n# @\n", &[1])]
fn a_directive_covers_a_comment_block(#[case] source: &str, #[case] lines_found: &[usize]) {
    let doc = lint(Language::Shell, source);
    assert_eq!(lines(&doc), lines_found);
}

/// An example of a directive is not a directive: text indented as a Markdown code block, or
/// inside a fence, is quoted. Two columns of the comment text count, as in 2.x: the delimiter
/// takes one blank and the rest is the author's indentation.
#[rstest]
#[case::hash_indented("#     @\n# leverage\n", Language::Shell, &[2])]
#[case::slashes_indented("//     @\n// leverage\n", Language::Rust, &[2])]
#[case::block_comment_indented("/*     @\n   leverage */\n", Language::JavaScript, &[2])]
#[case::fenced("# ```\n# @\n# ```\n# leverage\n", Language::Shell, &[4])]
#[case::three_columns_is_not_code("#    @\n# leverage\n", Language::Shell, &[])]
#[case::live("# @\n# leverage\n", Language::Shell, &[])]
fn an_indented_or_fenced_directive_is_an_example(
    #[case] source: &str,
    #[case] language: Language,
    #[case] lines_found: &[usize],
) {
    assert_eq!(lines(&lint(language, source)), lines_found);
}

#[rstest]
#[case::heading(json!({"scope": "heading"}))]
#[case::sentence(json!({"scope": "sentence"}))]
#[case::body_sentence(json!({"scope": "body-sentence"}))]
#[case::paragraph(json!({"scope": "paragraph"}))]
#[case::document(json!({"scope": "document"}))]
#[case::raw(json!({"scope": "raw"}))]
fn a_comment_is_the_unit_whatever_the_scope_of_the_rule(#[case] extra: Value) {
    let source = "// leverage it\n";
    let e = engine(&[tokens("dull", "leverage", &extra)]);
    let doc = e
        .lint(&Input::comments("f", source, Language::Rust))
        .unwrap();
    assert_eq!(covered(&doc, source), ["leverage"]);
}

#[rstest]
#[case::sentence("sentence")]
#[case::paragraph("paragraph")]
fn a_match_may_cross_the_lines_of_one_comment(#[case] scope: &str) {
    let source = "// One thing.\n// This can help.\n";
    let e = engine(&[rule(
        "demonstrative",
        &json!({"kind": "pattern", "pattern": r"thing\.\s+This"}),
        &json!({"scope": scope}),
    )]);
    let doc = e
        .lint(&Input::comments("f", source, Language::Rust))
        .unwrap();
    assert_eq!(covered(&doc, source), ["thing.\n// This"]);
    assert_eq!(lines(&doc), [1]);
}

#[test]
fn comments_apart_are_separate_units() {
    let source = "// One thing.\n\n// This can help.\n";
    let e = engine(&[rule(
        "demonstrative",
        &json!({"kind": "pattern", "pattern": r"thing\.\s+This"}),
        &json!({}),
    )]);
    let doc = e
        .lint(&Input::comments("f", source, Language::Rust))
        .unwrap();
    assert!(doc.findings.is_empty());
}

fn has_context(tags: &[slopvac_model::ContextTag], name: &str) -> bool {
    tags.iter().any(|t| t.as_str() == name)
}

#[rstest]
#[case::only_code_comment(json!({"contexts": {"only": ["code-comment"]}}), 1)]
#[case::skip_code_comment(json!({"contexts": {"skip": ["code-comment"]}}), 0)]
#[case::only_other_context(json!({"contexts": {"only": ["requirement"]}}), 0)]
#[case::skip_other_context(json!({"contexts": {"skip": ["requirement"]}}), 1)]
fn the_context_gate_sees_code_comment(#[case] extra: Value, #[case] expected: usize) {
    let e = engine(&[tokens("dull", "leverage", &extra)]);
    let doc = e
        .lint(&Input::comments("f", "# leverage it\n", Language::Shell))
        .unwrap();
    assert_eq!(doc.findings.len(), expected);
}

#[test]
fn a_rule_limited_to_code_comments_stays_silent_in_prose() {
    let e = engine(&[tokens(
        "dull",
        "leverage",
        &json!({"contexts": {"only": ["code-comment"]}}),
    )]);
    let doc = e.lint(&Input::markdown("f.md", "leverage it\n")).unwrap();
    assert!(doc.findings.is_empty());
}

#[test]
fn a_finding_and_its_document_report_the_code_comment_context() {
    let doc = lint(Language::Shell, "# leverage it\n");
    assert!(has_context(doc.findings[0].contexts(), "code-comment"));
    assert!(has_context(&doc.contexts_seen, "code-comment"));
}

#[test]
fn a_source_without_comments_has_no_code_comment_context() {
    let doc = lint(Language::Shell, "x=1\n");
    assert!(!has_context(&doc.contexts_seen, "code-comment"));
}

fn long_rule() -> Value {
    rule(
        "long",
        &json!({"kind": "metric", "metric": "sentence_words", "comparison": "gt", "threshold": 3}),
        &json!({}),
    )
}

/// A checker with one rule that no comment can reach.
struct Acme;

impl DiagramChecker for Acme {
    fn rules(&self) -> Vec<DiagramRule> {
        vec![DiagramRule {
            id: id("acme:diagram.every"),
            severity: slopvac_model::Severity::Suggestion,
        }]
    }

    fn check(&self, _: &DiagramInput<'_>) -> Vec<DiagramHit> {
        Vec::new()
    }
}

fn not_run(doc: &Document) -> Vec<String> {
    let [notice] = doc.unchecked.as_slice() else {
        panic!("{:?}", doc.unchecked)
    };
    assert_eq!(notice.code.as_str(), "comment-rules-not-run");
    assert_eq!(notice.level, NoticeLevel::Info);
    let mut rules: Vec<String> = notice.data["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_owned())
        .collect();
    rules.sort();
    rules
}

#[test]
fn rules_that_cannot_read_comments_are_listed_and_the_run_stays_complete() {
    let e = engine(&[tokens("dull", "leverage", &json!({})), long_rule()]);
    let doc = e
        .lint(&Input::comments("f", "# a b c d e\n", Language::Shell))
        .unwrap();
    assert!(doc.findings.is_empty());
    assert_eq!(not_run(&doc), ["core:cat.long"]);
    assert!(doc.gate.is_passed());
}

#[test]
fn diagram_rules_are_listed_with_the_rules_that_cannot_read_comments() {
    let label = rule(
        "label-run-on",
        &json!({"kind": "structure", "check": "diagram-label-run-on"}),
        &json!({"scope": "diagram-label"}),
    );
    let e = Engine::new(
        vec![ruleset(vec![category("cat", &[long_rule(), label])])],
        settings(),
    )
    .unwrap()
    .with_diagram_checker(Box::new(Acme));
    let doc = e
        .lint(&Input::comments("f", "# fine\n", Language::Shell))
        .unwrap();
    assert_eq!(
        not_run(&doc),
        [
            "acme:diagram.every",
            "core:cat.label-run-on",
            "core:cat.long"
        ]
    );
}

#[test]
fn a_judgement_rule_is_not_listed() {
    let judgement = rule(
        "vague",
        &json!({"kind": "judgement", "question": "Is it vague?"}),
        &json!({"severity": "suggestion"}),
    );
    let e = engine(&[tokens("dull", "leverage", &json!({})), judgement]);
    let doc = e
        .lint(&Input::comments("f", "# fine\n", Language::Shell))
        .unwrap();
    assert!(doc.unchecked.is_empty());
}

#[test]
fn a_clean_source_has_no_notice() {
    assert!(lint(Language::Shell, "# fine\n").unchecked.is_empty());
}

fn swaps() -> Engine {
    engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {
            "leverage": "use", "make use of": "use"}}),
        &json!({}),
    )])
}

/// The comment findings of `source` report the `swap` rule and carry no fix, so a fix run leaves
/// the file as it is.
fn assert_withheld(language: Language, source: &str) {
    let e = swaps();
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    assert!(!doc.findings.is_empty());
    for finding in &doc.findings {
        assert!(
            finding.rule_id().as_str().ends_with("swap"),
            "{}",
            finding.rule_id()
        );
        assert!(finding.fix().is_none(), "{finding:?}");
    }
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
}

/// A Proto comment finding reports and gets no fix: the file is returned as it is.
#[rstest]
#[case::line_comment(Language::Proto, "// leverage it\n")]
#[case::trailing_comment(Language::Proto, "message M {} // leverage it\n")]
#[case::star_column(Language::Proto, "/*\n * leverage it\n */\n")]
#[case::crlf(Language::Proto, "// leverage\r\n// it\r\n")]
#[case::bom(Language::Proto, "\u{feff}// leverage\n")]
#[case::case_of_the_match(Language::Proto, "// Leverage it\n")]
fn a_proto_comment_finding_reports_and_is_not_fixed(
    #[case] language: Language,
    #[case] source: &str,
) {
    assert_withheld(language, source);
}

/// A match that crosses a comment delimiter is reported, and the lint run gives it no fix.
#[rstest]
#[case::line_comments("// make use\n// of it\n")]
#[case::block_comment_lines("/* make use\n * of it */\n")]
fn a_match_across_a_delimiter_is_reported_with_no_fix(#[case] source: &str) {
    let e = swaps();
    let input = Input::comments("f", source, Language::Proto);
    let doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none());
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
}

/// A fix that a caller built across a comment delimiter is refused: it would delete the
/// delimiter of the next line.
#[test]
fn a_fix_across_a_delimiter_is_refused() {
    let e = swaps();
    let source = "// make use\n// of it\n";
    let input = Input::comments("f", source, Language::Proto);
    let mut doc = e.lint(&input).unwrap();
    let finding = doc.findings.first_mut().unwrap();
    // `make use\n// of` is at bytes 3 to 17.
    let span = Span::new(3, 17).unwrap();
    let end = finding.extent().unwrap().end;
    let fix = Fix::new(vec![Edit {
        span,
        text: "use".to_owned(),
    }])
    .unwrap();
    *finding = finding
        .clone()
        .with_extent(Some(Extent { span, end }))
        .with_matched_text(&source[3..17])
        .with_fix(Some(fix))
        .unwrap();
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// The first finding of `doc` with its fix replaced by one edit that writes `text` at
/// `start..end`.
fn with_edit(mut doc: Document, start: usize, end: usize, text: &str) -> Document {
    let fix = Fix::new(vec![Edit {
        span: Span::new(start, end).unwrap(),
        text: text.to_owned(),
    }])
    .unwrap();
    doc.findings[0] = doc.findings[0].clone().with_fix(Some(fix)).unwrap();
    doc
}

/// A Rust raw string is a string: the `//` in it starts no comment, so only the real comment
/// after it is linted.
#[rstest]
#[case::raw("let s = r#\"a \" // leverage\"#; // leverage it\n")]
#[case::raw_no_hashes("let s = r\"C:\\\"; // leverage it\n")]
#[case::raw_bytes("let s = br##\"a \"# // leverage\"##; // leverage it\n")]
fn a_comment_marker_in_a_raw_string_is_string_text(#[case] source: &str) {
    let doc = swaps()
        .lint(&Input::comments("f", source, Language::Rust))
        .unwrap();
    let starts: Vec<usize> = doc
        .findings
        .iter()
        .map(|f| f.extent().unwrap().span.start())
        .collect();
    assert_eq!(starts, [source.rfind("leverage").unwrap()]);
}

/// A replacement that would end the comment it sits in, or open another, is refused. The
/// engine hands out no comment fix, so the test plants one in the first finding. The second
/// finding has no fix and so is not skipped.
#[rstest]
#[case::newline_in_a_line_comment("// leverage it\n// leverage more\n", 3, 11, "use\n")]
#[case::closes_a_block_comment("/* leverage it */\n// leverage more\n", 3, 11, "*/ use")]
#[case::opens_a_block_comment(
    "// leverage it\nmessage M {}\n// leverage more */\n",
    3,
    11,
    "use\n/*"
)]
fn a_fix_that_moves_a_comment_boundary_is_refused(
    #[case] source: &str,
    #[case] start: usize,
    #[case] end: usize,
    #[case] text: &str,
) {
    let e = swaps();
    let input = Input::comments("f", source, Language::Proto);
    let doc = with_edit(e.lint(&input).unwrap(), start, end, text);
    assert_eq!(doc.findings.len(), 2);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A language whose reader misses a literal form gets no fix in its comments: the finding
/// reports with no fix, and a fix planted in it is refused, so a replacement cannot end a
/// docstring or rewrite a string the reader took for a comment.
#[rstest]
#[case::python_docstring(Language::Python, "def f():\n    'do not stop'\n    return 1\n")]
#[case::python_comment(Language::Python, "x = 1  # do not stop\n")]
#[case::shell(Language::Shell, "# do not stop\n")]
#[case::javascript(Language::JavaScript, "// do not stop\n")]
fn a_language_the_reader_does_not_fully_know_gets_no_fix(
    #[case] language: Language,
    #[case] source: &str,
) {
    let e = engine(&[rule(
        "contract",
        &json!({"kind": "substitution", "substitutions": {"do not": "don't"}}),
        &json!({}),
    )]);
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none());
    let start = source.find("do not").unwrap();
    let doc = with_edit(doc, start, start + 6, "don't");
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A comment fix applies in a language whose reader and toolchain agree on the comments.
#[rstest]
#[case::rust_line(Language::Rust, "fn f() {} // leverage it\n", "fn f() {} // use it\n")]
#[case::rust_block(
    Language::Rust,
    "/* leverage it */\nfn f() {}\n",
    "/* use it */\nfn f() {}\n"
)]
#[case::rust_after_a_shebang(
    Language::Rust,
    "#!/usr/bin/env x\n// leverage it\n",
    "#!/usr/bin/env x\n// use it\n"
)]
#[case::c(Language::C, "int x; // leverage it\n", "int x; // use it\n")]
#[case::c_splice_in_code(
    Language::C,
    "#define X \\\n  1\n// leverage it\n",
    "#define X \\\n  1\n// use it\n"
)]
#[case::java(
    Language::Java,
    "class A {\n  // leverage it\n}\n",
    "class A {\n  // use it\n}\n"
)]
#[case::java_escaped_backslash(
    Language::Java,
    "class A {\n  String s = \"\\\\u\"; // leverage it\n}\n",
    "class A {\n  String s = \"\\\\u\"; // use it\n}\n"
)]
#[case::go(
    Language::Go,
    "package p\n\n// leverage it\nvar f string\n",
    "package p\n\n// use it\nvar f string\n"
)]
fn a_comment_fix_applies_in_a_fix_safe_language(
    #[case] language: Language,
    #[case] source: &str,
    #[case] fixed: &str,
) {
    assert!(language.fix_safe());
    let e = swaps();
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_some());
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, fixed);
    assert_eq!(report.applied, 1);
}

/// The review cases of the re-enabled languages: the reader takes code for a comment, or the
/// toolchain reads the comment. No fix rewrites the file, so `leverage` in the code stays.
#[rstest]
#[case::rust_inner_attribute(Language::Rust, "#! [cfg(feature = \"leverage\")]\nfn f() {}\n")]
#[case::rust_inner_attribute_tab(Language::Rust, "#!\t[cfg(feature = \"leverage\")]\nfn f() {}\n")]
#[case::rust_inner_attribute_after_a_comment(
    Language::Rust,
    "#! /* x */ [cfg(feature = \"leverage\")]\nfn f() {}\n"
)]
#[case::java_unicode_escape(Language::Java, "class A {\n  // note \\u000a int leverage = 1;\n}\n")]
#[case::java_escape_opens_a_string(
    Language::Java,
    "class A {\n  String s = \\u0022 // leverage it\";\n}\n"
)]
#[case::c_splice(Language::C, "// leverage it \\\nint leverage = 1;\n")]
#[case::c_splice_in_a_block_end(Language::C, "/* leverage *\\\n/ int leverage = 1; /* x */\n")]
#[case::go_directive(Language::Go, "package p\n\n//go:embed leverage.txt\nvar f string\n")]
#[case::go_build_constraint(Language::Go, "// +build leverage\n\npackage p\n")]
#[case::go_cgo_preamble(Language::Go, "package p\n\n// int leverage(void);\nimport \"C\"\n")]
#[case::go_cgo_preamble_in_a_group(
    Language::Go,
    "package p\n\n// int leverage(void);\nimport (\n\t\"C\"\n)\n"
)]
fn a_comment_the_toolchain_reads_differently_is_not_fixed(
    #[case] language: Language,
    #[case] source: &str,
) {
    let e = swaps();
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert!(
        report
            .skipped
            .iter()
            .all(|s| s.reason == SkipReason::Protected)
    );
}

/// A fix that adds a `/*` or `*/` to a Rust block comment is refused, even when the comment
/// keeps its shape: the comments nest, so the pair changes what the comment holds. A fix that
/// keeps the delimiters applies.
#[rstest]
#[case::adds_a_pair("/* leverage it */\n", "use /* x */", false)]
#[case::closes_and_reopens("/* a /* leverage */ b */\n", "*/ c /*", false)]
#[case::joins_the_next_byte("/* a leverage*/\n", "use *", false)]
#[case::plain_text("/* leverage it */\n", "use", true)]
fn a_fix_that_adds_a_nested_comment_is_refused(
    #[case] source: &str,
    #[case] text: &str,
    #[case] applies: bool,
) {
    let e = swaps();
    let input = Input::comments("f", source, Language::Rust);
    let at = source.find("leverage").unwrap();
    let doc = with_edit(e.lint(&input).unwrap(), at, at + 8, text);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    if applies {
        assert_eq!(report.applied, 1);
        assert_eq!(report.text, source.replacen("leverage", text, 1));
    } else {
        assert_eq!(report.applied, 0);
        assert_eq!(report.text, source);
        assert_eq!(report.skipped[0].reason, SkipReason::Protected);
    }
}

/// An insertion lands strictly inside comment text or not at all: never at the edge of a run,
/// where it may touch a delimiter, and never at the end of a file. Proto comment fixes are
/// withheld, so the insertion inside comment text is refused too.
#[rstest]
#[case::at_the_end_of_a_file_without_comments("message M {}\n", 13, false)]
#[case::at_the_start_of_comment_text("// leverage it\n", 3, false)]
#[case::at_the_end_of_comment_text("// leverage it\n", 14, false)]
#[case::at_the_end_of_the_file("// leverage it", 14, false)]
#[case::inside_comment_text("// leverage it\n", 5, false)]
fn an_insertion_must_sit_inside_comment_text(
    #[case] source: &str,
    #[case] at: usize,
    #[case] applies: bool,
) {
    let e = swaps();
    let linted = e
        .lint(&Input::comments("f", "// leverage it\n", Language::Proto))
        .unwrap();
    let doc = with_edit(linted, at, at, "x");
    let input = Input::comments("f", source, Language::Proto);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.applied, usize::from(applies));
    if applies {
        assert_eq!(report.text, format!("{}x{}", &source[..at], &source[at..]));
    } else {
        assert_eq!(report.text, source);
        assert_eq!(report.skipped[0].reason, SkipReason::Protected);
    }
}

/// An address or a link destination in a comment decides where a link goes. Proto comment
/// fixes are withheld, so the prose around it stays as it is too.
#[rstest]
#[case::url("// see https://example.com/leverage and leverage it\n")]
#[case::link_destination("// [docs](leverage.md) leverage it\n")]
#[case::autolink("// <https://example.com/leverage> leverage\n")]
fn a_proto_comment_with_a_link_or_address_is_not_fixed(#[case] source: &str) {
    assert_withheld(Language::Proto, source);
}

/// A finding from an older version of the file is refused when its bytes are no longer comment
/// text, even if they read the same at the same offset.
#[rstest]
#[case::now_a_string("message M {} // leverage\n", "option o = \"    leverage\";\n")]
#[case::now_code("message M {} // leverage\n", "message M {}    leverage;\n")]
#[case::now_directive_text("//     leverage\n", "// <!--leverage -->\n")]
fn a_stale_fix_cannot_rewrite_text_that_was_a_comment(#[case] before: &str, #[case] after: &str) {
    let e = swaps();
    let doc = e
        .lint(&Input::comments("f", before, Language::Proto))
        .unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none());
    let at = before.find("leverage").unwrap();
    assert_eq!(Some(at), after.find("leverage"));
    let doc = with_edit(doc, at, at + 8, "use");
    let report = fix_document(
        &e,
        &Input::comments("f", after, Language::Proto),
        &doc,
        None,
    )
    .unwrap();
    assert_eq!(report.text, after);
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A Proto comment with a link is not fixed, whatever the decoration in front of it.
#[rstest]
#[case::doc_comment("/// [docs](leverage.md) leverage it\n")]
#[case::trailing_comment("message M {} // [docs](leverage.md) leverage it\n")]
#[case::block_doc_comment("/**\n      * [docs](leverage.md) leverage it\n      */\n")]
fn a_relative_destination_in_a_proto_comment_is_not_fixed(#[case] source: &str) {
    assert_withheld(Language::Proto, source);
}

/// A reference link is named by its label, and its definition may sit in another paragraph or
/// another comment: neither the reference nor the definition is rewritten. Labels match as
/// `CommonMark` matches them, with Unicode case folding, so `ß` finds `SS`.
#[rstest]
#[case::shortcut("// See [leverage] for more.\n//\n// [leverage]: https://example.com/docs\n")]
#[case::collapsed("// See [leverage][] for more.\n//\n// [leverage]: https://example.com/docs\n")]
#[case::explicit(
    "// See [the text][leverage] for more.\n//\n// [leverage]: https://example.com/docs\n"
)]
#[case::definition_in_another_comment(
    "// See [leverage] for more.\nmessage M {}\n// [leverage]: https://example.com/docs\n"
)]
#[case::collapsed_in_another_comment(
    "// See [leverage][] for more.\nmessage M {}\n// [leverage]: https://example.com/docs\n"
)]
#[case::explicit_in_another_comment(
    "// See [the text][leverage] for more.\nmessage M {}\n// [leverage]: https://example.com/docs\n"
)]
#[case::case_folded_label(
    "// See [leverage \u{df}] for more.\nmessage M {}\n// [leverage SS]: https://example.com/docs\n"
)]
fn a_reference_link_and_its_definition_are_protected(#[case] source: &str) {
    // Both the reference and its definition report, so dropping either fails the test.
    let doc = swaps()
        .lint(&Input::comments("f", source, Language::Proto))
        .unwrap();
    assert_eq!(doc.findings.len(), 2);
    assert_withheld(Language::Proto, source);
}

/// Brackets with no definition in any comment are prose, but a Proto comment is not fixed.
#[test]
fn an_unresolved_reference_is_reported_and_not_fixed() {
    assert_withheld(Language::Proto, "// See [leverage] for more.\n");
}

/// A code fence opened in one comment does not reach the next, and no fix applies either way.
#[test]
fn an_open_fence_in_one_comment_is_reported_and_not_fixed() {
    assert_withheld(
        Language::Proto,
        "// ```\nmessage M {}\n// [docs](leverage.md) leverage it\n",
    );
}

/// The id of a rule inside its own directive is not prose.
#[rstest]
#[case::tokens(json!({}), "# @\n# fine\n", 0)]
#[case::raw(json!({"scope": "raw"}), "# @\n# fine\n", 0)]
#[case::html_comment(json!({}), "# fine <!-- dull -->\n", 0)]
#[case::raw_html_comment(json!({"scope": "raw"}), "# fine <!-- dull -->\n", 0)]
#[case::prose_beside_an_html_comment_is_read(json!({}), "# dull <!-- note -->\n", 1)]
fn directive_text_is_not_matched(#[case] extra: Value, #[case] source: &str, #[case] n: usize) {
    let mut allow = tokens("dull", "dull", &extra);
    allow["exceptions"] = json!([{"name": "dead-metaphor"}]);
    let doc = lint_with(&engine(&[allow]), Language::Shell, source);
    assert_eq!(doc.findings.len(), n);
}

#[rstest]
#[case::on_by_default(
    false,
    "comment-rules-not-run",
    NoticeLevel::Info,
    "1 active rule(s) do not run on code comments, which only the tokens, pattern, substitution and capitalization rules read: core:cat.long"
)]
#[case::named_by_the_user(
    true,
    "comment-rule-named-not-run",
    NoticeLevel::Warning,
    "1 rule(s) you enabled by name do not run on code comments, which only the tokens, pattern, substitution and capitalization rules read: core:cat.long"
)]
fn a_prose_only_rule_is_info_by_default_and_a_warning_when_the_user_named_it(
    #[case] named: bool,
    #[case] code: &str,
    #[case] level: NoticeLevel,
    #[case] message: &str,
) {
    let mut s = settings();
    if named {
        s.named_rules.insert(id("core:cat.long"));
    }
    let e = Engine::new(vec![ruleset(vec![category("cat", &[long_rule()])])], s).unwrap();
    let doc = e
        .lint(&Input::comments("f", "# a b c d e\n", Language::Shell))
        .unwrap();
    let [n] = doc.unchecked.as_slice() else {
        panic!("{:?}", doc.unchecked)
    };
    assert_eq!((n.code.as_str(), n.level), (code, level));
    assert_eq!(n.message.as_str(), message);
    assert_eq!(n.data["rules"], json!(["core:cat.long"]));
    // A warning notice makes the run incomplete, which fails the gate.
    assert_eq!(doc.gate.is_passed(), !named);
}

/// An engine with the per-document genre choice, so `applies_to` genres decide per file.
fn per_document(rules: &[Value], named: &[&str]) -> Engine {
    let mut s = settings();
    s.genre_assignments = Some(Vec::new());
    s.named_rules.extend(named.iter().map(|n| id(n)));
    Engine::new(vec![ruleset(vec![category("cat", rules)])], s).unwrap()
}

fn reference_only_long() -> Value {
    let mut r = long_rule();
    r["applies_to"] = json!({"genres": ["reference"]});
    r
}

#[rstest]
#[case::matching_genre("reference", 1, false)]
#[case::other_genre("consumer", 0, true)]
fn a_named_rule_limited_to_another_genre_is_not_applicable_and_silent(
    #[case] genre: &str,
    #[case] notices: usize,
    #[case] complete: bool,
) {
    let e = per_document(&[reference_only_long()], &["core:cat.long"]);
    let doc = e
        .lint(&Input::comments("f", "# a b c d e\n", Language::Shell).with_declared_genre(genre))
        .unwrap();
    assert_eq!(doc.genre.id.as_str(), genre);
    assert_eq!(doc.unchecked.len(), notices, "{:?}", doc.unchecked);
    assert_eq!(doc.gate.is_passed(), complete);
}

#[test]
fn both_comment_notices_list_their_ids_in_sorted_order() {
    let mut zeta = long_rule();
    zeta["id"] = json!("zeta");
    let mut alpha = long_rule();
    alpha["id"] = json!("alpha");
    let mut mid = long_rule();
    mid["id"] = json!("mid");
    let mut beta = long_rule();
    beta["id"] = json!("beta");
    let e = per_document(
        &[zeta, mid, alpha, beta],
        &["core:cat.zeta", "core:cat.beta"],
    );
    let doc = e
        .lint(&Input::comments("f", "# fine\n", Language::Shell))
        .unwrap();
    let got: Vec<(&str, &Value)> = doc
        .unchecked
        .iter()
        .map(|n| (n.code.as_str(), &n.data["rules"]))
        .collect();
    assert_eq!(
        got,
        [
            (
                "comment-rules-not-run",
                &json!(["core:cat.alpha", "core:cat.mid"])
            ),
            (
                "comment-rule-named-not-run",
                &json!(["core:cat.beta", "core:cat.zeta"])
            ),
        ]
    );
}

#[test]
fn a_standalone_diagram_has_no_not_run_warning_for_prose_checkers() {
    // `syllables_per_word` is a metric the engine does not run, and no metric reads a diagram.
    // A diagram checker reads the file, so the diagram itself adds no `diagram-unchecked`.
    let unrun = rule(
        "unrun",
        &json!({"kind": "metric", "metric": "syllables_per_word", "threshold": 2, "comparison": "gt"}),
        &json!({"scope": "sentence"}),
    );
    let doc = engine(&[unrun])
        .with_diagram_checker(Box::new(Acme))
        .lint(&Input::diagram(
            "d.mmd",
            "flowchart TD\n  A --> B\n",
            slopvac_diagrams::Format::Mermaid,
        ))
        .unwrap();
    assert!(doc.unchecked.is_empty(), "{:?}", doc.unchecked);
    assert!(doc.gate.is_passed());
}

fn reference_only_signal() -> Value {
    rule(
        "label-run-on",
        &json!({"kind": "structure", "check": "diagram-label-run-on"}),
        &json!({"scope": "diagram-label", "applies_to": {"genres": ["reference"]}}),
    )
}

#[rstest]
#[case::matching_genre("reference", 1, false)]
#[case::other_genre("consumer", 0, true)]
fn a_named_diagram_signal_follows_the_genre_filter(
    #[case] genre: &str,
    #[case] warnings: usize,
    #[case] complete: bool,
) {
    let e = per_document(&[reference_only_signal()], &["core:cat.label-run-on"]);
    let doc = e
        .lint(&Input::comments("f", "# fine\n", Language::Shell).with_declared_genre(genre))
        .unwrap();
    let named: Vec<_> = doc
        .unchecked
        .iter()
        .filter(|n| n.code.as_str() == "comment-rule-named-not-run")
        .collect();
    assert_eq!(named.len(), warnings, "{:?}", doc.unchecked);
    if warnings == 1 {
        assert_eq!(named[0].data["rules"], json!(["core:cat.label-run-on"]));
    }
    assert_eq!(doc.unchecked.len(), warnings, "{:?}", doc.unchecked);
    assert_eq!(doc.gate.is_passed(), complete);
}

#[test]
fn a_standalone_diagram_still_warns_for_a_check_nothing_runs() {
    // A diagram checker reads the file, so the diagram itself adds no `diagram-unchecked`.
    let unknown = rule(
        "mystery",
        &json!({"kind": "structure", "check": "mystery-check"}),
        &json!({}),
    );
    let doc = engine(&[unknown])
        .with_diagram_checker(Box::new(Acme))
        .lint(&Input::diagram(
            "d.mmd",
            "flowchart TD\n  A --> B\n",
            slopvac_diagrams::Format::Mermaid,
        ))
        .unwrap();
    let [n] = doc.unchecked.as_slice() else {
        panic!("{:?}", doc.unchecked)
    };
    assert_eq!(n.code.as_str(), "rule-kind-not-implemented");
    assert_eq!(n.level, NoticeLevel::Warning);
    assert!(!doc.gate.is_passed());
}

#[test]
fn a_comment_limit_error_keeps_its_source() {
    let source = "x".repeat(64 * 1024 * 1024 + 1);
    let err = dull()
        .lint(&Input::comments("f", &source, Language::Rust))
        .unwrap_err();
    let reached = std::error::Error::source(&err)
        .and_then(|s| s.downcast_ref::<slopvac_comments::ExtractError>());
    assert!(
        matches!(
            reached,
            Some(slopvac_comments::ExtractError::TooLarge { .. })
        ),
        "{err:?}"
    );
}

/// Proto comment findings carry no fix where the tree-sitter grammar and `protoc` read
/// different comments. The grammar needs two hex digits in `\x` while `protoc` takes one, so the
/// grammar can read string text as a comment; and the text that the extractor builds has no line
/// breaks, which can hide a Markdown link behind a closed fence. Each finding still reports.
#[rstest]
#[case::one_digit_hex_escape(
    "syntax = \"proto2\";\noption java_package = \"\\xA // leverage it\";\nmessage M {}\n// leverage it\n"
)]
#[case::fence_then_link("// ~~~\n// ~~~\n// [docs](leverage.md) leverage it\n")]
fn proto_comment_findings_carry_no_fix_where_the_reader_may_disagree(#[case] source: &str) {
    assert_withheld(Language::Proto, source);
}
