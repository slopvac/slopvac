//! Containment of panics in the third-party TOML parser.
//!
//! `toml_edit` can panic on odd input, depending on the `toml_parser` version that the lock
//! selects. [`tree::parse_toml`](crate::tree::parse_toml), the one place that calls it, runs
//! the parser through [`contain`], which turns a panic into a [`ParseError`] with a fixed
//! message. The panic payload, which can hold input text or a source path, is dropped and
//! never reported.
//!
//! This crate installs no panic hook, because a hook would hide the panic from the fuzz
//! harness. The binary installs one that stays quiet while [`panic_is_contained`] is true.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::tree::ParseError;

/// The one message of a contained panic.
const FAILED: &str = "the parser failed on this input";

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

/// Whether the current thread is inside `contain`, so a panic here is caught and reported
/// as an error. A panic hook uses this to print nothing for it.
#[must_use]
pub fn panic_is_contained() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

#[cfg(test)]
thread_local! {
    static INJECT_PANIC: Cell<bool> = const { Cell::new(false) };
}

/// Make the next [`maybe_panic`] on this thread panic, so a test can check that an entry
/// point contains a panic in its parser. Compiled for tests only.
#[cfg(test)]
pub(crate) fn inject_panic() {
    INJECT_PANIC.with(|f| f.set(true));
}

/// Called first by each contained inner function; panics once after [`inject_panic`].
#[cfg(test)]
pub(crate) fn maybe_panic() {
    let injected = INJECT_PANIC.with(|f| f.replace(false));
    assert!(!injected, "injected panic with secret text at /home/user/x");
}

/// Run `f` as a contained region of any caller that parses TOML itself. A panic in it becomes
/// a [`ParseError`] with a fixed message, no span and `parser_failure` set; the payload is
/// dropped. While `f` runs on this thread, [`panic_is_contained`] is true.
///
/// # Errors
/// The fixed parser-failure error, when `f` panics.
pub fn contained<T>(f: impl FnOnce() -> T) -> Result<T, ParseError> {
    contain(|| Ok(f()))
}

/// Run `f`. A panic in it becomes a [`ParseError`] with a fixed message and no span.
pub(crate) fn contain<T>(f: impl FnOnce() -> Result<T, ParseError>) -> Result<T, ParseError> {
    let _guard = Guard::enter();
    // The state of `f` is built inside it and dropped with it, so nothing that a panic
    // left half-written is seen afterwards.
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(ParseError {
            message: FAILED.to_owned(),
            span: None,
            parser_failure: true,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_the_fixed_parse_error() {
        let result: Result<(), ParseError> = contain(|| panic!("secret text at /home/user/x"));
        let error = result.unwrap_err();
        assert_eq!(error.message, "the parser failed on this input");
        assert_eq!(error.span, None);
        assert_eq!(error.to_string(), "the parser failed on this input");
        assert!(!panic_is_contained());
    }

    #[test]
    fn the_flag_is_set_inside_and_clear_after() {
        assert!(!panic_is_contained());
        assert_eq!(contain(|| Ok(panic_is_contained())), Ok(true));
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
        let err = ParseError {
            message: "m".to_owned(),
            span: Some(1..2),
            parser_failure: false,
        };
        assert_eq!(contain::<()>(|| Err(err.clone())), Err(err));
        assert!(!panic_is_contained());
    }

    /// Every public entry point that reaches `toml_edit` must run it through `contain`.
    mod entry_points {
        use super::*;
        use crate::tree::parse_toml;

        fn assert_contained<T: std::fmt::Debug>(result: Result<T, ParseError>) {
            let error = result.unwrap_err();
            assert_eq!(error.message, "the parser failed on this input");
            assert_eq!(error.span, None);
            assert!(!panic_is_contained());
            // The injection fired once and is gone.
            maybe_panic();
        }

        #[test]
        fn parse_toml_contains_a_panic() {
            inject_panic();
            assert_contained(parse_toml("a = 1\n"));
        }

        /// A contained failure is told from malformed TOML by type, not by its message.
        #[test]
        fn a_contained_failure_differs_by_type_from_malformed_toml() {
            inject_panic();
            let contained = parse_toml("a = 1\n").unwrap_err();
            let malformed = parse_toml("a = \n").unwrap_err();
            assert!(contained.parser_failure);
            assert!(!malformed.parser_failure);
            assert!(malformed.span.is_some());
        }

        /// A contained failure is reported as `config-parse` with no position, and malformed
        /// TOML keeps its own.
        #[test]
        fn a_contained_failure_is_config_parse_with_no_position() {
            let first = |error: crate::ConfigError| match error {
                crate::ConfigError::Rejected(r) => {
                    (r.diagnostics[0].code, r.diagnostics[0].located)
                }
                other => panic!("not a rejection: {other:?}"),
            };
            inject_panic();
            let contained = crate::check_text("slopvac.toml", "a = 1\n".to_owned()).unwrap_err();
            let malformed = crate::check_text("slopvac.toml", "a = \n".to_owned()).unwrap_err();
            assert_eq!(first(contained), (crate::Code::Parse, false));
            assert_eq!(first(malformed), (crate::Code::Parse, true));
        }

        #[test]
        fn check_text_reports_config_parse_for_a_panic() {
            inject_panic();
            let error = crate::check_text("slopvac.toml", "a = 1\n".to_owned()).unwrap_err();
            assert_eq!(error.code(), crate::Code::Parse);
            let text = error.to_string();
            assert!(!text.contains("secret"), "{text}");
            assert!(!panic_is_contained());
        }
    }
}
