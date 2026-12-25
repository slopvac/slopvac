//! `slopvac lsp` with a real project config: per-document `[[overrides]]` and `[[genres]]`
//! settings, and a reload when a config file is saved or changes on disk.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::support;
use support::lsp::{Server, TestResult};

const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data.\n";
const HISTORY: &str = "# Notes\n\nWe refactored the parser.\n";
const LEXICON: &str = "core:prose-inflation.slop-lexicon";
const HISTORY_RULE: &str = "core:docs-discipline.history-internal-reference";
const WAIT: Duration = Duration::from_secs(20);

const OVERRIDE_OFF: &str = "schema_version = 3\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\n[overrides.rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n";

/// A running `slopvac lsp` in a project directory.
struct Session {
    server: Server,
}

impl Session {
    fn start(dir: &Path) -> TestResult<Self> {
        Self::start_with(dir, &[])
    }

    /// A session whose server runs with `envs` set.
    fn start_with(dir: &Path, envs: &[(&str, &str)]) -> TestResult<Self> {
        Self::spawn(dir, envs, &json!({}))
    }

    /// A session with a client that can register file watchers.
    fn start_watching(dir: &Path) -> TestResult<Self> {
        Self::spawn(
            dir,
            &[],
            &json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}),
        )
    }

    fn spawn(dir: &Path, envs: &[(&str, &str)], capabilities: &Value) -> TestResult<Self> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.arg("lsp")
            .current_dir(dir)
            .envs(envs.iter().copied())
            .env_remove("SLOPVAC_LOG")
            .env_remove("SLOPVAC_RST_CONVERTER");
        let server = Server::spawn(cmd, capabilities, WAIT)?;
        Ok(Self { server })
    }

    fn notify(&mut self, method: &str, params: &Value) -> TestResult {
        self.server.notify(method, params)
    }

    fn wait_for(&self, pred: impl Fn(&Value) -> bool) -> TestResult<Value> {
        self.server.wait_for(pred)
    }

    /// Every frame up to and including the first that satisfies `pred`.
    fn frames_until(&self, pred: impl Fn(&Value) -> bool) -> TestResult<Vec<Value>> {
        let seen = std::cell::RefCell::new(Vec::new());
        self.wait_for(|m| {
            seen.borrow_mut().push(m.clone());
            pred(m)
        })?;
        Ok(seen.into_inner())
    }

    fn open(&mut self, dir: &Path, rel: &str, text: &str) -> TestResult {
        let uri = uri_of(dir, rel);
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}),
        )
    }

    /// Diagnostic codes of the next `publishDiagnostics` for the document at `rel`.
    fn codes(&self, dir: &Path, rel: &str) -> TestResult<Vec<String>> {
        let uri = uri_of(dir, rel);
        let published = self.wait_for(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
        })?;
        codes_of(&published["params"]["diagnostics"])
    }

    fn finish(self) -> TestResult {
        self.server.finish()
    }

    /// Answer the server's request `request`, as a client that took it.
    fn respond(&mut self, request: &Value) -> TestResult {
        self.server.respond(request)
    }
}

/// The codes of a `diagnostics` array.
fn codes_of(diagnostics: &Value) -> TestResult<Vec<String>> {
    diagnostics
        .as_array()
        .ok_or("diagnostics is not an array")?
        .iter()
        .map(|d| {
            d["code"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "a diagnostic has no code".into())
        })
        .collect()
}

fn uri_of(dir: &Path, rel: &str) -> String {
    format!("file://{}", dir.join(rel).display())
}

/// A canonical project directory, so the document paths match what the server resolves.
fn project(config: &str, files: &[(&str, &str)]) -> TestResult<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("slopvac.toml"), config)?;
    for (rel, text) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().ok_or("a path with no parent")?)?;
        fs::write(path, text)?;
    }
    Ok(dir)
}

#[test]
fn an_override_block_turns_a_rule_off_only_for_the_documents_it_matches() -> TestResult {
    let dir = project(OVERRIDE_OFF, &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "docs/a.md", SLOPPY)?;
    session.open(&root, "top.md", SLOPPY)?;
    let inside = session.codes(&root, "docs/a.md")?;
    let outside = session.codes(&root, "top.md")?;
    assert!(!inside.iter().any(|c| c == LEXICON), "{inside:?}");
    assert!(outside.iter().any(|c| c == LEXICON), "{outside:?}");
    session.finish()?;
    Ok(())
}

#[test]
fn a_genres_block_gives_the_documents_it_matches_the_genre_level() -> TestResult {
    let config =
        "schema_version = 3\n\n[[genres]]\nfiles = [\"log/**\"]\ngenre = \"change-comms\"\n";
    let dir = project(config, &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "log/c.md", HISTORY)?;
    session.open(&root, "reference/e.md", HISTORY)?;
    let assigned = session.codes(&root, "log/c.md")?;
    let unassigned = session.codes(&root, "reference/e.md")?;
    assert!(!assigned.iter().any(|c| c == HISTORY_RULE), "{assigned:?}");
    assert!(
        unassigned.iter().any(|c| c == HISTORY_RULE),
        "{unassigned:?}"
    );
    session.finish()?;
    Ok(())
}

#[test]
fn saving_the_edited_config_lints_an_open_document_under_the_new_settings() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "docs/a.md", SLOPPY)?;
    assert!(
        session
            .codes(&root, "docs/a.md")?
            .iter()
            .any(|c| c == LEXICON)
    );
    fs::write(root.join("slopvac.toml"), OVERRIDE_OFF).expect("edit config");
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri_of(&root, "slopvac.toml")}}),
    )?;
    let after = session.codes(&root, "docs/a.md")?;
    assert!(!after.iter().any(|c| c == LEXICON), "{after:?}");
    session.finish()?;
    Ok(())
}

