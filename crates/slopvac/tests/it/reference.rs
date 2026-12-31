//! `slopvac reference` through the built binary: the rules reference on stdout, `--write`,
//! `--check`, and the committed copy in `docs/reference/rules.md`.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;
use std::process::Output;

use rstest::rstest;
use slopvac_cli::rule_catalog::Catalog;
use slopvac_rules::MatchKind;
use snapbox::cmd::{Command, cargo_bin};

use crate::stderr_mode;

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

fn run(dir: &Path, args: &[&str]) -> Output {
    slopvac(dir).arg("reference").args(args).output().unwrap()
}

/// The document `slopvac reference` prints in an empty directory.
fn printed() -> String {
    let dir = tempfile::tempdir().unwrap();
    String::from_utf8(run(dir.path(), &[]).stdout).unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The rule headings of `doc`, in order.
fn headings(doc: &str) -> Vec<&str> {
    doc.lines().filter(|l| l.starts_with("#### ")).collect()
}

fn stale_message(file: &str, line: usize) -> String {
    format!(
        "error[reference-stale]: {file} differs from the generated reference at line {line}. \
         Run `slopvac reference --write` on it to regenerate it.\n"
    )
}

#[test]
fn every_shipped_rule_has_one_heading_in_its_part() {
    let doc = printed();
    let judgement_at = doc.find("\n## Judgement rules\n");
    assert!(judgement_at.is_some(), "the document has no judgement part");
    let judgement_at = judgement_at.unwrap();
    let catalog = Catalog::load().unwrap();
    let rules: Vec<_> = catalog.rules().collect();
    for rule in &rules {
        let heading = format!("\n#### `{}`\n", rule.id());
        let at: Vec<usize> = doc.match_indices(&heading).map(|(i, _)| i).collect();
        assert_eq!(at.len(), 1, "{heading:?} appears {} times", at.len());
        let judgement = rule.kind() == MatchKind::Judgement;
        assert_eq!(
            at[0] > judgement_at,
            judgement,
            "{} is in the wrong part",
            rule.id()
        );
    }
    assert_eq!(headings(&doc).len(), rules.len());
}

#[test]
fn each_category_has_one_summary_row_and_at_most_one_section_per_part() {
    let doc = printed();
    let (checked, judgement) = doc.split_once("\n## Judgement rules\n").unwrap();
    let catalog = Catalog::load().unwrap();
    for (plugin, category) in catalog.plugin_categories() {
        let id = format!("{plugin}:{}", category.id());
        let title = category.title().as_str();
        let heading = format!("### {title} (`{id}`)");
        for (name, part) in [("checked", checked), ("judgement", judgement)] {
            let sections = part.lines().filter(|l| *l == heading).count();
            assert!(
                sections <= 1,
                "{id} has {sections} sections in the {name} part"
            );
        }
        let row = format!("| [{title}](#");
        let rows = doc.lines().filter(|l| l.starts_with(&row)).count();
        assert_eq!(rows, 1, "{id} has {rows} summary rows");
    }
}

#[test]
fn the_term_casing_rules_are_listed() {
    let doc = printed();
    let casing = slopvac_cli::lint_terms::casing_rule_set().unwrap();
    let ids: Vec<String> = casing.rules().map(|r| r.id().to_string()).collect();
    assert!(!ids.is_empty(), "the term-casing set has rules");
    for id in ids {
        assert!(doc.contains(&format!("\n#### `{id}`\n")), "{id} is missing");
    }
}

#[test]
fn the_committed_rules_reference_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/reference/rules.md");
    let committed = fs::read_to_string(path).unwrap_or_default();
    let doc = printed();
    assert!(
        doc.starts_with("# Rules reference\n"),
        "the command printed no reference"
    );
    assert!(
        doc == committed,
        "docs/reference/rules.md is stale; regenerate it with `slopvac reference --write docs/reference/rules.md`"
    );
}

