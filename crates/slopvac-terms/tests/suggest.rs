//! `terms suggest`: candidates listed with evidence, written only on request.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::path::{Path, PathBuf};

use slopvac_terms::cli::{command, run};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "slopvac-terms-suggest-{}-{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn terms(dir: &Path, cli_args: &[&str]) -> (i32, String) {
    let mut argv = vec!["terms"];
    argv.extend_from_slice(cli_args);
    let m = command().try_get_matches_from(argv).unwrap();
    let mut buf = Vec::new();
    let code = run(&m, dir, &mut buf).unwrap();
    (code, String::from_utf8(buf).unwrap())
}

const DOC: &str = "\
# Acme Platform

Acme builds tools. We deploy the Acme Platform with FluxCD and FluxCD syncs it.
Use QZX budgets: the QZX is enforced. We also run Quarkus. Quarkus is fast.
The `ZetaCorp` name in code is skipped.
";

#[test]
fn lists_candidates_with_counts_files_and_first_location() {
    let dir = scratch("list");
    std::fs::write(dir.join("a.md"), DOC).unwrap();
    std::fs::write(dir.join("b.md"), "FluxCD again. Nothing else.\n").unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "b.md"]);
    assert_eq!(code, 0);
    // Worked by hand, line by line:
    // - FluxCD: mixed case, twice on a.md line 3 (first at col 53) and once in
    //   b.md.
    // - Acme Platform: propernoun infers the pair from "the Acme Platform" on
    //   line 3 and suggests it as one phrase. It counts the heading (col 3) and
    //   line 3, so the first location is the heading. Acme alone is not a
    //   suggestion: its other use, "Acme builds", is part of no phrase and
    //   counts once, under the minimum of 2.
    // - QZX: an acronym, twice on line 4, first at col 5.
    // - Quarkus is a known term, and ZetaCorp is in a code span.
    assert_eq!(
        out,
        "FluxCD\t3\t2\ta.md:3:53\nAcme Platform\t2\t1\ta.md:1:3\nQZX\t2\t1\ta.md:4:5\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unknown_two_letter_acronyms_and_lowercase_initial_names_are_suggested() {
    let dir = scratch("odd-shapes");
    std::fs::write(
        dir.join("a.md"),
        "We ship QZ and QZ, plus eWidget and eWidget. Also qz and widget.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!(code, 0);
    // QZ: two all-caps letters, first at col 9. eWidget: lower-case initial with
    // one capital, first at col 25 ("We ship QZ and QZ, plus " is 24 chars).
    assert_eq!(out, "QZ\t2\t1\ta.md:1:9\neWidget\t2\t1\ta.md:1:25\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn all_caps_words_over_six_letters_are_shouting_not_acronyms() {
    let dir = scratch("shouting");
    std::fs::write(
        dir.join("a.md"),
        "This is IMPORTANT and IMPORTANT. ABCDEF here and ABCDEF. ABCDEFG there and ABCDEFG.\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["suggest", "a.md"]);
    // Six letters is the longest acronym; seven or more is shouting.
    assert_eq!(out, "ABCDEF\t2\t1\ta.md:1:34\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn accept_prints_nothing_when_the_save_fails() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("save-fails");
    std::fs::write(dir.join("a.md"), "We use MyProduct and MyProduct.\n").unwrap();
    let sub = dir.join(".slopvac");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    // A superuser ignores directory modes; then there is no failure to test.
    let writable = std::fs::File::create(sub.join("probe")).is_ok();
    if !writable {
        let m = command()
            .try_get_matches_from(["terms", "suggest", "a.md", "--accept", "MyProduct"])
            .unwrap();
        let mut buf = Vec::new();
        let result = run(&m, &dir, &mut buf);
        assert!(result.is_err(), "the save must fail");
        assert_eq!(String::from_utf8(buf).unwrap(), "");
    }
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn known_terms_and_the_min_option_filter_candidates() {
    let dir = scratch("known");
    std::fs::write(
        dir.join("a.md"),
        "We use GitHub and Kubernetes and MyProduct and MyProduct.\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!(out, "MyProduct\t2\t1\ta.md:1:34\n");
    let (_, out) = terms(&dir, &["suggest", "a.md", "--min", "3"]);
    assert_eq!(out, "");
    terms(&dir, &["add", "MyProduct"]);
    let (_, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!(out, "");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn nothing_is_written_without_accept() {
    let dir = scratch("no-write");
    std::fs::write(dir.join("a.md"), "We use MyProduct and MyProduct.\n").unwrap();
    terms(&dir, &["suggest", "a.md"]);
    assert!(!dir.join(".slopvac/terms.toml").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn accept_adds_only_the_named_suggestions() {
    let dir = scratch("accept");
    std::fs::write(
        dir.join("a.md"),
        "We use MyProduct and MyProduct, also OtherThing and OtherThing.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "--accept", "MyProduct"]);
    assert_eq!((code, out.as_str()), (0, "added MyProduct\n"));
    let text = std::fs::read_to_string(dir.join(".slopvac/terms.toml")).unwrap();
    assert!(text.contains("term = \"MyProduct\""), "{text}");
    assert!(!text.contains("OtherThing"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn accepting_something_that_is_not_a_suggestion_changes_nothing() {
    let dir = scratch("accept-bad");
    std::fs::write(dir.join("a.md"), "We use MyProduct and MyProduct.\n").unwrap();
    let m = command()
        .try_get_matches_from([
            "terms",
            "suggest",
            "a.md",
            "--accept",
            "MyProduct",
            "--accept",
            "Nope",
        ])
        .unwrap();
    let e = run(&m, &dir, &mut Vec::new()).unwrap_err();
    assert!(
        matches!(
            e,
            slopvac_terms::TermsError::Entry {
                problem: slopvac_terms::EntryProblem::NotASuggestion,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(!dir.join(".slopvac/terms.toml").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_word_used_in_lower_case_mid_sentence_is_not_suggested() {
    let dir = scratch("lower-case-use");
    std::fs::write(
        dir.join("a.md"),
        "We use Zorblax and Zorblax. The zorblax client talks to a zorblax broker and a zorblax topic.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md"]);
    // Two capitalised and three lower-case uses: 40% is under the 80% ratio.
    assert_eq!((code, out.as_str()), (0, ""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_inferred_phrase_is_suggested_as_one_entry() {
    let dir = scratch("phrase");
    std::fs::write(
        dir.join("a.md"),
        "We deploy the Acme Platform daily. Teams love the Acme Platform.\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!(out, "Acme Platform\t2\t1\ta.md:1:15\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_quoted_fence_is_neither_counted_nor_reported_as_the_first_location() {
    let dir = scratch("quoted-fence");
    std::fs::write(
        dir.join("a.md"),
        "> ```\n> Zorblax\n> ```\n\nWe use Zorblax.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "--min", "1"]);
    // Only the body use on line 5 counts; the fenced line 2 is code.
    assert_eq!((code, out.as_str()), (0, "Zorblax\t1\t1\ta.md:5:8\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn visible_anchor_link_labels_still_give_shape_candidates() {
    let dir = scratch("anchor-labels");
    std::fs::write(
        dir.join("a.md"),
        "See [eWidget](#setup) and [eWidget](#setup).\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!((code, out.as_str()), (0, "eWidget\t2\t1\ta.md:1:6\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn skipped_fence_content_does_not_lower_the_ratio() {
    let dir = scratch("skip-evidence-fence");
    std::fs::write(
        dir.join("a.md"),
        "```text\n> ```\nthe zorblax tool and zorblax again and zorblax\n```\n\nWe use Zorblax.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "--min", "1"]);
    assert_eq!((code, out.as_str()), (0, "Zorblax\t1\t1\ta.md:6:8\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_multi_line_inline_span_does_not_lower_the_ratio() {
    let dir = scratch("skip-evidence-span");
    std::fs::write(
        dir.join("a.md"),
        "Run `the zorblax tool\nand zorblax again` now.\n\nWe use Zorblax.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "--min", "1"]);
    assert_eq!((code, out.as_str()), (0, "Zorblax\t1\t1\ta.md:4:8\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_line_of_only_inline_code_is_not_a_paragraph_break() {
    let dir = scratch("code-only-line");
    std::fs::write(
        dir.join("a.md"),
        "We configure\n`--target`\nZorblax before deployment.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md", "--min", "1"]);
    // Zorblax continues the sentence; the code line does not start a new one.
    assert_eq!((code, out.as_str()), (0, "Zorblax\t1\t1\ta.md:3:1\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_fence_without_blank_lines_still_ends_the_paragraph() {
    let dir = scratch("tight-fence");
    let para = "We configure\n```\ncode\n```\nVerify the result.\n\n";
    std::fs::write(dir.join("a.md"), format!("{para}{para}")).unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!((code, out.as_str()), (0, ""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_comparison_is_not_an_html_tag_for_shape_candidates() {
    let dir = scratch("comparison");
    std::fs::write(dir.join("a.md"), "If x<y, use eWidget > 0. Also eWidget.\n").unwrap();
    let (code, out) = terms(&dir, &["suggest", "a.md"]);
    assert_eq!((code, out.as_str()), (0, "eWidget\t2\t1\ta.md:1:13\n"));
    std::fs::write(
        dir.join("b.md"),
        "A <span title=\"eWidget\">x</span> and <span title=\"eWidget\">y</span>.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["suggest", "b.md"]);
    assert_eq!((code, out.as_str()), (0, ""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lower_case_words_in_html_count_as_evidence_but_html_is_never_suggested() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let prose = "We saw Widget here. Then Widget again. Plus Widget once.\n\n";
    let html = "<p>a widget and a widget and widgets, every widget</p>\n";
    std::fs::write(dir.join("html.md"), format!("{prose}{html}")).unwrap();
    std::fs::write(
        dir.join("plain.md"),
        format!("{prose}A{}", &html[4..html.len() - 5]),
    )
    .unwrap();
    // The same lower-case use in plain prose says `Widget` is an ordinary word; HTML must too.
    let (_, plain) = terms(dir, &["suggest", "plain.md"]);
    assert_eq!(plain, "");
    let (code, out) = terms(dir, &["suggest", "html.md"]);
    assert_eq!(code, 0);
    assert_eq!(out, "");
    // A name that only HTML spells is still not suggested.
    std::fs::write(
        dir.join("only.md"),
        "<p>Use Zephyr Cloud. Run Zephyr Cloud. Zephyr Cloud.</p>\n",
    )
    .unwrap();
    let (_, only) = terms(dir, &["suggest", "only.md"]);
    assert_eq!(only, "");
}

/// Markup that is not visible text gives no evidence: `Zorblax` is only ever the first word of a
/// sentence in the prose, so it is not a name, however the hidden markup spells it.
#[rstest::rstest]
#[case::comment("<!-- We tried Zorblax last week. -->\n\nZorblax is fast.\n")]
#[case::quoted_attribute(
    "<a title=\"a > We tried Zorblax last week.\">x</a>\n\nZorblax is fast.\n"
)]
#[case::quoted_attribute_lines(
    "<a\n  title=\"We tried Zorblax last week.\">x</a>\n\nZorblax is fast.\n"
)]
#[case::opaque_body("<script>\nWe tried Zorblax last week.\n</script>\n\nZorblax is fast.\n")]
#[case::style_body("<style>\nWe tried Zorblax last week.\n</style>\n\nZorblax is fast.\n")]
#[case::textarea_body("<textarea>\nWe tried Zorblax last week.\n</textarea>\n\nZorblax is fast.\n")]
#[case::pre_body("<pre>\nWe tried Zorblax last week.\n</pre>\n\nZorblax is fast.\n")]
#[case::code_body("<code>\nWe tried Zorblax last week.\n</code>\n\nZorblax is fast.\n")]
#[case::longer_closing_name(
    "<script>\n</scripture>\nWe tried Zorblax last week.\n</script>\n\nZorblax is fast.\n"
)]
#[case::closing_lookalike(
    "<textarea>\n</textarea-note>\nWe tried Zorblax last week.\n</textarea>\n\nZorblax is fast.\n"
)]
#[case::front_matter_html(
    "---\nsummary: |\n  <p>We tried Zorblax last week.</p>\n---\n\nZorblax is fast.\n"
)]
#[case::quoted_tag_spanning_lines(
    "> <div\n> title=\"We tried Zorblax last week.\">x</div>\n\nZorblax is fast.\n"
)]
fn hidden_html_gives_no_evidence(#[case] doc: &str) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.md"), doc).unwrap();
    let (code, out) = terms(tmp.path(), &["suggest", "a.md", "--min", "1"]);
    assert_eq!((code, out.as_str()), (0, ""));
}

#[test]
fn visible_element_text_gives_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("a.md"),
        "<p>We tried Zorblax last week.</p>\n\nZorblax is fast.\n",
    )
    .unwrap();
    let (code, out) = terms(tmp.path(), &["suggest", "a.md", "--min", "1"]);
    assert_eq!((code, out.as_str()), (0, "Zorblax\t1\t1\ta.md:3:1\n"));
}

#[test]
fn a_literal_fence_in_html_text_does_not_hide_the_prose_after_it() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("a.md"),
        "We use Zorblax and Zorblax.\n\n<div>\n```\n</div>\n\nThe zorblax tool, a zorblax and a zorblax.\n",
    )
    .unwrap();
    let (code, out) = terms(tmp.path(), &["suggest", "a.md", "--min", "1"]);
    // Three lower-case uses after the fence against two capitalised: not a name.
    assert_eq!((code, out.as_str()), (0, ""));
}

#[test]
fn many_adjacent_opaque_elements_cost_linear_work() {
    let tmp = tempfile::tempdir().unwrap();
    let doc = format!(
        "{}\nWe use Zorblax and Zorblax.\n",
        "<script></script>\n".repeat(10_000)
    );
    std::fs::write(tmp.path().join("a.md"), doc).unwrap();
    let (code, out) = terms(tmp.path(), &["suggest", "a.md"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("Zorblax\t2\t1\t"), "{out}");
}

#[rstest::rstest]
#[case::opener_lookalike(
    "<textarea-note>\nWe tried Zorblax last week.\n</textarea-note>\n\nZorblax is fast.\n",
    "Zorblax\t1\t1\ta.md:5:1\n"
)]
#[case::opener_with_attribute(
    "<textarea\nrows=\"2\">We tried Zorblax last week.</textarea>\n\nZorblax is fast.\n",
    ""
)]
#[case::soft_wrap(
    "<p>We tried\nZorblax last week.</p>\n\nZorblax is fast.\n",
    "Zorblax\t1\t1\ta.md:4:1\n"
)]
fn html_text_evidence_edges(#[case] doc: &str, #[case] want: &str) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.md"), doc).unwrap();
    let (code, out) = terms(tmp.path(), &["suggest", "a.md", "--min", "1"]);
    assert_eq!((code, out.as_str()), (0, want));
}