#[test]
fn a_watched_change_of_an_extended_file_lints_an_open_document_under_the_new_settings() -> TestResult
{
    let dir = project("schema_version = 3\nextends = [\"base.toml\"]\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::write(root.join("base.toml"), "schema_version = 3\n").expect("base");
    let mut session = Session::start(&root)?;
    session.open(&root, "a.md", SLOPPY)?;
    assert!(session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    fs::write(
        root.join("base.toml"),
        "schema_version = 3\n\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    )
    .expect("edit base");
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": uri_of(&root, "base.toml"), "type": 2}]}),
    )?;
    let after = session.codes(&root, "a.md")?;
    assert!(!after.iter().any(|c| c == LEXICON), "{after:?}");
    session.finish()?;
    Ok(())
}

/// A change reported under the name of an extended file that is not UTF-8 reloads the config.
/// The file is reached through a link, as an editor reports a change under either name.
#[cfg(target_os = "linux")]
#[test]
fn a_watched_change_of_an_extended_file_with_a_non_utf_8_name_reloads_the_config() -> TestResult {
    use std::ffi::OsStr;
    use std::fmt::Write as _;
    use std::os::unix::ffi::OsStrExt;

    let dir = project("schema_version = 3\nextends = [\"base.toml\"]\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let target = root.join(OsStr::from_bytes(b"base-\xff.toml"));
    fs::write(&target, "schema_version = 3\n").expect("base");
    std::os::unix::fs::symlink(&target, root.join("base.toml")).expect("link");
    let mut session = Session::start(&root)?;
    session.open(&root, "a.md", SLOPPY)?;
    assert!(session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    fs::write(
        &target,
        "schema_version = 3\n\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n",
    )
    .expect("edit base");
    let mut uri = String::from("file://");
    for byte in target.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._".contains(byte) {
            uri.push(char::from(*byte));
        } else {
            write!(uri, "%{byte:02X}")?;
        }
    }
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": uri, "type": 2}]}),
    )?;
    let after = session.codes(&root, "a.md")?;
    assert!(!after.iter().any(|c| c == LEXICON), "{after:?}");
    session.finish()?;
    Ok(())
}

#[test]
fn a_reload_shows_an_unknown_rule_in_the_new_config() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\n\n[rules]\n\"core:orwell.no-such-rule\" = \"off\"\n",
    )
    .expect("edit config");
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri_of(&root, "slopvac.toml")}}),
    )?;
    let shown = session.wait_for(|m| m["method"] == "window/showMessage")?;
    let message = shown["params"]["message"].as_str().expect("message");
    assert!(
        message.contains("unknown rule \"core:orwell.no-such-rule\""),
        "{message}"
    );
    session.finish()?;
    Ok(())
}

/// The language server ignores `[hooks]` in 3.0: a route it cannot run does not stop the load,
/// and it says that hooks are command-line only once for each config that names them
/// (config.md, section 1.3.4).
#[test]
fn a_config_that_names_hooks_loads_and_shows_that_hooks_are_cli_only() -> TestResult {
    const HOOKS: &str = "schema_version = 3\n\n[hooks]\ntaggers = [\"acme:sentinel\"]\n";
    let dir = project(HOOKS, &[("top.md", SLOPPY), ("sub/slopvac.toml", HOOKS)])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "top.md", SLOPPY)?;

    let shown = session.wait_for(|m| m["method"] == "window/showMessage")?;
    let codes = session.codes(&root, "top.md")?;

    let message = shown["params"]["message"].as_str().expect("message");
    assert!(message.contains("only the command line runs"), "{message}");
    assert!(codes.iter().any(|c| c == LEXICON), "{codes:?}");

    // The nested config names hooks too, and says so for its own documents.
    session.open(&root, "sub/a.md", SLOPPY)?;
    // The notice of a config that linting found follows the document's diagnostics.
    let nested_codes = session.codes(&root, "sub/a.md")?;
    let nested = session.wait_for(|m| m["method"] == "window/showMessage")?;
    let message = nested["params"]["message"].as_str().expect("message");
    assert!(message.contains("only the command line runs"), "{message}");
    assert!(
        nested_codes.iter().any(|c| c == LEXICON),
        "{nested_codes:?}"
    );
    // A reload builds the nested config again, and the notice is not shown a second time.
    session.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri_of(&root, "sub/slopvac.toml")}}),
    )?;
    let again = std::cell::Cell::new(0_usize);
    let relinted = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let docs = [uri_of(&root, "top.md"), uri_of(&root, "sub/a.md")];
    session.wait_for(|m| {
        if m["method"] == "window/showMessage" {
            again.set(again.get() + 1);
        }
        if m["method"] == "textDocument/publishDiagnostics"
            && let Some(uri) = m["params"]["uri"].as_str()
            && docs.iter().any(|d| d == uri)
        {
            relinted.borrow_mut().insert(uri.to_owned());
        }
        relinted.borrow().len() == docs.len()
    })?;
    assert_eq!(
        again.get(),
        0,
        "the hooks notice shows once for each config"
    );
    session.finish()?;
    Ok(())
}

/// The language server does not check the `[hooks.options]` tables either, as it runs no
/// hook: a nested config with a reporter route and its options lints its documents with the
/// core rules, says once that hooks are command-line only, and shows no config failure
/// (config.md, section 1.3.4). No plugin is installed, so a launch would fail the load.
///
/// The worker shows what a lint found about the configs after the batch that linted the
/// document, so the frames are collected up to the publication of a document opened after
/// it: the worker lints that one in a later batch, once it has shown everything of the first.
#[test]
fn a_nested_config_with_reporter_options_lints_and_shows_one_hooks_notice() -> TestResult {
    const REPORTER: &str = "schema_version = 3\n\n[hooks]\nreporters = [\"acme:report\"]\n\n\
                            [hooks.options.\"acme:report\"]\nmode = \"strict\"\n";
    let dir = project("schema_version = 3\n", &[("sub/slopvac.toml", REPORTER)])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    let config = uri_of(&root, "sub/slopvac.toml");
    let doc = uri_of(&root, "sub/a.md");
    let marker = uri_of(&root, "marker.md");
    let notices = std::cell::Cell::new(0_usize);
    let on_config = std::cell::Cell::new(0_usize);
    let count = |m: &Value| {
        if m["method"] == "window/showMessage"
            && m["params"]["message"]
                .as_str()
                .is_some_and(|t| t.contains("only the command line runs"))
        {
            notices.set(notices.get() + 1);
        }
        if m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == config {
            on_config.set(on_config.get() + 1);
        }
    };
    let published = session.wait_for(|m| {
        count(m);
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == doc
    })?;
    session.open(&root, "marker.md", HISTORY)?;
    session.wait_for(|m| {
        count(m);
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == marker
    })?;
    let codes = codes_of(&published["params"]["diagnostics"])?;
    assert!(codes.iter().any(|c| c == LEXICON), "{codes:?}");
    assert!(
        !codes.iter().any(|c| c == "lsp-lint-incomplete"),
        "{codes:?}"
    );
    assert_eq!(on_config.get(), 0, "no failure shows on the config");
    assert_eq!(notices.get(), 1, "the hooks notice shows once");
    session.finish()?;
    Ok(())
}

