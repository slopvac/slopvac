//! Terms in `slopvac lint` and `slopvac lsp`: project terms files, `terms.allow`, blocklists
//! and the term-casing rule (bead 8.10 acceptance: a project term spelled wrongly is flagged,
//! `terms.allow` suppresses it, the language server reports the same).
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

use crate::support;

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

const TERMS_FILE: &str =
    "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\nkind = \"product\"\n";
const BLOCKLIST: &str = "schema_version = 3\n\n[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Business jargon.\"\n";
const MISCASED: &str = "# Title\n\nThe team deploys zorblax on Friday.\n";

/// A project with the given config, extra files and one document.
fn project(config: &str, extra: &[(&str, &str)], doc: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    for (name, text) in extra {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(path, text).expect("extra file");
    }
    let path = dir.path().join("doc.md");
    fs::write(&path, doc).expect("doc");
    (dir, path)
}

fn rule_ids(path: &Path) -> Vec<String> {
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(path)
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    report["documents"][0]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["rule_id"].as_str().expect("id").to_owned())
        .collect()
}

#[test]
fn a_project_terms_file_enforces_its_casing() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
    let (_dir, path) = project(config, &[("terms.toml", TERMS_FILE)], MISCASED);
    assert_eq!(rule_ids(&path), ["core:terms.casing"]);
    slopvac()
        .arg("lint")
        .arg(&path)
        .assert()
        .stdout(predicate::str::contains("Zorblax"));
}

#[test]
fn without_the_terms_file_the_term_is_not_known() {
    let (_dir, path) = project("schema_version = 3\n", &[], MISCASED);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

#[test]
fn terms_file_paths_are_relative_to_the_config_that_names_them() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"data/terms.toml\"]\n";
    let (_dir, path) = project(config, &[("data/terms.toml", TERMS_FILE)], MISCASED);
    assert_eq!(rule_ids(&path), ["core:terms.casing"]);
}

#[test]
fn terms_allow_suppresses_the_finding() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nallow = [\"zorblax\"]\n";
    let (_dir, path) = project(config, &[("terms.toml", TERMS_FILE)], MISCASED);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

/// The refusal says why the pattern does not compile, and quotes neither the pattern nor a word.
///
/// This launches the binary, which costs more than 100 ms here, because an in-process test cannot
/// prove both halves: the engine only returns the error, and the binary alone turns it into the
/// `lint-failed` notice and exit status 2.
#[test]
fn terms_allow_words_over_the_pattern_cap_refuse_the_document_with_the_cause() {
    // 700 distinct words of 100 letters: over the 65,536-byte cap behind the placeholder.
    let words: Vec<String> = (0..700_u32)
        .map(|i| {
            let tail = [i / 676, i / 26 % 26, i % 26]
                .map(|d| char::from(b'a' + u8::try_from(d).expect("a letter")));
            "q".repeat(97) + &String::from_iter(tail)
        })
        .collect();
    let config = format!("schema_version = 3\n\n[terms]\nallow = {words:?}\n");
    let (_dir, path) = project(&config, &[], "# Title\n\nThe cache holds a key.\n");

    let run = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .env_remove("SLOPVAC_LOG")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .current_dir(support::neutral_dir())
        .args(["lint", "--format", "json"])
        .arg(&path)
        .assert()
        .code(2);

    let report: Value = serde_json::from_slice(&run.get_output().stdout).expect("json report");
    let notices = report["notices"].as_array().expect("notices");
    let [notice] = notices.as_slice() else {
        panic!("one notice: {notices:?}")
    };
    assert_eq!(notice["code"], "lint-failed");
    let message = notice["message"].as_str().expect("message");
    assert!(
        message.contains("core:ai-tells-formatting.title-case-heading"),
        "{message}"
    );
    // The size follows the core rule's pattern, so only its relation to the cap is asserted.
    let (_, bytes) = message
        .strip_suffix(" bytes, over the 65536-byte limit")
        .and_then(|head| head.rsplit_once(": a pattern is "))
        .unwrap_or_else(|| panic!("the notice ends with the cause: {message}"));
    assert!(
        bytes.parse::<usize>().expect("a byte count") > 65_536,
        "{message}"
    );
    assert!(!message.contains("qqqq"), "{message}");
    assert!(!message.contains("(?"), "{message}");
}

#[test]
fn the_built_in_terms_still_apply_next_to_project_terms() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
    let doc = "# Title\n\nThe team uses Github for the code.\n";
    let (_dir, path) = project(config, &[("terms.toml", TERMS_FILE)], doc);
    assert_eq!(rule_ids(&path), ["core:terms.casing"]);
}

