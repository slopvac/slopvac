//! Comment-mode fixes over adversarial Rust and Go files. Each file is linted and fixed with
//! rules whose replacements are safe, break a line, add a comment delimiter or make a Go
//! directive. The check asserts that:
//!
//! - a Go file becomes exactly the file its case names, and a second fix run changes nothing;
//! - a Rust file keeps every byte, as no Rust comment gets a fix (slopvac-suh3.1).

use crate::common::{category, rule, settings};
use rstest::rstest;
use serde_json::json;
use slopvac_comments::Language;
use slopvac_engine::{Engine, Input, fix_document};
use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

/// An engine of the plugin plugin `acme` whose substitutions write safe text and unsafe text.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn engine() -> Engine {
    let swap = |id: &str, from: &str, to: &str| {
        rule(
            id,
            &json!({"kind": "substitution", "substitutions": {from: to}}),
            &json!({}),
        )
    };
    let rules = [
        swap("safe", "leverage", "use"),
        swap("closes", "utilize", "use */ x"),
        swap("opens", "facilitate", "help /* x"),
        swap("directive", "harness", "go:noinline"),
        swap("constraint", "robust", "+build ignore"),
        swap("splits", "seamless", "a\nb"),
    ];
    let set = RuleSet::from_sources(
        &PluginId::new("acme").unwrap(),
        vec![category("cat", &rules)],
        &CompileOptions::default(),
    )
    .unwrap();
    Engine::new(vec![set], settings()).unwrap()
}

/// Lint `source` and fix it once.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn fixed(e: &Engine, source: &str, language: Language) -> String {
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    fix_document(e, &input, &doc, None).unwrap().text
}

/// A Rust file of the corpus keeps every byte: a Rust comment gets no fix until the Rust
/// reader is total (slopvac-suh3.1).
#[rstest]
#[case::rust_line("fn f() {} // leverage utilize\n")]
#[case::rust_raw_hash("let s = r#\"// leverage\"#; // leverage\n")]
#[case::rust_raw_two_hashes("let s = r##\"a \"# // leverage\"##; /* facilitate */\n")]
#[case::rust_byte_raw("let s = br\"/* leverage\"; // utilize it\n")]
#[case::rust_byte_string("let s = b\"// leverage\\\"\"; // seamless\n")]
#[case::rust_c_string("let s = c\"/* leverage\"; // leverage\n")]
#[case::rust_nested("/* a /* leverage */ utilize */ fn f() {}\n")]
#[case::rust_deep_nested("/* /* /* leverage */ */ facilitate */\nfn f() {}\n")]
#[case::rust_doc_attr("#[doc = \"// leverage\"]\n/// leverage it\nfn f() {}\n")]
#[case::rust_doc_attr_block("#[doc = \"/* leverage\"]\nfn f() {} // leverage */\n")]
#[case::rust_lifetime("fn f<'a>(x: &'a str) -> &'a str { x } // leverage\n")]
#[case::rust_char_quote("let c = '\"'; // leverage \"\n")]
#[case::rust_char_escape("let c = '\\''; // leverage\nlet d = '/'; // utilize\n")]
#[case::rust_char_unicode("let c = '\\u{2F}'; // leverage\n")]
#[case::rust_macro_rules("macro_rules! m { ($x:expr) => { /* leverage */ $x }; } // harness\n")]
#[case::rust_crlf("// leverage\r\nfn f() {}\r\n/* utilize */\r\n")]
#[case::rust_lone_cr("// note\r/*\nfn leverage() {}\n// */\nfn main() { leverage(); }\n")]
#[case::rust_bom("\u{feff}// leverage\nfn f() {}\n")]
#[case::rust_nul("// leverage\nconst S: &str = \"\0\";\n")]
#[case::rust_unicode("// leverage — ünïcode 😀 utilize\nfn f() {} /* 漢字 leverage */\n")]
#[case::rust_no_newline("fn f() {} // leverage")]
#[case::rust_code_and_comment("let x = 1; /* leverage */ let y = 2; // utilize\n")]
#[case::rust_shebang_attr("#![allow(dead_code)] // leverage\nfn f() {}\n")]
#[case::rust_doc_test(
    "/// leverage\n///\n/// ```\n/// leverage();\n/// ```\n///\n///     leverage();\nfn f() {}\n"
)]
#[case::rust_unclosed_block("// leverage\nfn f() {} /* leverage\n")]
#[case::rust_unclosed_raw("// leverage\nlet s = r#\"leverage\n")]
#[case::rust_seamless_split("// a seamless b\nfn f() {}\n")]
fn a_rust_file_keeps_every_byte(#[case] source: &str) {
    assert_eq!(fixed(&engine(), source, Language::Rust), source);
}