#[test]
fn a_config_that_breaks_is_shown_on_the_file_and_a_fixed_one_restores_the_findings() -> TestResult {
    let dir = project(OVERRIDE_OFF, &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&root, "top.md", SLOPPY)?;
    assert!(session.codes(&root, "top.md")?.iter().any(|c| c == LEXICON));
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\nprofile = [\n",
    )
    .expect("break");
    let save = json!({"textDocument": {"uri": uri_of(&root, "slopvac.toml")}});
    session.notify("textDocument/didSave", &save)?;
    let config_uri = uri_of(&root, "slopvac.toml");
    let on_config = session.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == config_uri
    })?;
    let shown = &on_config["params"]["diagnostics"];
    assert_eq!(shown.as_array().map(Vec::len), Some(1), "{shown}");
    assert_eq!(shown[0]["severity"], 1);
    assert!(
        shown[0]["code"]
            .as_str()
            .is_some_and(|c| c.starts_with("config-")),
        "{shown}"
    );
    let incomplete = session.codes(&root, "top.md")?;
    assert_eq!(incomplete, ["lsp-lint-incomplete"]);
    fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("fix");
    session.notify("textDocument/didSave", &save)?;
    let cleared = session.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == config_uri
    })?;
    assert_eq!(cleared["params"]["diagnostics"], json!([]));
    assert!(session.codes(&root, "top.md")?.iter().any(|c| c == LEXICON));
    session.finish()?;
    Ok(())
}

const LEXICON_OFF: &str =
    "schema_version = 3\n\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n";

/// Tell the server that the file at `path` changed on disk.
fn changed(session: &mut Session, uri: &str) -> TestResult {
    session.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": uri, "type": 2}]}),
    )
}

fn diagnostics_on(session: &Session, uri: &str) -> TestResult<Value> {
    let frame = session.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
    })?;
    Ok(frame["params"]["diagnostics"].clone())
}

#[test]
fn a_buffer_outside_the_project_with_no_config_on_its_path_gets_the_core_defaults() -> TestResult {
    let dir = project(LEXICON_OFF, &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let other = elsewhere.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    session.open(&other, "a.md", SLOPPY)?;
    let codes = session.codes(&other, "a.md")?;
    assert!(codes.iter().any(|c| c == LEXICON), "{codes:?}");
    session.finish()?;
    Ok(())
}

/// A buffer with no local path takes the config of the folder the server runs in, even when
/// that folder holds a directory named like the buffer's uri scheme with a config of its own:
/// `untitled:/draft.md` is no path below the folder.
#[test]
fn a_buffer_with_no_local_path_ignores_a_folder_named_like_its_uri() -> TestResult {
    let dir = project(
        "schema_version = 3\n",
        &[("untitled:/slopvac.toml", LEXICON_OFF)],
    )?;
    let root = dir.path().canonicalize().expect("canonical");
    let mut session = Session::start(&root)?;
    let uri = "untitled:/draft.md";
    session.notify(
        "textDocument/didOpen",
        &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": SLOPPY}}),
    )?;
    let published = session.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
    })?;
    let codes = codes_of(&published["params"]["diagnostics"])?;
    assert!(codes.iter().any(|c| c == LEXICON), "{codes:?}");
    session.finish()?;
    Ok(())
}

