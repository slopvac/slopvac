//! The line a directive finding reports counts every kind of line terminator.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_migrate::{RenameTable, rewrite_directives};

#[test]
fn an_unknown_id_is_reported_on_its_line_for_every_terminator() {
    for nl in ["\n", "\r\n", "\r"] {
        let text =
            format!("Intro{nl}{nl}<!-- slopvac-allow: rule=orwell.gone reason=x -->{nl}text{nl}");
        let (out, found) = rewrite_directives(&text, &RenameTable::bundled());
        assert_eq!(out, text, "{nl:?}");
        let lines: Vec<(&str, usize)> = found
            .unknown
            .iter()
            .map(|u| (u.id.as_str(), u.line))
            .collect();
        assert_eq!(lines, vec![("orwell.gone", 3)], "{nl:?}");
    }
}

const OLD: &str = "<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->";

fn rewrite(text: &str) -> (String, slopvac_migrate::Found) {
    rewrite_directives(text, &RenameTable::bundled())
}

#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn a_closed_fence_does_not_hide_a_later_directive(#[case] nl: &str) {
    let text = format!("```{nl}code{nl}```{nl}{nl}{OLD}{nl}Text{nl}");
    let (out, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![5], "{nl:?}");
    assert!(!out.contains("rule=prose-format."), "{out:?}");
    assert!(out.contains(nl) && out.matches(nl).count() == 6, "{out:?}");
}

#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn a_directive_inside_an_example_is_never_rewritten(#[case] nl: &str) {
    let fenced = format!("```{nl}{OLD}{nl}```{nl}");
    let tilde = format!("~~~md{nl}{OLD}{nl}~~~{nl}after{nl}");
    let in_list = format!("- item{nl}{nl}  ```{nl}  {OLD}{nl}  ```{nl}");
    let in_quote = format!("> ```{nl}> {OLD}{nl}> ```{nl}");
    let indented = format!("para{nl}{nl}    {OLD}{nl}");
    for text in [fenced, tilde, in_list, in_quote, indented] {
        let (out, found) = rewrite(&text);
        assert_eq!(out, text, "{nl:?}");
        assert_eq!(found, slopvac_migrate::Found::default(), "{nl:?}");
    }
}

#[rstest]
#[case::single("")]
#[case::blank_line("\n")]
fn a_directive_that_ends_on_a_later_line_is_reported_for_every_terminator(#[case] gap: &str) {
    let lf = format!(
        "Intro\n\n<!-- slopvac-allow: rule=prose-format.no-unicode-dash\n{gap}reason=x -->\nText\n"
    );
    for nl in ["\n", "\r\n", "\r"] {
        let text = lf.replace('\n', nl);
        let (out, found) = rewrite(&text);
        assert_eq!(out, text, "{nl:?}");
        assert_eq!(found.invalid, vec![3], "{nl:?}");
        assert!(found.renamed.is_empty(), "{nl:?}");
    }
}

/// A fence in a list item is an example, and a directive after it is not. Two spaces
/// belong to a `- ` item and three to a `1. ` item; two under `1. ` open a top-level fence.
#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn a_fence_in_a_list_item_hides_its_directive(#[case] nl: &str) {
    for (marker, indent) in [("-", "  "), ("1.", "   "), ("10.", "    ")] {
        let example =
            format!("{marker} step\n{indent}```\n{indent}{OLD}\n\n{indent}```\n").replace('\n', nl);
        let (out, found) = rewrite(&example);
        assert_eq!(out, example, "{marker} {nl:?}");
        assert_eq!(found, slopvac_migrate::Found::default(), "{marker} {nl:?}");
        let after = format!("{example}{nl}{OLD}{nl}");
        let (out, found) = rewrite(&after);
        assert_eq!(found.renamed.len(), 1, "{marker} {nl:?}");
        assert!(out.starts_with(&example), "{marker} {nl:?}");
        assert!(
            !out[example.len()..].contains("rule=prose-format."),
            "{marker} {nl:?}"
        );
    }
}

