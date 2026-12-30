//! The 3.0 binary's output for the golden inputs (`tests/golden/v3/inputs.toml`), pinned as
//! `insta` snapshots in `tests/it/snapshots/golden/`.
//!
//! Each input is linted by the built binary at each profile in two configurations:
//!
//! - `legacy`: the profile and the `core:legacy-<profile>` style, the 2.x-equivalent rule set
//!   and dials (`docs/contract/profiles.md`);
//! - `default`: the profile alone, so the 3.0 default styles apply.
//!
//! A run stages its inputs in a scratch directory under their real extension, because the
//! format comes from the extension, and lints them in one process per surface and format with
//! `--config`, `--format json` and `--mode <surface>`, under a private home. A snapshot holds
//! the report's document with the keys below, and each run has a record of its process exit
//! status and summary. The record holds no timing, version or absolute path, so a snapshot
//! changes only when the binary reports something else. Review a change with
//! `cargo insta review`.
//!
//! The rule examples, issue samples and format samples are the pull request tier. The stacklok
//! pages, the human corpus documents and the run over every Markdown input run nightly, except
//! the `legacy` corpus documents at `strict` and `normal`, which run in the merge queue
//! (`.config/nextest.toml`).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use slopvac_engine::rst::{RstAdapter, RstOptions};

use crate::isolated_home::TestHome;

/// The keys of a report document that a snapshot keeps. The rest (genre, contexts, config
/// sources) have tests of their own.
const DOCUMENT_KEYS: [&str; 16] = [
    "path",
    "profile",
    "words",
    "sentences",
    "paragraphs",
    "total_findings",
    "errors",
    "warnings",
    "suggestions",
    "per_100_words",
    "score",
    "gate",
    "categories",
    "unchecked",
    "ai_register",
    "prose",
];

/// The keys of a finding that a snapshot keeps. `why`, `help_url`, `contexts` and
/// `provenance` have tests of their own.
const FINDING_KEYS: [&str; 12] = [
    "rule_id",
    "category",
    "severity",
    "line",
    "column",
    "end_line",
    "end_column",
    "span",
    "matched_text",
    "message",
    "ai_signal",
    "fix",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

#[derive(Clone)]
struct Entry {
    id: String,
    tier: String,
    path: String,
    sha256: String,
    surface: String,
    language: String,
}

impl Entry {
    /// The file name a run stages the input under. A corpus file ends in `.corpus`, so it is
    /// staged as Markdown.
    fn staged_name(&self) -> String {
        let suffix = Path::new(&self.path).extension().unwrap().to_str().unwrap();
        let suffix = if suffix == "corpus" { "md" } else { suffix };
        format!("{}.{suffix}", self.id)
    }

    /// One process lints each group.
    fn group(&self) -> String {
        format!("{}:{}", self.surface, self.language)
    }
}

fn inputs() -> Vec<Entry> {
    let inputs: toml::Table = std::fs::read_to_string(root().join("tests/golden/v3/inputs.toml"))
        .unwrap()
        .parse()
        .unwrap();
    inputs["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let text = |k: &str| i[k].as_str().unwrap().to_owned();
            Entry {
                id: text("id"),
                tier: text("tier"),
                path: text("path"),
                sha256: text("sha256"),
                surface: text("surface"),
                language: text("language"),
            }
        })
        .collect()
}

/// The interpreter that reads the RST sample, or `None` when discovery finds no usable docutils.
/// It reads `SLOPVAC_RST_CONVERTER` as the binary does, and a run passes the path back to the
/// binary in that variable, so the probe and the run use one converter. An unusable override
/// fails. CI sets `SLOPVAC_RST_LIVE`, so a missing docutils fails there too.
pub(crate) fn rst_converter(project: &Path) -> Option<PathBuf> {
    let mut options = RstOptions::from_env();
    options.project_roots = vec![project.to_path_buf()];
    let overridden = options.interpreter.is_some();
    match RstAdapter::new(options).interpreter() {
        Ok(path) => Some(path.to_owned()),
        Err(error) => {
            assert!(
                !overridden && std::env::var_os("SLOPVAC_RST_LIVE").is_none(),
                "SLOPVAC_RST_CONVERTER or SLOPVAC_RST_LIVE is set but there is no usable docutils: {error}"
            );
            eprintln!("skipped the RST sample: {error}");
            None
        }
    }
}

