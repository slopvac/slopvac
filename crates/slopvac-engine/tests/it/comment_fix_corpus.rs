//! A differential check of comment-mode fixes over adversarial Rust and Go files. Each file is
//! linted and fixed with rules whose replacements are safe, break a line, add a comment
//! delimiter or make a Go directive. A second lexer, written here apart from
//! `slopvac-comments`, cuts each file into code and comments. The check asserts that:
//!
//! - the code bytes of the fixed file equal those of the original;
//! - a file this lexer cannot read to the end keeps every byte;
//! - a second fix run changes nothing;
//! - a Rust file keeps every byte, as no Rust comment gets a fix (slopvac-suh3.1).

use crate::common::{category, rule, settings};
use rstest::rstest;
use serde_json::json;
use slopvac_comments::Language;
use slopvac_engine::{Engine, Input, fix_document};
use slopvac_model::PackId;
use slopvac_rules::{CompileOptions, RuleSet};

/// An engine of the plugin pack `acme` whose substitutions write safe text and unsafe text.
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
        &PackId::new("acme").unwrap(),
        vec![category("cat", &rules)],
        &CompileOptions::default(),
    )
    .unwrap();
    Engine::new(vec![set], settings()).unwrap()
}

/// What the independent lexer makes of a file: the code bytes, each comment cut to one NUL,
/// or `None` when it cannot read the file to the end with certainty.
fn code(source: &str, language: Language) -> Option<Vec<u8>> {
    let b = source.as_bytes();
    let lone_cr = |i: usize| b[i] == b'\r' && b.get(i + 1) != Some(&b'\n');
    if b.contains(&0) || (0..b.len()).any(lone_cr) {
        return None;
    }
    let is_rust = language == Language::Rust;
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let len = if b[i..].starts_with(b"//") {
            line_comment(b, i)
        } else if b[i..].starts_with(b"/*") {
            block_comment(b, i, is_rust)?
        } else {
            0
        };
        if len > 0 {
            out.push(0);
            i += len;
            continue;
        }
        let len = literal(b, i, is_rust).unwrap_or(Some(1))?;
        out.extend_from_slice(&b[i..i + len]);
        i += len;
    }
    Some(out)
}

/// The length of the line comment at `i`, up to its LF or the CR of a CRLF.
fn line_comment(b: &[u8], i: usize) -> usize {
    let end = b[i..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |n| i + n);
    let end = if end > i && b[end - 1] == b'\r' {
        end - 1
    } else {
        end
    };
    end - i
}

/// The length of the block comment at `i`, nested in Rust, or `None` when it does not close.
fn block_comment(b: &[u8], i: usize, nested: bool) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = i;
    while j < b.len() {
        let open = b[j..].starts_with(b"/*") && (depth == 0 || nested);
        let close = b[j..].starts_with(b"*/");
        depth = depth + usize::from(open) - usize::from(close && !open);
        j += if open || close { 2 } else { 1 };
        if close && !open && depth == 0 {
            return Some(j - i);
        }
    }
    None
}

/// The length of the literal that starts at `i` with closer `end`, or `None` when it does
/// not close. `escapes` lets a backslash take the next byte.
fn closing(b: &[u8], i: usize, from: usize, end: &[u8], escapes: bool) -> Option<usize> {
    let mut j = from;
    while j < b.len() {
        if escapes && b[j] == b'\\' {
            j += 2;
        } else if b[j..].starts_with(end) {
            return Some(j + end.len() - i);
        } else {
            j += 1;
        }
    }
    None
}

/// The literal at `i`: `None` when none starts there, `Some(None)` when it does not close,
/// and `Some(Some(len))` otherwise.
#[expect(
    clippy::option_option,
    reason = "test code: the outer option says a literal starts, the inner one that it closes"
)]
fn literal(b: &[u8], i: usize, rust: bool) -> Option<Option<usize>> {
    if rust && let Some(raw) = raw_string(b, i) {
        return Some(raw);
    }
    match (b[i], rust) {
        (b'"', _) => Some(closing(b, i, i + 1, b"\"", true)),
        (b'`', false) => Some(closing(b, i, i + 1, b"`", false)),
        (b'\'', false) => Some(closing(b, i, i + 1, b"'", true)),
        (b'\'', true) => rust_char(b, i).map(Some),
        _ => None,
    }
}

/// A Rust raw string at `i`, as [`literal`] reports one.
#[expect(
    clippy::option_option,
    reason = "test code: the outer option says a literal starts, the inner one that it closes"
)]
fn raw_string(b: &[u8], i: usize) -> Option<Option<usize>> {
    if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
        return None;
    }
    let p = match &b[i..] {
        [b'r', ..] => 1,
        [b'b' | b'c', b'r', ..] => 2,
        _ => return None,
    };
    let h = b[i + p..].iter().take_while(|&&c| c == b'#').count();
    if b.get(i + p + h) != Some(&b'"') {
        return None;
    }
    let mut end = vec![b'"'];
    end.extend(std::iter::repeat_n(b'#', h));
    Some(closing(b, i, i + p + h + 1, &end, false))
}

