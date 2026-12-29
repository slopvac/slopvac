//! Installed-binary tests for the 2.x `lint` command line that 3.0 preserves: the entry
//! point, bare paths, targets, formats, the rule filters, `--config`, `--mode`, colour and
//! verbosity (the compat rows `cmd:lint`, `cmd:root`, `opt:lint:*` and `behavior:*`).
//!
//! Each test reads the JSON report, or compares a human format with it, so the assertions
//! hold on the report's structure rather than on its wording.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

use crate::stderr_mode;

/// One sentence with four errors in `prose-inflation` and a warning in `prose-craft`.
const SLOPPY: &str = "# Title\n\nWe leverage synergy to delve into robust solutions.\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";
const SLOP_LEXICON: &str = "core:prose-inflation.slop-lexicon";
const JARGON: &str = "core:prose-inflation.business-jargon";
const FIRST_PERSON: &str = "core:prose-craft.first-person-plural";

#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after a lint.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(dir);
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "NO_COLOR",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd.env_remove(var);
    }
    cmd
}

/// A 3.0 project holding `files`, with a `slopvac.toml` of `config` after its schema line.
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn project(config: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        format!("schema_version = 3\n{config}"),
    )
    .expect("config");
    for (name, text) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).expect("parent");
        fs::write(path, text).expect("file");
    }
    dir
}

/// The exit code and stdout of `slopvac <args>` in `dir`.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn run(dir: &Path, args: &[&str]) -> (Option<i32>, Vec<u8>) {
    let out = slopvac(dir).args(args).output().expect("run");
    (out.status.code(), out.stdout)
}

/// The exit code and JSON report of `slopvac <args> --format json` in `dir`.
#[expect(clippy::panic, reason = "test helper: a panic is a failed test")]
fn report(dir: &Path, args: &[&str]) -> (Option<i32>, Value) {
    let (code, stdout) = run(dir, &[args, &["--format", "json"]].concat());
    let doc = serde_json::from_slice(&stdout)
        .unwrap_or_else(|e| panic!("{args:?}: not a JSON report ({e})"));
    (code, doc)
}

#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn rule_ids(report: &Value) -> BTreeSet<String> {
    report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .flat_map(|d| d["findings"].as_array().expect("findings"))
        .map(|f| f["rule_id"].as_str().expect("rule_id").to_owned())
        .collect()
}

#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn paths(report: &Value) -> Vec<String> {
    let mut paths: Vec<String> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|d| d["path"].as_str().expect("path").to_owned())
        .collect();
    paths.sort();
    paths
}

/// The `(rule_id, line, column)` of each finding in a JSON report, sorted.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn identities(report: &Value) -> Vec<(String, u64, u64)> {
    let mut ids: Vec<_> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .flat_map(|d| d["findings"].as_array().expect("findings"))
        .map(|f| {
            let rule = f["rule_id"].as_str().expect("rule_id").to_owned();
            let line = f["line"].as_u64().expect("line");
            (rule, line, f["column"].as_u64().expect("column"))
        })
        .collect();
    ids.sort();
    ids
}

/// Whether `bytes` hold an escape character, the start of every ANSI style sequence.
fn styled(bytes: &[u8]) -> bool {
    bytes.contains(&0x1b)
}

mod compat {
    mod preserve {
        use super::super::*;

        /// PR-justified: two lint runs, a failing and a passing document. The exit code is the 2.x
        /// contract, and only the binary's exit code and report show it.
        /// Compat: cmd:lint
        #[test]
        fn lint_gates_each_document_and_exits_on_the_verdict() {
            let dir = project("", &[("bad.md", SLOPPY), ("ok.md", CLEAN)]);
            let (code, doc) = report(dir.path(), &["lint", "bad.md"]);
            assert_eq!(code, Some(1));
            assert_eq!(doc["schema_version"], 3);
            assert_eq!(doc["summary"]["passed"], false);
            assert!(rule_ids(&doc).contains(SLOP_LEXICON), "{doc}");
            let (code, doc) = report(dir.path(), &["lint", "ok.md"]);
            assert_eq!(code, Some(0));
            assert_eq!(doc["summary"]["passed"], true);
            assert_eq!(doc["summary"]["findings"], 0);
        }

