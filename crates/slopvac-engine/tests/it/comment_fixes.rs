//! Comment-mode fixes in Go, the language whose comment reader knows every literal form
//! (`Language::fix_safe`), and the Rust cases that wait for the lint report contract to allow
//! Rust comment fixes. A fix edits comment text and nothing else: each case checks the whole
//! fixed file, so a byte changed outside the comment fails it.
//!
//! The rules here come from a plugin plugin, `acme`: in code-comment mode only the core rules
//! that the lint report contract lists keep their fixes.

use crate::common;

use common::{category, rule, settings};
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_comments::Language;
use slopvac_engine::{Engine, Input, SkipReason, fix_document};
use slopvac_model::{Document, Edit, Fix, PluginId, Span};
use slopvac_rules::{CompileOptions, RuleSet};

/// An engine over one category `cat` of the plugin plugin `acme`, holding `rules`.
fn engine(rules: &[Value]) -> Engine {
    plugin_engine("acme", "cat", rules)
}

/// An engine over the category `id` of the plugin `plugin`, holding `rules`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn plugin_engine(plugin: &str, id: &str, rules: &[Value]) -> Engine {
    let set = RuleSet::from_sources(
        &PluginId::new(plugin).unwrap(),
        vec![category(id, rules)],
        &CompileOptions::default(),
    )
    .unwrap();
    Engine::new(vec![set], settings()).unwrap()
}

/// A substitution rule `swap` with `substitutions`.
fn swap_rule(substitutions: &Value) -> Value {
    rule(
        "swap",
        &json!({"kind": "substitution", "substitutions": substitutions}),
        &json!({}),
    )
}

fn swaps() -> Engine {
    engine(&[swap_rule(&json!({"leverage": "use", "make use of": "use"}))])
}

/// Lint `source` and fix it; return the fixed text, the number of fixes applied and the
/// number of findings that carried a fix.
fn fix(language: Language, source: &str) -> (String, usize, usize) {
    let (text, applied, offered, _) = fix_with(&swaps(), language, source);
    (text, applied, offered)
}

/// Lint `source` with `e` and fix it; return the fixed text, the number of fixes applied,
/// the number of findings that carried a fix and the number of findings.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn fix_with(e: &Engine, language: Language, source: &str) -> (String, usize, usize, usize) {
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    let offered = doc.findings.iter().filter(|f| f.fix().is_some()).count();
    let report = fix_document(e, &input, &doc, None).unwrap();
    (report.text, report.applied, offered, doc.findings.len())
}

/// The finding of `source` is reported, and it carries no fix, so the file stays as it is.
fn reported_with_no_fix(e: &Engine, language: Language, source: &str) {
    let (text, applied, offered, found) = fix_with(e, language, source);
    assert!(found > 0, "the finding is reported");
    assert_eq!((text.as_str(), applied, offered), (source, 0, 0));
}

/// The findings of `source` with the first one's fix replaced by one edit that writes `text`
/// over `start..end`.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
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
#[case::go_line(
    Language::Go,
    "package p\n\nvar x = 1 // we leverage it\n",
    "package p\n\nvar x = 1 // we use it\n"
)]
#[case::go_block(
    Language::Go,
    "package p\n\n/* we leverage it */\nfunc F() {}\n",
    "package p\n\n/* we use it */\nfunc F() {}\n"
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
#[case::go_doc_beside_space_tab_code(
    Language::Go,
    "// Package p does leverage.\n//\n// \tleverage()\npackage p\n",
    "// Package p does use.\n//\n// \tleverage()\npackage p\n"
)]
#[case::go_block_beside_space_tab_code(
    Language::Go,
    "/*\nPackage p does leverage.\n\n \tleverage()\n*/\npackage p\n",
    "/*\nPackage p does use.\n\n \tleverage()\n*/\npackage p\n"
)]
#[case::go_backtick_string(
    Language::Go,
    "package p\n\nvar s = `// leverage\n/* leverage */`\n\n// we leverage it\n",
    "package p\n\nvar s = `// leverage\n/* leverage */`\n\n// we use it\n"
)]
#[case::go_block_beside_code(
    Language::Go,
    "/*\nPackage p does leverage.\n\n\tleverage()\n*/\npackage p\n",
    "/*\nPackage p does use.\n\n\tleverage()\n*/\npackage p\n"
)]
#[case::go_comment_away_from_cgo(
    Language::Go,
    "package p\n\n// int f(void);\nimport \"C\"\n\n// we leverage it\nfunc F() {}\n",
    "package p\n\n// int f(void);\nimport \"C\"\n\n// we use it\nfunc F() {}\n"
)]
#[case::go_link_beside_prose(
    Language::Go,
    "// See [docs](leverage.md) and leverage it.\npackage p\n",
    "// See [docs](leverage.md) and use it.\npackage p\n"
)]
#[case::go_string_with_marker(
    Language::Go,
    "package p\n\nvar s = \"/* leverage */\" // we leverage\n",
    "package p\n\nvar s = \"/* leverage */\" // we use\n"
)]
#[case::go_crlf(
    Language::Go,
    "package p\r\n\r\n// we leverage\r\nfunc F() {}\r\n",
    "package p\r\n\r\n// we use\r\nfunc F() {}\r\n"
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

