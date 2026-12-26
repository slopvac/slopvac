//! Elixir and Julia docstrings. Elixir: the string value of `@moduledoc`, `@doc` or
//! `@typedoc`. Julia: a string right before what it documents, or after `@doc`. Every
//! expected value below was worked out by hand from the source.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::common;

use common::{fragments, pairs, variants};
use rstest::rstest;
use slopvac_comments::{CommentKind, Language};

/// The texts of the documentation fragments, in source order.
fn docstrings(language: Language, source: &str) -> Vec<String> {
    fragments(language, source)
        .iter()
        .filter(|fragment| fragment.kind() == CommentKind::Doc)
        .map(|fragment| fragment.text().to_owned())
        .collect()
}

#[rstest]
#[case::moduledoc_heredoc(
    "defmodule A do\n  @moduledoc \"\"\"\n  Module doc.\n  \"\"\"\nend\n",
    &["Module doc."]
)]
#[case::doc_on_one_line("@doc \"Function doc.\"\ndef f, do: 1\n", &["Function doc."])]
#[case::typedoc("@typedoc \"Type doc.\"\n@type t :: atom\n", &["Type doc."])]
#[case::charlist_heredoc("@doc '''\nOld doc.\n'''\n", &["Old doc."])]
#[case::upper_sigil_heredoc("@doc ~S\"\"\"\nRaw \\n doc.\n\"\"\"\n", &["Raw \\n doc."])]
#[case::lower_sigil("@doc ~s\"Doc.\"\n", &["Doc."])]
#[case::trailing_comment("@doc \"Doc.\" # note\n", &["Doc."])]
#[case::statement_ends_at_semicolon("@doc \"Doc.\"; def f, do: 1\n", &["Doc."])]
#[case::after_a_semicolon("x = 1; @doc \"Doc.\"\n", &["Doc."])]
#[case::end_of_file("@doc \"Doc.\"", &["Doc."])]
#[case::one_per_function(
    "@doc \"One.\"\ndef a, do: 1\n@doc \"Two.\"\ndef b, do: 2\n",
    &["One.", "Two."]
)]
#[case::paragraphs(
    "@moduledoc \"\"\"\nFirst.\n\nSecond\nline.\n\"\"\"\n",
    &["First.", "Second line."]
)]
#[case::string_on_the_next_statement("@doc \"Doc.\"\n\"other\"\n", &["Doc."])]
fn an_elixir_doc_attribute_value_is_extracted(#[case] source: &str, #[case] expected: &[&str]) {
    assert_eq!(docstrings(Language::Elixir, source), expected);
}

#[rstest]
#[case::doc_false("@doc false\ndef f, do: \"not a doc\"\n")]
#[case::keyword_list("@doc since: \"1.0\"\n")]
#[case::concatenation("@doc \"a\" <> \"b\"\n")]
#[case::pipe_on_the_next_line("@doc \"a\"\n|> String.trim()\n")]
#[case::two_strings("@doc \"a\" \"b\"\n")]
#[case::assignment("x = \"not a doc\"\n")]
#[case::other_attribute("@other \"not a doc\"\n")]
#[case::longer_attribute_name("@docs \"not a doc\"\n")]
#[case::attribute_inside_an_expression("foo @doc \"not a doc\"\n")]
#[case::value_on_the_next_line("@doc\n\"not a doc\"\n")]
#[case::other_sigil("@doc ~r\"not a doc\"\n")]
#[case::sigil_modifier("@doc ~S\"not a doc\"i\n")]
#[case::inside_brackets("[\n@doc \"not a doc\"\n]\n")]
#[case::unterminated("@doc \"\"\"never closed\n")]
fn any_other_elixir_string_is_not_extracted(#[case] source: &str) {
    assert_eq!(docstrings(Language::Elixir, source), Vec::<String>::new());
}

