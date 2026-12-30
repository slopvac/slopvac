//! The spans every lexical core rule finds, pinned as `insta` snapshots.
//!
//! `fixtures/token-cover.json` holds texts that cover every rule and matched-form pair of the
//! frozen corpus, every text with U+0130 or U+0131, and a probe for each declared token that
//! no corpus text matches (`fixtures/derive_token_cover.py`). A rule or token that the core
//! data drops changes a snapshot, and so does a pattern edit that moves a span. The texts are
//! split into four shards so that nextest runs them in parallel.
//!
//! `core_rules.rs` runs the same projection over every text of `fixtures/pattern-parity.json`
//! (`nightly_full_corpus`), in a binary that nextest excludes from pull request runs.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::Path;

use slopvac_model::PluginId;
use slopvac_rules::{CompileOptions, RuleSet};

use crate::common;

use common::{spans, texts};

const SHARDS: usize = 4;

/// The core data, loaded with the options of the embedded core load (trusted, on the JIT).
fn core() -> RuleSet {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../slopvac-plugin-loader/core/categories");
    let options = CompileOptions {
        trusted_patterns: true,
        jit: true,
        ..CompileOptions::default()
    };
    RuleSet::load_dir(&PluginId::new("core").unwrap(), &dir, &options)
        .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
}

/// The texts of one shard: runs of consecutive texts with about the same byte count, since
/// the match time grows with the text length. A shard starts at the first text that takes the
/// running byte count past its share.
fn shard_range(texts: &[String], shard: usize) -> std::ops::Range<usize> {
    let total: usize = texts.iter().map(String::len).sum();
    let start_of = |n: usize| {
        if n == 0 {
            return 0;
        }
        if n == SHARDS {
            return texts.len();
        }
        let mut sum = 0;
        texts
            .iter()
            .position(|t| {
                sum += t.len();
                sum > total * n / SHARDS
            })
            .unwrap_or(texts.len())
    };
    start_of(shard)..start_of(shard + 1)
}

#[rstest::rstest]
#[case::shard_0(0)]
#[case::shard_1(1)]
#[case::shard_2(2)]
#[case::shard_3(3)]
fn heavy_token_cover_spans(#[case] shard: usize) {
    let texts = texts("token-cover.json");
    let range = shard_range(&texts, shard);
    insta::assert_snapshot!(
        format!("token_cover_shard_{shard}"),
        spans(&core(), &texts, range)
    );
}