/// The Rust cases that a Rust fix must pass once the lint report contract allows Rust comment
/// fixes (slopvac-suh3.1). Until then a Rust comment gets no fix, so they fail.
#[rstest]
#[case::rust_line(
    Language::Rust,
    "fn f() {} // we leverage it\n",
    "fn f() {} // we use it\n"
)]
#[case::rust_block(
    Language::Rust,
    "/*\n * we leverage it\n */\nfn f() {}\n",
    "/*\n * we use it\n */\nfn f() {}\n"
)]
#[case::rust_outer_doc(
    Language::Rust,
    "/// we leverage it\nfn f() {}\n",
    "/// we use it\nfn f() {}\n"
)]
#[case::rust_inner_doc(Language::Rust, "//! we leverage it\n", "//! we use it\n")]
#[case::rust_block_doc(
    Language::Rust,
    "/** we leverage it */\nfn f() {}\n",
    "/** we use it */\nfn f() {}\n"
)]
#[case::rust_nested_block(
    Language::Rust,
    "/* a /* leverage */ leverage */\nfn f() {}\n",
    "/* a /* use */ use */\nfn f() {}\n"
)]
#[case::rust_raw_string(
    Language::Rust,
    "let s = r#\"a \" // leverage\"#; // we leverage it\n",
    "let s = r#\"a \" // leverage\"#; // we use it\n"
)]
#[case::rust_string_with_marker(
    Language::Rust,
    "let s = \"/* leverage */\"; // we leverage\n",
    "let s = \"/* leverage */\"; // we use\n"
)]
#[case::rust_inner_attribute(
    Language::Rust,
    "#! [allow(dead_code)] // we leverage\n",
    "#! [allow(dead_code)] // we use\n"
)]
#[case::rust_crlf(
    Language::Rust,
    "// we leverage\r\nfn f() {}\r\n",
    "// we use\r\nfn f() {}\r\n"
)]
#[case::rust_doc_beside_a_doc_test(
    Language::Rust,
    "/// Does leverage.\n///\n/// ```\n/// leverage();\n/// ```\nfn f() {}\n",
    "/// Does use.\n///\n/// ```\n/// leverage();\n/// ```\nfn f() {}\n"
)]
#[case::rust_link_beside_prose(
    Language::Rust,
    "// See [docs](leverage.md) and leverage it.\nfn f() {}\n",
    "// See [docs](leverage.md) and use it.\nfn f() {}\n"
)]
#[ignore = "slopvac-suh3.1: Rust comment fixes after 3.0"]
fn a_finding_in_a_rust_comment_is_fixed_once_rust_fixes_return(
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
#[case::go_inline_code("// Call `leverage()`.\npackage p\n")]
#[case::go_indented_code("// Package p.\n//\n//\tleverage()\npackage p\n")]
#[case::go_space_tab_code("// Package p.\n//\n// \tleverage()\npackage p\n")]
#[case::go_block_code("/*\nPackage p.\n\n\tleverage()\n*/\npackage p\n")]
fn code_in_a_doc_comment_is_not_fixed(#[case] source: &str) {
    reported_with_no_fix(&swaps(), Language::Go, source);
}

/// A match across a comment delimiter reports with no fix, so the file stays as it is.
#[rstest]
#[case::go_block_lines(Language::Go, "package p\n\n/* make use\n * of it */\n")]
#[case::go_line_comments(Language::Go, "package p\n\n// make use\n// of it\n")]
fn a_match_across_a_delimiter_gets_no_fix(#[case] language: Language, #[case] source: &str) {
    reported_with_no_fix(&swaps(), language, source);
}

/// A fix that leaves the comment text it starts in, or adds or removes a comment delimiter,
/// is refused, even when a caller built it.
#[rstest]
#[case::go_into_code(Language::Go, "package p\n\n// leverage\nfunc F() {}\n", 14, 25, "use")]
#[case::go_newline(Language::Go, "package p\n\n// we leverage it\n", 14, 22, "use\n")]
#[case::go_opens_a_block(Language::Go, "package p\n\n/* we leverage it */\n", 14, 22, "/* use")]
#[case::go_joins_a_slash(Language::Go, "package p\n\n/* leverage*/\n", 14, 22, "use /")]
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
/// refused: a directive, the cgo preamble, alone or in an import group, the output that
/// `go test` expects of an example, every line of its comment group, and a generated-file
/// marker, which `ast.IsGenerated` reads.
#[rstest]
#[case::generated_marker("// Code generated by leverage. DO NOT EDIT.\n\npackage p\n")]
#[case::generated_marker_crlf("// Code generated by leverage. DO NOT EDIT.\r\n\r\npackage p\r\n")]
#[case::generated_marker_in_a_group(
    "// Copyright 2024.\n// Code generated by leverage. DO NOT EDIT.\n\npackage p\n"
)]
#[case::generated_marker_after_a_comment(
    "/* note */ // Code generated by leverage. DO NOT EDIT.\n\npackage p\n"
)]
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
#[case::cgo_import_comment_across_lines(
    "package p\n\n// int leverage(void);\nimport /* note\n*/ \"C\"\n\nfunc F() { C.leverage() }\n"
)]
#[case::cgo_spec_after_a_comment_across_lines(
    "package p\n\nimport (\n\t// int leverage(void);\n\t/* note\n\t*/ \"C\"\n)\n"
)]
#[case::nolint("package p\n\n//nolint:leverage\nfunc F() {}\n")]
#[case::tool_directive("package p\n\n//lint:ignore leverage\nfunc F() {}\n")]
#[case::cgo_before_a_single_spec_group(
    "package p\n\n// int leverage(void);\nimport (\n\t\"C\"\n)\n"
)]
#[case::example_output("package p\n\nfunc ExampleF() {\n\t// Output: leverage\n}\n")]
#[case::example_output_below("package p\n\nfunc ExampleF() {\n\t// Output:\n\t// leverage\n}\n")]
#[case::example_output_lowercase("package p\n\nfunc ExampleF() {\n\t// output: leverage\n}\n")]
#[case::example_unordered_output(
    "package p\n\nfunc ExampleF() {\n\t// Unordered output:\n\t// a\n\t// leverage\n}\n"
)]
#[case::example_output_block("package p\n\nfunc ExampleF() {\n\t/*\nOutput: leverage\n*/\n}\n")]
#[case::example_output_after_an_empty_block(
    "package p\n\nfunc ExampleF() {\n\t// Output:\n\t/**/\n\t// leverage\n}\n"
)]
#[case::example_output_after_an_empty_line_comment(
    "package p\n\nfunc ExampleF() {\n\t// Output:\n\t//\n\t/* */ //\n\t// leverage\n}\n"
)]
fn a_go_comment_the_toolchain_reads_is_not_fixed(#[case] source: &str) {
    reported_with_no_fix(&swaps(), Language::Go, source);
    let at = source.find("leverage").unwrap();
    let e = swaps();
    let input = Input::comments("f", source, Language::Go);
    let doc = planted(Language::Go, source, at, at + 8, "use");
    assert_eq!(doc.findings.len(), 1);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!((report.text.as_str(), report.applied), (source, 0));
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// A built-in fix whose replacement would end the comment or break its line carries no fix in
/// the report, so the report offers only a fix that a fix run applies, and the file stays as
/// it is.
#[rstest]
#[case::go_opens_a_block(Language::Go, "package p\n\n/* we leverage it */\n", "/* use")]
#[case::go_breaks_a_line_comment(Language::Go, "package p\n\n// we leverage it\n", "use\nx")]
#[case::go_closes_a_block(Language::Go, "package p\n\n/* we leverage it */\n", "*/ use")]
fn a_report_carries_no_fix_that_a_fix_run_refuses(
    #[case] language: Language,
    #[case] source: &str,
    #[case] replacement: &str,
) {
    let e = engine(&[swap_rule(&json!({"leverage": replacement}))]);
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    assert!(doc.findings[0].fix().is_none(), "{:?}", doc.findings[0]);
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!((report.text.as_str(), report.applied), (source, 0));
}

/// A fix that would make a Go comment a directive or an example output line, or change a
/// comment's prefix, is not offered and not applied: the toolchain would read the new line.
#[rstest]
#[case::go_noinline("package p\n\n//leverage\nfunc F() {}\n", "go:noinline")]
#[case::build_constraint("package p\n\n// leverage\n\nfunc F() {}\n", "+build ignore")]
#[case::line_directive("package p\n\n//leverage\nvar x = 1\n", "line a.go:1")]
#[case::export("package p\n\nimport \"C\"\n\n//leverage\nfunc F() {}\n", "export F")]
#[case::example_output("package p\n\nfunc ExampleF() {\n\t// leverage: x\n}\n", "Output")]
#[case::unordered_output(
    "package p\n\nfunc ExampleF() {\n\t// leverage output: x\n}\n",
    "unordered"
)]
#[case::generated_marker_end("// Code generated by x. DO NOT leverage\n\npackage p\n", "EDIT.")]
#[case::generated_marker_start("// Code leverage by x. DO NOT EDIT.\n\npackage p\n", "generated")]
fn a_fix_that_makes_a_go_directive_is_refused(#[case] source: &str, #[case] replacement: &str) {
    let e = engine(&[swap_rule(&json!({ "leverage": replacement }))]);
    reported_with_no_fix(&e, Language::Go, source);
}