#[rstest]
#[case::function("\"Doc f.\"\nfunction f() end\n", &["Doc f."])]
#[case::triple_quoted_with_signature(
    "\"\"\"\n    f(x)\n\nDoc.\n\"\"\"\nf(x) = x\n",
    &["f(x)", "Doc."]
)]
#[case::short_form_method("\"Doc.\"\nf(x) = 2x\n", &["Doc."])]
#[case::binding("\"Doc.\"\nx = 1\n", &["Doc."])]
#[case::constant("\"Doc.\"\nconst X = 1\n", &["Doc."])]
#[case::structure("\"Doc.\"\nstruct S\n    x::Int\nend\n", &["Doc."])]
#[case::mutable_structure("\"Doc.\"\nmutable struct S end\n", &["Doc."])]
#[case::abstract_type_then_another(
    "\"One.\"\nabstract type T end\n\"Two.\"\nf() = 1\n",
    &["One.", "Two."]
)]
#[case::module_and_its_contents(
    "\"Module doc.\"\nmodule M\n\n\"Doc.\"\nf() = 1\n\nend\n",
    &["Module doc.", "Doc."]
)]
#[case::macro_call("\"Doc.\"\n@inline f(x) = x\n", &["Doc."])]
#[case::macro_definition("\"Doc.\"\nmacro m() end\n", &["Doc."])]
#[case::raw_prefix("raw\"\"\"\nRaw \\d doc.\n\"\"\"\nf() = 1\n", &["Raw \\d doc."])]
#[case::doc_prefix("doc\"Doc.\"\nf() = 1\n", &["Doc."])]
#[case::doc_macro("@doc \"Doc.\" f\n", &["Doc."])]
#[case::doc_macro_with_raw_prefix("@doc raw\"Doc.\" f\n", &["Doc."])]
#[case::after_a_closed_block("function g() end\n\"Doc.\"\nf() = 1\n", &["Doc."])]
#[case::trailing_comment("\"Doc.\" # note\nf() = 1\n", &["Doc."])]
#[case::crlf_counts_as_one_line_end("\"Doc.\"\r\nf() = 1\r\n", &["Doc."])]
fn a_julia_string_before_a_definition_is_extracted(
    #[case] source: &str,
    #[case] expected: &[&str],
) {
    assert_eq!(docstrings(Language::Julia, source), expected);
}

#[rstest]
#[case::assignment("x = \"not a doc\"\nf() = 1\n")]
#[case::call_argument("println(\"not a doc\")\nf() = 1\n")]
#[case::expression("\"a\" * \"b\"\nf() = 1\n")]
#[case::code_after_it_on_its_line("\"not a doc\" |> println\nf() = 1\n")]
#[case::blank_line_before_the_definition("\"not a doc\"\n\nf() = 1\n")]
#[case::comment_line_before_the_definition("\"not a doc\"\n# note\nf() = 1\n")]
#[case::end_of_file("\"not a doc\"\n")]
#[case::before_end("module M\n\"not a doc\"\nend\n")]
#[case::before_return("\"not a doc\"\nreturn 1\n")]
#[case::function_body("function g()\n    \"not a doc\"\n    x\nend\n")]
#[case::if_body("if c\n    \"not a doc\"\n    f() = 1\nend\n")]
#[case::do_block("map(xs) do x\n    \"not a doc\"\n    x\nend\n")]
#[case::field_named_end_does_not_close_a_block(
    "function g()\n    y = x.end\n    \"not a doc\"\n    f() = 1\nend\n"
)]
#[case::regex_string_macro("r\"not a doc\"\nf() = 1\n")]
#[case::bytes_string_macro("b\"not a doc\"\nf() = 1\n")]
#[case::continued_expression("x =\n\"not a doc\"\nf() = 1\n")]
#[case::inside_brackets("[\n\"not a doc\"\nf]\n")]
#[case::doc_macro_with_a_string_macro("@doc r\"not a doc\" f\n")]
#[case::unterminated("\"\"\"never closed\nf() = 1\n")]
fn any_other_julia_string_is_not_extracted(#[case] source: &str) {
    assert_eq!(docstrings(Language::Julia, source), Vec::<String>::new());
}