#[test]
fn two_runs_print_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let first = run(dir.path(), &[]).stdout;
    let second = run(dir.path(), &[]).stdout;
    assert!(
        first.starts_with(b"# Rules reference\n"),
        "the command printed no reference"
    );
    assert_eq!(first, second);
}

#[test]
fn the_document_uses_line_feeds_and_ends_in_one() {
    let doc = printed();
    assert!(!doc.contains('\r'));
    assert!(
        doc.ends_with('\n') && !doc.ends_with("\n\n"),
        "{:?}",
        doc.get(doc.len().saturating_sub(20)..)
    );
}

#[test]
fn a_config_that_does_not_parse_does_not_change_the_output() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "{{{ not toml").unwrap();
    let out = run(dir.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), printed());
}

#[rstest]
#[case::changed_line(|doc: &str| {
    let mut lines: Vec<String> = doc.split_inclusive('\n').map(str::to_owned).collect();
    lines[2] = "changed\n".to_owned();
    (lines.concat(), 3)
})]
#[case::last_line_missing(|doc: &str| {
    let lines: Vec<&str> = doc.split_inclusive('\n').collect();
    (lines[..lines.len() - 1].concat(), lines.len())
})]
#[case::extra_line(|doc: &str| {
    (format!("{doc}extra\n"), doc.split_inclusive('\n').count() + 1)
})]
#[case::empty_file(|_: &str| (String::new(), 1))]
#[case::carriage_returns(|doc: &str| (doc.replace('\n', "\r\n"), 1))]
fn check_names_the_first_line_that_differs(#[case] stale: fn(&str) -> (String, usize)) {
    let dir = tempfile::tempdir().unwrap();
    let doc = printed();
    assert!(doc.lines().count() > 3, "the command printed no reference");
    let (text, line) = stale(&doc);
    fs::write(dir.path().join("rules.md"), text).unwrap();
    let out = run(dir.path(), &["--write", "rules.md", "--check"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), stale_message("rules.md", line));
}

#[test]
fn check_treats_a_missing_file_as_stale_at_line_1() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--write", "rules.md", "--check"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr(&out), stale_message("rules.md", 1));
    assert!(
        !dir.path().join("rules.md").exists(),
        "--check writes nothing"
    );
}

/// `--check` only compares (`docs/contract/compat`, `behavior:reference-check`): a file that
/// matches or differs keeps its bytes and modification time, and nothing is added beside it.
#[rstest]
#[case::matching(false, 0)]
#[case::stale(true, 1)]
fn check_only_compares_an_existing_file_and_leaves_it_as_it_was(
    #[case] stale: bool,
    #[case] code: i32,
) {
    let dir = tempfile::tempdir().unwrap();
    let doc = if stale {
        "stale\n".to_owned()
    } else {
        printed()
    };
    let file = dir.path().join("rules.md");
    fs::write(&file, &doc).unwrap();
    let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();

    let out = run(dir.path(), &["--write", "rules.md", "--check"]);

    assert_eq!(out.status.code(), Some(code), "{}", stderr(&out));
    assert_eq!(fs::read_to_string(&file).unwrap(), doc);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), long_ago);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[rstest]