/// A fix that changes a Go generated-file marker so that `ast.IsGenerated` no longer reads it
/// is not offered, and a caller's fix of it is refused: `go fix` would then edit the file.
#[test]
fn a_fix_that_erases_a_go_generated_marker_is_refused() {
    let source = "// Code generated by tool. DO NOT EDIT.\n\npackage p\n";
    let e = engine(&[swap_rule(&json!({"generated": "produced"}))]);
    reported_with_no_fix(&e, Language::Go, source);
    let input = Input::comments("f", source, Language::Go);
    let mut doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 1);
    let at = source.find("generated").unwrap();
    let fix = Fix::new(vec![Edit {
        span: Span::new(at, at + 9).unwrap(),
        text: "produced".to_owned(),
    }])
    .unwrap();
    doc.findings[0] = doc.findings[0].clone().with_fix(Some(fix)).unwrap();
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!((report.text.as_str(), report.applied), (source, 0));
}

/// A file that the reader cannot read with certainty gets no fix at all: a lone CR, which
/// `rustc` and `go` read as comment text but the reader as a line end, a NUL, and an
/// unclosed string or comment. The finding still reports.
#[rstest]
#[case::go_lone_cr(Language::Go, "package p\n\n// note\r/*\nfunc leverage() {}\n// */\n")]
#[case::go_nul(Language::Go, "package p\n\n// we leverage it\nvar s = \"\0\"\n")]
#[case::go_unclosed_string(Language::Go, "package p\n\n// we leverage it\nvar s = \"open\n")]
#[case::go_unclosed_raw_string(Language::Go, "package p\n\n// we leverage it\nvar s = `open\n")]
#[case::go_unclosed_block(Language::Go, "package p\n\n// we leverage it\n/* open\n")]
#[case::go_syntax_error(Language::Go, "package p\n\n// we leverage it\nfunc F( {\n")]
fn a_file_the_reader_cannot_read_with_certainty_gets_no_fix(
    #[case] language: Language,
    #[case] source: &str,
) {
    reported_with_no_fix(&swaps(), language, source);
}

