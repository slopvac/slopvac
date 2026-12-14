//! A filter for the known panics of `toml_edit` in the `parse` target.
//!
//! This is the smallest copy of `fuzz/src/known_panics.rs` of the `slopvac-fuzz` crate, with
//! the `toml_edit` entries only. This crate is its own workspace, and a path dependency on
//! `slopvac-fuzz` would pull in the whole slopvac tree. `FrontMatter::parse` catches those
//! panics, but libFuzzer's hook aborts before any unwinding, so the target would stop at the
//! first one. [`install`] adds a hook that stays silent for a panic at an exact version, file
//! and line of the allow-list that `FrontMatter` contains. Every other panic goes to the hook
//! that was installed before, which aborts. Remove an entry when a bump fixes it.

use std::panic::{PanicHookInfo, set_hook, take_hook};
use std::path::Path;

/// A panic location that is known and contained: the source path under the registry,
/// starting at the crate directory, and the line.
const ALLOWED: [(&str, u32); 2] = [
    ("toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs", 198),
    ("toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs", 201),
];

/// Whether a panic at `file:line` is a known one that a `catch_unwind` contains
/// (`contained`). The path matches by whole components.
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

/// Installs the filter over the current hook. Call it once, after libFuzzer installed its
/// hook, from the `init` block of `fuzz_target!` (libfuzzer-sys 0.4.13, `lib.rs:253`, `256`).
pub fn install() {
    let previous = take_hook();
    set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        let (file, line) = info.location().map_or(("", 0), |at| (at.file(), at.line()));
        on_panic(file, line, frontmatter_spans::panic_is_contained(), || {
            previous(info)
        });
    }));
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::panic::set_hook;
    use std::process::{Command, ExitStatus, abort};

    use super::{install, is_known_contained, on_panic};

    const TOML: &str = "/home/runner/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/toml_edit-0.25.21+spec-1.1.0/src/parser/document.rs";
    const SCENARIO: &str = "SLOPVAC_KNOWN_PANICS_SCENARIO";
    const CHILD: &str = "known_panics::tests::child";

    #[test]
    fn a_listed_location_that_is_contained_is_silent() {
        for line in [198, 201] {
            assert!(is_known_contained(TOML, line, true), "{line}");
        }
    }

    #[test]
    fn a_listed_location_that_is_not_contained_is_not_silent() {
        for line in [198, 201] {
            assert!(!is_known_contained(TOML, line, false), "{line}");
        }
    }

    #[test]
    fn a_location_that_is_not_listed_is_not_silent() {
        for contained in [true, false] {
            for (file, line) in [
                (TOML, 199),
                (TOML, 0),
                (
                    "/r/toml_edit-0.25.22+spec-1.1.0/src/parser/document.rs",
                    198,
                ),
                (
                    "/r/toml_edit-0.25.19+spec-1.1.0/src/parser/document.rs",
                    198,
                ),
                (
                    "/r/xtoml_edit-0.25.21+spec-1.1.0/src/parser/document.rs",
                    198,
                ),
                ("/r/toml_edit-0.25.21+spec-1.1.0/src/parser/other.rs", 198),
                ("/r/markdown-1.0.0/src/to_mdast.rs", 1277),
                ("", 198),
            ] {
                assert!(
                    !is_known_contained(file, line, contained),
                    "{file}:{line} contained={contained}"
                );
            }
        }
    }

    /// Tests the hook body, not `install`, for the listed case: no input is guaranteed to
    /// panic at a listed location in this crate (`toml_parser` 1.1.5 returns an error, 1.1.7
    /// panics), so the subprocess tests below drive `install` with a foreign panic.
    #[test]
    fn the_hook_body_calls_the_previous_hook_unless_silent() {
        for (contained, called) in [(true, false), (false, true)] {
            let mut ran = false;
            on_panic(TOML, 198, contained, || ran = true);
            assert_eq!(ran, called, "contained={contained}");
        }
    }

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

    /// The child side: a stand-in for libFuzzer's hook (abort), the filter over it, then the
    /// scenario. Without the variable it does nothing, so a normal run passes it.
    #[test]
    fn child() {
        let Ok(scenario) = std::env::var(SCENARIO) else {
            return;
        };
        set_hook(Box::new(|_| abort()));
        install();
        match scenario.as_str() {
            "foreign" => panic!("a panic of this crate"),
            // The hook body with a listed location, as the hook would call it. No reachable
            // input is guaranteed to panic at a listed location: with `toml_parser` 1.1.5
            // `toml_edit` returns an error where 1.1.7 panics. So the listed case tests
            // `on_panic` directly, and `install` is driven by the `foreign` scenario.
            "listed-uncontained" => on_panic(TOML, 198, false, || abort()),
            "listed-contained" => on_panic(TOML, 198, true, || abort()),
            other => panic!("unknown scenario {other}"),
        }
    }

    #[test]
    fn a_panic_outside_the_list_aborts() {
        assert_eq!(run_child("foreign").signal(), Some(6));
    }

    #[test]
    fn a_listed_location_that_is_not_contained_aborts() {
        assert_eq!(run_child("listed-uncontained").signal(), Some(6));
    }

    #[test]
    fn a_listed_location_that_is_contained_does_not_abort() {
        assert_eq!(run_child("listed-contained").code(), Some(0));
    }
}
