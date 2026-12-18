//! The length floor of a genre file's text fields, read through `GenreSpec::from_yaml` and
//! `validate`. One character is enough and none is refused, whichever field holds the text.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use slopvac_context::GenreSpec;

fn verdict(body: &str) -> bool {
    let text = format!("schema_version: 3\nid: t\n{body}");
    GenreSpec::from_yaml(&text).unwrap().validate().is_ok()
}

#[rstest]
#[case::title("title: '{}'\n")]
#[case::description("description: '{}'\n")]
#[case::surfaces("surfaces: '{}'\n")]
#[case::path_glob("detect:\n  signals:\n    - {{kind: path, glob: '{}'}}\n")]
#[case::front_matter_key("detect:\n  signals:\n    - {{kind: front-matter, key: '{}'}}\n")]
#[case::heading_pattern("detect:\n  signals:\n    - {{kind: heading, pattern: '{}'}}\n")]
fn a_field_takes_one_character_and_refuses_none(#[case] template: &str) {
    // One ASCII character, then one non-ASCII character of two bytes and one of three: the floor
    // counts characters, so a byte-length check would pass here too at a floor of one and only
    // fail once the floor rises.
    for text in ["a", "\u{e9}", "\u{65e5}"] {
        assert!(verdict(
            &template
                .replace("{}", text)
                .replace("{{", "{")
                .replace("}}", "}")
        ));
    }
    assert!(!verdict(
        &template
            .replace("{}", "")
            .replace("{{", "{")
            .replace("}}", "}")
    ));
}