#[rstest]
#[case::elixir(Language::Elixir, "@doc \"Doc.\" # note\n")]
#[case::julia(Language::Julia, "\"Doc.\" # note\nf() = 1\n")]
fn a_comment_after_a_docstring_is_still_a_comment(
    #[case] language: Language,
    #[case] source: &str,
) {
    assert_eq!(
        pairs(language, source),
        [
            (CommentKind::Doc, "Doc.".to_owned()),
            (CommentKind::Line, "note".to_owned())
        ]
    );
}

#[rstest]
#[case::elixir_sigil(
    Language::Elixir,
    "@doc ~S\"\"\"\nDoc é 😀.\n\"\"\"\n",
    "~S\"\"\"\nDoc é 😀.\n\"\"\"",
    "Doc é 😀."
)]
#[case::elixir_plain(Language::Elixir, "  @doc \"Doc.\"\n", "\"Doc.\"", "Doc.")]
#[case::julia_raw(Language::Julia, "raw\"Doc é.\"\nf() = 1\n", "raw\"Doc é.\"", "Doc é.")]
#[case::julia_plain(
    Language::Julia,
    "\"\"\"Doc 😀.\"\"\"\nf() = 1\n",
    "\"\"\"Doc 😀.\"\"\"",
    "Doc 😀."
)]
fn the_comment_span_covers_the_literal_and_the_text_span_the_text(
    #[case] language: Language,
    #[case] source: &str,
    #[case] literal: &str,
    #[case] text: &str,
) {
    let found: Vec<_> = fragments(language, source)
        .into_iter()
        .filter(|fragment| fragment.kind() == CommentKind::Doc)
        .collect();
    assert_eq!(found.len(), 1, "{source:?}");
    let fragment = &found[0];
    let literal_start = source.find(literal).expect("literal in source");
    let text_start = literal_start + literal.find(text).expect("text in literal");
    assert_eq!(fragment.comment_span().start(), literal_start);
    assert_eq!(fragment.comment_span().end(), literal_start + literal.len());
    assert_eq!(fragment.text_span().start(), text_start);
    assert_eq!(fragment.text_span().end(), text_start + text.len());
}

#[rstest]
#[case::elixir(
    Language::Elixir,
    "# c\n@moduledoc \"\"\"\nFirst.\n\nSecond\nline.\n\"\"\"\n@doc \"Two.\"\n"
)]
#[case::julia(
    Language::Julia,
    "# c\n\"\"\"\nFirst.\n\nSecond\nline.\n\"\"\"\nfunction f() end\n\n\"Two.\"\nf(x) = x\n"
)]
fn line_endings_and_a_byte_order_mark_do_not_change_the_docstrings(
    #[case] language: Language,
    #[case] source: &str,
) {
    for (name, variant) in variants(source) {
        assert_eq!(
            docstrings(language, &variant),
            ["First.", "Second line.", "Two."],
            "{name}"
        );
    }
}

/// The source text of each documentation fragment's comment span, in source order.
fn doc_spans(language: Language, source: &str) -> Vec<String> {
    fragments(language, source)
        .iter()
        .filter(|fragment| fragment.kind() == CommentKind::Doc)
        .map(|fragment| {
            let span = fragment.comment_span();
            source[span.start()..span.end()].to_owned()
        })
        .collect()
}

#[rstest]
#[case::paren_char_literal("c = '('\n\"Doc.\"\nf() = 1\n")]
#[case::bracket_char_literal("c = ']'\n\"Doc.\"\nf() = 1\n")]
#[case::quote_char_literal("c = '\"'\n\"Doc.\"\nf() = 1\n")]
#[case::adjoint_after_a_parenthesis("y = (x')'\n\"Doc.\"\nf() = 1\n")]
#[case::adjoint_after_a_name("y = x' * z'\n\"Doc.\"\nf() = 1\n")]
#[case::adjoint_inside_brackets("y = [a' b']\n\"Doc.\"\nf() = 1\n")]
fn a_julia_char_literal_or_adjoint_does_not_hide_a_later_docstring(#[case] source: &str) {
    assert_eq!(doc_spans(Language::Julia, source), ["\"Doc.\""]);
}