#[case::dot_dot_to_a_current_file("new/../rules.md")]
#[case::dot_dot_to_a_link_loop("new/../loop/x")]
#[case::two_dot_dots_to_a_link_loop("a/missing/../../loop/x")]
#[case::missing_parent_of_a_link_loop("missing/a/../../loop/x")]
fn check_treats_a_path_through_a_missing_directory_as_a_missing_file(#[case] path: &str) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("rules.md"), printed()).unwrap();
    fs::create_dir(dir.path().join("a")).unwrap();
    std::os::unix::fs::symlink("loop", dir.path().join("loop")).unwrap();
    let out = run(dir.path(), &["--write", path, "--check"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[reference-stale]: "),
        "{}",
        stderr(&out)
    );
    assert!(stderr(&out).contains(" at line 1. "), "{}", stderr(&out));
    assert!(!dir.path().join("new").exists(), "--check writes nothing");
    assert!(
        !dir.path().join("a/missing").exists(),
        "--check writes nothing"
    );
    assert!(
        !dir.path().join("missing").exists(),
        "--check writes nothing"
    );
}

#[test]
fn write_through_a_missing_directory_to_a_link_loop_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("loop", dir.path().join("loop")).unwrap();
    let out = run(dir.path(), &["--write", "new/../loop/x"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[output-failed]: "),
        "{}",
        stderr(&out)
    );
    assert!(
        !dir.path().join("new").exists(),
        "a failed write creates nothing"
    );
}

#[test]
fn write_applies_dot_dot_after_a_missing_directory_to_the_names() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--write", "new/deep/../rules.md"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(dir.path().join("new/rules.md")).unwrap(),
        printed()
    );
    assert!(!dir.path().join("new/deep").exists());
}

#[test]
fn check_leaves_a_stale_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("rules.md"), "old\n").unwrap();
    let out = run(dir.path(), &["--write", "rules.md", "--check"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(dir.path().join("rules.md")).unwrap(),
        "old\n"
    );
}

#[test]
fn check_that_cannot_read_the_file_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("rules.md")).unwrap();
    let out = run(dir.path(), &["--write", "rules.md", "--check"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).starts_with("error[input-unreadable]: "),
        "{}",
        stderr(&out)
    );
}

#[test]
fn write_that_cannot_write_the_file_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("blocker"), "a file, not a directory\n").unwrap();
    let out = run(dir.path(), &["--write", "blocker/rules.md"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).starts_with("error[output-failed]: "),
        "{}",
        stderr(&out)
    );
}

#[test]
fn write_through_a_symlinked_directory_is_refused_and_the_target_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("rules.md"), "kept\n").unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
    let out = run(dir.path(), &["--write", "link/rules.md"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[output-failed]: "),
        "{}",
        stderr(&out)
    );
    assert_eq!(fs::read_to_string(real.join("rules.md")).unwrap(), "kept\n");
}

#[test]
fn write_outside_the_working_directory_follows_a_symlinked_ancestor() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let work = root.join("work");
    let real = root.join("real");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
    let target = root.join("link/rules.md");
    let out = run(&work, &["--write", target.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(real.join("rules.md")).unwrap(),
        printed()
    );
}

#[rstest]
#[case::under_the_working_directory(false)]
#[case::outside_the_working_directory(true)]
fn write_to_a_symlinked_file_is_refused_and_its_target_is_unchanged(#[case] outside: bool) {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    let home = if outside { root.clone() } else { work.clone() };
    fs::write(home.join("target.md"), "kept\n").unwrap();
    std::os::unix::fs::symlink(home.join("target.md"), home.join("out.md")).unwrap();
    let arg = if outside {
        home.join("out.md").to_str().unwrap().to_owned()
    } else {
        "out.md".to_owned()
    };
    let out = run(&work, &["--write", &arg]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[output-failed]: "),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        fs::read_to_string(home.join("target.md")).unwrap(),
        "kept\n"
    );
}

/// A working directory `work` with a file `rules.md`, a directory `elsewhere/dir` beside it
/// with a `rules.md` of its own in `elsewhere`, and `link` to `elsewhere/dir`, placed in the
/// working directory or beside it.
fn link_layout(link_in_work: bool) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let work = base.join("work");
    fs::create_dir(&work).unwrap();
    fs::create_dir_all(base.join("elsewhere/dir")).unwrap();
    fs::write(work.join("rules.md"), "kept here\n").unwrap();
    fs::write(base.join("elsewhere/rules.md"), "kept there\n").unwrap();
    let link = if link_in_work {
        work.join("link")
    } else {
        base.join("link")
    };
    std::os::unix::fs::symlink(base.join("elsewhere/dir"), &link).unwrap();
    (root, work, link)
}

