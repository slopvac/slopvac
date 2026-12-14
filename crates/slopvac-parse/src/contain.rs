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

    /// Every public entry point must run its parser through `contain`. Each test injects a
    /// panic into the inner function and calls the public one.
    mod entry_points {
        use slopvac_model::{SourceIndex, Span};

        use super::*;
        use crate::{
            HtmlView, mdx_syntax_spans, mdx_syntax_spans_counted, parse_html, parse_html_budget,
            parse_html_segments, parse_html_segments_stats, parse_html_stats, parse_markdown,
            parse_mdx,
        };

        const SOURCE: &str = "# Title\n\nSome text.\n";

        fn whole() -> Span {
            Span::new(0, SOURCE.len()).unwrap()
        }

        fn assert_contained<T: std::fmt::Debug>(result: Result<T, ParseError>) {
            assert_eq!(result.unwrap_err(), ParseError::Parser);
            assert!(!panic_is_contained());
            // The injection fired once and is gone.
            maybe_panic();
        }

        #[test]
        fn parse_mdx_contains_a_panic() {
            inject_panic();
            assert_contained(parse_mdx(SOURCE, whole()));
        }

        #[test]
        fn mdx_syntax_spans_contains_a_panic() {
            inject_panic();
            assert_contained(mdx_syntax_spans(SOURCE, whole()));
        }

        #[test]
        fn mdx_syntax_spans_counted_contains_a_panic() {
            inject_panic();
            assert_contained(mdx_syntax_spans_counted(SOURCE, whole()));
        }

        #[test]
        fn parse_markdown_contains_a_panic() {
            inject_panic();
            assert_contained(parse_markdown(SOURCE, whole()));
        }

        #[test]
        fn parse_html_contains_a_panic() {
            inject_panic();
            assert_contained(parse_html(SOURCE, whole()));
        }

        #[test]
        fn parse_html_stats_contains_a_panic() {
            inject_panic();
            assert_contained(parse_html_stats(SOURCE, whole()));
        }

        #[test]
        fn parse_html_budget_contains_a_panic() {
            inject_panic();
            assert_contained(parse_html_budget(SOURCE, whole(), 32, 4096));
        }

        #[test]
        fn parse_html_segments_contains_a_panic() {
            let index = SourceIndex::disk(SOURCE);
            inject_panic();
            assert_contained(parse_html_segments(SOURCE, &index, &[whole()]));
        }

        #[test]
        fn parse_html_segments_stats_contains_a_panic() {
            let index = SourceIndex::disk(SOURCE);
            inject_panic();
            assert_contained(parse_html_segments_stats(SOURCE, &index, &[whole()]));
        }

        #[test]
        fn html_view_new_contains_a_panic() {
            inject_panic();
            assert_contained(HtmlView::new(SOURCE));
        }
    }
}