fn config_text(config: &str, profile: &str) -> String {
    match config {
        "legacy" => format!(
            "schema_version = 3\nprofile = \"{profile}\"\nstyles = [\"core:legacy-{profile}\"]\n"
        ),
        "default" => format!("schema_version = 3\nprofile = \"{profile}\"\n"),
        other => panic!("no golden configuration {other}"),
    }
}

fn keep(value: &Value, keys: &[&str]) -> Value {
    let object = value.as_object().unwrap();
    let kept: Map<String, Value> = keys
        .iter()
        .map(|&k| {
            let v = object
                .get(k)
                .unwrap_or_else(|| panic!("the report has no {k}"));
            (k.to_owned(), v.clone())
        })
        .collect();
    Value::Object(kept)
}

/// The snapshot of one document: [`DOCUMENT_KEYS`] and its findings with those of
/// [`FINDING_KEYS`] they carry (a finding without a fix or a range omits those keys).
fn project(document: &Value) -> Value {
    let mut kept = keep(document, &DOCUMENT_KEYS);
    let findings: Vec<Value> = document["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let object = f.as_object().unwrap();
            let present: Vec<&str> = FINDING_KEYS
                .into_iter()
                .filter(|k| object.contains_key(*k))
                .collect();
            keep(f, &present)
        })
        .collect();
    kept["findings"] = Value::Array(findings);
    kept
}

/// Lint `entries` (one group) at `profile` in `config`, reading RST with `converter`. Returns
/// the process exit status, the run summary and each document by input id.
fn run(
    entries: &[&Entry],
    config: &str,
    profile: &str,
    converter: Option<&Path>,
) -> (i32, Value, Vec<(String, Value)>) {
    let home = TestHome::new().unwrap();
    let scratch = home.path().join("project");
    std::fs::create_dir(&scratch).unwrap();
    let mut names = Vec::new();
    for entry in entries {
        let source = root().join(&entry.path);
        let data = std::fs::read(&source).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&data)),
            entry.sha256,
            "{} differs from its sha256 in inputs.toml",
            entry.path
        );
        std::fs::write(scratch.join(entry.staged_name()), data).unwrap();
        names.push(entry.staged_name());
    }
    std::fs::write(scratch.join("golden.toml"), config_text(config, profile)).unwrap();
    let output = Command::cargo_bin("slopvac")
        .unwrap()
        .current_dir(&scratch)
        .envs(home.vars())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .envs(converter.map(|path| ("SLOPVAC_RST_CONVERTER", path)))
        .arg("lint")
        .args(&names)
        .args(["--config", "golden.toml", "--format", "json", "--mode"])
        .arg(&entries[0].surface)
        .output()
        .unwrap();
    let code = output.status.code().unwrap();
    assert!(
        (0..=2).contains(&code) && !output.stdout.is_empty(),
        "exit {code}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let documents = documents_by_input(report["documents"].as_array().unwrap(), entries);
    (code, report["summary"].clone(), documents)
}

/// Each report document by the id of the input it names. Every input must be named exactly once:
/// a report that repeats one document and omits another has the right length and resolves every
/// path, so neither check alone catches it.
fn documents_by_input(documents: &[Value], entries: &[&Entry]) -> Vec<(String, Value)> {
    let mut by_input: Vec<(String, Value)> = Vec::new();
    for d in documents {
        let path = d["path"].as_str().unwrap();
        let entry = entries
            .iter()
            .find(|e| e.staged_name() == path)
            .unwrap_or_else(|| panic!("the report names {path}, which no input stages"));
        assert!(
            by_input.iter().all(|(id, _)| *id != entry.id),
            "the report names {path} twice"
        );
        by_input.push((entry.id.clone(), project(d)));
    }
    for entry in entries {
        assert!(
            by_input.iter().any(|(id, _)| *id == entry.id),
            "the report holds no document for {}",
            entry.id
        );
    }
    by_input
}

