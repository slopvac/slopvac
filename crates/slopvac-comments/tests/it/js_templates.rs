//! JavaScript and TypeScript template literals, and the constructs the lexer still misreads.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::common;

use common::pairs_lexical;
use rstest::rstest;
use slopvac_comments::CommentKind::{Block, Line};
use slopvac_comments::{CommentKind, Language};

fn texts(language: Language, source: &str) -> Vec<(CommentKind, String)> {
    pairs_lexical(language, source)
}

fn line(text: &str) -> (CommentKind, String) {
    (Line, text.to_owned())
}

#[test]
fn comment_markers_in_a_template_string_are_text() {
    for language in [Language::JavaScript, Language::TypeScript, Language::Tsx] {
        let got = texts(language, "const a = `// no /* no */`; // yes\n");
        assert_eq!(got, vec![line("yes")], "{language:?}");
    }
}

#[test]
fn a_comment_inside_an_interpolation_is_a_comment() {
    let got = texts(
        Language::JavaScript,
        "const a = `x ${ f(1) /* in */ } y`;\n",
    );
    assert_eq!(got, vec![(Block, "in".to_owned())]);
    let got = texts(
        Language::JavaScript,
        "const a = `${ // in\n 1 } // text`;\n",
    );
    assert_eq!(got, vec![line("in")]);
}

#[test]
fn a_backtick_in_an_interpolation_string_or_comment_does_not_end_the_template() {
    let got = texts(
        Language::JavaScript,
        "const a = `${ '`' } // text`; // yes\n",
    );
    assert_eq!(got, vec![line("yes")]);
    let got = texts(
        Language::JavaScript,
        "const a = `${ /* ` */ 1 } // text`; // yes\n",
    );
    assert_eq!(got, vec![(Block, "`".to_owned()), line("yes")]);
}

#[test]
fn braces_and_nested_templates_in_an_interpolation_balance() {
    let got = texts(
        Language::TypeScript,
        "const a = `${ {b: `${ c }`}.b } // text`; // yes\n",
    );
    assert_eq!(got, vec![line("yes")]);
}

#[test]
fn a_regex_in_an_interpolation_moves_no_brace_or_quote() {
    let got = texts(
        Language::JavaScript,
        "const a = `${ s.replace(/[{]/g, '') } // text`; // yes\n",
    );
    assert_eq!(got, vec![line("yes")]);
    let got = texts(
        Language::TypeScript,
        "const a = `${ s.split(/[`\"]/).length / 2 } // text`; // yes\n",
    );
    assert_eq!(got, vec![line("yes")]);
}

/// A `/` in an interpolation is division after an operand (a name, a number, a string, `)`,
/// `]`, `}` or a postfix `++`/`--`) and a regex after an operator, so the `}` after a
/// division still closes the interpolation and the `//` after it stays template text.
#[rstest]
#[case::after_postfix_increment("`${n++ / 2} // text`")]
#[case::after_postfix_decrement_without_spaces("`${x--/2} // text`")]
#[case::after_a_name("`${a / b} // text`")]
#[case::after_a_number("`${1 / 2} // text`")]
#[case::after_a_string("`${'a' / 2} // text`")]
#[case::after_a_close_paren("`${(a) / b} // text`")]
#[case::after_a_close_bracket("`${a[0] / b} // text`")]
#[case::regex_class_after_the_open_brace("`${ /[{]/ } // text`")]
#[case::regex_after_a_unary_minus("`${ -/[}]/.source.length } // text`")]
#[case::regex_after_a_postfix_increment_and_a_plus("`${ n+++/[}]/.source.length } // text`")]
fn a_slash_in_an_interpolation_is_division_after_an_operand(#[case] template: &str) {
    let got = texts(
        Language::JavaScript,
        &format!("const a = {template}; // yes\n"),
    );
    assert_eq!(got, vec![line("yes")]);
}

#[test]
fn an_escaped_dollar_brace_stays_text() {
    let got = texts(Language::JavaScript, "const a = `\\${ // text`; // yes\n");
    assert_eq!(got, vec![line("yes")]);
}

/// A JS regex literal at the top level holding a backtick still opens a template, so it
/// hides the comments after it: a known limitation, pinned at today's output. The right
/// output is `[line("a"), line("b")]`.
#[test]
fn a_js_regex_with_a_backtick_opens_a_template_and_hides_the_comments_after_it() {
    let got = texts(
        Language::JavaScript,
        "const r = /`/; // a\nconst s = 1; // b\n",
    );
    assert_eq!(got, vec![]);
}

/// Constructs the shared lexer once misread: a string that hides a comment, or a comment
/// marker inside a string. Code-comment mode reads the same text the same way.
mod strings_that_hide_or_fake_a_comment {
    use super::*;

    #[test]
    fn a_shell_heredoc_body_is_a_string() {
        let got = texts(Language::Shell, "cat <<EOF\n# not a comment\nEOF\n");
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_ruby_heredoc_body_is_a_string() {
        let got = texts(Language::Ruby, "x = <<~EOS\n  # not a comment\nEOS\n");
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_ruby_percent_q_string_is_a_string() {
        let got = texts(Language::Ruby, "x = %q(# not a comment)\n");
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_cpp_raw_string_is_a_string() {
        let got = texts(Language::Cpp, "auto s = R\"(a \" // not a comment)\";\n");
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_swift_raw_string_is_a_string() {
        let got = texts(Language::Swift, "let s = #\"a \" // not a comment\"#\n");
        assert_eq!(got, vec![]);
    }
}