#[test]
fn a_config_that_fails_in_an_extended_file_recovers_when_only_that_file_is_fixed() -> TestResult {
    let dir = project("schema_version = 3\nextends = [\"base.toml\"]\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::write(root.join("base.toml"), LEXICON_OFF).expect("base");
    let mut session = Session::start(&root)?;
    session.open(&root, "a.md", SLOPPY)?;
    assert!(!session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    let base = uri_of(&root, "base.toml");
    fs::write(root.join("base.toml"), "schema_version = 3\nprofile = [\n").expect("break");
    changed(&mut session, &base)?;
    let shown = diagnostics_on(&session, &base)?;
    assert_eq!(shown.as_array().map(Vec::len), Some(1), "{shown}");
    assert_eq!(session.codes(&root, "a.md")?, ["lsp-lint-incomplete"]);
    fs::write(root.join("base.toml"), "schema_version = 3\n").expect("fix");
    changed(&mut session, &base)?;
    assert_eq!(diagnostics_on(&session, &base)?, json!([]));
    assert!(session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    session.finish()?;
    Ok(())
}

#[test]
fn an_extended_file_outside_the_project_is_watched_and_shows_its_own_error() -> TestResult {
    let dir = tempfile::tempdir().expect("tempdir");
    let top = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(top.join("shared")).expect("mkdir");
    fs::create_dir_all(top.join("proj")).expect("mkdir");
    fs::write(top.join("shared/base.toml"), LEXICON_OFF).expect("base");
    fs::write(
        top.join("proj/slopvac.toml"),
        "schema_version = 3\nextends = [\"../shared/base.toml\"]\n",
    )
    .expect("config");
    let root = top.join("proj");
    let mut session = Session::start(&root)?;
    session.open(&root, "a.md", SLOPPY)?;
    assert!(!session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    let base = uri_of(&top, "shared/base.toml");
    fs::write(
        top.join("shared/base.toml"),
        "schema_version = 3\nprofile = [\n",
    )
    .expect("break");
    // The client may name the file with a `..` in it.
    changed(&mut session, &uri_of(&root, "../shared/base.toml"))?;
    let shown = diagnostics_on(&session, &base)?;
    assert_eq!(shown.as_array().map(Vec::len), Some(1), "{shown}");
    // The reload lints the open document again, which reads the file, and `fs::write`
    // truncates before it writes: a fix written during that read can leave it empty for the
    // lint, which shows it as a 2.x config until the reload for the fix. The lint has read the
    // file once the document is published.
    assert_eq!(session.codes(&root, "a.md")?, ["lsp-lint-incomplete"]);
    fs::write(top.join("shared/base.toml"), "schema_version = 3\n").expect("fix");
    changed(&mut session, &base)?;
    assert_eq!(diagnostics_on(&session, &base)?, json!([]));
    session.finish()?;
    Ok(())
}

/// The error from a lint's read of a half written extended file clears after a repair.
/// `fs::write` truncates before it writes, and an empty file is a 2.x config, so the test leaves
/// the file empty and edits the document to have it read.
#[test]
fn the_error_from_a_half_written_extended_file_clears_after_a_repair() -> TestResult {
    let dir = project("schema_version = 3\nextends = [\"base.toml\"]\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::write(root.join("base.toml"), "schema_version = 3\nprofile = [\n").expect("base");
    let mut session = Session::start(&root)?;
    let base = uri_of(&root, "base.toml");
    assert_eq!(
        codes_of(&diagnostics_on(&session, &base)?)?,
        ["config-parse"]
    );
    session.open(&root, "a.md", SLOPPY)?;
    assert_eq!(session.codes(&root, "a.md")?, ["lsp-lint-incomplete"]);
    fs::write(root.join("base.toml"), "").expect("truncate");
    session.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": uri_of(&root, "a.md"), "version": 2}, "contentChanges": [{"text": SLOPPY}]}),
    )?;
    assert_eq!(session.codes(&root, "a.md")?, ["lsp-lint-incomplete"]);
    assert_eq!(
        codes_of(&diagnostics_on(&session, &base)?)?,
        ["config-legacy-version"]
    );
    fs::write(root.join("base.toml"), "schema_version = 3\n").expect("fix");
    changed(&mut session, &base)?;
    assert_eq!(diagnostics_on(&session, &base)?, json!([]));
    assert!(session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    session.finish()?;
    Ok(())
}

#[test]
fn a_change_to_a_file_that_a_nested_config_extends_lints_the_open_document_again() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("shared")).expect("mkdir");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(root.join("shared/nested.toml"), LEXICON_OFF).expect("base");
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\nextends = [\"../shared/nested.toml\"]\n",
    )
    .expect("nested config");
    let mut session = Session::start(&root)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    assert!(
        !session
            .codes(&root, "sub/a.md")?
            .iter()
            .any(|c| c == LEXICON)
    );
    fs::write(root.join("shared/nested.toml"), "schema_version = 3\n").expect("edit");
    changed(&mut session, &uri_of(&root, "shared/nested.toml"))?;
    assert!(
        session
            .codes(&root, "sub/a.md")?
            .iter()
            .any(|c| c == LEXICON)
    );
    session.finish()?;
    Ok(())
}

#[test]
fn a_nested_config_is_checked_as_lint_checks_it() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("bad")).expect("mkdir");
    fs::create_dir_all(root.join("warn")).expect("mkdir");
    fs::write(
        root.join("bad/slopvac.toml"),
        "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
    )
    .expect("config");
    fs::write(
        root.join("warn/slopvac.toml"),
        "schema_version = 3\n\n[rules]\n\"core:orwell.no-such-rule\" = \"off\"\n",
    )
    .expect("config");
    let mut session = Session::start(&root)?;
    session.open(&root, "bad/a.md", SLOPPY)?;
    let published = diagnostics_on(&session, &uri_of(&root, "bad/a.md"))?;
    assert_eq!(published[0]["code"], "lsp-lint-incomplete");
    let message = published[0]["message"].as_str().expect("message");
    assert!(message.contains("no-such-category"), "{message}");
    session.open(&root, "warn/a.md", SLOPPY)?;
    let shown = session.wait_for(|m| m["method"] == "window/showMessage")?;
    let message = shown["params"]["message"].as_str().expect("message");
    assert!(
        message.contains("unknown rule \"core:orwell.no-such-rule\""),
        "{message}"
    );
    session.finish()?;
    Ok(())
}

#[test]
fn a_symlinked_document_gets_the_settings_of_the_file_it_links_to() -> TestResult {
    let dir = project(OVERRIDE_OFF, &[("docs/real.md", SLOPPY)])?;
    let root = dir.path().canonicalize().expect("canonical");
    std::os::unix::fs::symlink(root.join("docs/real.md"), root.join("alias.md")).expect("link");
    let mut session = Session::start(&root)?;
    session.open(&root, "alias.md", SLOPPY)?;
    // `slopvac lint alias.md` resolves the link first, so the `docs/**` block applies.
    let codes = session.codes(&root, "alias.md")?;
    assert!(!codes.iter().any(|c| c == LEXICON), "{codes:?}");
    session.finish()?;
    Ok(())
}

#[test]
fn a_change_to_the_target_of_a_symlinked_extended_file_lints_the_open_document_again() -> TestResult
{
    let dir = project(
        "schema_version = 3\nextends = [\"link.toml\"]\n",
        &[("real/base.toml", LEXICON_OFF)],
    )?;
    let root = dir.path().canonicalize().expect("canonical");
    std::os::unix::fs::symlink(root.join("real/base.toml"), root.join("link.toml")).expect("link");
    let mut session = Session::start(&root)?;
    session.open(&root, "a.md", SLOPPY)?;
    assert!(!session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    fs::write(root.join("real/base.toml"), "schema_version = 3\n").expect("edit");
    // An editor that resolves links reports the file the link points to.
    changed(&mut session, &uri_of(&root, "real/base.toml"))?;
    assert!(session.codes(&root, "a.md")?.iter().any(|c| c == LEXICON));
    session.finish()?;
    Ok(())
}

#[test]
fn a_category_error_in_an_external_extended_file_is_shown_on_that_file_at_the_key() -> TestResult {
    let dir = tempfile::tempdir().expect("tempdir");
    let top = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(top.join("shared")).expect("mkdir");
    fs::create_dir_all(top.join("proj")).expect("mkdir");
    fs::write(top.join("shared/base.toml"), "schema_version = 3\n").expect("base");
    fs::write(
        top.join("proj/slopvac.toml"),
        "schema_version = 3\nextends = [\"../shared/base.toml\"]\n",
    )
    .expect("config");
    let root = top.join("proj");
    let mut session = Session::start(&root)?;
    fs::write(
        top.join("shared/base.toml"),
        "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
    )
    .expect("break");
    let base = uri_of(&top, "shared/base.toml");
    changed(&mut session, &base)?;
    let shown = diagnostics_on(&session, &base)?;
    assert_eq!(shown[0]["code"], "config-unknown-category", "{shown}");
    assert_eq!(
        shown[0]["range"]["start"],
        json!({"line": 3, "character": 0})
    );
    let message = shown[0]["message"].as_str().expect("message");
    assert!(
        !message.contains(top.to_str().expect("utf-8")),
        "an absolute path in {message}"
    );
    session.finish()?;
    Ok(())
}

/// A nested config that breaks leaves only its own documents unchecked: the document under the
/// root config keeps its findings, and a fix restores the nested document's.
#[test]
fn a_nested_config_that_breaks_stops_only_its_documents_and_a_fix_restores_them() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").expect("nested");
    let mut session = Session::start(&root)?;
    session.open(&root, "top.md", SLOPPY)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    assert!(session.codes(&root, "top.md")?.iter().any(|c| c == LEXICON));
    assert!(
        session
            .codes(&root, "sub/a.md")?
            .iter()
            .any(|c| c == LEXICON)
    );
    let nested = uri_of(&root, "sub/slopvac.toml");
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
    )
    .expect("break");
    changed(&mut session, &nested)?;
    let files = ["sub/slopvac.toml", "top.md", "sub/a.md"];
    let broken = after_reload(&session, &root, &files)?;
    assert_eq!(broken["sub/slopvac.toml"], ["config-unknown-category"]);
    assert!(broken["top.md"].iter().any(|c| c == LEXICON), "{broken:?}");
    assert_eq!(broken["sub/a.md"], ["lsp-lint-incomplete"]);
    fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").expect("fix");
    changed(&mut session, &nested)?;
    let fixed = after_reload(&session, &root, &files)?;
    assert!(fixed["sub/slopvac.toml"].is_empty(), "{fixed:?}");
    assert!(fixed["sub/a.md"].iter().any(|c| c == LEXICON), "{fixed:?}");
    assert!(fixed["top.md"].iter().any(|c| c == LEXICON), "{fixed:?}");
    session.finish()?;
    Ok(())
}

/// A nested config that fails to parse when the first document under it is linted shows its
/// error on the config file at once, the same diagnostic that a reload shows for it, and the
/// document reads as not linted (config.md, section 2.2). The diagnostic is zero-width, at the
/// end of the line where the array is left open. Once the file is fixed on disk, an edit of
/// the document, with no change reported, reads the config again: the document is linted, and
/// the server clears the diagnostic on the config, also after a reload showed it.
#[rstest::rstest]
#[case::lint_only(false)]
#[case::after_a_reload(true)]
fn a_nested_config_that_fails_to_parse_shows_on_the_file_when_its_first_document_lints(
    #[case] reload_first: bool,
) -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\nprofile = [\n",
    )
    .expect("nested");
    let mut session = Session::start(&root)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    let config = uri_of(&root, "sub/slopvac.toml");
    let doc = uri_of(&root, "sub/a.md");
    let published = diagnostics_on(&session, &doc)?;
    assert_eq!(codes_of(&published)?, ["lsp-lint-incomplete"]);
    let first = diagnostics_on(&session, &config)?;
    assert_eq!(codes_of(&first)?, ["config-parse"], "{first}");
    assert_eq!(
        first[0]["range"],
        json!({"start": {"line": 1, "character": 11}, "end": {"line": 1, "character": 11}}),
        "{first}"
    );
    if reload_first {
        changed(&mut session, &config)?;
        assert_eq!(diagnostics_on(&session, &config)?, first);
        assert_eq!(
            codes_of(&diagnostics_on(&session, &doc)?)?,
            ["lsp-lint-incomplete"]
        );
    }

    fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").expect("fixed");
    session.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": doc, "version": 2}, "contentChanges": [{"text": SLOPPY}]}),
    )?;
    let relinted = diagnostics_on(&session, &doc)?;
    assert!(
        codes_of(&relinted)?.iter().any(|c| c == LEXICON),
        "{relinted}"
    );
    assert_eq!(diagnostics_on(&session, &config)?, json!([]));
    session.finish()?;
    Ok(())
}