/// A fix that a caller built in a file that does not read cleanly is refused, and the report
/// counts it as unverified, for the `fix-comment-unverified` notice.
#[test]
fn a_planted_fix_in_an_uncertain_file_is_unverified() {
    let source = "package p\n\n// note\r/*\nfunc leverage() {}\n// */\n";
    let at = source.find("leverage").unwrap();
    let e = swaps();
    let input = Input::comments("f", source, Language::Go);
    let doc = planted(Language::Go, source, at, at + 8, "use");
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!((report.applied, report.unverified), (0, 1));
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// An indented code block in a Rust doc comment is a doc test: it stays, and the prose
/// beside it is fixed.
#[rstest]
#[case::line_doc(
    "/// Does leverage.\n///\n///     leverage();\nfn f() {}\n",
    "/// Does use.\n///\n///     leverage();\nfn f() {}\n"
)]
#[case::inner_doc(
    "//! Does leverage.\n//!\n//!\tleverage();\n",
    "//! Does use.\n//!\n//!\tleverage();\n"
)]
#[case::block_doc(
    "/**\n * Does leverage.\n *\n *     leverage();\n */\nfn f() {}\n",
    "/**\n * Does use.\n *\n *     leverage();\n */\nfn f() {}\n"
)]
// With no `*` on its lines, rustdoc unindents the lines of a block doc comment alone.
#[case::block_doc_without_stars(
    "/**\nDoes leverage.\n\n    leverage();\n*/\nfn f() {}\n",
    "/**\nDoes use.\n\n    leverage();\n*/\nfn f() {}\n"
)]
#[ignore = "slopvac-suh3.1: Rust comment fixes after 3.0"]
fn an_indented_rust_doc_test_is_not_fixed(#[case] source: &str, #[case] expected: &str) {
    let (text, applied, offered) = fix(Language::Rust, source);
    assert_eq!((text.as_str(), applied, offered), (expected, 1, 1));
}