#[test]
fn a_lowercase_single_word_term_is_reported_once_and_the_run_exits_0() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
    let terms =
        "schema_version = 3\n\n[[terms]]\nterm = \"seamless\"\n\n[[terms]]\nterm = \"Zorblax\"\n";
    let doc = "# Title\n\nThe team deploys Zorblax on Friday.\n";
    let (dir, path) = project(config, &[("terms.toml", terms), ("other.md", doc)], doc);
    let out = slopvac()
        .args(["lint", "--format", "json"])
        .arg(&path)
        .arg(dir.path().join("other.md"))
        .output()
        .expect("run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    let refused: Vec<&Value> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "term-exemption-refused")
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0]["level"], "info");
    assert_eq!(refused[0]["data"]["terms"], serde_json::json!(["seamless"]));
}

#[test]
fn heavy_a_blocklist_entry_is_flagged_and_without_one_the_run_says_so() {
    let doc = "# Title\n\nManagers synergize the teams on Friday.\n";
    // Only the STE vocabulary rules read a blocklist, and STE ships off, so one is turned on.
    let config = "schema_version = 3\n\n[terms]\nblocklists = [\"words.toml\"]\n\n[rules]\n\
                  \"ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n";
    let (_dir, path) = project(config, &[("words.toml", BLOCKLIST)], doc);
    let ids = rule_ids(&path);
    assert!(ids.iter().any(|id| id.contains("vocabulary")), "{ids:?}");
    let (_dir2, bare) = project("schema_version = 3\n", &[], doc);
    assert!(
        !rule_ids(&bare).iter().any(|id| id.contains("vocabulary")),
        "no blocklist, no finding"
    );
}

#[test]
fn an_unreadable_terms_file_exits_2_without_its_directories() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"missing.toml\"]\n";
    let (dir, path) = project(config, &[], MISCASED);
    let sentinel = dir
        .path()
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    let out = slopvac().arg("lint").arg(&path).output().expect("run");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error[terms-io]"), "{stderr}");
    assert!(!stderr.contains(&sentinel), "{stderr}");
}

/// A refused terms file or blocklist reports the entry number and the kind of failure, and
/// never the words in the file: the message reaches stderr, reports and the language server.
#[rstest::rstest]
#[case::blocklist_unknown_pos(
    "blocklists",
    "words.toml",
    "schema_version = 3\n\n[[entries]]\nword = \"SENTINELWORD\"\npos = \"wizard\"\nreason = \"r\"\n",
    "entry 1 has an unrecognized part of speech"
)]
#[case::blocklist_no_reason(
    "blocklists",
    "words.toml",
    "schema_version = 3\n\n[[entries]]\nword = \"ok\"\npos = \"verb\"\nreason = \"r\"\n\n[[entries]]\nword = \"SENTINELWORD\"\npos = \"verb\"\nreason = \" \"\n",
    "entry 2 has no reason"
)]
#[case::blocklist_duplicate(
    "blocklists",
    "words.toml",
    "schema_version = 3\n\n[[entries]]\nword = \"SENTINELWORD\"\npos = \"verb\"\nreason = \"r\"\n\n[[entries]]\nword = \"SENTINELWORD\"\npos = \"verb\"\nreason = \"r\"\n",
    "entry 2 is a duplicate"
)]
#[case::blocklist_unknown_key(
    "blocklists",
    "words.toml",
    "schema_version = 3\nentries = []\nSENTINELKEY = 1\n",
    "has an unknown key"
)]
#[case::blocklist_syntax(
    "blocklists",
    "words.toml",
    "schema_version = 3\n[[entries]]\nword = SENTINELSYNTAX\n",
    "is malformed"
)]
#[case::terms_duplicate(
    "files",
    "terms.toml",
    "schema_version = 3\n\n[[terms]]\nterm = \"SENTINELTERM\"\n\n[[terms]]\nterm = \"SENTINELTERM\"\n",
    "entry 2 is a duplicate"
)]
#[case::terms_conflicting_casing(
    "files",
    "terms.toml",
    "schema_version = 3\n\n[[terms]]\nterm = \"SENTINELTERM\"\nignore_case = true\ncase_sensitive = true\n",
    "entry 1 sets both casing modes"
)]
fn a_refused_terms_input_is_described_without_its_words(
    #[case] key: &str,
    #[case] name: &str,
    #[case] text: &str,
    #[case] expected: &str,
) {
    let config = format!("schema_version = 3\n\n[terms]\n{key} = [\"{name}\"]\n");
    let (_dir, path) = project(&config, &[(name, text)], MISCASED);
    let out = slopvac().arg("lint").arg(&path).output().expect("run");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("error[terms-invalid]"), "{stderr}");
    assert!(stderr.contains(expected), "{stderr}");
    assert!(!stderr.contains("SENTINEL"), "{stderr}");
}