/// A failed read of a folder's config that shows on another file than the failed read before
/// it clears the first file: the nested config, fixed to extend a base that fails to parse,
/// gets an empty list as the base gets the error, and once the base is fixed it gets an empty
/// list too. No change is reported; an edit of the document reads the config again each time.
/// The worker shows what a lint found about the configs after the batch of that lint, so the
/// frames are collected up to the publication of a document opened after it.
#[test]
fn a_failed_read_that_moves_to_another_file_clears_the_first_one() -> TestResult {
    const BROKEN: &str = "schema_version = 3\nprofile = [\n";
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(root.join("sub/slopvac.toml"), BROKEN).expect("nested");
    let mut session = Session::start(&root)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    let nested = uri_of(&root, "sub/slopvac.toml");
    let base = uri_of(&root, "sub/base.toml");
    let doc = uri_of(&root, "sub/a.md");
    assert_eq!(
        codes_of(&diagnostics_on(&session, &doc)?)?,
        ["lsp-lint-incomplete"]
    );
    assert_eq!(
        codes_of(&diagnostics_on(&session, &nested)?)?,
        ["config-parse"]
    );
    // Each edit of the document, and the publications after its lint up to a marker.
    let edit = |session: &mut Session, version: u64, marker: &str| -> TestResult<Vec<Value>> {
        session.notify(
            "textDocument/didChange",
            &json!({"textDocument": {"uri": doc, "version": version}, "contentChanges": [{"text": SLOPPY}]}),
        )?;
        diagnostics_on(session, &doc)?;
        session.open(&root, marker, SLOPPY)?;
        let marker = uri_of(&root, marker);
        session.frames_until(|m| {
            m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == marker
        })
    };
    let codes_on = |frames: &[Value], uri: &str| -> TestResult<Vec<Vec<String>>> {
        frames
            .iter()
            .filter(|m| {
                m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
            })
            .map(|m| codes_of(&m["params"]["diagnostics"]))
            .collect()
    };

    fs::write(root.join("sub/base.toml"), BROKEN).expect("base");
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\nextends = [\"base.toml\"]\n",
    )
    .expect("extends the base");
    let frames = edit(&mut session, 2, "b.md")?;
    assert_eq!(codes_on(&frames, &nested)?, [Vec::<String>::new()]);
    assert_eq!(codes_on(&frames, &base)?, [["config-parse"]]);

    fs::write(root.join("sub/base.toml"), "schema_version = 3\n").expect("fixed");
    let frames = edit(&mut session, 3, "c.md")?;
    assert_eq!(codes_on(&frames, &base)?, [Vec::<String>::new()]);
    assert_eq!(codes_on(&frames, &nested)?, Vec::<Vec<String>>::new());
    session.finish()?;
    Ok(())
}

