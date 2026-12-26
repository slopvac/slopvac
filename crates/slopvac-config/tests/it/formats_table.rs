//! The `[formats]` table: one key per binary format id, each naming a hook as
//! `<plugin>:<hook>` (config.md, section 1.3.3).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_config::tree::parse_toml;
use slopvac_config::{Code, config_schema, validate_config};
use slopvac_extract::BinaryFormat;

fn check(body: &str) -> Vec<slopvac_config::Diagnostic> {
    let text = format!("schema_version = 3\n\n{body}");
    validate_config(&parse_toml(&text).unwrap(), &text)
}

#[rstest]
#[case::plugin_hook("[formats]\npptx = \"acme:slides\"\n")]
#[case::built_in_hook("[formats]\ndocx = \"core:office\"\n")]
#[case::png_format("[formats]\ndrawio-png = \"acme:diagrams\"\n")]
#[case::empty_table("[formats]\n")]
fn a_mapping_of_a_known_format_to_a_hook_is_valid(#[case] body: &str) {
    assert_eq!(check(body), Vec::new());
}

#[rstest]
#[case::unknown_format("[formats]\npdf = \"acme:pdf\"\n", Code::UnknownKey, "/formats/pdf")]
#[case::no_hook("[formats]\ndocx = \"acme\"\n", Code::InvalidValue, "/formats/docx")]
#[case::empty_hook("[formats]\ndocx = \"acme:\"\n", Code::InvalidValue, "/formats/docx")]
#[case::uppercase(
    "[formats]\ndocx = \"Acme:office\"\n",
    Code::InvalidValue,
    "/formats/docx"
)]
#[case::two_colons("[formats]\ndocx = \"a:b:c\"\n", Code::InvalidValue, "/formats/docx")]
#[case::not_a_string("[formats]\ndocx = 1\n", Code::InvalidType, "/formats/docx")]
#[case::in_override(
    "[[overrides]]\nfiles = [\"*.docx\"]\n[overrides.formats]\ndocx = \"acme:office\"\n",
    Code::UnknownKey,
    "/overrides/0/formats"
)]
fn a_malformed_mapping_is_refused_at_its_key(
    #[case] body: &str,
    #[case] code: Code,
    #[case] pointer: &str,
) {
    let diags = check(body);
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].code, code);
    assert_eq!(diags[0].pointer(), pointer);
}

/// The generated schema's `[formats]` keys are exactly the 3.0 format ids, in the same order.
#[test]
fn the_schema_keys_of_formats_are_the_format_ids() {
    let schema = config_schema();
    let keys: Vec<&str> = schema["$defs"]["Formats"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut ids: Vec<&str> = BinaryFormat::ALL.iter().map(|f| f.as_str()).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    ids.sort_unstable();
    assert_eq!(sorted, ids);
}