        /// PR-justified: two runs, bare paths and `lint`. The row says that both give one report,
        /// so the test needs both runs.
        /// Compat: cmd:root, behavior:bare-path-lint
        #[test]
        fn bare_paths_give_the_report_of_the_lint_command() {
            let dir = project("", &[("bad.md", SLOPPY), ("ok.md", CLEAN)]);
            let bare = report(dir.path(), &["bad.md", "ok.md"]);
            let lint = report(dir.path(), &["lint", "bad.md", "ok.md"]);
            assert_eq!(bare, lint);
            assert_eq!(paths(&bare.1), ["bad.md", "ok.md"]);
        }

        /// Compat: opt:root:--version
        #[test]
        fn version_prints_the_release_that_the_report_names() {
            let dir = project("", &[("ok.md", CLEAN)]);
            let (code, stdout) = run(dir.path(), &["--version"]);
            assert_eq!(code, Some(0));
            let (_, doc) = report(dir.path(), &["lint", "ok.md"]);
            let version = doc["slopvac_version"].as_str().expect("version");
            assert_eq!(
                String::from_utf8(stdout).unwrap(),
                format!("slopvac {version}\n")
            );
        }

        /// Directories are walked; the built-in `exclude` list and the config's `exclude` leave
        /// files out, and a file named outright is linted.
        /// PR-justified: two lint runs, named targets and a walk of `.`. The walk and the exclude
        /// rules run in the binary, and only its report lists the files it selected.
        /// Compat: opt:lint:targets
        #[test]
        fn targets_take_files_and_directories_with_the_exclude_rules() {
            let dir = project(
                "exclude = [\"drafts/**\"]\n",
                &[
                    ("a.md", CLEAN),
                    ("docs/sub/b.md", CLEAN),
                    ("node_modules/pkg/n.md", SLOPPY),
                    ("drafts/d.md", SLOPPY),
                    ("other/c.md", CLEAN),
                ],
            );
            let (code, doc) = report(dir.path(), &["lint", "a.md", "docs"]);
            assert_eq!(code, Some(0), "{doc}");
            assert_eq!(paths(&doc), ["a.md", "docs/sub/b.md"]);
            let (_, doc) = report(dir.path(), &["lint", "."]);
            assert_eq!(paths(&doc), ["a.md", "docs/sub/b.md", "other/c.md"]);
        }

        /// text, json, github, sarif and html still render; every format reports the findings of
        /// the JSON report, each by its rule, line and column, and json is schema version 3.
        /// PR-justified: five runs, the JSON report and four renders side by side. The renders are
        /// compared with the JSON report, so each format needs its run.
        /// Compat: opt:lint:--format
        #[test]
        fn the_2x_formats_render_the_same_findings() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let (code, doc) = report(dir.path(), &["lint", "bad.md"]);
            assert_eq!((code, &doc["schema_version"]), (Some(1), &Value::from(3)));
            let want = identities(&doc);
            assert_eq!(want.len() as u64, doc["summary"]["findings"]);
            assert_ne!(want.len(), 0, "{doc}");
            let render = |format: &str| {
                let (code, out) = run(dir.path(), &["lint", "--format", format, "bad.md"]);
                assert_eq!(code, Some(1), "{format}");
                String::from_utf8(out).unwrap()
            };
            // The four renders are independent runs: run them side by side.
            let [sarif, github, html, text] = std::thread::scope(|scope| {
                ["sarif", "github", "html", "text"]
                    .map(|format| scope.spawn(move || render(format)))
                    .map(|run| run.join().unwrap())
            });
            // `line:column` and a rule ID, as the text, GitHub and HTML formats print them.
            let at = |line: &str, column: &str, rule: &str| -> (String, u64, u64) {
                (
                    rule.to_owned(),
                    line.parse().unwrap(),
                    column.parse().unwrap(),
                )
            };
            let sorted = |mut ids: Vec<(String, u64, u64)>| {
                ids.sort();
                ids
            };
            let sarif: Value = serde_json::from_str(&sarif).unwrap();
            assert_eq!(sarif["version"], "2.1.0");
            let results = sarif["runs"][0]["results"].as_array().unwrap();
            let ids = results.iter().map(|r| {
                let region = &r["locations"][0]["physicalLocation"]["region"];
                let rule = r["ruleId"].as_str().unwrap().to_owned();
                let line = region["startLine"].as_u64().unwrap();
                (rule, line, region["startColumn"].as_u64().unwrap())
            });
            assert_eq!(sorted(ids.collect()), want, "{sarif}");
            // `::error file=bad.md,line=3,col=4,title=core%3A...::message`
            let ids = github.lines().filter_map(|l| {
                let (_, rest) = l.strip_prefix("::")?.split_once(' ')?;
                let props: BTreeMap<&str, &str> = rest
                    .split_once("::")?
                    .0
                    .split(',')
                    .filter_map(|p| p.split_once('='))
                    .collect();
                let rule = props["title"].replace("%3A", ":");
                Some(at(props["line"], props["col"], &rule))
            });
            assert_eq!(sorted(ids.collect()), want, "{github}");
            assert!(
                html.to_ascii_lowercase().starts_with("<!doctype html"),
                "{html}"
            );
            // `<tr><td>3:4</td><td>error</td><td><code>core:...</code></td>...`
            let ids = html.lines().filter_map(|l| {
                let (place, rest) = l.strip_prefix("<tr><td>")?.split_once("</td>")?;
                let (line, column) = place.split_once(':')?;
                let rule = rest.split_once("<code>")?.1.split_once("</code>")?.0;
                Some(at(line, column, rule))
            });
            assert_eq!(sorted(ids.collect()), want, "{html}");
            // `bad.md:3:4 error core:... message`
            let ids = text.lines().filter_map(|l| {
                let (place, rest) = l.strip_prefix("bad.md:")?.split_once(' ')?;
                let (line, column) = place.split_once(':')?;
                Some(at(line, column, rest.split_whitespace().nth(1)?))
            });
            assert_eq!(sorted(ids.collect()), want, "{text}");
        }

