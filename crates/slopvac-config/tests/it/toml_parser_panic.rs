//! Inputs that `toml_parser` 1.1.7 turned into a `toml_edit` 0.25.21 panic
//! (`parser/document.rs:198` and `:201`). Shipped builds hold `toml_edit` 0.25.22 with
//! `toml_parser` 1.1.7 and answer each with a parse error.
//! A dependency bump that brings the panic back fails these tests, because every call below
//! runs bare: nothing here catches an unwind, so a panic is a failed test.
//!
//! The inputs come from the `config_load` fuzz target (rust-fuzz run 49296411428). Each file
//! is named by the SHA-1 of its bytes, and `fuzz/seeds/config_load/rv-panic-<sha1>` holds the
//! same bytes as a seed.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::Path;

use slopvac_config::tree::parse_toml;
use slopvac_config::{Code, ConfigError, PluginFile, Presets, Setting, load_text};

const INPUTS: [(&str, &str); 2] = [
    (
        "cbc7a19558595013399799c6256ae0ada049b2c6",
        include_str!("../fixtures/toml-panic/cbc7a19558595013399799c6256ae0ada049b2c6"),
    ),
    (
        "d33d6db442e836adc88e145c0573b79e23639bd8",
        include_str!("../fixtures/toml-panic/d33d6db442e836adc88e145c0573b79e23639bd8"),
    ),
];

/// No plugins behind the loader: the tests exercise config parsing alone.
struct NoPresets;

impl Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
        None
    }
}

#[test]
fn parse_toml_returns_an_error_for_each_input() {
    for (name, text) in INPUTS {
        assert!(parse_toml(text).is_err(), "{name} parsed");
    }
}

#[test]
fn load_text_rejects_each_input_as_config_parse() {
    for (name, text) in INPUTS {
        let err = load_text(
            Path::new("slopvac.toml"),
            "slopvac.toml",
            text.to_owned(),
            &NoPresets,
        )
        .expect_err(name);
        let ConfigError::Rejected(rejected) = err else {
            panic!("{name}: not a rejection: {err}");
        };
        assert!(
            rejected.diagnostics.iter().any(|d| d.code == Code::Parse),
            "{name}: no config-parse diagnostic in {:?}",
            rejected.diagnostics
        );
    }
}