/// The watch that the first lint under a broken nested config adds covers that file only once
/// the client takes it. A fix made on disk before the client answered sends no event; the
/// answer alone makes the server check the files it watches, so the error on the config
/// clears and the open document is linted again (config.md, section 2.2).
#[test]
fn a_config_fixed_before_the_client_takes_its_watch_clears_on_the_answer() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    let nested = root.join("sub/slopvac.toml");
    fs::write(&nested, "schema_version = 3\nprofile = [\n").expect("nested");
    let mut session = Session::start_watching(&root)?;
    let first = session.wait_for(|m| m["method"] == "client/registerCapability")?;
    session.respond(&first)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    let config = uri_of(&root, "sub/slopvac.toml");
    let doc = uri_of(&root, "sub/a.md");
    let watches_nested = |m: &Value| {
        m["method"] == "client/registerCapability"
            && m["params"]["registrations"][0]["registerOptions"]["watchers"]
                .as_array()
                .is_some_and(|w| {
                    w.iter()
                        .any(|w| w["globPattern"] == nested.display().to_string())
                })
    };
    let frames = session.frames_until(watches_nested)?;
    let codes_on = |frames: &[Value], uri: &str| -> TestResult<Vec<Vec<String>>> {
        frames
            .iter()
            .filter(|m| {
                m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
            })
            .map(|m| codes_of(&m["params"]["diagnostics"]))
            .collect()
    };
    assert_eq!(codes_on(&frames, &doc)?, [["lsp-lint-incomplete"]]);
    assert_eq!(codes_on(&frames, &config)?, [["config-parse"]]);
    let replacement = frames.last().expect("the registration").clone();

    fs::write(&nested, "schema_version = 3\n").expect("fixed");
    session.respond(&replacement)?;
    // The answer is handled before the next document opens, so whatever it shows comes first.
    session.open(&root, "b.md", SLOPPY)?;
    let barrier = uri_of(&root, "b.md");
    let frames = session.frames_until(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == barrier
    })?;
    assert_eq!(codes_on(&frames, &config)?, [Vec::<String>::new()]);
    // The reload lints the open document again, before or after the new one.
    let relinted = match codes_on(&frames, &doc)?.pop() {
        Some(codes) => codes,
        None => codes_of(&diagnostics_on(&session, &doc)?)?,
    };
    assert!(relinted.iter().any(|c| c == LEXICON), "{relinted:?}");
    session.finish()?;
    Ok(())
}

/// The diagnostic codes of the next publication for each of `files`, in whatever order they come.
fn after_reload(
    session: &Session,
    root: &Path,
    files: &[&str],
) -> TestResult<std::collections::HashMap<String, Vec<String>>> {
    let uris: Vec<String> = files.iter().map(|f| uri_of(root, f)).collect();
    let mut seen = std::collections::HashMap::new();
    while seen.len() < files.len() {
        let frame = session.wait_for(|m| {
            m["method"] == "textDocument/publishDiagnostics"
                && uris.iter().any(|u| m["params"]["uri"] == *u)
        })?;
        let uri = frame["params"]["uri"]
            .as_str()
            .ok_or("a publication has no uri")?;
        let at = uris.iter().position(|u| u == uri).ok_or("an unknown uri")?;
        let codes = codes_of(&frame["params"]["diagnostics"])?;
        seen.insert(files[at].to_owned(), codes);
    }
    Ok(seen)
}

#[test]
fn a_second_reload_of_a_still_broken_nested_config_keeps_the_error_and_its_documents_incomplete()
-> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").expect("nested");
    let mut session = Session::start(&root)?;
    session.open(&root, "top.md", SLOPPY)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    session.codes(&root, "top.md")?;
    session.codes(&root, "sub/a.md")?;
    let nested = uri_of(&root, "sub/slopvac.toml");
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
    )
    .expect("break");
    changed(&mut session, &nested)?;
    let files = ["sub/slopvac.toml", "top.md", "sub/a.md"];
    let first = after_reload(&session, &root, &files)?;
    assert_eq!(first["sub/slopvac.toml"], ["config-unknown-category"]);
    assert!(first["top.md"].iter().any(|c| c == LEXICON), "{first:?}");
    assert_eq!(first["sub/a.md"], ["lsp-lint-incomplete"]);
    // The file is still broken: a second notification must not forget that.
    changed(&mut session, &nested)?;
    let again = after_reload(&session, &root, &files)?;
    assert_eq!(again["sub/slopvac.toml"], ["config-unknown-category"]);
    assert!(again["top.md"].iter().any(|c| c == LEXICON), "{again:?}");
    assert_eq!(again["sub/a.md"], ["lsp-lint-incomplete"]);
    session.finish()?;
    Ok(())
}
#[test]
fn an_unknown_style_in_an_extended_file_is_shown_on_its_styles_key() -> TestResult {
    let dir = tempfile::tempdir().expect("tempdir");
    let top = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(top.join("shared")).expect("mkdir");
    fs::create_dir_all(top.join("proj")).expect("mkdir");
    fs::write(top.join("shared/base.toml"), "schema_version = 3\n").expect("base");
    fs::write(
        top.join("proj/slopvac.toml"),
        "schema_version = 3\nextends = [\"../shared/base.toml\"]\n",
    )
    .expect("config");
    let mut session = Session::start(&top.join("proj"))?;
    fs::write(
        top.join("shared/base.toml"),
        "schema_version = 3\nstyles = [\"no-such-style\"]\n",
    )
    .expect("break");
    let base = uri_of(&top, "shared/base.toml");
    changed(&mut session, &base)?;
    let shown = diagnostics_on(&session, &base)?;
    assert_eq!(shown[0]["code"], "unknown-style", "{shown}");
    assert_eq!(
        shown[0]["range"]["start"],
        json!({"line": 1, "character": 0})
    );
    session.finish()?;
    Ok(())
}