/// Every one of many independent comment fixes is offered and applied.
#[rstest]
#[case(100)]
#[case(200)]
fn many_independent_fixes_all_apply(#[case] n: usize) {
    independent_fixes_all_apply(n);
}

/// [`many_independent_fixes_all_apply`] on 20,000 comment lines, which takes tens of seconds,
/// so it runs in the nightly tier (`.config/nextest.toml`).
#[test]
fn nightly_twenty_thousand_independent_fixes_all_apply() {
    independent_fixes_all_apply(20_000);
}

/// A Go file of `n` comment lines that each hold one fix: every fix is offered and applied.
fn independent_fixes_all_apply(n: usize) {
    let source = std::iter::once("package p\n\n".to_owned())
        .chain((0..n).map(|i| format!("// we leverage {i}\n")))
        .collect::<String>();
    let (text, applied, offered) = fix(Language::Go, &source);
    assert_eq!((applied, offered), (n, n));
    assert_eq!(text, source.replace("leverage", "use"));
}

/// In code-comment mode, a core rule keeps its fix only when the lint report contract lists
/// it: `core:prose-craft.versions` does; another core rule reports with no fix.
#[test]
fn only_a_listed_core_rule_fixes_a_comment() {
    let source = "package p\n\n// An older version.\nfunc F() {}\n";
    let listed = plugin_engine(
        "core",
        "prose-craft",
        &[{
            let mut r = swap_rule(&json!({ "older version": "earlier version" }));
            r["id"] = json!("versions");
            r
        }],
    );
    let (text, applied, offered, _) = fix_with(&listed, Language::Go, source);
    assert_eq!(
        (text.as_str(), applied, offered),
        ("package p\n\n// An earlier version.\nfunc F() {}\n", 1, 1)
    );
    let unlisted = plugin_engine(
        "core",
        "prose-craft",
        &[swap_rule(&json!({ "older version": "earlier version" }))],
    );
    reported_with_no_fix(&unlisted, Language::Go, source);
}

/// An engine of the core plugin whose `prose-craft.versions` rule writes "earlier version"
/// over "older version": a rule the contract lists, so its fix may apply in a comment.
fn versions() -> Engine {
    plugin_engine(
        "core",
        "prose-craft",
        &[{
            let mut r = swap_rule(&json!({ "older version": "earlier version" }));
            r["id"] = json!("versions");
            r
        }],
    )
}

/// The shipped `core:prose-craft.versions` rule in an engine of the core plugin.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn shipped_versions() -> Engine {
    let doc = common::read_json(
        &common::root().join("crates/slopvac-plugin-loader/core/categories/prose-craft.json"),
    );
    let rule = doc["rules"]
        .as_array()
        .expect("prose-craft.json lists rules")
        .iter()
        .find(|r| r["id"] == "versions")
        .expect("prose-craft.json has the versions rule")
        .clone();
    plugin_engine("core", "prose-craft", &[rule])
}

/// A Go `Example` output group that holds an empty block comment is one group for `go test`,
/// so its expected output `An older version` is held: the shipped rule reports it with
/// no fix and a fix run leaves the file byte for byte. With a blank line in place of `/**/`,
/// Go reads two groups, and the same rule fixes the line that is no longer output.
#[rstest]
#[case::one_group("\t/**/\n", "An older version")]
#[case::two_groups("\n", "An earlier version")]
fn a_go_example_output_after_an_empty_block_comment_is_not_fixed(
    #[case] between: &str,
    #[case] want: &str,
) {
    let source = format!(
        "package p\n\nimport \"fmt\"\n\nfunc ExampleF() {{\n\tfmt.Println(\"x\")\n\t// Output:\n{between}\t// An older version\n}}\n"
    );
    let (text, applied, offered, found) = fix_with(&shipped_versions(), Language::Go, &source);
    assert_eq!(found, 1);
    let fixed = want != "An older version";
    assert_eq!(
        (text, applied, offered),
        (
            source.replace("An older version", want),
            usize::from(fixed),
            usize::from(fixed)
        )
    );
}

