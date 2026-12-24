//! A config has no `root` key: the nearest config is the root for its files (config.md, section 2).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use slopvac_config::tree::parse_toml;
use slopvac_config::{Code, validate_config};

fn check(body: &str) -> Vec<slopvac_config::Diagnostic> {
    let text = format!("schema_version = 3\n{body}");
    validate_config(&parse_toml(&text).unwrap(), &text)
}

#[test]
fn a_root_key_is_unknown_and_its_help_points_to_extends() {
    let found = check("root = true\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, Code::UnknownKey);
    assert_eq!(found[0].pointer(), "/root");
    let help = found[0].help.as_deref().unwrap();
    assert!(help.contains("`extends`"), "{help}");
    assert!(!help.contains("did you mean"), "{help}");
}

#[test]
fn another_unknown_key_keeps_its_own_help() {
    let found = check("profil = \"normal\"\n");
    assert_eq!(found[0].code, Code::UnknownKey);
    assert!(found[0].help.as_deref().unwrap().contains("did you mean"));
}

#[test]
fn a_root_key_in_a_style_keeps_the_ordinary_unknown_key_help() {
    let text = "schema_version = 3\nroot = true\n";
    let found = slopvac_config::validate_style(&parse_toml(text).unwrap(), text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, Code::UnknownKey);
    let help = found[0].help.as_deref().unwrap_or_default();
    assert!(!help.contains("`extends`"), "{help}");
}