#[test]
fn write_does_not_fold_dot_dot_past_a_link_in_the_working_directory() {
    let (root, work, _) = link_layout(true);
    let base = root.path().canonicalize().unwrap();
    let out = run(&work, &["--write", "link/../rules.md"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[output-failed]: "),
        "{}",
        stderr(&out)
    );
    assert_eq!(
        fs::read_to_string(work.join("rules.md")).unwrap(),
        "kept here\n"
    );
    assert_eq!(
        fs::read_to_string(base.join("elsewhere/rules.md")).unwrap(),
        "kept there\n"
    );
}

#[test]
fn check_and_write_mean_the_file_that_dot_dot_after_a_link_names() {
    let (root, work, link) = link_layout(false);
    let base = root.path().canonicalize().unwrap();
    let arg = format!("{}/../rules.md", link.to_str().unwrap());
    let out = run(&work, &["--write", &arg]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(base.join("elsewhere/rules.md")).unwrap(),
        printed()
    );
    assert!(
        !base.join("rules.md").exists(),
        "the write folded `..` past the link"
    );
    assert_eq!(
        fs::read_to_string(work.join("rules.md")).unwrap(),
        "kept here\n"
    );
    let out = run(&work, &["--write", &arg, "--check"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn check_names_the_first_differing_line_of_a_file_over_the_document_cap() {
    let dir = tempfile::tempdir().unwrap();
    let doc = printed();
    let path = dir.path().join("rules.md");
    fs::write(&path, &doc).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(slopvac_fs::MAX_DOCUMENT_BYTES + 1).unwrap();
    let out = run(dir.path(), &["--write", "rules.md", "--check"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let line = doc.split_inclusive('\n').count() + 1;
    assert_eq!(stderr(&out), stale_message("rules.md", line));
}

#[test]
fn write_takes_an_absolute_path() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().canonicalize().unwrap().join("out/rules.md");
    let out = run(dir.path(), &["--write", target.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(fs::read_to_string(&target).unwrap(), printed());
}

#[rstest]
#[case::write_trailing_slash("new/", false)]
#[case::write_trailing_dot("new/.", false)]
#[case::write_trailing_dot_dot("new/..", false)]
#[case::write_dot(".", false)]
#[case::write_dot_dot("..", false)]
#[case::check_trailing_slash("new/", true)]
#[case::check_trailing_dot("new/.", true)]
#[case::check_trailing_dot_dot("new/..", true)]
#[case::check_dot(".", true)]
#[case::check_dot_dot("..", true)]
fn a_path_that_does_not_end_in_a_file_name_is_refused_before_any_read_or_write(
    #[case] path: &str,
    #[case] check: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut args = vec!["--write", path];
    if check {
        args.push("--check");
    }
    let out = run(dir.path(), &args);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("error[usage]: "),
        "{}",
        stderr(&out)
    );
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert!(left.is_empty(), "the run wrote {left:?}");
}

/// A file name that holds an ESC byte, and the form `slopvac_sanitize::line` gives it.
const ESC_NAME: &str = "a\u{1b}[31mb.md";
const ESC_SHOWN: &str = "a\\u{1b}[31mb.md";

#[test]
fn write_escapes_the_path_it_prints() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--write", ESC_NAME]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(!stdout(&out).contains('\u{1b}'), "{:?}", stdout(&out));
    assert!(
        stdout(&out).starts_with(&format!("wrote {ESC_SHOWN} (")),
        "{:?}",
        stdout(&out)
    );
}

#[test]
fn check_escapes_the_path_of_a_current_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(ESC_NAME), printed()).unwrap();
    let out = run(dir.path(), &["--write", ESC_NAME, "--check"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stdout(&out), format!("{ESC_SHOWN} is current\n"));
}

#[test]
fn check_escapes_the_path_of_a_stale_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(ESC_NAME), "old\n").unwrap();
    let out = run(dir.path(), &["--write", ESC_NAME, "--check"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(!stderr(&out).contains('\u{1b}'), "{:?}", stderr(&out));
    assert_eq!(stderr(&out), stale_message(ESC_SHOWN, 1));
}

#[test]
fn check_escapes_the_path_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(ESC_NAME)).unwrap();
    let out = run(dir.path(), &["--write", ESC_NAME, "--check"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!stderr(&out).contains('\u{1b}'), "{:?}", stderr(&out));
    assert!(
        stderr(&out).starts_with(&format!("error[input-unreadable]: {ESC_SHOWN}: ")),
        "{:?}",
        stderr(&out)
    );
}

#[test]
fn write_escapes_the_path_it_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(ESC_NAME)).unwrap();
    let out = run(dir.path(), &["--write", ESC_NAME]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!stderr(&out).contains('\u{1b}'), "{:?}", stderr(&out));
    assert!(
        stderr(&out).starts_with(&format!("error[output-failed]: {ESC_SHOWN}: ")),
        "{:?}",
        stderr(&out)
    );
}

#[test]
fn check_without_write_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--check"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).starts_with("error[usage]: "),
        "{}",
        stderr(&out)
    );
}