/// The shipped versions rule turns no "or newer" or "or older" of a Go comment into an
/// "and" range, in any case: a digit before it need not be a version. The finding is
/// reported with no fix, and a fix run leaves the file byte for byte.
#[rstest]
#[case::numbered("// Read from shard 2 or older backups.")]
#[case::version("// Needs Node 18 or newer.")]
#[case::title("// Needs Node 18 Or Newer.")]
fn a_version_disjunction_in_a_go_comment_is_not_fixed(#[case] comment: &str) {
    let source = format!("package p\n\n{comment}\nfunc F() {{}}\n");
    let (text, applied, offered, found) = fix_with(&shipped_versions(), Language::Go, &source);
    assert_eq!((text, applied, offered, found), (source, 0, 0, 1));
}

/// The Go importer test quotes the exact error text its code searches for: the shipped
/// versions rule reports `'newer version'` in the comment with no fix, because a quote is
/// right beside the match, and a fix run leaves the file byte for byte. Without the quotes the
/// same comment is fixed.
#[rstest]
#[case::quoted("'newer version'", None)]
#[case::unquoted("newer version", Some("later version"))]
fn a_quoted_error_text_in_a_go_comment_is_not_fixed(
    #[case] quoted: &str,
    #[case] fixed: Option<&str>,
) {
    let source = format!(
        "package p\n\nimport \"strings\"\n\nfunc f(err error) bool {{\n\t// ok to fail if it fails \
         with a {quoted} error for select files\n\treturn strings.Contains(err.Error(), \"newer \
         version\")\n}}\n"
    );
    let (text, applied, offered, found) = fix_with(&shipped_versions(), Language::Go, &source);
    let want = fixed.map_or_else(
        || source.clone(),
        |to| source.replacen("newer version", to, 1),
    );
    let n = usize::from(fixed.is_some());
    assert_eq!((text, applied, offered, found), (want, n, n, 1));
}

/// A Rust comment lints but gets no fix: the lint report contract keeps Rust comments out of
/// `--fix` in this release (slopvac-suh3.1). A fix that a caller built is refused too.
#[test]
fn a_rust_comment_is_reported_with_no_fix() {
    reported_with_no_fix(
        &versions(),
        Language::Rust,
        "// An older version.\nfn f() {}\n",
    );
    let source = "// we leverage it\nfn f() {}\n";
    let at = source.find("leverage").unwrap();
    let e = swaps();
    let input = Input::comments("f", source, Language::Rust);
    let doc = planted(Language::Rust, source, at, at + 8, "use");
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!((report.text.as_str(), report.applied), (source, 0));
    assert_eq!(report.skipped[0].reason, SkipReason::Protected);
}

