//! The slug check: a lower-case letter, then lower-case letters, digits and hyphens.
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use rstest::rstest;
use slopvac_model::is_slug;

#[rstest]
#[case::one_letter("a", true)]
#[case::letter_hyphen_digit("a-1", true)]
#[case::empty("", false)]
#[case::starts_with_a_digit("1a", false)]
#[case::upper_case("A", false)]
#[case::underscore("a_b", false)]
#[case::space("a b", false)]
#[case::trailing_newline("a\n", false)]
fn a_slug_is_a_lower_case_letter_then_letters_digits_and_hyphens(
    #[case] text: &str,
    #[case] expected: bool,
) {
    assert_eq!(is_slug(text), expected);
}
