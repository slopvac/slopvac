//! Comment-mode fixes in Rust and Go, the languages whose comment reader knows every literal
//! form (`Language::fix_safe`). A fix edits comment text and nothing else: each case checks
//! the whole fixed file, so a byte changed outside the comment fails it.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{engine, rule};
use rstest::rstest;
use serde_json::json;
use slopvac_comments::Language;
use slopvac_engine::{Engine, Input, SkipReason, fix_document};
use slopvac_model::{Document, Edit, Fix, Span};

fn swaps() -> Engine {
    engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {
            "leverage": "use", "make use of": "use"}}),
        &json!({}),
    )])
}

/// Lint `source` and fix it; return the fixed text, the number of fixes applied and the
/// number of findings that carried a fix.
fn fix(language: Language, source: &str) -> (String, usize, usize) {
    let e = swaps();
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    let offered = doc.findings.iter().filter(|f| f.fix().is_some()).count();
    let report = fix_document(&e, &input, &doc, None).unwrap();
    (report.text, report.applied, offered)
}

/// The findings of `source` with the first one's fix replaced by one edit that writes `text`
/// over `start..end`.
fn planted(language: Language, source: &str, start: usize, end: usize, text: &str) -> Document {
    let mut doc = swaps()
        .lint(&Input::comments("f", source, language))
        .unwrap();
    let fix = Fix::new(vec![Edit {
        span: Span::new(start, end).unwrap(),
        text: text.to_owned(),
    }])
    .unwrap();
    doc.findings[0] = doc.findings[0].clone().with_fix(Some(fix)).unwrap();
    doc
}

/// A finding in comment text is fixed, and every other byte of the file stays: code, strings,
/// delimiters and the decoration of a block comment.
#[rstest]
#[case::rust_line(Language::Rust, "fn f() {} // leverage it\n", "fn f() {} // use it\n")]
#[case::rust_block(
    Language::Rust,
    "/*\n * leverage it\n */\nfn f() {}\n",
    "/*\n * use it\n */\nfn f() {}\n"
)]
#[case::rust_outer_doc(
    Language::Rust,
    "/// leverage it\nfn f() {}\n",
    "/// use it\nfn f() {}\n"
)]
#[case::rust_inner_doc(Language::Rust, "//! leverage it\n", "//! use it\n")]
#[case::rust_block_doc(
    Language::Rust,
    "/** leverage it */\nfn f() {}\n",
    "/** use it */\nfn f() {}\n"
)]
#[case::rust_nested_block(
    Language::Rust,
    "/* a /* leverage */ leverage */\nfn f() {}\n",
    "/* a /* use */ use */\nfn f() {}\n"
)]
#[case::rust_raw_string(
    Language::Rust,
    "let s = r#\"a \" // leverage\"#; // leverage it\n",
    "let s = r#\"a \" // leverage\"#; // use it\n"
)]
#[case::rust_string_with_marker(
    Language::Rust,
    "let s = \"/* leverage */\"; // leverage\n",
    "let s = \"/* leverage */\"; // use\n"
)]
#[case::rust_inner_attribute(
    Language::Rust,
    "#! [allow(dead_code)] // leverage\n",
    "#! [allow(dead_code)] // use\n"
)]
#[case::rust_crlf(
    Language::Rust,
    "// leverage\r\nfn f() {}\r\n",
    "// use\r\nfn f() {}\r\n"
)]
#[case::go_line(
    Language::Go,
    "package p\n\nvar x = 1 // leverage it\n",
    "package p\n\nvar x = 1 // use it\n"
)]
#[case::go_block(
    Language::Go,
    "package p\n\n/* leverage it */\nfunc F() {}\n",
    "package p\n\n/* use it */\nfunc F() {}\n"
)]
#[case::go_doc(
    Language::Go,
    "// Package p does leverage.\npackage p\n",
    "// Package p does use.\npackage p\n"
)]
#[case::go_doc_beside_code(
    Language::Go,
    "// Package p does leverage.\n//\n//\tleverage()\n//   leverage()\npackage p\n",
    "// Package p does use.\n//\n//\tleverage()\n//   leverage()\npackage p\n"
)]
#[case::rust_doc_beside_a_doc_test(
    Language::Rust,
    "/// Does leverage.\n///\n/// ```\n/// leverage();\n/// ```\nfn f() {}\n",
    "/// Does use.\n///\n/// ```\n/// leverage();\n/// ```\nfn f() {}\n"
)]
#[case::go_backtick_string(
    Language::Go,
    "package p\n\nvar s = `// leverage\n/* leverage */`\n\n// leverage it\n",
    "package p\n\nvar s = `// leverage\n/* leverage */`\n\n// use it\n"
)]
#[case::rust_link_beside_prose(
    Language::Rust,
    "// See [docs](leverage.md) and leverage it.\nfn f() {}\n",
    "// See [docs](leverage.md) and use it.\nfn f() {}\n"
)]
#[case::go_block_beside_code(
    Language::Go,
    "/*\nPackage p does leverage.\n\n\tleverage()\n*/\npackage p\n",
    "/*\nPackage p does use.\n\n\tleverage()\n*/\npackage p\n"
)]
#[case::go_comment_away_from_cgo(
    Language::Go,
    "package p\n\n// int f(void);\nimport \"C\"\n\n// leverage it\nfunc F() {}\n",
    "package p\n\n// int f(void);\nimport \"C\"\n\n// use it\nfunc F() {}\n"
)]
fn a_finding_in_comment_text_is_fixed_and_nothing_else_changes(
    #[case] language: Language,
    #[case] source: &str,
    #[case] expected: &str,
) {
    let (text, applied, offered) = fix(language, source);
    assert_eq!(text, expected);
    assert_eq!(applied, offered);
    assert!(applied > 0);
}