/// The entries of `selected`, grouped as the runs lint them, and the converter for the RST
/// sample, which is left out when docutils is missing. Only a selection with an RST input probes
/// for docutils.
fn groups(selected: Vec<Entry>) -> (Option<PathBuf>, Vec<(String, Vec<Entry>)>) {
    let converter = if selected.iter().any(|e| e.language == "rst") {
        rst_converter(&root())
    } else {
        None
    };
    let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
    for entry in selected {
        if entry.language == "rst" && converter.is_none() {
            continue;
        }
        let key = entry.group();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(entry),
            None => groups.push((key, vec![entry])),
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    (converter, groups)
}

fn run_record(code: i32, summary: &Value) -> Value {
    serde_json::json!({ "exit_code": code, "summary": summary })
}

fn settings() -> insta::Settings {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path("snapshots/golden");
    settings.set_prepend_module_to_snapshot(false);
    settings
}

/// Snapshot every input of `tier` as `<config>__<profile>__<input id>`, and each run as
/// `<config>__<profile>__run__<tier>__<group>`.
fn snapshot_tier(tier: &str, config: &str, profile: &str) {
    let selected: Vec<Entry> = inputs().into_iter().filter(|e| e.tier == tier).collect();
    assert!(!selected.is_empty(), "no golden input has the tier {tier}");
    settings().bind(|| {
        let (converter, groups) = groups(selected);
        for (group, members) in groups {
            let members: Vec<&Entry> = members.iter().collect();
            let (code, summary, documents) = run(&members, config, profile, converter.as_deref());
            for (id, document) in documents {
                insta::assert_json_snapshot!(format!("{config}__{profile}__{id}"), document);
            }
            let group = group.replace(':', "-");
            insta::assert_json_snapshot!(
                format!("{config}__{profile}__run__{tier}__{group}"),
                run_record(code, &summary)
            );
        }
    });
}

/// Snapshot the run over every Markdown prose input of every tier in one process, as
/// `<config>__<profile>__run__all__prose-markdown`. Its summary and exit status cover the whole
/// suite, which no single tier's run does.
fn snapshot_markdown_run(config: &str, profile: &str) {
    let selected: Vec<Entry> = inputs()
        .into_iter()
        .filter(|e| e.group() == "prose:markdown")
        .collect();
    let members: Vec<&Entry> = selected.iter().collect();
    let (code, summary, _) = run(&members, config, profile, None);
    settings().bind(|| {
        insta::assert_json_snapshot!(
            format!("{config}__{profile}__run__all__prose-markdown"),
            run_record(code, &summary)
        );
    });
}

/// One test per tier, configuration and profile, so that nextest runs them in parallel.
#[allow(
    clippy::module_inception,
    reason = "the nextest profiles select these tests by the module name"
)]
mod golden {
    use super::{Entry, documents_by_input, snapshot_markdown_run, snapshot_tier};
    use rstest::rstest;

    fn entry(id: &str) -> Entry {
        Entry {
            id: id.to_owned(),
            tier: "formats".to_owned(),
            path: format!("tests/golden/v3/{id}.md"),
            sha256: String::new(),
            surface: "prose".to_owned(),
            language: "markdown".to_owned(),
        }
    }

    fn document(path: &str) -> serde_json::Value {
        let mut document = serde_json::Map::new();
        for key in super::DOCUMENT_KEYS {
            document.insert(key.to_owned(), serde_json::Value::Null);
        }
        document.insert("path".to_owned(), path.into());
        document.insert("findings".to_owned(), serde_json::json!([]));
        serde_json::Value::Object(document)
    }

    /// A report of two inputs that names the first twice and the second never has as many
    /// documents as inputs, and each path resolves; it must still be refused.
    #[test]
    #[should_panic(expected = "the report names first.md twice")]
    fn a_report_that_repeats_one_input_and_omits_another_is_refused() {
        let (first, second) = (entry("first"), entry("second"));
        let repeated = document(&first.staged_name());
        documents_by_input(&[repeated.clone(), repeated], &[&first, &second]);
    }

    #[test]
    #[should_panic(expected = "the report holds no document for second")]
    fn a_report_that_omits_an_input_is_refused() {
        let (first, second) = (entry("first"), entry("second"));
        documents_by_input(&[document(&first.staged_name())], &[&first, &second]);
    }

    #[rstest]
    fn heavy_rule_examples(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_tier("rule-examples", config, profile);
    }

    #[rstest]
    fn issue_samples(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_tier("issues", config, profile);
    }

    #[rstest]
    fn heavy_format_samples(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_tier("formats", config, profile);
    }

    #[rstest]
    fn nightly_stacklok_pages(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_tier("stacklok", config, profile);
    }

    #[rstest]
    fn heavy_corpus_documents(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_tier("corpus", config, profile);
    }

    #[rstest]
    fn nightly_markdown_run(
        #[values("legacy", "default")] config: &str,
        #[values("strict", "normal", "relaxed")] profile: &str,
    ) {
        snapshot_markdown_run(config, profile);
    }
}