#[test]
fn a_terms_file_outside_the_project_shows_as_external_even_when_missing() {
    let config =
        "schema_version = 3\n\n[terms]\nfiles = [\"../SENTINELDIR/nested/../terms.toml\"]\n";
    let (_dir, path) = project(config, &[], MISCASED);
    let out = slopvac().arg("lint").arg(&path).output().expect("run");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("<external>/terms.toml"), "{stderr}");
    assert!(!stderr.contains("SENTINELDIR"), "{stderr}");
    assert!(!stderr.contains(".."), "{stderr}");
}

#[test]
fn projects_with_the_same_settings_and_different_terms_files_stay_apart() {
    // Both projects have the same config text, so their settings are equal; only the terms
    // files differ. One run must lint each document against its own project's terms.
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
    let doc = "# Title\n\nThe team deploys zorblax and quuxify on Friday.\n";
    let dir = tempfile::tempdir().expect("tempdir");
    // Each project also declares a lowercase single word, so each group refuses one.
    for (project, term, lower) in [("a", "Zorblax", "wibble"), ("b", "Quuxify", "awoo")] {
        let root = dir.path().join(project);
        fs::create_dir_all(&root).expect("project");
        fs::write(root.join("slopvac.toml"), config).expect("config");
        fs::write(
            root.join("terms.toml"),
            format!(
                "schema_version = 3\n\n[[terms]]\nterm = \"{term}\"\n\n[[terms]]\nterm = \"{lower}\"\n"
            ),
        )
        .expect("terms");
        fs::write(root.join("doc.md"), doc).expect("doc");
    }
    let out = slopvac()
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "a/doc.md", "b/doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("json report");
    let matched = |path: &str| -> Vec<String> {
        report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .find(|d| d["path"] == path)
            .expect("document")["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .map(|f| f["matched_text"].as_str().expect("matched").to_owned())
            .collect()
    };
    assert_eq!(matched("a/doc.md"), ["zorblax"]);
    assert_eq!(matched("b/doc.md"), ["quuxify"]);
    // The run reports one refusal notice with the spellings of both groups, sorted.
    let refused: Vec<&Value> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .filter(|n| n["code"] == "term-exemption-refused")
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0]["data"]["terms"],
        serde_json::json!(["awoo", "wibble"])
    );
}

#[test]
fn a_category_qualified_with_the_wrong_plugin_is_a_config_error() {
    // `orwell` is a core category; the `terms` plugin has no such category.
    let config = "schema_version = 3\n\n[categories]\n\"terms:orwell\" = \"off\"\n";
    let (_dir, path) = project(config, &[], MISCASED);
    slopvac()
        .arg("lint")
        .arg(&path)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[config-unknown-category]"));
}

#[test]
fn disabling_a_category_with_the_wrong_plugin_does_not_disable_the_core_category() {
    let (_dir, path) = project("schema_version = 3\n", &[], MISCASED);
    slopvac()
        .args(["lint", "--disable", "terms:orwell"])
        .arg(&path)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown category or rule"));
}