/// The Rust fixes that need a reader that reads Rust as `rustc` and `rustdoc` do
/// (slopvac-suh3.1): each source holds one real comment to fix and text that only looks like
/// one. In a doc test, the line is `assert_eq!("an older version here", concat!("an older ",
/// "version here"));`, whose match lies away from its quotes, so only the doc test guard can
/// keep it.
#[rstest]
// Rust reads `r#"…"#` after a U+200E (Rust whitespace) as one raw string, so the `//` in
// it is string text.
#[case::raw_string_after_a_non_ascii_byte(
    "fn main() {\n    let s = \u{200e}r#\"first\" // an older version\n\" second\"#;\n}\n// An older version.\n",
    "fn main() {\n    let s = \u{200e}r#\"first\" // an older version\n\" second\"#;\n}\n// An earlier version.\n"
)]
// The OS passes the shebang line to the interpreter: it is not a comment.
#[case::shebang(
    "#!/opt/bin/dispatcher older version\n// an older version\nfn main() {}\n",
    "#!/opt/bin/dispatcher older version\n// an earlier version\nfn main() {}\n"
)]
// rustdoc joins the doc attributes of one item, so the `///` line is doc test code.
#[case::doc_test_across_doc_attributes(
    "#[doc = \"```rust\"]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[doc = \"```\"]\nfn f() {}\n// An older version.\n",
    "#[doc = \"```rust\"]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[doc = \"```\"]\nfn f() {}\n// An earlier version.\n"
)]
// rustc gives an inline module's inner doc to the item its outer doc attribute documents.
#[case::doc_test_across_an_inline_module(
    "#[doc = \"```rust\"]\npub mod m {\n//! assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n}\n// An older version.\n",
    "#[doc = \"```rust\"]\npub mod m {\n//! assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n}\n// An earlier version.\n"
)]
// A module file's inner doc joins the outer doc of its `mod m;` in another file, such as
// `#[doc = "```rust"] pub mod m;`, which a fix of this file cannot see.
#[case::doc_test_across_a_module_file(
    "//! assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\npub fn f() {}\n// An older version.\n",
    "//! assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\npub fn f() {}\n// An earlier version.\n"
)]
// A macro can put a doc attribute before the doc comment of the item it is given.
#[case::doc_test_across_a_macro_expansion(
    "macro_rules! d { ($($i:tt)*) => { #[doc = \"```rust\"] $($i)* } }\nd! {\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\npub fn f() {}\n}\n// An older version.\n",
    "macro_rules! d { ($($i:tt)*) => { #[doc = \"```rust\"] $($i)* } }\nd! {\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\npub fn f() {}\n}\n// An earlier version.\n"
)]
// rustc resolves the raw path segment `r#doc` to `doc`.
#[case::doc_test_across_raw_doc_attributes(
    "#[r#doc = \"```rust\"]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[r#doc = \"```\"]\npub fn f() {}\n// An older version.\n",
    "#[r#doc = \"```rust\"]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[r#doc = \"```\"]\npub fn f() {}\n// An earlier version.\n"
)]
#[case::doc_test_across_raw_doc_attributes_in_cfg_attr(
    "#[cfg_attr(all(), r#doc = \"```rust\")]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[cfg_attr(all(), r#doc = \"```\")]\npub fn f() {}\n// An older version.\n",
    "#[cfg_attr(all(), r#doc = \"```rust\")]\n/// assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n#[cfg_attr(all(), r#doc = \"```\")]\npub fn f() {}\n// An earlier version.\n"
)]
// rustdoc joins block and line doc comments into one Markdown text, where the fence in the
// block quote opens a doc test.
#[case::doc_test_in_a_block_quote_across_block_and_line_docs(
    "/** > ```rust */\n/// > assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n/** > ``` */\npub fn f() {}\n// An older version.\n",
    "/** > ```rust */\n/// > assert_eq!(\"an older version here\", concat!(\"an older \", \"version here\"));\n/** > ``` */\npub fn f() {}\n// An earlier version.\n"
)]
// A Cargo script's frontmatter is TOML: its `//` line is text of the package description.
#[case::cargo_script_frontmatter(
    "---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An older version.\n",
    "---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An earlier version.\n"
)]
#[case::cargo_script_frontmatter_after_a_byte_order_mark(
    "\u{feff}---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An older version.\n",
    "\u{feff}---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An earlier version.\n"
)]
#[case::cargo_script_frontmatter_after_a_shebang(
    "#!/usr/bin/env cargo\n---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An older version.\n",
    "#!/usr/bin/env cargo\n---cargo\n[package]\ndescription = \"\"\"first\"\n// An older version.\n\"last\"\"\"\n---\nfn main() {}\n// An earlier version.\n"
)]
#[ignore = "slopvac-suh3.1: Rust comment fixes after 3.0"]
fn a_rust_fix_edits_only_what_rustc_reads_as_a_comment(
    #[case] source: &str,
    #[case] expected: &str,
) {
    let (text, applied, offered, _) = fix_with(&versions(), Language::Rust, source);
    assert_eq!((text.as_str(), applied, offered), (expected, 1, 1));
}

/// A fix that turns Rust doc prose into a code fence would make rustdoc run the lines after
/// it as a doc test, so it is refused, while a fix elsewhere in the file applies.
#[test]
#[ignore = "slopvac-suh3.1: Rust comment fixes after 3.0"]
fn a_rust_fix_that_opens_a_doc_test_is_refused() {
    let e = engine(&[swap_rule(
        &json!({"open": "```", "older version": "earlier version"}),
    )]);
    let source = "/// > open\n/// > this is not Rust.\npub fn f() {}\n// An older version.\n";
    let (text, applied, offered, _) = fix_with(&e, Language::Rust, source);
    assert_eq!(
        (text.as_str(), applied, offered),
        (
            "/// > open\n/// > this is not Rust.\npub fn f() {}\n// An earlier version.\n",
            1,
            1
        )
    );
}

/// `n` Go comments `// a` and `// leverage harness x`, each before a `var`. Writing `unordered` over
/// `leverage` or `output:` over `harness` passes every check of one fix alone, but the two
/// together make the example output line `// unordered output: x`, which only the whole-file
/// check of the pair sees: each pair fails together and costs checks to isolate.
fn pairs(n: usize) -> String {
    (0..n)
        .map(|i| format!("// a\n// leverage harness x\nvar v{i} = {i}\n"))
        .collect::<Vec<_>>()
        .concat()
}

/// How many failing pairs the budget tests plant: enough that isolating them costs more
/// whole-file checks than the budget, and few enough that the file is small.
const PAIRS: usize = 40;