/// Code in a doc comment is not prose: a doc test and inline code stay as they are.
#[rstest]
#[case::rust_doc_test("/// ```\n/// let leverage = 1;\n/// ```\nfn f() {}\n")]
#[case::rust_inline_code("/// Call `leverage()`.\nfn f() {}\n")]
#[case::go_indented_code("// Package p.\n//\n//\tleverage()\npackage p\n")]
fn code_in_a_doc_comment_is_not_fixed(#[case] source: &str) {
    let language = if source.contains("package") {
        Language::Go
    } else {
        Language::Rust
    };
    let (text, applied, offered) = fix(language, source);
    assert_eq!((text.as_str(), applied, offered), (source, 0, 0));
}

/// A match across a comment delimiter reports with no fix, so the file stays as it is.
#[rstest]
#[case::rust_line_comments(Language::Rust, "// make use\n// of it\n")]
#[case::rust_block_lines(Language::Rust, "/* make use\n * of it */\n")]
#[case::go_line_comments(Language::Go, "package p\n\n// make use\n// of it\n")]
fn a_match_across_a_delimiter_gets_no_fix(#[case] language: Language, #[case] source: &str) {
    let (text, applied, offered) = fix(language, source);
    assert_eq!((text.as_str(), applied, offered), (source, 0, 0));
}

