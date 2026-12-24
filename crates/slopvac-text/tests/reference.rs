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
use slopvac_text::{TextType, classify_text_type, count_words, split_sentences};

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
/// "Sentence start before a lowercase name"). [`a_lowercase_name_opens_a_sentence`] pins them.
const LOWERCASE_NAME_CASES: &[&str] = &[
    "Status: approved direction, 2026-11-14.",
    "- **Language:** Rust, in a Cargo workspace.",
    "- **Data plugins** hold rules, styles, genres, terms,",
    "- **prime:**\n  - The base topic is about 250 words",
    "- **Compatibility:** a generated matrix of every 2",
];

#[test]
fn sentences_match_the_python_reference() {
    for c in cases() {
        let text = c["text"].as_str().unwrap();
        if LOWERCASE_NAME_CASES.iter().any(|p| text.starts_with(p)) {
            continue;
        }
        let got = split_sentences(text).unwrap();
        let want = c["sentences"].as_array().unwrap();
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

/// Intended divergence from the Python reference (slopvac-8l4.24.83): a period after an
/// ordinary lowercase word ends the sentence when a lowercase name follows, and so does a
/// period before a numbered alternative such as `(2) A`. Python keeps both joined.
#[test]
fn a_lowercase_name_opens_a_sentence() {
    let mut seen = 0;
    for case in cases() {
        let text = case["text"].as_str().unwrap();
        if !LOWERCASE_NAME_CASES.iter().any(|p| text.starts_with(p)) {
            continue;
        }
        seen += 1;
        let got = split_sentences(text).unwrap();
        assert!(
            got.len() > case["sentences"].as_array().unwrap().len(),
            "{text:?}"
        );
        assert!(got.iter().all(|s| text[s.start..s.end] == s.text));
    }
    assert_eq!(seen, LOWERCASE_NAME_CASES.len());
}