/// When the whole-file checks of a fix run on a Go file run out, the file keeps every byte:
/// no fix applies, not even the `utilize` fix, which holds on its own. Isolating the
/// [`PAIRS`] failing pairs ([`pairs`]) costs more checks than the budget.
#[test]
fn a_file_whose_checks_run_out_keeps_every_byte() {
    let source = format!("package p\n\n// we utilize\n{}", pairs(PAIRS));
    let e = engine(&[swap_rule(&json!({
        "utilize": "use", "leverage": "use", "harness": "use"
    }))]);
    let input = Input::comments("f", &source, Language::Go);
    let mut doc = e.lint(&input).unwrap();
    assert_eq!(doc.findings.len(), 2 * PAIRS + 1);
    // The report path drops the failing pairs itself, so the fix run gets them as a caller
    // builds them.
    for finding in &mut doc.findings[1..] {
        let edit = finding.fix().unwrap().edits()[0].clone();
        let text = if finding.matched_text() == "leverage" {
            "unordered"
        } else {
            "output:"
        };
        let fix = Fix::new(vec![Edit {
            text: text.to_owned(),
            ..edit
        }])
        .unwrap();
        *finding = finding.clone().with_fix(Some(fix)).unwrap();
    }
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(report.text, source);
    assert_eq!(report.applied, 0);
    assert!(report.unverified > 0, "{}", report.unverified);
}

/// The report drops every fix of a file whose checks run out, the ones of an earlier round
/// too, so `--fix` keeps every byte. Two rules match each word: the fixes of `a` write `use`
/// and pass in one round, and those of `b`, which overlap them, fail in pairs ([`pairs`]) in
/// the next round until the budget runs out.
#[test]
fn a_report_whose_checks_run_out_offers_no_fix() {
    let source = format!("package p\n\n{}", pairs(PAIRS));
    let swap = |id: &str, substitutions: &Value| {
        rule(
            id,
            &json!({"kind": "substitution", "substitutions": substitutions}),
            &json!({}),
        )
    };
    let e = engine(&[
        swap("a", &json!({"leverage": "use", "harness": "use"})),
        swap("b", &json!({"leverage": "unordered", "harness": "output:"})),
    ]);
    let (text, applied, offered, found) = fix_with(&e, Language::Go, &source);
    assert_eq!(
        (text.as_str(), applied, offered, found),
        (source.as_str(), 0, 0, 4 * PAIRS)
    );
}

/// Two fixes whose edits overlap can each be reported, as each holds on its own, but a fix
/// run applies only the first: report eligibility is per fix, not a promise that every
/// reported fix applies together.
#[test]
fn of_two_overlapping_fixes_a_fix_run_applies_the_first() {
    let source = "package p\n\n// we make use of it\n";
    let e = engine(&[
        rule(
            "a",
            &json!({"kind": "substitution", "substitutions": {"make use": "employ"}}),
            &json!({}),
        ),
        rule(
            "b",
            &json!({"kind": "substitution", "substitutions": {"use of": "of"}}),
            &json!({}),
        ),
    ]);
    let input = Input::comments("f", source, Language::Go);
    let doc = e.lint(&input).unwrap();
    let offered = doc.findings.iter().filter(|f| f.fix().is_some()).count();
    let report = fix_document(&e, &input, &doc, None).unwrap();
    assert_eq!(offered, 2);
    assert_eq!(report.applied, 1);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].reason, SkipReason::Overlap);
    assert_eq!(report.text, "package p\n\n// we employ of it\n");
}

/// The Go grammar is looser than the compiler: it accepts a statement at the top level, so
/// a file that does not compile but parses still gets its comment fixes. A grammar error,
/// as in `func F( {`, keeps every byte.
#[test]
fn a_go_file_the_grammar_accepts_is_fixed_though_it_does_not_compile() {
    let source = "package p\n\nprintln(\"x\") // an older version\n";
    let (text, applied, offered, _) = fix_with(&versions(), Language::Go, source);
    assert_eq!(
        (text.as_str(), applied, offered),
        ("package p\n\nprintln(\"x\") // an earlier version\n", 1, 1)
    );
    reported_with_no_fix(
        &versions(),
        Language::Go,
        "package p\n\n// older version\nfunc F( {\n",
    );
    // The grammar reads an unclosed `/*` after an operand as a division and a dereference.
    let (text, applied, _, _) = fix_with(
        &versions(),
        Language::Go,
        "package p\n\n// an older version\nvar x = 1 /* open\n",
    );
    assert_eq!(
        (text.as_str(), applied),
        ("package p\n\n// an earlier version\nvar x = 1 /* open\n", 1)
    );
}
