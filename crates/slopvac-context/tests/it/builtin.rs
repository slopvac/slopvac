//! Behaviour of the built-in taggers through the public API.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::assert_is_empty)]

use rstest::rstest;
use slopvac_context::{BlockKind, OwnedBlock, PlainDocument, builtin_registry};

fn kinds_for(path: &str, src: &str, needle: &str) -> Vec<String> {
    let doc = PlainDocument::from_markdown(path, src);
    let idx = builtin_registry().unwrap().tag_document(&doc).unwrap();
    let start = src
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` not in source"));
    idx.kinds_at(&(start..start + needle.len()))
        .into_iter()
        .map(String::from)
        .collect()
}

fn has(kinds: &[String], kind: &str) -> bool {
    kinds.iter().any(|k| k == kind)
}

#[test]
fn requirement_sentences() {
    let cases = [
        ("You must set the token.", true),
        ("Never commit secrets.", true),
        ("Do not touch the config.", true),
        ("Pass --force only on CI.", true),
        ("Do not use `--force` here.", true),
        ("Skip the cache, but not `--force`.", true),
        ("The tool is fast.", false),
        ("It supports model-only mode.", false),
        ("The loader never stops.", false),
    ];
    for (sentence, want) in cases {
        let src = format!("# T\n\n{sentence}\n");
        let kinds = kinds_for("a.md", &src, sentence);
        assert_eq!(has(&kinds, "requirement"), want, "{sentence}: {kinds:?}");
    }
}

#[test]
fn enforced_invariant_sentences() {
    let cases = [
        ("The server rejects unsigned requests.", true),
        ("Writes are atomic because the file is renamed.", true),
        ("The server never rejects requests.", false),
        ("The server does not block requests.", false),
        ("The server is fast.", false),
    ];
    for (sentence, want) in cases {
        let src = format!("# T\n\n{sentence}\n");
        let kinds = kinds_for("a.md", &src, sentence);
        assert_eq!(
            has(&kinds, "enforced-invariant"),
            want,
            "{sentence}: {kinds:?}"
        );
    }
}

/// Only `rejects`, `blocks`, `refuses`, `prevents` and `forbids` count, and `blocks` only
/// after `also`, `always` or `still`, or before `the`, `a`, `an`, `every`, `each`, `all`,
/// `any`, `it` or `them`. Rows marked `loss_` document accepted recall losses.
#[rstest]
#[case::noun_after_a_verb_phrase(
    "The agent never edits the lockfile or prints the error message.",
    false
)]
#[case::noun_after_article("A mode never overrides a deny.", false)]
#[case::stacklok_deny_or_ask("A mode never overrides a deny or configured ask.", false)]
#[case::noun_after_possessive("The tool logs its errors.", false)]
#[case::noun_modifier("The block size is fixed.", false)]
#[case::deny_list_modifier("The deny list is checked first.", false)]
#[case::bare_compound("Error messages go to stderr; it never writes the lockfile.", false)]
#[case::each_block_is_a_noun("Each block holds a hash; it never writes the lockfile.", false)]
#[case::each_error_is_a_noun("Each error is logged once.", false)]
#[case::some_block_size_is_a_noun("Some block size is fixed.", false)]
#[case::some_error_is_a_noun("Some error is logged once.", false)]
#[case::some_blocks_is_a_plural_noun("Some blocks hold a hash.", false)]
#[case::any_deny_is_a_noun("Any deny wins.", false)]
#[case::each_verb_after_a_pronoun_subject(
    "Each rejects unsigned requests; it never writes the lockfile.",
    true
)]
#[case::loss_some_deny_is_read_as_a_noun(
    "Some deny unsigned requests; they never write the lockfile.",
    false
)]
#[case::loss_each_errors_out("Each errors out; it never writes the lockfile.", false)]
#[case::each_bare_block_with_a_relative_clause_is_a_noun(
    "Each block that loads stays local; it never writes the lockfile.",
    false
)]
#[case::each_rejects_that_request_is_a_verb("Each rejects that request.", true)]
#[case::each_rejects_the_request_is_a_verb("Each rejects the request.", true)]
#[case::just_before_a_compound_is_a_noun(
    "It writes just error messages; it never edits the lockfile.",
    false
)]
#[case::also_before_a_verb_is_a_verb(
    "The proxy also blocks path traversal; it never writes the lockfile.",
    true
)]
#[case::loss_we_block_is_read_as_a_noun(
    "We block                            listings; it never writes the lockfile.",
    false
)]
#[case::verb_after_a_conjunction("It logs and each rejects unsigned requests.", true)]
#[case::kelvin_sign_spells_a_noun_form(
    "The agent never edits the lockfile or prints the bloc\u{212a}s.",
    false
)]
#[case::long_s_spells_a_verb_cue(
    "The proxy al\u{17f}o blocks path traversal; it never writes the lockfile.",
    true
)]
#[case::dotless_i_does_not_spell_a_verb_cue("It st\u{131}ll blocks ports.", false)]
#[case::dotted_capital_i_does_not_spell_a_verb_cue("It st\u{130}ll blocks ports.", false)]
#[case::still_before_blocks_is_a_cue("It still blocks ports.", true)]
#[case::rejects("The loader rejects a bad file.", true)]
#[case::refuses("The loader refuses a bad file.", true)]
#[case::prevents("The lock prevents concurrent writes.", true)]
#[case::forbids("The policy forbids direct pushes.", true)]
#[case::blocks_before_an_object("The firewall blocks the port.", true)]
#[case::blocks_before_a_pronoun("The hook blocks it.", true)]
#[case::loss_blocks_before_a_bare_noun("The proxy blocks path traversal.", false)]
#[case::noun_blocks_before_a_relative_clause("Code blocks that run stay local.", false)]
#[case::a_modal_is_no_promise("A hook may reject edits to the lockfile.", false)]
#[case::a_modal_before_block_is_no_promise("The proxy will block the port.", false)]
#[case::validates_prohibits_nothing("A hook validates edits to the lockfile.", false)]
#[case::loss_plural_subject("Some reject that request.", false)]
#[case::loss_past_tense("The hook rejected the edit.", false)]
#[case::loss_passive("The edit is rejected by the hook.", false)]
#[case::loss_denies("The proxy denies unsigned requests.", false)]
#[case::loss_fails("Validation fails and the run errors.", false)]
#[case::loss_returns_an_error("The call returns an error.", false)]
#[case::loss_drops("The server drops unsigned requests.", false)]
#[case::print_error_file_paths("Print error file path(s) to stderr.", false)]
#[case::link_text_is_a_verb("The [rejects](http://x) page loads.", true)]
#[case::negated_block("The server does not block requests.", false)]
#[case::negated_rejects("The server never rejects requests.", false)]
#[case::code_blocks_never_run("Code blocks never run.", false)]
fn enforced_invariant_takes_only_indicative_prohibiting_verbs(
    #[case] sentence: &str,
    #[case] want: bool,
) {
    let src = format!("# T\n\n{sentence}\n");
    let kinds = kinds_for("a.md", &src, sentence);
    assert_eq!(
        has(&kinds, "enforced-invariant"),
        want,
        "{sentence}: {kinds:?}"
    );
}

#[test]
fn change_note_by_heading_or_version() {
    let cases = [
        (
            "# Guide\n\n## Breaking changes\n\nThe flag is gone.\n",
            "The flag is gone.",
            true,
        ),
        (
            "# Log\n\n## 2.19.0 (2018-06-12)\n\nThe flag is gone.\n",
            "The flag is gone.",
            true,
        ),
        (
            "# Log\n\n## Version 2.2.0\n\nThe flag is gone.\n",
            "The flag is gone.",
            true,
        ),
        (
            "# Log\n\n### Fixed\n\nThe flag is gone.\n",
            "The flag is gone.",
            true,
        ),
        (
            "# Guide\n\nThe flag was removed in v2.0.\n",
            "The flag was removed in v2.0.",
            true,
        ),
        (
            "# Guide\n\n## Usage\n\nThe flag is gone.\n",
            "The flag is gone.",
            false,
        ),
        (
            "# Guide\n\n## Fixed-point maths\n\nThe flag is gone.\n",
            "The flag is gone.",
            false,
        ),
        (
            "# Guide\n\nIt waits 1.5 seconds.\n",
            "It waits 1.5 seconds.",
            false,
        ),
    ];
    for (src, needle, want) in cases {
        let kinds = kinds_for("a.md", src, needle);
        assert_eq!(has(&kinds, "change-note"), want, "{src:?}: {kinds:?}");
    }
}

#[test]
fn change_note_by_file_name() {
    let src = "# Project\n\nThe flag is gone.\n";
    assert!(has(
        &kinds_for("docs/CHANGELOG.md", src, "The flag"),
        "change-note"
    ));
    assert!(!has(
        &kinds_for("docs/guide.md", src, "The flag"),
        "change-note"
    ));
}

#[test]
fn change_note_covers_list_under_a_version_lead_in() {
    let src = "# T\n\nIn 2.0 these changed:\n\n- The flag is gone.\n- The mode is gone.\n\nOther text here.\n";
    assert!(has(
        &kinds_for("a.md", src, "The flag is gone."),
        "change-note"
    ));
    assert!(has(
        &kinds_for("a.md", src, "The mode is gone."),
        "change-note"
    ));
    assert!(!has(
        &kinds_for("a.md", src, "Other text here."),
        "change-note"
    ));
}

#[test]
fn structural_sections() {
    let cases = [
        ("# T\n\n## Install\n\nRun it.\n", "Run it.", "procedure"),
        ("# T\n\n## Examples\n\nRun it.\n", "Run it.", "example"),
        ("# T\n\n## Warnings\n\nRun it.\n", "Run it.", "safety"),
        (
            "# T\n\n## Generated reference\n\nRun it.\n",
            "Run it.",
            "generated",
        ),
        (
            "---\ngenerated: true\n---\n# T\n\nRun it.\n",
            "Run it.",
            "generated",
        ),
    ];
    for (src, needle, kind) in cases {
        let kinds = kinds_for("a.md", src, needle);
        assert!(has(&kinds, kind), "{src:?}: {kinds:?}");
    }
    assert!(kinds_for("a.md", "# T\n\nRun it.\n", "Run it.").is_empty());
}

#[test]
fn admonition_and_quote_blocks() {
    let mut doc = PlainDocument::from_markdown("a.md", "# T\n\nBody text.\n");
    let mk = |kind, span, title: Option<&str>| OwnedBlock {
        kind,
        span,
        text: "x".repeat(10),
        heading_path: vec!["T".into()],
        heading_level: None,
        admonition_title: title.map(String::from),
    };
    doc.blocks
        .push(mk(BlockKind::Paragraph, 100..110, Some("Warning")));
    doc.blocks
        .push(mk(BlockKind::Paragraph, 200..210, Some("Note")));
    doc.blocks.push(mk(BlockKind::Quote, 300..310, None));
    doc.blocks
        .push(mk(BlockKind::Paragraph, 400..410, Some("Changed in 2.0")));
    let idx = builtin_registry().unwrap().tag_document(&doc).unwrap();
    assert_eq!(idx.kinds_at(&(100..110)), vec!["safety"]);
    assert!(idx.kinds_at(&(200..210)).is_empty());
    assert_eq!(idx.kinds_at(&(300..310)), vec!["quote"]);
    assert_eq!(
        idx.kinds_at(&(400..410)),
        vec!["change-note", "structural-change-note"]
    );
}

#[test]
fn code_spans_of_any_backtick_length_hide_their_words_from_the_taggers() {
    let cases = [
        ("Set ``must`` to true.", false),
        ("Set ``a `must` b`` to true.", false),
        ("Set `must` to true.", false),
        ("You must set ``x`` first.", true),
        ("The server ``rejects`` nothing.", false),
        ("Do not use `` `--force` `` here.", true),
    ];
    for (sentence, want) in cases {
        let src = format!("# T\n\n{sentence}\n");
        let kinds = kinds_for("a.md", &src, sentence);
        let got = has(&kinds, "requirement") || has(&kinds, "enforced-invariant");
        assert_eq!(got, want, "{sentence}: {kinds:?}");
    }
}

#[test]
fn example_admonition_tags_only_example_titles() {
    let mut doc = PlainDocument::from_markdown("a.md", "# T\n\nBody text.\n");
    for (span, title) in [
        (100..110, "Example: usage"),
        (200..210, "Note"),
        (300..310, "Counterexample"),
    ] {
        doc.blocks.push(OwnedBlock {
            kind: BlockKind::Paragraph,
            span,
            text: "x".repeat(10),
            heading_path: vec!["T".into()],
            heading_level: None,
            admonition_title: Some(title.into()),
        });
    }
    let idx = builtin_registry().unwrap().tag_document(&doc).unwrap();
    assert_eq!(idx.kinds_at(&(100..110)), vec!["example"]);
    assert!(idx.kinds_at(&(200..210)).is_empty());
    assert!(idx.kinds_at(&(300..310)).is_empty());
}

#[test]
fn generated_notice_tags_its_paragraph_only() {
    let src = "# T\n\nThis file is generated by the build. Do not edit.\n\nYou can generate files with the tool.\n";
    let notice = kinds_for("a.md", src, "This file is generated by the build.");
    assert!(has(&notice, "generated"), "{notice:?}");
    let other = kinds_for("a.md", src, "You can generate files with the tool.");
    assert!(!has(&other, "generated"), "{other:?}");
}

#[test]
fn generated_notice_also_covers_list_items_and_headings() {
    let src = "# This file is generated\n\n- Do not edit this by hand.\n- Plain item.\n";
    let heading = kinds_for("a.md", src, "This file is generated");
    assert!(has(&heading, "generated"), "{heading:?}");
    let item = kinds_for("a.md", src, "Do not edit this by hand.");
    assert!(has(&item, "generated"), "{item:?}");
    let plain = kinds_for("a.md", src, "Plain item.");
    assert!(!has(&plain, "generated"), "{plain:?}");
}

#[rstest]
#[case::emphasis_and_link_are_reduced_to_words(
    "**Never** pass `--force` to [the tool](http://x).",
    true
)]
#[case::a_marker_in_a_code_span_is_dropped("Use `must` here.", false)]
#[case::a_marker_in_a_link_target_is_dropped("See [docs](http://x/must) now.", false)]
#[case::an_unmatched_link_opener_keeps_the_text_after_it("Read a](b and you must stop.", true)]
#[case::an_unclosed_backtick_stays_literal("Use ` and you must stop.", true)]
#[case::a_shorter_run_does_not_close_a_longer_span("Use `` a ` must `` now.", false)]
#[case::an_unclosed_run_leaves_a_later_span_to_close("A ``` b `x` you must stop.", true)]
fn requirement_reads_the_cleaned_sentence(#[case] sentence: &str, #[case] want: bool) {
    let src = format!("# T\n\n{sentence}\n");
    let kinds = kinds_for("a.md", &src, sentence);
    assert_eq!(has(&kinds, "requirement"), want, "{kinds:?}");
}

#[rstest]
#[case::link_text_is_kept("The [rejects](http://x) page loads.", true)]
#[case::a_verb_in_a_code_span_is_dropped("The server `rejects` unsigned requests.", false)]
#[case::an_unmatched_link_opener_keeps_the_text_after_it("The server a](b rejects requests.", true)]
#[case::an_unclosed_backtick_stays_literal("The server ` rejects requests.", true)]
fn enforced_invariant_reads_the_cleaned_sentence(#[case] sentence: &str, #[case] want: bool) {
    let src = format!("# T\n\n{sentence}\n");
    let kinds = kinds_for("a.md", &src, sentence);
    assert_eq!(has(&kinds, "enforced-invariant"), want, "{kinds:?}");
}

/// F5: the mechanism may come in the next sentence of the same paragraph, or in the sentence
/// before when its enforcement covers the guaranteed action and object, and a heading counts
/// only when the first paragraph of its section names it.
#[rstest]
#[case::next_sentence(
    "# T\n\nAn index never grants access. The server rejects every grant.\n",
    "An index never grants access.",
    "enforced-invariant",
    true
)]
#[case::next_sentence_without_mechanism(
    "# T\n\nAn index never grants access. It is a plain file.\n",
    "An index never grants access.",
    "enforced-invariant",
    false
)]
#[case::next_paragraph_is_too_far(
    "# T\n\nAn index never grants access.\n\nThe server rejects every grant.\n",
    "An index never grants access.",
    "enforced-invariant",
    false
)]
#[case::heading_with_mechanism(
    "# T\n\n## An index never grants access\n\nThe server rejects every grant.\n",
    "An index never grants access",
    "enforced-invariant",
    true
)]
#[case::heading_without_mechanism(
    "# T\n\n## An index never grants access\n\nIt is a plain file.\n",
    "An index never grants access",
    "enforced-invariant",
    false
)]
#[case::heading_mechanism_in_a_later_paragraph(
    "# T\n\n## An index never grants access\n\nIt is a plain file.\n\nThe server rejects every grant.\n",
    "An index never grants access",
    "enforced-invariant",
    false
)]
#[case::next_sentence_unrelated_enforcement(
    "# T\n\nThe agent never edits the lockfile. The UI rejects theme names.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::next_sentence_names_the_same_object(
    "# T\n\nThe agent never edits the lockfile. A hook rejects every edit to the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    true
)]
#[case::next_sentence_refers_back_with_a_pronoun(
    "# T\n\nThe agent never edits the lockfile. A hook rejects it.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    true
)]
#[case::previous_sentence_possible_rejection_is_no_enforcement(
    "# T\n\nA hook may reject edits to the lockfile. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_validation_is_no_enforcement(
    "# T\n\nA hook validates edits to the lockfile. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_names_the_same_object(
    "# T\n\nA hook rejects every edit to the lockfile. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    true
)]
#[case::previous_sentence_unrelated_enforcement(
    "# T\n\nThe UI rejects theme names. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_enforces_the_action_on_another_object(
    "# T\n\nA hook rejects edits to the cache. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_prevents_the_same_short_action_on_the_same_object(
    "# T\n\nA policy prevents logging tokens. The agent never logs tokens.\n",
    "The agent never logs tokens.",
    "enforced-invariant",
    true
)]
#[case::previous_sentence_quantifier_on_the_target_is_not_a_determiner(
    "# T\n\nA policy prevents logging any IP. The agent never logs an IP.\n",
    "The agent never logs an IP.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_coordinated_target_is_not_one_target(
    "# T\n\nA hook rejects edits to the staging and release manifests. The agent never edits staging credentials.\n",
    "The agent never edits staging credentials.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_names_the_same_target_explicitly(
    "# T\n\nA hook rejects edits to staging credentials. The agent never edits staging credentials.\n",
    "The agent never edits staging credentials.",
    "enforced-invariant",
    true
)]
#[case::previous_sentence_conditional_enforcement(
    "# T\n\nA hook rejects edits to the release manifest if it is signed. The agent never edits the release manifest.\n",
    "The agent never edits the release manifest.",
    "enforced-invariant",
    false
)]
#[case::previous_sentence_unconditional_enforcement(
    "# T\n\nA hook rejects edits to the release manifest. The agent never edits the release manifest.\n",
    "The agent never edits the release manifest.",
    "enforced-invariant",
    true
)]
#[case::a_pronoun_in_the_previous_sentence_does_not_point_ahead(
    "# T\n\nA hook rejects it. The agent never edits the lockfile.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::next_sentence_demonstrative_names_a_new_noun(
    "# T\n\nThe agent never edits the lockfile. This validator rejects malformed themes.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    false
)]
#[case::next_sentence_demonstrative_pronoun(
    "# T\n\nThe agent never edits the lockfile. This also prevents it.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    true
)]
#[case::next_sentence_demonstrative_pronoun_before_the_verb(
    "# T\n\nThe agent never edits the lockfile. That rejects the push.\n",
    "The agent never edits the lockfile.",
    "enforced-invariant",
    true
)]
#[case::heading_unrelated_enforcement(
    "# T\n\n## The agent never edits the lockfile\n\nThe UI rejects theme names.\n",
    "The agent never edits the lockfile",
    "enforced-invariant",
    false
)]
#[case::heading_names_the_same_object(
    "# T\n\n## The agent never edits the lockfile\n\nA hook rejects every edit to the lockfile.\n",
    "The agent never edits the lockfile",
    "enforced-invariant",
    true
)]
#[case::expect_label(
    "# T\n\n- **Expect:** `prime` writes no file.\n",
    "`prime` writes no file.",
    "expectation",
    true
)]
#[case::expect_negative_label(
    "# T\n\n**Expect (negative):** `prime` writes no file and creates no `.slopvac` directory.\n",
    "`prime` writes no file and creates no `.slopvac` directory.",
    "expectation",
    true
)]
#[case::expect_label_is_not_a_requirement(
    "# T\n\n**Expect:** the index is a plain file.\n",
    "the index is a plain file.",
    "requirement",
    false
)]
#[case::no_label(
    "# T\n\nThe `prime` command writes no file.\n",
    "The `prime` command writes no file.",
    "expectation",
    false
)]
fn reach_beyond_one_sentence(
    #[case] src: &str,
    #[case] needle: &str,
    #[case] kind: &str,
    #[case] want: bool,
) {
    let kinds = kinds_for("a.md", src, needle);
    assert_eq!(has(&kinds, kind), want, "{kinds:?}");
}

