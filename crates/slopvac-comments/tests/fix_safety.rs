//! Which languages a fix may edit, and which files the reader reads with certainty.

use rstest::rstest;
use slopvac_comments::{Language, extract, reads_cleanly};

/// Go is fix-safe only in a build with its grammar: the fallback lexer reads a backslash in
/// a Go raw string as an escape. Rust is not: the check that reads a fixed file again uses
/// the same lexer, which is not total for Rust (slopvac-suh3.1).
#[test]
fn go_is_fix_safe_only_with_its_grammar() {
    assert!(!Language::Rust.fix_safe());
    assert_eq!(Language::Go.fix_safe(), cfg!(feature = "lang-go"));
}

/// A raw string that ends in a backslash, then a second raw string that holds `// leverage`.
/// The grammar reads no comment in it. The fallback lexer misses the first closing backtick
/// and reads the second string as a comment, which is why it never fixes Go.
#[test]
fn a_go_raw_string_that_ends_in_a_backslash() -> Result<(), slopvac_comments::ExtractError> {
    let source = "package p\n\nvar a = `x\\`\nvar b = `// leverage`\n";
    let texts: Vec<String> = extract(Language::Go, source)?
        .iter()
        .map(|f| f.text().to_owned())
        .collect();
    if cfg!(feature = "lang-go") {
        assert_eq!(texts, Vec::<String>::new());
    } else {
        assert!(texts.iter().any(|t| t.contains("leverage")), "{texts:?}");
    }
    Ok(())
}

/// A file reads cleanly unless it holds a NUL, a lone CR or an unclosed string or comment.
#[rstest]
#[case::plain(Language::Rust, "// a\nfn f() {}\n", true)]
#[case::crlf(Language::Rust, "// a\r\nfn f() {}\r\n", true)]
#[case::raw_string(Language::Rust, "let s = r#\"/* \"#; // a\n", true)]
#[case::nested(Language::Rust, "/* a /* b */ c */\n", true)]
#[case::lifetime(Language::Rust, "fn f<'a>(x: &'a u8) {}\n", true)]
#[case::lone_cr(Language::Rust, "// a\r/*\nfn f() {}\n// */\n", false)]
#[case::nul(Language::Rust, "// a\nconst S: &str = \"\0\";\n", false)]
#[case::unclosed_string(Language::Rust, "let s = \"open;\n", false)]
#[case::unclosed_raw_string(Language::Rust, "let s = r#\"open\"; // a\n", false)]
#[case::unclosed_block(Language::Rust, "fn f() {} /* open /* */\n", false)]
#[case::go_plain(Language::Go, "package p\n\n// a\nfunc F() {}\n", true)]
#[case::go_lone_cr(Language::Go, "package p\n\n// a\r/*\nfunc F() {}\n// */\n", false)]
fn a_file_reads_cleanly_unless_the_reader_has_a_doubt(
    #[case] language: Language,
    #[case] source: &str,
    #[case] clean: bool,
) -> Result<(), slopvac_comments::ExtractError> {
    assert_eq!(reads_cleanly(language, source)?, clean);
    Ok(())
}

/// A Go syntax error is a doubt for the grammar. The grammar is looser than the compiler: a
/// statement at the top level is no doubt, though `go build` rejects it.
#[cfg(feature = "lang-go")]
#[test]
fn a_go_syntax_error_does_not_read_cleanly() -> Result<(), slopvac_comments::ExtractError> {
    assert!(!reads_cleanly(Language::Go, "package p\n\nfunc F( {\n")?);
    assert!(reads_cleanly(
        Language::Go,
        "package p\n\nprintln(\"x\") // a\n"
    )?);
    Ok(())
}
