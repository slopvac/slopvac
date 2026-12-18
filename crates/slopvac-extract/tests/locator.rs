//! The report escape of a locator (lint-report.md, section Locator).

use rstest::rstest;
use slopvac_extract::{escape_locator, escaped_len};

#[rstest]
#[case::lrm("a\u{200E}b", "a%E2%80%8Eb")]
#[case::rlm("a\u{200F}b", "a%E2%80%8Fb")]
#[case::alm("a\u{61C}b", "a%D8%9Cb")]
fn a_bidirectional_mark_is_escaped_per_utf8_byte(#[case] locator: &str, #[case] escaped: &str) {
    assert_eq!(escape_locator(locator), escaped);
    assert_eq!(escaped_len(locator), escaped.chars().count());
}
