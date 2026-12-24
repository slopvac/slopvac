//! Checks the Python reference cases for word counts, text types and sentence splits against `slopvac-text`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::cast_possible_truncation)]
#![expect(
    clippy::disallowed_methods,
    reason = "test: the reference texts are a few lines, and these tests check the unlimited split itself"
)]

use serde_json::Value;
use slopvac_text::{Sentence, TextType, classify_text_type, count_words, split_sentences};

fn cases() -> Vec<Value> {
    serde_json::from_str::<Value>(include_str!("fixtures/reference.json"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn kind(name: &str) -> TextType {
    serde_json::from_value(Value::String(name.to_owned())).unwrap()
}

#[test]
fn word_counts_match_the_python_reference() {
    for c in cases() {
        let text = c["text"].as_str().unwrap();
        assert_eq!(
            count_words(text).unwrap(),
            c["words"].as_u64().unwrap() as usize,
            "{text:?}"
        );
    }
}

#[test]
fn text_types_match_the_python_reference() {
    for c in cases() {
        let text = c["text"].as_str().unwrap();
        assert_eq!(
            classify_text_type(text).unwrap(),
            kind(c["text_type"].as_str().unwrap()),
            "{text:?}"
        );
    }
}

/// Reference cases the Rust splitter splits differently on purpose (fixtures/divergences.md,
/// "Sentence start before a lowercase name"): each fixture text with its full Rust records,
/// reviewed by hand. Every other reference case must match Python exactly.
fn divergent_cases() -> Vec<Value> {
    serde_json::from_str::<Value>(include_str!("fixtures/divergent_sentences.json"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn assert_records(text: &str, got: &[Sentence], want: &[Value]) {
    assert_eq!(
        got.len(),
        want.len(),
        "sentence count for {text:?}: {got:?}"
    );
    for (g, w) in got.iter().zip(want) {
        assert_eq!(g.text, w["text"].as_str().unwrap(), "{text:?}");
        assert_eq!(g.start, w["start"].as_u64().unwrap() as usize, "{text:?}");
        assert_eq!(g.end, w["end"].as_u64().unwrap() as usize, "{text:?}");
        assert_eq!(
            g.word_count,
            w["word_count"].as_u64().unwrap() as usize,
            "{text:?}"
        );
        assert_eq!(
            g.text_type,
            kind(w["text_type"].as_str().unwrap()),
            "{text:?}"
        );
        assert_eq!(&text[g.start..g.end], g.text);
    }
}

#[test]
fn sentences_match_the_python_reference() {
    let divergent = divergent_cases();
    let mut used = vec![0; divergent.len()];
    for c in cases() {
        let text = c["text"].as_str().unwrap();
        let got = split_sentences(text).unwrap();
        let want = match divergent.iter().position(|d| d["text"] == text) {
            Some(i) => {
                used[i] += 1;
                // The divergence must be real: Python's records differ from the Rust ones.
                assert_ne!(divergent[i]["sentences"], c["sentences"], "{text:?}");
                &divergent[i]["sentences"]
            }
            None => &c["sentences"],
        };
        assert_records(text, &got, want.as_array().unwrap());
    }
    assert_eq!(
        used,
        vec![1; divergent.len()],
        "each divergent case names one fixture"
    );
}

/// The `- **Language:**` fixture: a period after an ordinary word ends the sentence before
/// a lowercase crate name that a verb follows, so `rayon`, `crossbeam-channel` and `ureq`
/// each open a sentence. Python keeps each joined to the sentence before it.
#[test]
fn a_lowercase_crate_name_opens_a_sentence() {
    let text = cases()
        .into_iter()
        .map(|c| c["text"].as_str().unwrap().to_owned())
        .find(|t| t.starts_with("- **Language:** Rust, in a Cargo workspace."))
        .unwrap();
    let got: Vec<(usize, usize, usize, &str)> = split_sentences(&text)
        .unwrap()
        .iter()
        .map(|s| (s.start, s.end, s.word_count, &text[s.start..s.end]))
        .collect();
    assert_eq!(
        got,
        [
            (0, 43, 6, "- **Language:** Rust, in a Cargo workspace."),
            (
                44,
                163,
                18,
                "The Python 2.x code is the reference implementation until the golden suite \
                 passes.\n- **Concurrency:** no async runtime."
            ),
            (164, 187, 4, "rayon handles CPU work."),
            (188, 226, 5, "Dedicated threads handle waiting work."),
            (
                227,
                306,
                9,
                "crossbeam-channel connects them, and `select!` with deadlines handles timeouts."
            ),
            (
                307,
                404,
                14,
                "ureq handles HTTP.\n- **Engine:** slopvac matches every rule itself, and Vale \
                 is removed entirely."
            ),
            (
                405,
                476,
                10,
                "The README keeps an \"Inspired by Vale\" section that thanks the project."
            ),
        ]
    );
}

/// Intended divergence from the Python reference (tests/fixtures/divergences.md): the
/// lead-in of a vertical list reports its true start when the text begins with
/// whitespace. Python reports offset 0, which does not slice back to the sentence.
#[test]
fn list_lead_in_keeps_its_true_offset_after_leading_whitespace() {
    let text = "  Do the following:\n- Open the file.\n- Close the file.";
    let got = split_sentences(text).unwrap();
    let spans: Vec<(usize, usize, &str)> = got
        .iter()
        .map(|s| (s.start, s.end, s.text.as_str()))
        .collect();
    assert_eq!(
        spans,
        [
            (2, 19, "Do the following:"),
            (20, 36, "- Open the file."),
            (37, 54, "- Close the file."),
        ]
    );
    for s in &got {
        assert_eq!(&text[s.start..s.end], s.text);
    }
}

#[test]
fn spacing_marks_are_word_characters_like_python() {
    // U+0903 is a spacing mark. Python's \w includes it, so the digits after it are not
    // a standalone number and "degrees Celsius" stays two words: 3 in total.
    assert_eq!(count_words("a\u{903}10 degrees Celsius").unwrap(), 3);
}

/// U+A7CE is a capital letter only from Unicode 17. The reference reads Unicode 16, where
/// `str.isupper` is false for it, so "Check it. \u{A7CE} more prose follows." is one
/// sentence there (Python 3.14.8). Rust's own `char::is_uppercase` would split it. The
/// word count is not compared: `regex` reads a later Unicode release than PCRE2, a
/// divergence recorded in tests/fixtures/divergences.md.
#[test]
fn sentence_opener_uppercase_follows_unicode_16_like_python() {
    let got = split_sentences("Check it. \u{A7CE} more prose follows.").unwrap();
    assert_eq!(got.len(), 1);
}

/// The lowercase counterpart: U+A7CF is a small letter only from Unicode 17, so it opens no
/// sentence after a plain period, even before a verb. The lowercase-name opener reads ASCII
/// case only, which no Unicode release changes; Rust's own `char::is_lowercase` would split.
#[test]
fn sentence_opener_lowercase_follows_unicode_16_like_python() {
    let got = split_sentences("Check the file. \u{A7CF} reads more prose.").unwrap();
    assert_eq!(got.len(), 1);
}