#[test]
fn a_broken_config_in_a_folder_with_no_open_document_does_not_fail_the_reload() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize().expect("canonical");
    fs::create_dir_all(root.join("sub")).expect("mkdir");
    fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").expect("nested");
    let mut session = Session::start(&root)?;
    session.open(&root, "top.md", SLOPPY)?;
    session.open(&root, "sub/a.md", SLOPPY)?;
    session.codes(&root, "top.md")?;
    session.codes(&root, "sub/a.md")?;
    session.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": uri_of(&root, "sub/a.md")}}),
    )?;
    // The close is done once the server clears the document's diagnostics.
    assert_eq!(session.codes(&root, "sub/a.md")?, Vec::<String>::new());
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\n\n[categories]\nno-such-category = \"off\"\n",
    )
    .expect("break");
    changed(&mut session, &uri_of(&root, "slopvac.toml"))?;
    // Nothing is open under `sub`, so its config is not part of this reload.
    assert!(session.codes(&root, "top.md")?.iter().any(|c| c == LEXICON));
    session.finish()?;
    Ok(())
}

/// An inline directive that `slopvac validate` reports is a diagnostic of the open buffer too.
/// `<!-- slopvac: ` is 14 bytes, so the key starts at byte 14.
#[test]
fn a_bad_inline_directive_is_a_diagnostic_of_the_buffer() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start(&root)?;
    session.open(
        &root,
        "a.md",
        "<!-- slopvac: network.offline=true -->\n# T\n",
    )?;
    let codes = session.codes(&root, "a.md")?;
    assert!(codes.iter().any(|c| c == "config-unknown-key"), "{codes:?}");
    session.finish()?;
    Ok(())
}

/// A front matter category that no plugin defines is refused in the editor as lint refuses it.
#[test]
fn an_unknown_front_matter_category_is_a_diagnostic_of_the_buffer() -> TestResult {
    let dir = project(
        "schema_version = 3\n\n[frontmatter]\nallow = [\"categories\"]\n",
        &[],
    )?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start(&root)?;
    session.open(
        &root,
        "a.md",
        "---\nslopvac:\n  v: 3\n  categories:\n    no-such-category:\n      severity: error\n---\n# T\n",
    )?;
    let diagnostics = diagnostics_on(&session, &uri_of(&root, "a.md"))?.to_string();
    session.finish()?;
    assert!(
        diagnostics.contains("unknown category \\\"no-such-category\\\""),
        "{diagnostics}"
    );
    Ok(())
}

/// What a fake docutils driver prints for one RST document: a title and a paragraph, as the
/// real driver reports them, with 1-based lines.
fn rst_driver_output(title: &str, paragraph: &str) -> String {
    json!({
        "docutils": "0.21.2",
        "nodes": [
            {"tag": "title", "start": 1, "end": 1, "level": 1, "containers": [],
             "pieces": [{"k": "t", "t": title}]},
            {"tag": "paragraph", "start": 4, "end": 4, "containers": [],
             "pieces": [{"k": "t", "t": paragraph}]},
        ],
    })
    .to_string()
}

/// The genre of an RST buffer follows its content, as the genre of a Markdown buffer does. The
/// interpreter is the first `python3` on `PATH`, outside the project, so the server finds it
/// only when it knows the project roots.
///
/// The fake driver answers by the text it reads. `Release notes` is a heading signal of
/// `change-comms` (weight 3, its minimum), which turns the history rule off. `Overview` is no
/// signal, so the buffer stays `consumer`, where the rule is a warning. The two buffers have
/// no path signal.
#[cfg(unix)]
#[test]
fn an_rst_buffer_gets_the_genre_its_content_signals() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    const SENTENCE: &str = "The retry loop landed in commit 3f9a2c1 after the outage.";
    let tools = tempfile::tempdir()?;
    let notes = tools.path().join("notes.json");
    let overview = tools.path().join("overview.json");
    fs::write(&notes, rst_driver_output("Release notes", SENTENCE))?;
    fs::write(&overview, rst_driver_output("Overview", SENTENCE))?;
    let driver = tools.path().join("python3");
    fs::write(
        &driver,
        format!(
            "#!/bin/sh\ninput=$(cat)\ncase \"$input\" in\n*'Release notes'*) cat '{}' ;;\n*) cat '{}' ;;\nesac\n",
            notes.display(),
            overview.display()
        ),
    )?;
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o755))?;
    let path = format!("{}:/usr/bin:/bin", tools.path().canonicalize()?.display());
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start_with(&root, &[("PATH", &path)])?;
    session.open(
        &root,
        "notes.rst",
        &format!("Release notes\n=============\n\n{SENTENCE}\n"),
    )?;
    session.open(
        &root,
        "overview.rst",
        &format!("Overview\n========\n\n{SENTENCE}\n"),
    )?;
    let signalled = session.codes(&root, "notes.rst")?;
    let plain = session.codes(&root, "overview.rst")?;
    session.finish()?;
    // The plain buffer reports the rule, which shows the adapter ran; the other does not.
    assert!(plain.iter().any(|c| c == HISTORY_RULE), "{plain:?}");
    assert!(
        !signalled.iter().any(|c| c == HISTORY_RULE),
        "{signalled:?}"
    );
    Ok(())
}