/// A fence inside an HTML block stays open at the blank line that ends the block; the
/// next fence marker closes it, so a directive after the block is live.
#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn a_fence_split_by_an_html_block_closes_at_its_marker(#[case] nl: &str) {
    let text = format!("<div>\n~~~\n\nexample\n~~~\n</div>\n\n{OLD}\nText\n").replace('\n', nl);
    let (out, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![8], "{nl:?}");
    assert!(!out.contains("rule=prose-format."), "{out:?}");
}

/// Only the close of a split fence is recovered: the text after it keeps its own
/// reading, so an indented example there stays as written.
#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn a_split_fence_keeps_an_indented_example_after_its_close(#[case] nl: &str) {
    let lf = format!("<div>\n~~~\n\nexample\n~~~\n</div>\n\n{OLD}\nText\n\n    {OLD}\n");
    let text = lf.replace('\n', nl);
    let (out, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![8], "{nl:?}");
    assert!(out.ends_with(&format!("{nl}    {OLD}{nl}")), "{out:?}");
}

/// An ordinary comment between the halves of a split fence lies inside the fence and
/// leaves it open, so the fence still closes at its marker.
#[rstest]
#[case::lf("\n")]
#[case::crlf("\r\n")]
#[case::cr("\r")]
fn an_ordinary_comment_inside_a_split_fence_keeps_it_open(#[case] nl: &str) {
    let lf = format!("<div>\n~~~\n\n<!-- note -->\n\n~~~\n</div>\n\n{OLD}\nText\n");
    let text = lf.replace('\n', nl);
    let (out, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![9], "{nl:?}");
    assert!(!out.contains("rule=prose-format."), "{out:?}");
}

#[test]
fn an_ordinary_comment_ends_at_its_first_close() {
    let text = "<!-- example: <!-- slopvac-allow: rule=orwell.gone reason=x -->\n";
    let (out, found) = rewrite(text);
    assert_eq!(out, text);
    assert_eq!(found, slopvac_migrate::Found::default());
}

#[test]
fn a_comment_opened_in_code_does_not_hide_the_directive_after_the_code() {
    let text = format!("`<!--` x\n\n{OLD}\n");
    let (_, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![3]);
}

#[test]
fn a_large_fence_followed_by_large_prose_is_rewritten() {
    let n = 100_000;
    let text = format!(
        "```\n{}```\n\n{}{OLD}\n",
        "code\n".repeat(n),
        "prose\n".repeat(n)
    );
    let (out, found) = rewrite(&text);
    assert_eq!(found.renamed, vec![n + 3 + n + 1]);
    assert!(!out.contains("rule=prose-format."));
}

#[rstest]
#[case::list_fence(
    "- a\n\n  ```\n  code\n  ```\n\n  <!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\n  more\n"
)]
#[case::quote(
    "> ```\n> x\n> ```\n\n<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\nT\n"
)]
#[case::list_example(
    "1. step\n   ```\n   <!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\n   ```\n2. next\n"
)]
#[case::unclosed("```\n<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\n")]
fn a_document_reads_the_same_with_every_terminator(#[case] lf: &str) {
    let (lf_out, lf_found) = rewrite(lf);
    for nl in ["\r\n", "\r"] {
        let (out, found) = rewrite(&lf.replace('\n', nl));
        assert_eq!(out, lf_out.replace('\n', nl), "{nl:?}");
        assert_eq!(found, lf_found, "{nl:?}");
    }
}

#[test]
fn mixed_terminators_keep_their_place() {
    let text = format!("a\r\nb\rc\n{OLD}\rd\r\n");
    let (out, _) = rewrite(&text);
    let kinds = |s: &str| {
        s.chars()
            .filter(|c| *c == '\r' || *c == '\n')
            .collect::<String>()
    };
    assert_eq!(kinds(&out), kinds(&text));
}