/// Each Go file of the corpus becomes exactly `expected`, or keeps every byte when that is
/// `None`, and a second fix run changes nothing.
#[rstest]
#[case::go_line(
    "package p\n\nvar x = 1 // we leverage utilize\n",
    Some("package p\n\nvar x = 1 // we use utilize\n")
)]
#[case::go_raw_backslash(
    "package p\n\nvar a = `x\\`\nvar b = `// we leverage`\n// we leverage\n",
    Some("package p\n\nvar a = `x\\`\nvar b = `// we leverage`\n// we use\n")
)]
#[case::go_raw_comment_markers(
    "package p\n\nvar s = `/* leverage */ // utilize`\n// facilitate\n",
    None
)]
#[case::go_rune(
    "package p\n\nvar r = '\\'' // we leverage\nvar q = '/' // utilize\n",
    Some("package p\n\nvar r = '\\'' // we use\nvar q = '/' // utilize\n")
)]
#[case::go_go_directive("package p\n\n//go:noinline leverage\nfunc F() {}\n", None)]
#[case::go_made_directive("package p\n\n//harness\nfunc F() {}\n", None)]
#[case::go_line_directive("package p\n\n//line leverage.go:1\nvar x = 1\n", None)]
#[case::go_export("package p\n\nimport \"C\"\n\n//export leverage\nfunc F() {}\n", None)]
#[case::go_build("// +build leverage\n\npackage p\n", None)]
#[case::go_made_build("// robust\n\npackage p\n", None)]
#[case::go_go_build("//go:build leverage\n\npackage p\n", None)]
#[case::go_cgo_single("package p\n\n// int leverage(void);\nimport \"C\"\n", None)]
#[case::go_cgo_multiline_import(
    "package p\n\n// int leverage(void);\nimport /* x\n*/ \"C\"\n",
    None
)]
#[case::go_cgo_group("package p\n\nimport (\n\t// int leverage(void);\n\t\"C\"\n)\n", None)]
#[case::go_cgo_block(
    "package p\n\n/*\n#cgo LDFLAGS: -lleverage\nint leverage(void);\n*/\nimport \"C\"\n",
    None
)]
#[case::go_struct_tag(
    "package p\n\ntype T struct {\n\tA int `json:\"a\"` // we leverage\n}\n",
    Some("package p\n\ntype T struct {\n\tA int `json:\"a\"` // we use\n}\n")
)]
#[case::go_embed(
    "package p\n\nimport _ \"embed\"\n\n//go:embed leverage.txt\nvar s string\n",
    None
)]
#[case::go_generics(
    "package p\n\n// we leverage\nfunc F[T any](x T) T { return x } // utilize\n",
    Some("package p\n\n// we use\nfunc F[T any](x T) T { return x } // utilize\n")
)]
#[case::go_crlf(
    "package p\r\n\r\n// we leverage\r\nfunc F() {}\r\n",
    Some("package p\r\n\r\n// we use\r\nfunc F() {}\r\n")
)]
#[case::go_lone_cr("package p\n\n// note\r/*\nfunc leverage() {}\n// */\n", None)]
#[case::go_no_newline("package p\n\n// we leverage", Some("package p\n\n// we use"))]
#[case::go_syntax_error("package p\n\n// we leverage\nfunc F( {\n", None)]
#[case::go_doc_code(
    "// Package p does leverage.\n//\n//\tleverage()\npackage p\n",
    Some("// Package p does use.\n//\n//\tleverage()\npackage p\n")
)]
#[case::go_doc_space_tab_code(
    "// Package p does leverage.\n//\n// \tleverage()\npackage p\n",
    Some("// Package p does use.\n//\n// \tleverage()\npackage p\n")
)]
#[case::go_example_output(
    "package p\n\n// ExampleF does leverage.\nfunc ExampleF() {\n\t// Output: leverage\n}\n",
    Some("package p\n\n// ExampleF does use.\nfunc ExampleF() {\n\t// Output: leverage\n}\n")
)]
fn a_go_file_is_fixed_as_expected_and_idempotently(
    #[case] source: &str,
    #[case] expected: Option<&str>,
) {
    let e = engine();
    let once = fixed(&e, source, Language::Go);
    assert_eq!(once, expected.unwrap_or(source));
    assert_eq!(
        fixed(&e, &once, Language::Go),
        once,
        "a second run changes nothing"
    );
}

/// The corpus engine fixes a plain comment, so the corpus checks fixes that apply.
#[test]
fn the_corpus_engine_fixes_a_plain_comment() {
    let e = engine();
    assert_eq!(
        fixed(&e, "package p\n\nvar x = 1 // we leverage\n", Language::Go),
        "package p\n\nvar x = 1 // we use\n"
    );
}