        /// `--config` reads the named 3.0 file instead of the nearest one, and a 2.x file is
        /// refused (exit 2) with the notice that points to `slopvac migrate`.
        /// PR-justified: three lint runs: the nearest config, the named one and a 2.x file. Config
        /// discovery and the legacy refusal happen in the binary, and only the binary's exit code
        /// and report show it.
        /// Compat: opt:lint:--config
        #[test]
        fn config_names_one_file_and_refuses_a_2x_config() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            fs::write(
                dir.path().join("ci.toml"),
                format!("schema_version = 3\n\n[rules]\n\"{SLOP_LEXICON}\" = \"off\"\n"),
            )
            .unwrap();
            let (_, nearest) = report(dir.path(), &["lint", "bad.md"]);
            assert!(rule_ids(&nearest).contains(SLOP_LEXICON));
            let (_, named) = report(dir.path(), &["lint", "--config", "ci.toml", "bad.md"]);
            assert!(!rule_ids(&named).contains(SLOP_LEXICON), "{named}");
            assert!(rule_ids(&named).contains(JARGON), "{named}");

            fs::write(dir.path().join("old.toml"), "profile = \"strict\"\n").unwrap();
            let (code, refused) = report(dir.path(), &["lint", "--config", "old.toml", "bad.md"]);
            assert_eq!(code, Some(2));
            assert_eq!(refused["summary"]["documents"], 0);
            let notice = &refused["notices"][0];
            assert_eq!(notice["code"], "config-legacy-version");
            assert!(
                notice["message"]
                    .as_str()
                    .unwrap()
                    .contains("slopvac migrate"),
                "{notice}"
            );
        }

        /// prose stays the default mode; `code-comments` lints the comments of source files.
        /// PR-justified: three lint runs: the default, `--mode prose` and `--mode code-comments`.
        /// The row compares the default with each mode, and only the binary's exit code and report
        /// show it.
        /// Compat: opt:lint:--mode
        #[test]
        fn prose_is_the_default_mode_and_code_comments_lints_source_comments() {
            let source = "// We leverage synergy to delve into robust code.\nfn main() {}\n";
            let dir = project("", &[("bad.md", SLOPPY), ("m.rs", source)]);
            let (_, default) = report(dir.path(), &["lint", "bad.md", "m.rs"]);
            let (_, prose) = report(dir.path(), &["lint", "--mode", "prose", "bad.md", "m.rs"]);
            assert_eq!(default, prose);
            assert_eq!(paths(&prose), ["bad.md"]);
            let (code, comments) = report(dir.path(), &["lint", "--mode", "code-comments", "m.rs"]);
            assert_eq!(code, Some(1), "{comments}");
            assert_eq!(paths(&comments), ["m.rs"]);
            assert!(rule_ids(&comments).contains(SLOP_LEXICON), "{comments}");
        }

        /// Compat: opt:lint:--category
        #[test]
        fn category_keeps_only_the_rules_of_that_category() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let (_, all) = report(dir.path(), &["lint", "bad.md"]);
            assert!(rule_ids(&all).contains(FIRST_PERSON));
            let (_, one) = report(
                dir.path(),
                &["lint", "--category", "prose-inflation", "bad.md"],
            );
            let want: BTreeSet<String> = [JARGON, SLOP_LEXICON].map(str::to_owned).into();
            assert_eq!(rule_ids(&one), want);
        }

        /// A rule ID disables with or without the `core:` plugin namespace.
        /// PR-justified: two lint runs, one per spelling of the rule ID. Each spelling is a 2.x
        /// form of the flag, and the flag is parsed only in the binary.
        /// Compat: opt:lint:--disable
        #[test]
        fn disable_turns_off_a_rule_by_its_id_with_or_without_the_namespace() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let want: BTreeSet<String> = [FIRST_PERSON, JARGON].map(str::to_owned).into();
            for id in [SLOP_LEXICON, "prose-inflation.slop-lexicon"] {
                let (_, doc) = report(dir.path(), &["lint", "--disable", id, "bad.md"]);
                assert_eq!(rule_ids(&doc), want, "{id}");
            }
        }

        /// Compat: behavior:category-disable-filters
        #[test]
        fn category_and_disable_combine_to_select_the_rules_of_a_run() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let args = [
                "lint",
                "--category",
                "prose-inflation",
                "--disable",
                SLOP_LEXICON,
            ];
            let (code, doc) = report(dir.path(), &[&args[..], &["bad.md"]].concat());
            assert_eq!(code, Some(1));
            assert_eq!(rule_ids(&doc), BTreeSet::from([JARGON.to_owned()]));
        }

        /// The pretty format is styled when colour is forced; `--no-color` and `NO_COLOR` turn
        /// the styling off, and the words stay the same.
        /// PR-justified: three runs: forced colour, `--no-color` and `NO_COLOR`. The terminal
        /// styling is decided at process start, so each setting needs its own process.
        /// Compat: opt:lint:--no-color, behavior:colour-verbosity
        #[test]
        fn no_color_and_the_no_color_variable_leave_the_output_unstyled() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let pretty = ["lint", "--format", "pretty", "bad.md"];
            let forced = slopvac(dir.path())
                .env("FORCE_COLOR", "1")
                .args(pretty)
                .output()
                .unwrap();
            assert!(styled(&forced.stdout));
            let flag = slopvac(dir.path())
                .env("FORCE_COLOR", "1")
                .arg("--no-color")
                .args(pretty)
                .output()
                .unwrap();
            let variable = slopvac(dir.path())
                .env("FORCE_COLOR", "1")
                .env("NO_COLOR", "1")
                .args(pretty)
                .output()
                .unwrap();
            for out in [&flag, &variable] {
                assert_eq!(out.status.code(), Some(1));
                assert!(!styled(&out.stdout));
            }
            assert_eq!(flag.stdout, variable.stdout);
        }

        /// `--verbose` adds each category of the JSON report to the text output, which
        /// otherwise lists none.
        /// PR-justified: three runs: the JSON report, the text output and `--verbose`. The row
        /// compares the two text outputs with the categories of the JSON report.
        /// Compat: opt:lint:--verbose, behavior:colour-verbosity
        #[test]
        fn verbose_adds_the_category_breakdown_of_the_report() {
            let dir = project("", &[("bad.md", SLOPPY)]);
            let (_, doc) = report(dir.path(), &["lint", "bad.md"]);
            let categories: Vec<&str> = doc["documents"][0]["categories"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["category"].as_str().unwrap())
                .collect();
            assert!(categories.contains(&"prose-inflation"));
            let text = |args: &[&str]| {
                let (code, out) = run(
                    dir.path(),
                    &[&["lint", "--format", "text"], args, &["bad.md"]].concat(),
                );
                assert_eq!(code, Some(1));
                String::from_utf8(out).unwrap()
            };
            let rows = |out: &str, category: &str| {
                let prefix = format!("bad.md: {category}: ");
                out.lines().filter(|l| l.starts_with(&prefix)).count()
            };
            let (plain, verbose) = (text(&[]), text(&["--verbose"]));
            for category in &categories {
                assert_eq!(rows(&plain, category), 0, "{plain}");
                assert_eq!(rows(&verbose, category), 1, "{category}: {verbose}");
            }
        }

        /// A reStructuredText file lints through the docutils converter: the prose sentence gives
        /// its findings, and the same sentence in an RST comment, which a Markdown parse would
        /// read as prose, gives none. The test fails without a usable docutils, so a run that
        /// selects it never passes without linting the file.
        /// Compat: behavior:rst-linting
        #[test]
        fn rst_lints_through_the_docutils_converter() {
            let sentence = "We leverage synergy to delve into robust solutions.";
            let rst = format!("Title\n=====\n\n{sentence}\n\n.. {sentence}\n");
            let dir = project("", &[("bad.rst", &rst)]);
            let converter = crate::golden::rst_converter(dir.path()).unwrap_or_else(|| {
                panic!(
                    "behavior:rst-linting needs docutils; set SLOPVAC_RST_CONVERTER to its Python"
                )
            });
            let out = slopvac(dir.path())
                .env("SLOPVAC_RST_CONVERTER", &converter)
                .args(["lint", "--format", "json", "bad.rst"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1));
            let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(paths(&doc), ["bad.rst"]);
            let findings: Vec<(&str, u64, &str)> = doc["documents"][0]["findings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["rule_id"].as_str().unwrap(),
                        f["line"].as_u64().unwrap(),
                        f["matched_text"].as_str().unwrap(),
                    )
                })
                .collect();
            assert_eq!(
                findings,
                [
                    ("core:prose-craft.first-person-plural", 4, "We "),
                    (SLOP_LEXICON, 4, "leverage"),
                    ("core:prose-inflation.business-jargon", 4, "synergy"),
                    (SLOP_LEXICON, 4, "delve"),
                    (SLOP_LEXICON, 4, "robust"),
                ],
                "{doc}"
            );
        }

        /// Each 2.x locale value still loads from the flag, the config and the front matter.
        /// The setting is deprecated and has no effect: the run keeps its exit code, its
        /// findings and its notices.
        /// Compat: behavior:locale-overrides, opt:lint:--locale
        #[test]
        fn each_locale_value_loads_from_every_source_and_changes_nothing() {
            // Each locale line is padded to the byte length of the `title` line that stands in
            // for it, so every document keeps its findings' lines and spans.
            let outcome = |config: String, field: String, flags: Vec<&str>| {
                let text =
                    format!("---\nslopvac:\n  v: 3\n{field}---\n\n{SLOPPY}The colour is grey.\n");
                let dir = project(&config, &[("d.md", &text)]);
                let (code, doc) = report(dir.path(), &[&["lint"], &flags[..], &["d.md"]].concat());
                (
                    code,
                    doc["documents"][0]["findings"].clone(),
                    doc["notices"].clone(),
                )
            };
            let title = || "title: TTTTTTTT\n".to_owned();
            let mut cases = vec![("no locale", String::new(), title(), vec![])];
            for value in ["en-US", "en-GB", "und"] {
                cases.extend([
                    ("the flag", String::new(), title(), vec!["--locale", value]),
                    (
                        "the config",
                        format!("locale = \"{value}\"\n"),
                        title(),
                        vec![],
                    ),
                    (
                        "the front matter",
                        String::new(),
                        format!("  locale: {value:<5}\n"),
                        vec![],
                    ),
                ]);
            }
            // The runs are independent: run them side by side.
            let runs: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = cases
                    .into_iter()
                    .map(|(source, config, field, flags)| {
                        let label = format!("{source} {flags:?} {config}{field}");
                        (label, scope.spawn(move || outcome(config, field, flags)))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|(label, run)| (label, run.join().unwrap()))
                    .collect()
            });
            let base = &runs[0].1;
            assert_eq!(base.0, Some(1));
            assert!(base.1.as_array().is_some_and(|f| !f.is_empty()), "{base:?}");
            for (label, run) in &runs[1..] {
                assert_eq!(run, base, "{label}");
            }
        }
    }
}
