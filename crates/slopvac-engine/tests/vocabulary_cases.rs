//! The vocabulary rules on the shipped example blocklist, with fixed expectations.
//!
//! The golden suite runs an empty config, so it sets no word blocklist and records no
//! vocabulary finding. These cases lint a few texts with `examples/blocklist.toml` and the
//! `normal` profile, and assert where the vocabulary rule reports: line, start column, end
//! column and matched text. The texts and positions were recorded from the Vale oracle that
//! this file replaces.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(missing_docs, reason = "test code")]

mod common;

use common::{legacy_engine_with_blocklist, root};
use slopvac_engine::Input;
use slopvac_terms::Blocklist;

const OWNER: &str = "core:ste-words.word-outside-controlled-vocabulary";

/// One finding: line, start column, end column, matched text.
type Row = (usize, usize, usize, String);

fn sweep(text: &str) -> Vec<Row> {
    let blocklist =
        Blocklist::load(&root().join("packages/slopvac-lint/examples/blocklist.toml")).unwrap();
    let engine = legacy_engine_with_blocklist("normal", &blocklist);
    let doc = engine.lint(&Input::markdown("case.md", text)).unwrap();
    let mut rows: Vec<Row> = doc
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == OWNER)
        .map(|f| {
            // A match that spans lines ends at the end of its first line.
            let end = f.extent().map_or(f.start(), |e| e.end);
            let end_column = if end.line() == f.start().line() {
                end.column()
            } else {
                text.lines()
                    .nth(f.start().line() - 1)
                    .map_or(0, |l| l.chars().count())
                    + 1
            };
            (
                f.start().line(),
                f.start().column(),
                end_column,
                f.matched_text().to_owned(),
            )
        })
        .collect();
    rows.sort();
    rows
}

fn rows(expected: &[(usize, usize, usize, &str)]) -> Vec<Row> {
    expected
        .iter()
        .map(|&(line, column, end, word)| (line, column, end, word.to_owned()))
        .collect()
}

#[test]
fn markdown_scopes_and_word_forms() {
    // Prose in inline HTML counts, inline code does not, a hyphenated word stays whole, and
    // a table cell and a list item are prose.
    let text = "# Deploy the app\n\nThe deploy failed. We deploy it again.\n\nThe `deploy` flag sets deploy-time mode.\n\nPlease request the data.\n\nThis is <em>easy</em> to do, and the <b>request</b> works.\n\n| Step | Action |\n| --- | --- |\n| 1 | Please <b>request</b> the data quickly |\n\n- Execute the plan correctly\n- Added the key\n\n<table>\n<tr><td>request</td></tr>\n</table>\n";
    assert_eq!(
        sweep(text),
        rows(&[
            (3, 5, 11, "deploy"),
            (7, 8, 15, "request"),
            (9, 13, 17, "easy"),
            (13, 17, 24, "request"),
            (13, 38, 45, "quickly"),
            (15, 3, 10, "Execute"),
            (15, 20, 29, "correctly"),
        ])
    );
}

#[test]
fn a_blocked_word_in_a_list_of_adjectives() {
    let text = "The guide is clear, concise, and easy to follow.\n\nThe release covers planning, implementation, and testing.\n";
    assert_eq!(sweep(text), rows(&[(1, 34, 38, "easy")]));
}

#[test]
fn a_blocked_word_in_a_negative_sentence() {
    let text = "The deploy helper itself never creates a branch, a tag, a release or a webhook.\n\nThe deploy helper writes one file, `.deploy/state.json`; branch protection rejects its token on `main`.\n";
    assert_eq!(
        sweep(text),
        rows(&[(1, 5, 11, "deploy"), (3, 5, 11, "deploy")])
    );
}

#[test]
fn a_blocked_word_after_a_first_sentence() {
    let text = "The release agent never merges a pull request. It runs no deploy step before the release gate resolves.\n\nA maintainer merges the release pull request. CI starts the deploy job after the release gate resolves.\n";
    assert_eq!(
        sweep(text),
        rows(&[(1, 59, 65, "deploy"), (3, 61, 67, "deploy")])
    );
}

#[test]
fn a_blocked_word_in_a_figurative_phrase() {
    let text = "Caching the manifest is an easy win.\n\nCaching the manifest removes 300 ms from every cold start.\n";
    assert_eq!(sweep(text), rows(&[(1, 28, 32, "easy")]));
}

#[test]
fn a_blocked_word_after_an_opener() {
    let text = "Obviously, the flag is easy to use.\n\nThe flag takes one argument, a glob.\n";
    assert_eq!(sweep(text), rows(&[(1, 24, 28, "easy")]));
}

#[test]
fn deploy_as_a_verb_only_matches_the_verb_form() {
    // Only the verb form is on the blocklist; the noun "deployment" on line 3 is not reported.
    let text = "The deploy failed because the image tag was missing.\n\nThe deployment failed because the image tag was missing.\n";
    assert_eq!(sweep(text), rows(&[(1, 5, 11, "deploy")]));
}

#[test]
fn clean_prose_has_no_finding() {
    let text = "As of my last update, the loader retried twice.\n\nThe loader retries twice.\n";
    assert_eq!(sweep(text), rows(&[]));
}