#[test]
fn a_julia_char_literal_is_not_a_docstring() {
    assert_eq!(
        doc_spans(Language::Julia, "'a'\nf() = 1\n"),
        Vec::<String>::new()
    );
}

#[rstest]
#[case::parentheses("~S(", ")")]
#[case::brackets("~S[", "]")]
#[case::braces("~S{", "}")]
#[case::angle_brackets("~S<", ">")]
#[case::pipes("~S|", "|")]
#[case::slashes("~S/", "/")]
#[case::lower_case("~s|", "|")]
#[case::multi_letter("~HTML|", "|")]
#[case::double_quote_heredoc("~S\"\"\"", "\"\"\"")]
#[case::single_quote_heredoc("~S'''", "'''")]
fn an_elixir_sigil_hides_attributes_and_comments(#[case] open: &str, #[case] close: &str) {
    let source = format!("x = {open}\n@doc \"fake\"\n# fake\n{close}\n@doc \"Real.\"\n");
    assert_eq!(
        pairs(Language::Elixir, &source),
        [(CommentKind::Doc, "Real.".to_owned())],
        "{source:?}"
    );
    assert_eq!(doc_spans(Language::Elixir, &source), ["\"Real.\""]);
}

#[rstest]
#[case::double_quote("~S\"", "\"")]
#[case::single_quote("~S'", "'")]
fn an_elixir_quote_sigil_hides_comments(#[case] open: &str, #[case] close: &str) {
    let source = format!("x = {open}\n# fake\n{close}\n@doc \"Real.\"\n");
    assert_eq!(
        pairs(Language::Elixir, &source),
        [(CommentKind::Doc, "Real.".to_owned())],
        "{source:?}"
    );
}

#[test]
fn an_escaped_sigil_closer_does_not_end_the_sigil() {
    let source = "x = ~s(a\\) # fake)\n@doc \"Real.\"\n";
    assert_eq!(
        pairs(Language::Elixir, source),
        [(CommentKind::Doc, "Real.".to_owned())]
    );
}

#[rstest]
#[case::elixir_string(Language::Elixir, "@doc \"a #{\"b\"} c\"\n@doc \"Two.\"\n")]
#[case::elixir_value_split_over_lines(Language::Elixir, "@doc \"x #{\"\n\"}\"\n@doc \"Two.\"\n")]
#[case::elixir_sigil(Language::Elixir, "@doc ~s\"a #{\"b\"} c\"\n@doc \"Two.\"\n")]
#[case::julia_string(
    Language::Julia,
    "\"Doc $(\"x\") more.\"\nf() = 1\n\"Two.\"\ng() = 2\n"
)]
#[case::julia_doc_macro(Language::Julia, "@doc \"Doc $(\"x\").\" f\n\"Two.\"\ng() = 2\n")]
fn a_docstring_cut_by_a_quote_in_an_interpolation_is_declined(
    #[case] language: Language,
    #[case] source: &str,
) {
    assert_eq!(doc_spans(language, source), ["\"Two.\""]);
}

#[rstest]
#[case::elixir(Language::Elixir, "@doc \"a #{b} c\"\n", "\"a #{b} c\"")]
#[case::elixir_heredoc(
    Language::Elixir,
    "@doc \"\"\"\na #{\"b\"} c\n\"\"\"\n",
    "\"\"\"\na #{\"b\"} c\n\"\"\""
)]
#[case::julia(Language::Julia, "\"Doc $(x).\"\nf() = 1\n", "\"Doc $(x).\"")]
#[case::julia_triple_quoted(
    Language::Julia,
    "\"\"\"\nDoc $(f(\"x\")).\n\"\"\"\nf() = 1\n",
    "\"\"\"\nDoc $(f(\"x\")).\n\"\"\""
)]
fn an_interpolation_the_lexer_bounds_keeps_the_full_span(
    #[case] language: Language,
    #[case] source: &str,
    #[case] literal: &str,
) {
    assert_eq!(doc_spans(language, source), [literal]);
}
