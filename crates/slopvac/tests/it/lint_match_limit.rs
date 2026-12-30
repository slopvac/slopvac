//! A rule that reaches the PCRE2 match limit in a `slopvac lint` run, through the installed
//! binary (threat model, TM-55). The run is incomplete: it exits 2, its `lint-failed`
//! diagnostic names the file, the rule and the limit, and no output carries the pattern or the
//! document text (policies, section 1.7).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The qualified id of the plugin rule that hits the limit.
const RULE_ID: &str = "acme:limits.backtrack";

/// The rule's pattern. On a run of `a`s followed by any other character, the alternation can
/// split the run in about 2^40 ways before it fails, far past the policy match limit.
const PATTERN: &str = "^(a|aa)+$";

/// A word in the document that no output may repeat.
const MARKER: &str = "markerword";

/// A category with one rule, which matches [`PATTERN`].
fn category() -> String {
    format!(
        r#"{{"schema_version":3,"id":"limits","title":"T","description":"D","rules":[{{"id":"backtrack","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"pattern","pattern":"{PATTERN}"}},"citation":{{"source":"s"}}}}]}}"#
    )
}

/// `slopvac` in `project`, with per-user directories under `home` and no ambient settings.
fn slopvac(project: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "SLOPVAC_CACHE_DIR",
        "SLOPVAC_TRUST",
        "CI",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.current_dir(project)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
}

/// Put data plugin `acme`, which provides [`category`], in `project` as the directory
/// `plugins/acme`, lock it by its tree hash, list it in the config and sync it, which uses it
/// in place.
fn install_plugin(project: &Path, home: &Path) {
    let dir = project.join("plugins/acme");
    fs::create_dir_all(dir.join("categories")).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"data\"\n\n[provides]\ncategories = [\"categories/limits.json\"]\n",
    )
    .unwrap();
    fs::write(dir.join("categories/limits.json"), category()).unwrap();
    let digest =
        slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
            .unwrap();
    fs::write(
        project.join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    fs::create_dir_all(project.join(".slopvac")).unwrap();
    fs::write(
        project.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .unwrap();
    slopvac(project, home)
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    // A data plugin's content changes lint results, so the user trusts it, as for code.
    slopvac(project, home)
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
}

#[test]
fn nightly_a_rule_that_hits_the_match_limit_exits_2_and_names_the_rule_but_no_document_text() {
    let sandbox = tempfile::tempdir().unwrap();
    let project = sandbox.path().join("project");
    let home = sandbox.path().join("home");
    fs::create_dir_all(&project).unwrap();
    install_plugin(&project, &home);
    let run_of_a = "a".repeat(64);
    fs::write(project.join("doc.md"), format!("{run_of_a}{MARKER}\n")).unwrap();

    let run = slopvac(&project, &home)
        .args(["lint", "--format", "json", "doc.md"])
        .assert();
    let output = run.get_output();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let report: Value = serde_json::from_str(&stdout).expect("a JSON report");

    assert_eq!(output.status.code(), Some(2), "{stderr}\n{stdout}");
    let rule = format!("rule `{RULE_ID}`");
    let limit = format!("match limit of {} exceeded", slopvac_pcre2::Limits::MATCH);
    let failed: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("error[lint-failed]: "))
        .collect();
    let named = failed.len() == 1
        && failed[0].starts_with("error[lint-failed]: doc.md: ")
        && failed[0].contains(&rule)
        && failed[0].contains(&limit);
    assert!(
        named,
        "want one lint-failed line for doc.md with {rule} and {limit}: {stderr}"
    );
    let notices = report["notices"].as_array().expect("a notices array");
    let reported: Vec<&Value> = notices
        .iter()
        .filter(|notice| notice["code"] == "lint-failed")
        .collect();
    let one_notice = reported.len() == 1
        && reported[0]["path"] == "doc.md"
        && reported[0]["message"]
            .as_str()
            .is_some_and(|message| message.contains(&rule) && message.contains(&limit));
    assert!(
        one_notice,
        "want one lint-failed notice for doc.md with {rule} and {limit}: {notices:?}"
    );
    let mut decoded = Vec::new();
    strings(&report, &mut decoded);
    let fixtures = [
        ("the pattern", PATTERN),
        ("the marker", MARKER),
        ("the run of a", run_of_a.as_str()),
    ];
    for (stream, texts) in [
        ("stderr", vec![stderr.as_str()]),
        ("the raw report", vec![stdout.as_str()]),
        ("a decoded report string", decoded),
    ] {
        for (fixture, needle) in fixtures {
            let leaked = texts.iter().any(|text| text.contains(needle));
            assert!(!leaked, "{stream} carries {fixture}");
        }
    }
}

/// Push every object key and string value in `value` onto `out`, depth first.
fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key);
                strings(item, out);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}