/// Each `structural-change-note-*` tagger keeps the conditions of its `change-note-*` twin,
/// so the structural tag covers the same headings and admonitions as `change-note` does.
#[test]
fn each_structural_change_note_tagger_keeps_the_conditions_of_its_twin() {
    let files = slopvac_context::TAGGER_FILES;
    let body = |name: &str| -> Vec<&str> {
        let (_, text) = files
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("no tagger {name}"));
        text.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("id:") && !l.starts_with("tag:"))
            .collect()
    };
    let twins: Vec<&str> = files
        .iter()
        .filter_map(|(n, _)| n.strip_prefix("taggers/structural-"))
        .collect();
    assert_eq!(
        twins,
        [
            "change-note-heading.yaml",
            "change-note-changelog-heading.yaml",
            "change-note-version-heading.yaml",
            "change-note-admonition.yaml"
        ]
    );
    for twin in twins {
        assert_eq!(
            body(&format!("taggers/structural-{twin}")),
            body(&format!("taggers/{twin}")),
            "{twin}"
        );
    }
}

/// The structural tag marks a change-note heading or admonition and not a sentence that only
/// names a version, which `change-note` also tags. `admonition_and_quote_blocks` covers the
/// admonition.
#[rstest]
#[case::upgrade_heading("# Upgrading\n\nThe old docs.\n", "The old docs", true)]
#[case::version_heading("# 2.0\n\nThe old docs.\n", "The old docs", true)]
#[case::version_sentence("# Flags\n\nThe v2 docs.\n", "The v2 docs", false)]
fn the_structural_change_note_tag_skips_a_version_sentence(
    #[case] src: &str,
    #[case] needle: &str,
    #[case] want: bool,
) {
    let kinds = kinds_for("a.md", src, needle);
    assert_eq!(
        has(&kinds, "structural-change-note"),
        want,
        "{src:?}: {kinds:?}"
    );
    assert!(has(&kinds, "change-note"), "{src:?}: {kinds:?}");
}
