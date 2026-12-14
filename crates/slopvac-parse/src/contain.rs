//! Containment of panics in the third-party parsers.
//!
//! `markdown`, `pulldown-cmark`, `html5gum` and `html5ever` can panic on odd input. Each
//! public entry point of this crate runs its parser through [`contain`], which turns a
//! panic into [`ParseError::Parser`]. The panic payload, which can hold input text or a
//! source path, is dropped and never reported.
//!
//! This crate installs no panic hook, because a hook would hide the panic from the fuzz
//! harness. The binary installs one that stays quiet while [`panic_is_contained`] is true.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ParseError;

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Restores the depth on every exit path, including an unwind.
struct Guard;

impl Guard {
    fn enter() -> Self {
        DEPTH.with(|d| d.set(d.get().saturating_add(1)));
        Self
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// Whether the current thread is inside [`contain`], so a panic here is caught and reported
/// as an error. A panic hook uses this to print nothing for it.
#[must_use]
pub fn panic_is_contained() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

/// Run `f`. A panic in it becomes [`ParseError::Parser`].
pub(crate) fn contain<T>(f: impl FnOnce() -> Result<T, ParseError>) -> Result<T, ParseError> {
    let _guard = Guard::enter();
    // The state of `f` is built inside it and dropped with it, so nothing that a panic
    // left half-written is seen afterwards.
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(ParseError::Parser))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::mdx("mdx")]
    #[case::markdown("markdown")]
    #[case::html_stream("html stream")]
    fn a_panic_becomes_the_fixed_parser_error(#[case] format: &str) {
        let result: Result<(), ParseError> =
            contain(|| panic!("secret {format} text at /home/user/x"));
        let error = result.unwrap_err();
        assert_eq!(error, ParseError::Parser);
        assert_eq!(error.to_string(), "the parser failed on this input");
        assert!(!panic_is_contained());
    }

    #[test]
    fn the_flag_is_set_inside_and_clear_after() {
        assert!(!panic_is_contained());
        let inside = contain(|| Ok(panic_is_contained()));
        assert_eq!(inside, Ok(true));
        assert!(!panic_is_contained());
    }

    #[test]
    fn nested_calls_keep_the_flag_until_the_outer_one_ends() {
        let after_inner = contain(|| {
            let _ = contain(|| Ok(()));
            Ok(panic_is_contained())
        });
        assert_eq!(after_inner, Ok(true));
        assert!(!panic_is_contained());
    }

    #[test]
    fn ok_and_err_pass_through_unchanged() {
        assert_eq!(contain(|| Ok(7)), Ok(7));
        assert_eq!(
            contain::<()>(|| Err(ParseError::Budget)),
            Err(ParseError::Budget)
        );
        assert!(!panic_is_contained());
    }
}