/// A buffer from a repository outside the directory the server runs in is untrusted code, as
/// a file of that repository is for `slopvac lint`: a `python3` the repository ships on `PATH`
/// never runs, and the buffer reports `rst-converter-missing`. The fake `python3` leaves a
/// marker file if it runs.
#[cfg(unix)]
#[test]
fn an_rst_buffer_never_runs_a_python_from_its_own_repository() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let repo = tempfile::tempdir()?;
    let repo_root = repo.path().canonicalize()?;
    fs::create_dir(repo_root.join(".git"))?;
    let bin = repo_root.join("bin");
    fs::create_dir(&bin)?;
    let marker = repo_root.join("executed");
    // The search path is only the repository's `bin`, so no other interpreter is found, and
    // the script names `touch` by its full path.
    let script = format!("#!/bin/sh\n/usr/bin/touch '{}'\nexit 0\n", marker.display());
    for name in ["python3", "python"] {
        let tool = bin.join(name);
        fs::write(&tool, &script)?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755))?;
    }
    let text = "Title\n=====\n\nText.\n";
    fs::create_dir(repo_root.join("docs"))?;
    fs::write(repo_root.join("docs/a.rst"), text)?;
    let path = bin.display().to_string();
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start_with(&root, &[("PATH", &path)])?;
    session.open(&repo_root, "docs/a.rst", text)?;
    let codes = session.codes(&repo_root, "docs/a.rst")?;
    session.finish()?;
    assert!(!marker.exists(), "the repository's python3 was run");
    assert!(
        codes.iter().any(|c| c == "rst-converter-missing"),
        "{codes:?}"
    );
    Ok(())
}

/// A buffer opened through a symlink has two repositories: the link's and the target's. Both
/// are untrusted when they sit outside the server's directory, so a `python3` that the link's
/// repository ships on `PATH` never runs, even though the config lookup follows the link to
/// the target. The fake `python3` leaves a marker file if it runs.
///
/// The link is the file itself, or a directory of the link repository that points at the
/// target repository's root, so the nearest `.git` above the opened path is the target's.
#[cfg(unix)]
#[rstest::rstest]
#[case::file_link("docs/a.rst")]
#[case::directory_link_to_the_target_repository("sub/docs/a.rst")]
fn an_rst_buffer_through_a_symlink_never_runs_a_python_from_the_link_repository(
    #[case] opened: &str,
) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let link_repo = tempfile::tempdir()?;
    let link_root = link_repo.path().canonicalize()?;
    fs::create_dir(link_root.join(".git"))?;
    let bin = link_root.join("bin");
    fs::create_dir(&bin)?;
    let marker = link_root.join("executed");
    // The search path is only the link repository's `bin`, so no other interpreter is found,
    // and the script names `touch` by its full path.
    let script = format!("#!/bin/sh\n/usr/bin/touch '{}'\nexit 0\n", marker.display());
    for name in ["python3", "python"] {
        let tool = bin.join(name);
        fs::write(&tool, &script)?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755))?;
    }
    let target_repo = tempfile::tempdir()?;
    let target_root = target_repo.path().canonicalize()?;
    fs::create_dir(target_root.join(".git"))?;
    let text = "Title\n=====\n\nText.\n";
    fs::create_dir(target_root.join("docs"))?;
    fs::write(target_root.join("docs/a.rst"), text)?;
    if opened == "docs/a.rst" {
        fs::create_dir(link_root.join("docs"))?;
        std::os::unix::fs::symlink(target_root.join("docs/a.rst"), link_root.join(opened))?;
    } else {
        std::os::unix::fs::symlink(&target_root, link_root.join("sub"))?;
    }
    let path = bin.display().to_string();
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start_with(&root, &[("PATH", &path)])?;
    session.open(&link_root, opened, text)?;
    let codes = session.codes(&link_root, opened)?;
    session.finish()?;
    assert!(!marker.exists(), "the link repository's python3 was run");
    assert!(
        codes.iter().any(|c| c == "rst-converter-missing"),
        "{codes:?}"
    );
    Ok(())
}

/// A directive diagnostic carries the code and a fixed text, never the value of the document
/// (policies, logging and redaction). `zz-ZZ` is no locale, so the check refuses it.
#[test]
fn a_directive_diagnostic_does_not_quote_the_value_it_refused() -> TestResult {
    const VALUE: &str = "zz-ZZ-secretvalue";
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    let mut session = Session::start(&root)?;
    session.open(
        &root,
        "a.md",
        &format!("<!-- slopvac: locale={VALUE} -->\n# T\n"),
    )?;
    let uri = uri_of(&root, "a.md");
    let published = session.wait_for(|m| {
        m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri
    })?;
    session.finish()?;
    let diagnostics = published["params"]["diagnostics"].to_string();
    assert!(
        diagnostics.contains("config-invalid-value"),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains(VALUE), "{diagnostics}");
    Ok(())
}

/// A buffer that names an unregistered genre is refused with the location of its `genre` key,
/// shown relative to the project root and never as the absolute path the client sent
/// (policies, logging and redaction). The key follows the 14 characters of `<!-- slopvac: `,
/// at column 15.
#[test]
fn an_unregistered_genre_refusal_names_the_buffer_relative_to_the_root() -> TestResult {
    let dir = project("schema_version = 3\n", &[])?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("docs"))?;
    let mut session = Session::start(&root)?;
    session.open(
        &root,
        "docs/a.md",
        "<!-- slopvac: genre=zzsecretgenre -->\n# T\n",
    )?;
    let diagnostics = diagnostics_on(&session, &uri_of(&root, "docs/a.md"))?.to_string();
    session.finish()?;
    assert!(diagnostics.contains("docs/a.md:1:15"), "{diagnostics}");
    let absolute = root.display().to_string();
    assert!(!diagnostics.contains(&absolute), "{diagnostics}");
    assert!(!diagnostics.contains("zzsecretgenre"), "{diagnostics}");
    Ok(())
}