#[test]
fn a_category_qualified_with_its_own_plugin_still_resolves() {
    let config = "schema_version = 3\n\n[categories]\n\"core:orwell\" = \"off\"\n";
    let (_dir, path) = project(config, &[], MISCASED);
    slopvac().arg("lint").arg(&path).assert().code(0);
}

#[test]
fn the_term_casing_rule_can_be_turned_off_by_its_id() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n\n[rules]\n\"core:terms.casing\" = \"off\"\n";
    let (_dir, path) = project(config, &[("terms.toml", TERMS_FILE)], MISCASED);
    assert_eq!(rule_ids(&path), Vec::<String>::new());
}

/// A malformed default terms file fails `lint`, but `rules` and `explain` read no terms file,
/// because no rule they list depends on its terms (docs/contract/config.md, section 1.2).
#[test]
fn a_malformed_default_terms_file_fails_lint_but_not_rules_or_explain() {
    let (dir, path) = project(
        "schema_version = 3\n",
        &[(
            ".slopvac/terms.toml",
            "schema_version = 3\n\n[[terms]]\nterm = 1\n",
        )],
        MISCASED,
    );
    let lint = slopvac().arg("lint").arg(&path).output().expect("run");
    assert_eq!(lint.status.code(), Some(2));
    assert_eq!(
        error_code(&lint.stderr).as_deref(),
        Some("terms-invalid"),
        "{}",
        String::from_utf8_lossy(&lint.stderr)
    );
    for args in [&["rules"][..], &["explain", "core:terms.casing"][..]] {
        let out = slopvac()
            .current_dir(dir.path())
            .args(args)
            .output()
            .expect("run");
        assert_eq!(
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).into_owned()
            ),
            (Some(0), String::new()),
            "{args:?}"
        );
    }
}

fn frame(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

/// The messages a `slopvac lsp` session writes for `text` opened in `dir`.
fn lsp_output(dir: &Path, text: &str) -> String {
    // The document sits in the project, so the project config applies to it.
    let uri = format!("file://{}/doc.md", dir.display());
    let open = serde_json::json!({
        "jsonrpc": "2.0", "method": "textDocument/didOpen",
        "params": {"textDocument": {
            "uri": uri, "languageId": "markdown", "version": 1, "text": text}}
    });
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_owned(),
        open.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#.to_owned(),
        r#"{"jsonrpc":"2.0","method":"exit"}"#.to_owned(),
    ]
    .iter()
    .map(|m| frame(m))
    .collect::<String>();
    let out = slopvac()
        .current_dir(dir)
        .arg("lsp")
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn heavy_the_language_server_reports_a_project_term_and_honours_terms_allow() {
    let config = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n";
    let (dir, _) = project(config, &[("terms.toml", TERMS_FILE)], MISCASED);
    let reported = lsp_output(dir.path(), MISCASED);
    assert!(reported.contains("core:terms.casing"), "{reported}");

    let allowed =
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nallow = [\"zorblax\"]\n";
    let (dir2, _) = project(allowed, &[("terms.toml", TERMS_FILE)], MISCASED);
    let quiet = lsp_output(dir2.path(), MISCASED);
    assert!(!quiet.contains("core:terms.casing"), "{quiet}");
}

/// `terms suggest` takes a directory and walks it as `lint` does: prose files, no
/// `node_modules`, no source files.
#[test]
fn terms_suggest_walks_a_directory_like_lint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let docs = dir.path().join("docs");
    fs::create_dir_all(docs.join("node_modules")).expect("dirs");
    fs::write(docs.join("a.md"), "Ask Zephyrix about Zephyrix today.\n").expect("a");
    fs::write(
        docs.join("b.txt"),
        "Zephyrix and Quuxlabs agree. Quuxlabs ships.\n",
    )
    .expect("b");
    fs::write(
        docs.join("node_modules/c.md"),
        "Vendored Vendoria. Vendoria.\n",
    )
    .expect("c");
    fs::write(docs.join("d.rs"), "// Sourceco and Sourceco\n").expect("d");
    let out = slopvac()
        .current_dir(dir.path())
        .args(["terms", "suggest", "docs"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).expect("utf8");
    let suggested: Vec<&str> = text.lines().filter_map(|l| l.split('\t').next()).collect();
    assert!(suggested.contains(&"Zephyrix"), "{suggested:?}");
    assert!(suggested.contains(&"Quuxlabs"), "{suggested:?}");
    assert!(!suggested.contains(&"Vendoria"), "{suggested:?}");
    assert!(!suggested.contains(&"Sourceco"), "{suggested:?}");
}

/// One row of `terms suggest`: the term, its count, the files it is in and its first place.
#[derive(Debug, PartialEq, Eq)]
struct Suggested {
    term: String,
    count: usize,
    files: usize,
    first: String,
}

/// The rows of `terms suggest` output; a row that is not four tab-separated fields fails.
fn suggested(stdout: &[u8]) -> Vec<Suggested> {
    let text = std::str::from_utf8(stdout).expect("utf8");
    text.lines()
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!(fields.len(), 4, "a row of four fields: {line:?}");
            let (term, count, files, first) = (fields[0], fields[1], fields[2], fields[3]);
            Suggested {
                term: term.to_owned(),
                count: count.parse().expect("count"),
                files: files.parse().expect("files"),
                first: first.to_owned(),
            }
        })
        .collect()
}

