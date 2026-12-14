//! A filter for the known panics of two third-party parsers, for the targets that reach them.
//!
//! `markdown` 1.0.0 and `toml_edit` 0.25.19 and 0.25.21 panic on small inputs. `slopvac-parse` and
//! `frontmatter-spans` catch those panics and report a parse error, but libFuzzer's hook
//! aborts before any unwinding, so a target would stop at the first known panic and never
//! fuzz past it. [`install`] adds a hook that stays silent for a panic that matches the
//! allow-list and is contained. Every other panic goes to the hook that was installed
//! before, which aborts.
//!
//! The decision is [`is_known_contained`]: the exact crate directory with its version, the
//! file, the line, and a containing `catch_unwind` around the panic. The entries are
//! approved departures in `docs/engineering.md`. Remove an entry when a bump fixes it.
//!
//! Targets that call [`install`] from `fuzz_target!(init: ..)`, which libfuzzer-sys 0.4.13
//! runs after it installs its hook (`lib.rs:253` then `256`): `parse_document`,
//! `lint_document`, `fix_document`, `lsp_session`, `lsp_wire`, `frontmatter_spans`,
//! `config_load`, `config_extends`, `pack_load`, `claims_compare`, `migrate_inputs` and
//! `diagram_extract`.

use std::panic::{PanicHookInfo, set_hook, take_hook};
use std::path::Path;

/// A panic location that is known and contained: the source path under the registry,
/// starting at the crate directory, and the line.
const ALLOWED: [(&str, u32); 6] = [
    ("markdown-1.0.0/src/to_mdast.rs", 193),
    ("markdown-1.0.0/src/to_mdast.rs", 1277),
    ("toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs", 198),
    ("toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs", 201),
    // The version that `fuzz/Cargo.lock` pins, with the same two `expect` calls.
    ("toml_edit-0.25.19+spec-1.1.0/src/parser/document.rs", 198),
    ("toml_edit-0.25.19+spec-1.1.0/src/parser/document.rs", 201),
];

/// Whether a panic at `file:line` is a known one that a `catch_unwind` contains
/// (`contained`). The path matches by whole components, so `xmarkdown-1.0.0/..` does not.
#[must_use]
pub fn is_known_contained(file: &str, line: u32, contained: bool) -> bool {
    contained
        && ALLOWED
            .iter()
            .any(|&(suffix, at)| at == line && Path::new(file).ends_with(suffix))
}

/// Runs `previous` unless the panic is known and contained.
fn on_panic(file: &str, line: u32, contained: bool, previous: impl FnOnce()) {
    if !is_known_contained(file, line, contained) {
        previous();
    }
}

/// Whether the panicking thread is inside a containing call of a crate this crate links.
fn contained() -> bool {
    slopvac_parse::panic_is_contained() || frontmatter_spans::panic_is_contained()
}

/// Installs the filter over the current hook. Call it once, after libFuzzer installed its
/// hook, from the `init` block of `fuzz_target!`.
pub fn install() {
    install_with(contained);
}