/// A fix that leaves the comment text it starts in, or adds or removes a comment delimiter,
/// is refused, even when a caller built it.
#[rstest]
#[case::rust_across_lines(Language::Rust, "// leverage\n// it\n", 3, 17, "use")]
#[case::rust_into_code(Language::Rust, "// leverage\nfn f() {}\n", 3, 14, "use")]
#[case::rust_newline(Language::Rust, "// leverage it\nfn f() {}\n", 3, 11, "use\n")]
#[case::rust_closes_the_block(Language::Rust, "/* leverage it */\n", 3, 11, "*/ use")]
#[case::rust_nests_a_pair(Language::Rust, "/* leverage it */\n", 3, 11, "/* use */")]
#[case::rust_joins_a_slash(Language::Rust, "/* leverage*/\n", 3, 11, "use /")]
#[case::go_across_lines(Language::Go, "package p\n\n// leverage\n// it\n", 14, 28, "use")]
#[case::go_closes_the_block(Language::Go, "package p\n\n/* leverage */\n", 14, 22, "*/ use")]
#[case::go_into_a_string(Language::Go, "package p\n\n// leverage\nvar s = `x`\n", 14, 32, "use")]
fn a_fix_that_crosses_a_comment_boundary_is_refused(
    #[case] language: Language,
    #[case] source: &str,
    #[case] start: usize,
    #[case] end: usize,
    #[case] text: &str,
) {
    let e = swaps();
    let input = Input::comments("f", source, language);
    let doc = planted(language, source, start, end, text);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A Go comment the toolchain reads reports and gets no fix, and a fix a caller built in it is
/// refused: a directive, and the cgo preamble, alone or in an import group.
#[rstest]
#[case::go_generate("package p\n\n//go:generate leverage\n")]
#[case::go_embed("package p\n\n//go:embed leverage.txt\nvar f string\n")]
#[case::line_directive("package p\n\n//line leverage.go:10\nvar x = 1\n")]
#[case::build_constraint("// +build leverage\n\npackage p\n")]
#[case::export("package p\n\nimport \"C\"\n\n//export leverage\nfunc F() {}\n")]
#[case::cgo_preamble("package p\n\n// int leverage(void);\nimport \"C\"\n")]
#[case::cgo_preamble_group(
    "package p\n\n// #include <stdio.h>\n// int leverage(void);\nimport \"C\"\n"
)]
#[case::cgo_block_preamble("package p\n\n/*\nint leverage(void);\n*/\nimport \"C\"\n")]
#[case::cgo_in_an_import_group(
    "package p\n\nimport (\n\t// int leverage(void);\n\t\"C\"\n\t\"fmt\"\n)\n"
)]
#[case::cgo_import_with_a_comment("package p\n\n// int leverage(void);\nimport /* note */ \"C\"\n")]
#[case::cgo_spec_after_a_comment(
    "package p\n\nimport (\n\t// int leverage(void);\n\t/* note */ \"C\"\n)\n"
)]
#[case::cgo_preamble_on_the_import_line("package p\n\n/* int leverage(void); */ import \"C\"\n")]
#[case::cgo_before_a_single_spec_group(
    "package p\n\n// int leverage(void);\nimport (\n\t\"C\"\n)\n"
)]
fn a_go_comment_the_toolchain_reads_is_not_fixed(#[case] source: &str) {
    let (text, applied, offered) = fix(Language::Go, source);
    assert_eq!((text.as_str(), applied, offered), (source, 0, 0));
    let at = source.find("leverage").unwrap();
    let e = swaps();
    let input = Input::comments("f", source, Language::Go);
    let doc = planted(Language::Go, source, at, at + 8, "use");
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A built-in fix whose replacement would end the comment or break its line carries no fix in
/// the report, so the report offers only a fix that a fix run applies, and the file stays as
/// it is.
#[rstest]
#[case::closes_a_block(Language::Rust, "/* leverage it */\nfn f() {}\n", "*/ use")]
#[case::nests_a_block(Language::Rust, "/* leverage it */\nfn f() {}\n", "/* use */")]
#[case::breaks_a_line_comment(Language::Rust, "// leverage it\nfn f() {}\n", "use\nx")]
#[case::go_closes_a_block(Language::Go, "package p\n\n/* leverage it */\n", "*/ use")]
fn a_report_carries_no_fix_that_a_fix_run_refuses(
    #[case] language: Language,
    #[case] source: &str,
    #[case] replacement: &str,
) {
    let e = engine(&[rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": {"leverage": replacement}}),
        &json!({}),
    )]);
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none(), "{:?}", doc.findings[0]);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!((report.text.as_str(), report.applied), (source, 0));
}
