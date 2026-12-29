//! A relative root keeps the paths of a lint failure relative to the project, not to the
//! working directory. This file holds one test because it changes the working directory,
//! which every test of a binary shares.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use crate::support;

use std::path::Path;

use slopvac_migrate::{EngineLinter, Error, Finding, Linter, Phase, command, run};

const STEERING: &str = "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n";
const DIRECTIVE: &str =
    "<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\nText\n";

/// Makes a document invalid UTF-8 after the plan has read it, then lints.
struct Corrupting(EngineLinter);

impl Linter for Corrupting {
    fn lint(
        &self,
        root: &Path,
        phase: Phase,
        overlay: &[(std::path::PathBuf, String)],
    ) -> Result<Vec<Finding>, Error> {
        std::fs::write(root.join("sub/a.md"), [0xff, 0xfe, b'\n']).unwrap();
        self.0.lint(root, phase, overlay)
    }

    fn lint_selected(
        &self,
        root: &Path,
        phase: Phase,
        overlay: &[(std::path::PathBuf, String)],
        documents: &[std::path::PathBuf],
    ) -> Result<Vec<Finding>, Error> {
        std::fs::write(root.join("sub/a.md"), [0xff, 0xfe, b'\n']).unwrap();
        self.0.lint_selected(root, phase, overlay, documents)
    }
}

#[test]
fn a_lint_read_failure_under_a_relative_root_names_the_file_below_the_root() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(outer.path().join("checkout/sub")).unwrap();
    std::fs::write(outer.path().join("checkout/sub/a.md"), "Text\n").unwrap();
    // A second document gives the plan a change, so the run lints.
    std::fs::write(outer.path().join("checkout/b.md"), DIRECTIVE).unwrap();
    std::env::set_current_dir(outer.path()).unwrap();

    let linter = Corrupting(EngineLinter::new(
        Vec::<slopvac_rules::RuleSet>::new(),
        Box::new(support::NoConfig),
    ));
    let m = command().get_matches_from(["migrate", "checkout"]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let state = tempfile::tempdir().unwrap();
    let code = run(&m, &linter, STEERING, state.path(), &mut out, &mut err);

    let err = String::from_utf8(err).unwrap();
    assert_eq!(code, 2, "{err}");
    assert!(
        err.starts_with("error[migrate-not-utf8]: sub/a.md: "),
        "{err}"
    );
}