fn install_with(is_contained: fn() -> bool) {
    let previous = take_hook();
    set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        let (file, line) = info.location().map_or(("", 0), |at| (at.file(), at.line()));
        on_panic(file, line, is_contained(), || previous(info));
    }));
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::panic::{catch_unwind, set_hook};
    use std::process::{Command, ExitStatus, abort};

    use slopvac_model::Span;

    use super::{install_with, is_known_contained, on_panic};

    const MARKDOWN: &str = "/home/runner/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/markdown-1.0.0/src/to_mdast.rs";
    const TOML: &str = "/home/runner/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs";

    #[test]
    fn a_listed_location_that_is_contained_is_silent() {
        for (file, line) in [
            (MARKDOWN, 1277),
            (MARKDOWN, 193),
            (TOML, 198),
            (TOML, 201),
            (
                "/r/toml_edit-0.25.19+spec-1.1.0/src/parser/document.rs",
                198,
            ),
            ("markdown-1.0.0/src/to_mdast.rs", 1277),
        ] {
            assert!(is_known_contained(file, line, true), "{file}:{line}");
        }
    }

    #[test]
    fn a_listed_location_that_is_not_contained_is_not_silent() {
        for (file, line) in [(MARKDOWN, 1277), (MARKDOWN, 193), (TOML, 198), (TOML, 201)] {
            assert!(!is_known_contained(file, line, false), "{file}:{line}");
        }
    }

    #[test]
    fn a_location_that_is_not_listed_is_not_silent_even_if_contained() {
        for (file, line) in [
            (MARKDOWN, 1278),
            (MARKDOWN, 0),
            ("/r/markdown-1.0.0/src/to_hast.rs", 1277),
            ("/r/markdown-1.0.1/src/to_mdast.rs", 1277),
            (
                "/r/toml_edit-0.25.22+spec-1.1.0/src/parser/document.rs",
                198,
            ),
            (TOML, 199),
            ("/r/xmarkdown-1.0.0/src/to_mdast.rs", 1277),
            ("/r/markdown-1.0.0/src/x/to_mdast.rs", 1277),
            ("/r/markdown-1.0.0/src/to_mdast.rs.bak", 1277),
            (MARKDOWN, 198),
            ("", 1277),
        ] {
            assert!(!is_known_contained(file, line, true), "{file}:{line}");
        }
    }

    #[test]
    fn a_location_that_is_not_listed_and_not_contained_is_not_silent() {
        for (file, line) in [(MARKDOWN, 1278), ("/src/lib.rs", 10), ("", 0)] {
            assert!(!is_known_contained(file, line, false), "{file}:{line}");
        }
    }

    #[test]
    fn the_hook_body_calls_the_previous_hook_unless_silent() {
        for (file, line, contained, called) in [
            (MARKDOWN, 1277, true, false),
            (MARKDOWN, 1277, false, true),
            (MARKDOWN, 1, true, true),
        ] {
            let mut ran = false;
            on_panic(file, line, contained, || ran = true);
            assert_eq!(ran, called, "{file}:{line} contained={contained}");
        }
    }

    /// The seed of `parse_document` that makes `markdown` 1.0.0 panic at `to_mdast.rs:1277`
    /// (checked by `markdown_panics_on_the_seed`), without the selector byte.
    const MDX_SEED: &str = "<>\t -\n --";
    const SCENARIO: &str = "SLOPVAC_KNOWN_PANICS_SCENARIO";
    const CHILD: &str = "known_panics::tests::child";

    fn mdx_options() -> markdown::ParseOptions {
        markdown::ParseOptions::mdx()
    }

    /// Runs the scenario in a child process of this test binary and returns its exit status.
    fn run_child(scenario: &str) -> ExitStatus {
        let exe = std::env::current_exe().expect("the path of the test binary");
        Command::new(exe)
            .args(["--exact", CHILD, "--nocapture", "--test-threads=1"])
            .env(SCENARIO, scenario)
            .env("RUST_BACKTRACE", "0")
            .output()
            .expect("the child process runs")
            .status
    }

    fn is_sigabrt(status: ExitStatus) -> bool {
        status.signal() == Some(6)
    }

    /// The child side: stands in for libFuzzer's hook (print nothing, abort), installs the
    /// filter over it, and then acts out the scenario. Without the variable it does nothing,
    /// so a normal run of the suite passes it.
    #[test]
    fn child() {
        let Ok(scenario) = std::env::var(SCENARIO) else {
            return;
        };
        set_hook(Box::new(|_| abort()));
        install_with(slopvac_parse::panic_is_contained);
        match scenario.as_str() {
            // A panic that is in no list.
            "foreign" => panic!("a panic of this crate"),
            // The real known panic, inside the containing entry point.
            "listed-contained" => {
                let body = Span::new(0, MDX_SEED.len()).expect("a span");
                let parsed = slopvac_parse::parse_mdx(MDX_SEED, body);
                assert!(matches!(parsed, Err(slopvac_parse::ParseError::Parser)));
            }
            // The real known panic, with no containing call around it.
            "listed-uncontained" => {
                let _ = catch_unwind(|| markdown::to_mdast(MDX_SEED, &mdx_options()));
            }
            other => panic!("unknown scenario {other}"),
        }
    }

    #[test]
    fn markdown_panics_on_the_seed() {
        // Bypasses the filter on purpose: the default hook is quiet enough in a test.
        let outcome = catch_unwind(|| markdown::to_mdast(MDX_SEED, &mdx_options()));
        assert!(
            outcome.is_err(),
            "the seed no longer panics: update MDX_SEED"
        );
    }

    #[test]
    fn a_panic_outside_the_list_aborts() {
        assert!(is_sigabrt(run_child("foreign")));
    }

    #[test]
    fn a_listed_panic_outside_a_containing_call_aborts() {
        assert!(is_sigabrt(run_child("listed-uncontained")));
    }

    #[test]
    fn a_listed_panic_inside_a_containing_call_does_not_abort() {
        let status = run_child("listed-contained");
        assert_eq!(status.code(), Some(0), "{status:?}");
    }
}