#[test]
fn rules_dir_is_a_removed_option() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--rules-dir", "rules"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).starts_with("error[removed-option]: "),
        "{}",
        stderr(&out)
    );
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: cmd:reference
        #[test]
        fn reference_prints_the_rules_reference() {
            let dir = tempfile::tempdir().unwrap();
            let out = run(dir.path(), &[]);
            assert_eq!(out.status.code(), Some(0));
            assert_eq!(stderr(&out), "");
            assert!(
                stdout(&out).starts_with("# Rules reference\n"),
                "{}",
                stdout(&out)
            );
        }

        /// Compat: opt:reference:--write
        #[test]
        fn write_creates_the_file_and_its_missing_directories() {
            let dir = tempfile::tempdir().unwrap();
            let out = run(dir.path(), &["--write", "out/deep/rules.md"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let written =
                fs::read_to_string(dir.path().join("out/deep/rules.md")).unwrap_or_default();
            assert_eq!(written, printed());
        }

        /// Compat: behavior:reference-write
        #[test]
        fn write_names_the_file_and_the_number_of_rules() {
            let dir = tempfile::tempdir().unwrap();
            let doc = printed();
            let stale = doc.replacen("# Rules reference\n", "# Old reference\n", 1);
            fs::write(dir.path().join("rules.md"), stale).unwrap();
            let out = run(dir.path(), &["--write", "rules.md"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            let count = headings(&doc).len();
            assert_eq!(stdout(&out), format!("wrote rules.md ({count} rules)\n"));
            assert_eq!(
                fs::read_to_string(dir.path().join("rules.md")).unwrap(),
                doc
            );
        }

        /// Compat: opt:reference:--check
        #[test]
        fn check_passes_on_a_current_file() {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("rules.md"), printed()).unwrap();
            let out = run(dir.path(), &["--write", "rules.md", "--check"]);
            assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
            assert_eq!(stdout(&out), "rules.md is current\n");
        }

        /// Compat: behavior:reference-check
        #[test]
        fn check_fails_on_a_stale_file() {
            let dir = tempfile::tempdir().unwrap();
            let doc = printed();
            let stale = doc.replacen("# Rules reference\n", "# Old reference\n", 1);
            fs::write(dir.path().join("rules.md"), stale).unwrap();
            let out = run(dir.path(), &["--write", "rules.md", "--check"]);
            assert_eq!(out.status.code(), Some(1));
            assert_eq!(stderr(&out), stale_message("rules.md", 1));
        }
    }
}

#[cfg(unix)]
#[test]
fn write_through_a_dangling_directory_link_outside_the_working_directory_creates_the_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let work = root.join("work");
    let outside = root.join("outside");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink("absent", outside.join("link")).unwrap();
    let out = run(&work, &["--write", "../outside/link/rules.md"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        fs::read_to_string(outside.join("absent/rules.md")).unwrap(),
        printed()
    );
}