/// `terms suggest <args>` in `dir`, exit 0, and its rows.
fn suggest_rows(dir: &Path, args: &[&str]) -> Vec<Suggested> {
    let out = slopvac()
        .current_dir(dir)
        .args(["terms", "suggest"])
        .args(args)
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    suggested(&out)
}

/// A walked file is read by its own path, so a name that is not UTF-8 still reads. A file
/// system that refuses such a name, as APFS does with `EILSEQ`, can hold no such file, so the
/// test skips there and says so.
#[cfg(unix)]
#[test]
fn terms_suggest_reads_a_walked_file_whose_name_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = tempfile::tempdir().expect("tempdir");
    let docs = dir.path().join("docs");
    fs::create_dir_all(&docs).expect("docs");
    let raw = docs.join(std::ffi::OsStr::from_bytes(b"\xff.md"));
    match fs::write(raw, "Ask Zephyrix about Zephyrix today.\n") {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {
            eprintln!("skipped: this file system refuses a name that is not UTF-8 ({e})");
            return;
        }
        Err(e) => panic!("raw: {e}"),
    }
    let rows = suggest_rows(dir.path(), &["docs"]);
    let zephyrix = rows
        .iter()
        .find(|r| r.term == "Zephyrix")
        .expect("Zephyrix");
    assert_eq!((zephyrix.count, zephyrix.files), (2, 1), "{rows:?}");
}

/// A walked file's name is escaped in its row, so a tab in it cannot add a field.
#[cfg(unix)]
#[test]
fn terms_suggest_escapes_a_tab_in_a_walked_file_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let docs = dir.path().join("docs");
    fs::create_dir_all(&docs).expect("docs");
    fs::write(docs.join("a\tb.md"), "Quuxlabs and Quuxlabs agree.\n").expect("tab");
    let rows = suggest_rows(dir.path(), &["docs"]);
    let quux = rows
        .iter()
        .find(|r| r.term == "Quuxlabs")
        .expect("Quuxlabs");
    assert_eq!((quux.count, quux.files), (2, 1), "{rows:?}");
    assert!(quux.first.starts_with("docs/a\\u{9}b.md:"), "{rows:?}");
}

/// A project for the config tests: a ceiling at the root and `docs/guide.md`, which holds a
/// term that every case suggests.
fn nested_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join(".git")).expect("ceiling");
    fs::create_dir_all(dir.path().join("docs/sub/private")).expect("dirs");
    fs::write(
        dir.path().join("docs/guide.md"),
        "Ask Zephyrix about Zephyrix today.\n",
    )
    .expect("guide");
    fs::write(
        dir.path().join("docs/sub/private/notes.md"),
        "Hiddenco and Hiddenco meet.\n",
    )
    .expect("notes");
    dir
}

