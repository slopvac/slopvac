//! A default `--fix` run writes no withheld edit (bead slopvac-sc49.32).
//!
//! The engine test `withheld_fixes` checks the five narrowed rules alone. This one runs the
//! CLI with every default rule on, so a second rule that offers the same edit fails it.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn withheld_sentences() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-engine/tests/fixtures/withheld-fixes.json");
    let fixture: Value = serde_json::from_str(&fs::read_to_string(path).expect("read fixture"))
        .expect("fixture json");
    fixture["withheld"]
        .as_array()
        .expect("withheld list")
        .iter()
        .map(|case| format!("{}\n", case["text"].as_str().expect("text")))
        .collect()
}

/// Runs `lint` with no config of the user, and returns the JSON report of a run that
/// completed and lists each of `files`.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn lint(dir: &Path, fix: bool, files: &[PathBuf]) -> Value {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in ["HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"] {
        cmd = cmd.env(var, dir);
    }
    cmd = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"]);
    if fix {
        cmd = cmd.arg("--fix");
    }
    let out = cmd.args(files).output().expect("run");
    assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    let listed: Vec<&Path> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .map(|document| Path::new(document["path"].as_str().expect("path")))
        .collect();
    for file in files {
        assert!(
            listed.contains(&file.as_path()),
            "{} is not in {listed:?}",
            file.display()
        );
    }
    report
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn write_each(dir: &Path, sentences: &[String]) -> Vec<PathBuf> {
    sentences
        .iter()
        .enumerate()
        .map(|(index, sentence)| {
            let name = PathBuf::from(format!("case{index}.md"));
            fs::write(dir.join(&name), sentence).expect("write case");
            name
        })
        .collect()
}

#[test]
fn heavy_a_default_fix_run_leaves_every_withheld_sentence_unchanged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sentences = withheld_sentences();
    let files = write_each(dir.path(), &sentences);
    lint(dir.path(), true, &files);
    let changed: Vec<_> = files
        .iter()
        .zip(&sentences)
        .filter_map(|(file, sentence)| {
            let fixed = fs::read_to_string(dir.path().join(file)).expect("read case");
            (fixed != *sentence).then_some(fixed)
        })
        .collect();
    assert!(changed.is_empty(), "{changed:#?}");
}

/// `orwell.compound-preposition` matches the same words as `wordiness`, so neither may
/// offer the edit.
#[rstest::rstest]
#[case::purpose("The table exists for the purpose of caching.\n", "for the purpose of")]
#[case::respect("Take the derivative with respect to x.\n", "with respect to")]
fn neither_rule_fixes_the_shared_phrase(#[case] sentence: &str, #[case] matched: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let files = write_each(dir.path(), &[sentence.to_owned()]);
    let report = lint(dir.path(), true, &files);
    let written = fs::read(dir.path().join("case0.md")).expect("read case");
    assert_eq!(written, sentence.as_bytes());
    let findings: Vec<_> = report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| finding["matched_text"] == matched)
        .collect();
    let mut rules: Vec<_> = findings
        .iter()
        .map(|finding| finding["rule_id"].as_str().expect("rule id"))
        .collect();
    rules.sort_unstable();
    assert_eq!(
        rules,
        [
            "core:orwell.compound-preposition",
            "core:prose-craft.wordiness"
        ],
        "{report:#}"
    );
    for finding in findings {
        assert!(finding.get("fix").is_none_or(Value::is_null), "{finding:#}");
    }
}
