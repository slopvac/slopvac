//! Containment of panics in the third-party front-matter parsers (`toml_edit`, `saphyr`).
//!
//! A panic becomes a [`ParseError`] with a fixed message. The panic payload, which can hold
//! input text or a source path, is dropped. This crate installs no panic hook: a hook would
//! hide the panic from the fuzz harness. A binary can install one that stays quiet while
//! [`panic_is_contained`] is true.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::{Format, ParseError};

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

/// Whether the current thread is inside a contained parse, so a panic here is caught and
/// reported as an error. A panic hook uses this to print nothing for it.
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

/// Called first by the contained inner function; panics once after [`inject_panic`].
#[cfg(test)]
pub(crate) fn maybe_panic() {
    let injected = INJECT_PANIC.with(|f| f.replace(false));
    assert!(!injected, "injected panic with secret text at /home/user/x");
}

/// Run `f`. A panic in it becomes a [`ParseError`] for `format`.
pub(crate) fn contain<T>(
    format: Format,
    f: impl FnOnce() -> Result<T, ParseError>,
) -> Result<T, ParseError> {
    let _guard = Guard::enter();
    // The state of `f` is built inside it and dropped with it.
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err(ParseError::parser_failure(format)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_the_fixed_error() {
        let result: Result<(), ParseError> =
            contain(Format::Toml, || panic!("secret text at /home/user/x"));
        let error = result.unwrap_err();
        assert_eq!(error.format, Format::Toml);
        assert_eq!(error.message, "the parser failed on this input");
        assert_eq!(error.span, None);
        assert!(error.is_parser_failure());
        assert!(!panic_is_contained());
    }

    #[test]
    fn the_flag_is_set_inside_and_clear_after() {
        assert!(!panic_is_contained());
        assert_eq!(contain(Format::Yaml, || Ok(panic_is_contained())), Ok(true));
        assert!(!panic_is_contained());
    }

    #[test]
    fn ok_and_err_pass_through_unchanged() {
        assert_eq!(contain(Format::Json, || Ok(7)), Ok(7));
        let error = ParseError::new(Format::Json, "bad", None);
        assert_eq!(
            contain::<()>(Format::Json, || Err(error.clone())),
            Err(error)
        );
    }

    /// Every public entry point must run its parser through `contain`.
    mod entry_points {
        use super::*;
        use crate::{FrontMatter, Limits, detect};

        const DOC: &str = "---\ntitle: x\n---\nbody\n";

        fn assert_contained<T: std::fmt::Debug>(result: Result<T, ParseError>) {
            let error = result.unwrap_err();
            assert_eq!(error.format, Format::Yaml);
            assert_eq!(error.message, "the parser failed on this input");
            assert_eq!(error.span, None);
            assert!(error.is_parser_failure());
            assert!(!panic_is_contained());
            maybe_panic();
        }

        #[test]
        fn malformed_blocks_are_not_parser_failures() {
            for doc in [
                "+++\nkey = \n+++\nbody\n",
                "---\nkey: [unclosed\n---\nbody\n",
                "{\"a\": }\nbody\n",
            ] {
                let error = FrontMatter::parse(doc).unwrap_err();
                assert!(!error.is_parser_failure(), "{doc:?}: {error}");
            }
        }

        #[test]
        fn a_block_over_the_limit_is_not_a_parser_failure() {
            let limits = Limits {
                max_input_bytes: 1,
                ..Limits::default()
            };
            let error = FrontMatter::parse_with(DOC, &limits).unwrap_err();
            assert!(!error.is_parser_failure());
        }

        #[test]
        fn parse_contains_a_panic() {
            inject_panic();
            assert_contained(FrontMatter::parse(DOC));
        }

        #[test]
        fn parse_with_contains_a_panic() {
            inject_panic();
            assert_contained(FrontMatter::parse_with(DOC, &Limits::default()));
        }

        #[test]
        fn parse_block_contains_a_panic() {
            let block = detect(DOC).unwrap();
            inject_panic();
            assert_contained(FrontMatter::parse_block(DOC, block));
        }

        #[test]
        fn parse_block_with_contains_a_panic() {
            let block = detect(DOC).unwrap();
            inject_panic();
            assert_contained(FrontMatter::parse_block_with(
                DOC,
                block,
                &Limits::default(),
            ));
        }
    }
}