/// Each walked file follows its own nearest config, as in `lint`: a nested config's `exclude`
/// drops a file that the config of the operand would keep.
#[test]
fn terms_suggest_skips_a_file_that_its_nested_config_excludes() {
    let dir = nested_project();
    fs::write(
        dir.path().join("docs/sub/slopvac.toml"),
        "schema_version = 3\nexclude = [\"private/**\"]\n",
    )
    .expect("config");
    let rows = suggest_rows(dir.path(), &["docs"]);
    let terms: Vec<&str> = rows.iter().map(|r| r.term.as_str()).collect();
    assert_eq!(terms, ["Zephyrix"], "{rows:?}");
    assert_eq!((rows[0].count, rows[0].files), (2, 1), "{rows:?}");
}

/// The code of the first `error[<code>]` line on `stderr`.
fn error_code(stderr: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(stderr).ok()?;
    let rest = text.lines().next()?.strip_prefix("error[")?;
    Some(rest.split(']').next()?.to_owned())
}

/// A governing config that does not load stops the run with the code `lint` gives it, and no
/// file under it is read.
#[test]
fn terms_suggest_reports_a_governing_config_that_does_not_load() {
    let dir = nested_project();
    fs::write(
        dir.path().join("docs/sub/slopvac.toml"),
        "schema_version = [\n",
    )
    .expect("bad");
    let suggest = slopvac()
        .current_dir(dir.path())
        .args(["terms", "suggest", "docs"])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert_eq!(suggest.stdout, b"");
    let lint = slopvac()
        .current_dir(dir.path())
        .args(["lint", "docs/sub/private/notes.md"])
        .assert()
        .code(2)
        .get_output()
        .clone();
    let code = error_code(&suggest.stderr);
    assert!(
        code.is_some(),
        "{:?}",
        String::from_utf8_lossy(&suggest.stderr)
    );
    assert_eq!(code, error_code(&lint.stderr));
}

/// A config that does not load is no failure when the config above it excludes its files, as
/// in `lint`.
#[test]
fn terms_suggest_skips_a_broken_config_that_the_enclosing_one_excludes() {
    let dir = nested_project();
    fs::write(
        dir.path().join("docs/slopvac.toml"),
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    )
    .expect("config");
    fs::write(
        dir.path().join("docs/sub/slopvac.toml"),
        "schema_version = [\n",
    )
    .expect("bad");
    let rows = suggest_rows(dir.path(), &["docs"]);
    let terms: Vec<&str> = rows.iter().map(|r| r.term.as_str()).collect();
    assert_eq!(terms, ["Zephyrix"], "{rows:?}");
}

/// A nested config linked from outside the repository has its root there, but its files sit
/// under the enclosing config, whose `exclude` still drops them, as in `lint`.
#[cfg(unix)]
#[test]
fn terms_suggest_skips_a_file_under_a_linked_config_that_the_enclosing_one_excludes() {
    let dir = nested_project();
    let outside = tempfile::tempdir().expect("outside");
    fs::write(
        dir.path().join("docs/slopvac.toml"),
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    )
    .expect("config");
    fs::write(outside.path().join("slopvac.toml"), "schema_version = 3\n").expect("linked");
    std::os::unix::fs::symlink(
        outside.path().join("slopvac.toml"),
        dir.path().join("docs/sub/slopvac.toml"),
    )
    .expect("link");
    let rows = suggest_rows(dir.path(), &["docs"]);
    let terms: Vec<&str> = rows.iter().map(|r| r.term.as_str()).collect();
    assert_eq!(terms, ["Zephyrix"], "{rows:?}");
}

/// Operands that overlap read each file once, so the counts of `suggest docs docs/sub` and of a
/// file named twice are those of `suggest docs`.
#[test]
fn terms_suggest_reads_a_file_once_however_many_operands_reach_it() {
    let dir = nested_project();
    fs::write(
        dir.path().join("docs/sub/private/notes.md"),
        "Zephyrix and Hiddenco meet. Hiddenco agrees.\n",
    )
    .expect("notes");
    let once = suggest_rows(dir.path(), &["docs"]);
    assert!(
        once.iter().any(|r| r.term == "Zephyrix" && r.files == 2),
        "{once:?}"
    );
    assert_eq!(suggest_rows(dir.path(), &["docs", "docs/sub"]), once);
    assert_eq!(
        suggest_rows(
            dir.path(),
            &["docs", "docs/sub/private/notes.md", "./docs/guide.md"]
        ),
        once
    );
}