/// The length of a Rust char literal at `i`: `'\..'` or one character and `'`. `None` is a
/// lifetime.
fn rust_char(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i + 1) == Some(&b'\\') {
        return closing(b, i, i + 3, b"'", false);
    }
    let ch = std::str::from_utf8(&b[i + 1..]).ok()?.chars().next()?;
    (b.get(i + 1 + ch.len_utf8()) == Some(&b'\'')).then_some(ch.len_utf8() + 2)
}

/// Lint `source` and fix it once.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn fixed(e: &Engine, source: &str, language: Language) -> String {
    let input = Input::comments("f", source, language);
    let doc = e.lint(&input).unwrap();
    fix_document(e, &input, &doc, None).unwrap().text
}

/// Each file of the corpus, Go when it has a `package` clause, Rust otherwise.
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
#[case::go_line("package p\n\nvar x = 1 // leverage utilize\n")]
#[case::go_raw_backslash("package p\n\nvar a = `x\\`\nvar b = `// leverage`\n// leverage\n")]
#[case::go_raw_comment_markers("package p\n\nvar s = `/* leverage */ // utilize`\n// facilitate\n")]
#[case::go_rune("package p\n\nvar r = '\\'' // leverage\nvar q = '/' // utilize\n")]
#[case::go_go_directive("package p\n\n//go:noinline leverage\nfunc F() {}\n")]
#[case::go_made_directive("package p\n\n//harness\nfunc F() {}\n")]
#[case::go_line_directive("package p\n\n//line leverage.go:1\nvar x = 1\n")]
#[case::go_export("package p\n\nimport \"C\"\n\n//export leverage\nfunc F() {}\n")]
#[case::go_build("// +build leverage\n\npackage p\n")]
#[case::go_made_build("// robust\n\npackage p\n")]
#[case::go_go_build("//go:build leverage\n\npackage p\n")]
#[case::go_cgo_single("package p\n\n// int leverage(void);\nimport \"C\"\n")]
#[case::go_cgo_multiline_import("package p\n\n// int leverage(void);\nimport /* x\n*/ \"C\"\n")]
#[case::go_cgo_group("package p\n\nimport (\n\t// int leverage(void);\n\t\"C\"\n)\n")]
#[case::go_cgo_block(
    "package p\n\n/*\n#cgo LDFLAGS: -lleverage\nint leverage(void);\n*/\nimport \"C\"\n"
)]
#[case::go_struct_tag("package p\n\ntype T struct {\n\tA int `json:\"a\"` // leverage\n}\n")]
#[case::go_embed("package p\n\nimport _ \"embed\"\n\n//go:embed leverage.txt\nvar s string\n")]
#[case::go_generics("package p\n\n// leverage\nfunc F[T any](x T) T { return x } // utilize\n")]
#[case::go_crlf("package p\r\n\r\n// leverage\r\nfunc F() {}\r\n")]
#[case::go_lone_cr("package p\n\n// note\r/*\nfunc leverage() {}\n// */\n")]
#[case::go_no_newline("package p\n\n// leverage")]
#[case::go_syntax_error("package p\n\n// leverage\nfunc F( {\n")]
#[case::go_doc_code("// Package p does leverage.\n//\n//\tleverage()\npackage p\n")]
fn a_fix_changes_no_code_and_is_idempotent(#[case] source: &str) {
    let language = if source.contains("package p") {
        Language::Go
    } else {
        Language::Rust
    };
    let e = engine();
    let once = fixed(&e, source, language);
    if language == Language::Rust {
        // A Rust comment gets no fix until the Rust reader is total (slopvac-suh3.1).
        assert_eq!(once, source, "a Rust file keeps every byte");
        return;
    }
    match code(source, language) {
        Some(code_before) => {
            assert_eq!(code(&once, language), Some(code_before), "{once:?}");
        }
        None => assert_eq!(once, source, "a file read with doubt keeps every byte"),
    }
    assert_eq!(
        fixed(&e, &once, language),
        once,
        "a second run changes nothing"
    );
}

/// The corpus engine fixes a plain comment, so the corpus checks fixes that apply.
#[test]
fn the_corpus_engine_fixes_a_plain_comment() {
    let e = engine();
    assert_eq!(
        fixed(&e, "package p\n\nvar x = 1 // leverage\n", Language::Go),
        "package p\n\nvar x = 1 // use\n"
    );
}
