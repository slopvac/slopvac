//! Contract tests for the reporter hook (`reporter/render`) of hook wiring slice S3: the
//! `--format plugin:<plugin>:<hook>` selector, the escaped standard output, the raw `--out`
//! file and failure handling.
//!
//! The source is section 3 (Reporter) and "Trust and routing (shared)" of the hook wiring
//! design, revision 3, signed 2026-12-22, with its proposed contract text for config.md section
//! 1.3.4 and plugin-protocol.md section 5.2. Each test quotes the sentence it checks.
//!
//! Each test builds a project with the reporter plugin `fixtures/hooks/s3/reporter.py`, locked
//! by its tree hash, and runs the built binary. The plugin logs each start and the params of each
//! `reporter/render` request, so a test asserts on what the plugin received and on the bytes the
//! binary wrote. The tests marked `PR-justified` run on pull requests; the rest run in the
//! `ci` profile (nightly, merge queue and release candidates), because each costs a second
//! (`.config/nextest.toml`). A run asserts only the exit code, an empty standard output, whether
//! the `--out` file exists and its bytes, and the plugin's request log. The error codes are
//! asserted in process, at the preflight (`rule_catalog/formats.rs`) and the adapter
//! (`slopvac-plugins` `hooks.rs`). Nothing in the binary is replaced.
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const REPORTER: &str = include_str!("../fixtures/hooks/s3/reporter.py");

/// The manifest hooks: two reporters, `html` and `other`, and a tagger `sentinel`.
const HOOKS: &str = "[{ kind = \"reporter\", id = \"html\" }, \
     { kind = \"reporter\", id = \"other\" }, \
     { kind = \"tagger\", id = \"sentinel\", tags = [\"acme-sentinel\"] }]";

/// The selector of the listed reporter.
const HTML: &str = "plugin:acme:html";

/// A document with no finding.
const CLEAN: &str = "# Notes\n\nThe cat sat on the mat.\n";

/// A document with findings.
const SLOPPY: &str = "# Notes\n\nWe leverage synergy to unlock seamless value.\n";

/// Text that holds every character the standard output escapes: ESC, BEL, CR, DEL and a C1
/// control, a backslash, a `::` at the start of a line (also after spaces), and `##[`, beside a
/// tab, newlines and a `::` inside a line that stay.
const HOSTILE: &str = "a\u{1b}[31mred\u{7}\tz\r\n::warning::x\n  ::error::y\nkeep a::b \
     C:\\dir\\file \u{7f}\u{9b}\nlog ##[group]g\n";

/// A Python 3 that runs with an empty environment, as a plugin child does.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("python3"))
        .find(|cand| {
            std::process::Command::new(cand)
                .env_clear()
                .args(["-c", "import json"])
                .status_fenced()
                .is_ok_and(|s| s.success())
        })
        .expect("a python3 on PATH that runs with an empty environment")
}

/// A project with `clean.md`, `sloppy.md`, the plugin `acme` locked by its tree hash, and
/// per-user directories of its own.
struct World {
    dir: tempfile::TempDir,
}

impl World {
    /// A world whose config lists the plugin, with `extra` after the plugin entry. The plugin is
    /// synced, and trusted when `trusted` holds.
    fn new(extra: &str, trusted: bool) -> Self {
        Self::build(extra, trusted, false)
    }

    /// [`Self::new`], with a plugin that declares `network = network`.
    #[expect(
        clippy::expect_used,
        clippy::unwrap_used,
        reason = "test code: a panic is a failed test"
    )]
    fn build(extra: &str, trusted: bool, network: bool) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let world = Self {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        let project = world.project();
        let plugin = project.join("plugins/acme");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        fs::create_dir_all(world.logs()).unwrap();
        fs::write(project.join("clean.md"), CLEAN).unwrap();
        fs::write(project.join("sloppy.md"), SLOPPY).unwrap();
        world.write_config(extra);
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/reporter\"\n\
                 args = ['{}']\nnetwork = {network}\nhooks = {HOOKS}\n\
                 features = {{ required = [], optional = [] }}\n",
                world.logs().display()
            ),
        )
        .unwrap();
        let script = plugin.join("bin/reporter");
        fs::write(&script, format!("#!{}\n{REPORTER}", python().display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(plugin.join(".slopvac-exec"), "bin/reporter\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        fs::write(
            project.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .unwrap();
        world
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        if trusted {
            world
                .slopvac()
                .args(["--offline", "plugins", "trust", "acme"])
                .assert()
                .success();
        }
        world
    }

    /// A trusted world with `extra` config.
    fn trusted(extra: &str) -> Self {
        Self::new(extra, true)
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn logs(&self) -> PathBuf {
        self.dir.path().join("logs")
    }

    /// Replace the config with one that lists the plugin, then `extra`.
    #[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    fn write_config(&self, extra: &str) {
        fs::write(
            self.project().join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n\n\
                 {extra}"
            ),
        )
        .unwrap();
    }

    /// How the plugin answers the next run.
    #[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    fn script(&self, script: &Value) {
        fs::write(self.logs().join("script.json"), script.to_string()).unwrap();
    }

    /// The installed binary, run in the project with per-user directories of the world's own
    /// and terminal-mode stderr.
    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
            "GITHUB_ACTIONS",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd
    }

    /// `slopvac lint <args>`.
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn lint(&self, args: &[&str]) -> Output {
        self.slopvac().arg("lint").args(args).output().expect("run")
    }

    /// `slopvac lint --format <format> <files>`.
    fn lint_as(&self, format: &str, files: &[&str]) -> Output {
        let mut args = vec!["--format", format];
        args.extend_from_slice(files);
        self.lint(&args)
    }

    /// How many times the plugin process started.
    fn spawns(&self) -> usize {
        fs::read_to_string(self.logs().join("spawns")).map_or(0, |s| s.lines().count())
    }

    /// The params of every `reporter/render` request the plugin received.
    #[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    fn renders(&self) -> Vec<Value> {
        fs::read_to_string(self.logs().join("renders"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The one `reporter/render` request of the run.
    fn render(&self) -> Value {
        let mut all = self.renders();
        assert_eq!(all.len(), 1, "{all:#?}");
        all.remove(0)
    }
}

/// The config that lists `acme:html` as a reporter, then `extra`.
fn listed(extra: &str) -> String {
    format!("[hooks]\nreporters = [\"acme:html\"]\n{extra}")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The run exited 2 and wrote nothing to standard output.
fn assert_stopped(out: &Output, case: &str) {
    assert_eq!(out.status.code(), Some(2), "{case}: {}", stderr(out));
    assert!(
        out.stdout.is_empty(),
        "{case}: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Standard output as JSON.
#[expect(clippy::panic, reason = "test code: a panic is a failed test")]
fn stdout_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {:?}\n{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(out)
        )
    })
}

/// Render `output` through the listed reporter and return standard output.
fn rendered_stdout(output: &str) -> Vec<u8> {
    let world = World::trusted(&listed(""));
    world.script(&json!({ "output": output }));
    let out = world.lint_as(HTML, &["clean.md"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    out.stdout
}

// ---------------------------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------------------------

/// "`[hooks] reporters = ["acme:html"]`, then `lint --format plugin:acme:html`." and "the
/// route table resolves the hook": the listed reporter renders the run, its `output` is what the
/// run prints, the request names the hook, and the plugin starts once ("Each routed plugin starts
/// once per run at most."). Also "`[hooks.options."acme:html"]` becomes `RenderParams.options`.":
/// the options table reaches the plugin through the real wire.
///
/// PR-justified: the reporter selection and its options reach a real plugin process, which no
/// in-process test starts; a change to the route table, the adapter or the host must break it
/// before merge.
#[test]
fn a_listed_reporter_selected_by_format_renders_the_run_with_its_options() {
    let world = World::trusted(&listed(
        "\n[hooks.options.\"acme:html\"]\ntitle = \"Weekly\"\ndepth = 3\n\
         tags = [\"a\", \"b\"]\nempty = {}\n\n[hooks.options.\"acme:html\".theme]\ndark = true\n",
    ));

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stdout_json(&out),
        json!({"sentinel": "acme-render", "passed": true})
    );
    let render = world.render();
    assert_eq!(render["reporter"], "html");
    assert_eq!(
        render["options"],
        json!({"title": "Weekly", "depth": 3, "tags": ["a", "b"], "empty": {}, "theme": {"dark": true}})
    );
    assert_eq!(world.spawns(), 1);
}

/// "The parser accepts those and the `plugin:` form": a built-in name still parses beside a
/// reporters list and starts no plugin. One name stands for the 12, since the parser's list of
/// names is unchanged (`output.rs` tests it).
#[test]
fn heavy_a_built_in_format_name_still_parses_and_starts_no_plugin() {
    let world = World::trusted(&listed(""));

    let out = world.lint_as("text", &["clean.md"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.renders(), Vec::<Value>::new());
}

/// "The parser accepts those and the `plugin:` form": a value that is neither a built-in name
/// nor `plugin:<plugin>:<hook>` with two non-empty parts is a usage error, and starts nothing.
#[test]
fn heavy_a_malformed_plugin_format_is_refused_by_the_parser() {
    let world = World::trusted(&listed(""));

    for value in [
        "plugin:",
        "plugin:acme",
        "plugin:acme:",
        "plugin::html",
        "plugin:acme:html:extra",
        "acme:html",
    ] {
        let out = world.lint_as(value, &["clean.md"]);

        assert_stopped(&out, value);
    }
    assert_eq!(world.spawns(), 0);
}

/// "`--format` always names the reporter, and `[hooks]` sets no default.": with a reporter
/// listed, a run without `--format` and a `--format json` run start no plugin, and the JSON run
/// prints the lint report.
#[test]
fn nightly_a_listed_reporter_is_not_a_default_format() {
    let world = World::trusted(&listed(""));

    let plain = world.lint(&["clean.md"]);
    let as_json = world.lint_as("json", &["clean.md"]);

    assert_eq!(plain.status.code(), Some(0), "{}", stderr(&plain));
    assert_eq!(as_json.status.code(), Some(0), "{}", stderr(&as_json));
    assert_eq!(stdout_json(&as_json)["schema_version"], 3);
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.renders(), Vec::<Value>::new());
}

/// "`[hooks.options."acme:html"]` becomes `RenderParams.options`.", absence case: without a
/// table the request carries no option, as an absent or empty `options`.
#[test]
fn heavy_without_an_options_table_the_request_carries_no_option() {
    let world = World::trusted(&listed(""));

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let options = &world.render()["options"];
    assert!(
        options.is_null() || *options == json!({}),
        "options: {options}"
    );
}

/// "A command-line selector can pick only a listed hook. ... An unlisted pick is
/// `hook-not-allowed` with exit 2, before any spawn.": no `[hooks]` table, and a hook listed
/// under another kind. The in-process tests of `rule_catalog/formats.rs` and `plugin_host.rs`
/// cover the other unlisted forms and the code.
///
/// PR-justified: the allowlist is the command-line trust boundary of the reporter, and only the
/// built binary proves that an unlisted pick starts nothing and prints nothing.
#[test]
fn an_unlisted_reporter_pick_stops_before_any_spawn() {
    let world = World::trusted("");

    for (case, extra, format) in [
        ("no_hooks_table", "", HTML),
        (
            "listed_as_tagger",
            "[hooks]\ntaggers = [\"acme:sentinel\"]\n",
            "plugin:acme:sentinel",
        ),
    ] {
        world.write_config(extra);

        let out = world.lint_as(format, &["clean.md"]);

        assert_stopped(&out, case);
    }
    assert_eq!(world.spawns(), 0);
}

/// Reporter option A (config.md, section 1.3.5): without `--config`, a plugin reporter runs
/// only when the run takes one config. `clean.md` takes the root config, which lists the
/// reporter, and `b/y.md` takes `b/slopvac.toml`, so the run stops before any input is linted and
/// starts no plugin. With `--config slopvac.toml` the root config decides alone and the reporter
/// renders both inputs.
///
/// PR-justified: only the built binary shows that the refusal starts no plugin and prints no
/// report; the code is asserted in process (`engine/reporter.rs`).
#[test]
fn nightly_a_reporter_over_two_configs_starts_nothing_without_config() {
    let world = World::trusted(&listed(""));
    fs::create_dir_all(world.project().join("b")).unwrap();
    fs::write(
        world.project().join("b/slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();
    fs::write(world.project().join("b/y.md"), CLEAN).unwrap();

    let out = world.lint_as(HTML, &["clean.md", "b/y.md"]);

    assert_stopped(&out, "two configs");
    assert_eq!(world.spawns(), 0);

    world.script(&json!({ "output": "ok" }));
    let out = world.lint(&[
        "--config",
        "slopvac.toml",
        "--format",
        HTML,
        "clean.md",
        "b/y.md",
    ]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        world.render()["report"]["documents"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
}

/// "`[hooks.options."<p>:<h>"]` enables nothing. A table for a hook that `reporters` or
/// `recipes` does not list is `config-hook-options-invalid`.": an options table for `acme:html`
/// while only `acme:other` is listed.
#[test]
fn heavy_an_options_table_for_an_unlisted_reporter_is_refused() {
    let world = World::trusted(
        "[hooks]\nreporters = [\"acme:other\"]\n\n[hooks.options.\"acme:html\"]\ntitle = \"x\"\n",
    );

    let out = world.lint_as("plugin:acme:other", &["clean.md"]);

    assert_stopped(&out, "options_for_unlisted");
    assert_eq!(world.spawns(), 0);
}

/// "Only `Trusted` and `TrustedByEnv` pass. `Untrusted` is `plugin-untrusted`" and "A failed
/// check stops the command with its code and exit 2 before any document is linted.": a listed
/// reporter of a plugin that is not trusted. The code is asserted in process, at the preflight
/// (`rule_catalog/formats.rs`).
///
/// PR-justified: the trust gate is the security boundary of every routed plugin, and only the built binary with a real trust store proves nothing spawns.
#[test]
fn a_listed_reporter_of_an_untrusted_plugin_stops_before_any_spawn() {
    let world = World::new(&listed(""), false);

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_stopped(&out, "untrusted");
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.renders(), Vec::<Value>::new());
}

/// "the manifest declares each routed hook with the kind the route needs" and "The codes are
/// ... `config-hook-unclaimed`": a reporters entry that names a tagger hook, or a hook the
/// manifest does not declare.
#[test]
fn nightly_a_reporter_route_the_manifest_does_not_claim_stops_before_any_spawn() {
    let world = World::trusted("");

    for (case, hook) in [("tagger_kind", "sentinel"), ("undeclared", "nope")] {
        world.write_config(&format!("[hooks]\nreporters = [\"acme:{hook}\"]\n"));

        let out = world.lint_as(&format!("plugin:acme:{hook}"), &["clean.md"]);

        assert_stopped(&out, case);
    }
    assert_eq!(world.spawns(), 0);
}

/// "A routed hook that the reply omits fails each route to it with `plugin-hook-missing`. That
/// fails the affected documents, or the whole command for a reporter or recipe.": the
/// `initialize` reply offers only `acme:other`.
#[test]
fn nightly_a_reporter_the_initialize_reply_omits_fails_the_whole_command() {
    let world = World::trusted(&listed(""));
    world.script(&json!({"offer_hooks": [{"kind": "reporter", "id": "other"}]}));

    let out = world.lint_as(HTML, &["clean.md", "sloppy.md"]);

    assert_stopped(&out, "omitted");
    assert_eq!(world.renders(), Vec::<Value>::new());
}

// ---------------------------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------------------------

/// "**Input.** The same schema-3 report that `--format json` writes."
#[test]
fn nightly_the_reporter_receives_the_report_that_format_json_writes() {
    let world = World::trusted(&listed(""));

    let json_run = world.lint_as("json", &["clean.md", "sloppy.md"]);
    let plugin_run = world.lint_as(HTML, &["clean.md", "sloppy.md"]);

    assert_eq!(plugin_run.status.code(), json_run.status.code());
    assert_eq!(world.render()["report"], stdout_json(&json_run));
}

// ---------------------------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------------------------

/// "To standard output, a terminal or a pipe, the host passes `output` through
/// `slopvac_sanitize::terminal`" and "Standard output is therefore not byte-identical to
/// `output`.": a pipe gets exactly these escaped bytes. The expected text is written out, not
/// computed by the sanitizer: ESC, BEL, CR, DEL and a C1 control become `\u{..}` and the tab and
/// newlines stay; each backslash is doubled; a `::` that starts a line (also after spaces) and
/// each `##[` are escaped, and a `::` inside a line stays.
///
/// PR-justified: the escape of plugin text on standard output guards terminal injection through the binary's real stdout, so a PR that touches delivery must catch it.
#[test]
fn standard_output_is_the_escaped_output() {
    let stdout = rendered_stdout(HOSTILE);

    assert_eq!(
        String::from_utf8(stdout).unwrap(),
        "a\\u{1b}[31mred\\u{7}\tz\\u{d}\n\\u{3a}:warning::x\n  \\u{3a}:error::y\n\
         keep a::b C:\\\\dir\\\\file \\u{7f}\\u{9b}\nlog \\u{23}#[group]g\n"
    );
}

/// "`--out <file>` is the only raw path. The host writes `output` byte for byte.": the file
/// holds the exact bytes of `output`, and standard output holds the `report: <path>` line and no
/// raw control byte.
///
/// PR-justified: the raw `--out` path is the one place plugin bytes skip the escape, so the file bytes must be proven through the binary.
#[test]
fn out_writes_the_output_byte_for_byte() {
    let world = World::trusted(&listed(""));
    world.script(&json!({ "output": HOSTILE }));
    let target = world.project().join("report.out");

    let out = world.lint(&[
        "--format",
        HTML,
        "--out",
        target.to_str().unwrap(),
        "clean.md",
    ]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(fs::read(&target).unwrap(), HOSTILE.as_bytes());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("report: "), "{stdout:?}");
    assert!(!stdout.contains('\u{1b}'), "{stdout:?}");
    assert_eq!(world.spawns(), 1);
}

/// A document whose one finding has a safe fix, and the document after it.
const FIXABLE: &str = "# Title\n\nWe leverage the parser.\n";
const FIXED: &str = "# Title\n\nWe use the parser.\n";

/// "`--open` with a plugin format is a usage error": the run exits 2 before it lints, so it
/// starts no plugin, writes no `--out` file and, with `--fix`, leaves the input as it was. The
/// same run without `--open` fixes the input, so the refusal is the flag's.
///
/// PR-justified: a refused command must not change the user's files, and only the built binary
/// proves that no fix is written before the refusal.
#[test]
fn open_with_a_plugin_format_is_refused_before_any_fix_is_written() {
    let world = World::trusted(&listed(
        "\n[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n",
    ));
    let input = world.project().join("fix.md");
    fs::write(&input, FIXABLE).unwrap();
    let target = world.project().join("report.html");

    let refused = world.lint(&[
        "--open",
        "--fix",
        "--format",
        HTML,
        "--out",
        target.to_str().unwrap(),
        "fix.md",
    ]);

    assert_stopped(&refused, "open");
    assert_eq!(fs::read(&input).unwrap(), FIXABLE.as_bytes());
    assert!(!target.exists());
    assert_eq!(world.spawns(), 0);
    let control = world.lint(&["--fix", "--format", HTML, "fix.md"]);
    assert_eq!(
        fs::read(&input).unwrap(),
        FIXED.as_bytes(),
        "{}",
        stderr(&control)
    );
    assert_eq!(world.spawns(), 1);
}

/// "`media_type` ... changes nothing.": two media types give the same standard output and the
/// same `--out` bytes.
#[test]
fn nightly_media_type_changes_neither_stdout_nor_the_out_file() {
    let world = World::trusted(&listed(""));
    let run = |media_type: &str, name: &str| {
        world.script(&json!({"output": "<p>hi</p>\n", "media_type": media_type}));
        let target = world.project().join(name);
        let piped = world.lint_as(HTML, &["clean.md"]);
        let saved = world.lint(&[
            "--format",
            HTML,
            "--out",
            target.to_str().unwrap(),
            "clean.md",
        ]);
        assert_eq!(piped.status.code(), Some(0), "{}", stderr(&piped));
        assert_eq!(saved.status.code(), Some(0), "{}", stderr(&saved));
        (piped.stdout, fs::read(target).unwrap())
    };

    let html = run("text/html", "a.out");
    let other = run("application/x-acme-unknown", "b.out");

    assert_eq!(html, other);
    assert_eq!(html.1, b"<p>hi</p>\n");
}

// ---------------------------------------------------------------------------------------------
// Failure
// ---------------------------------------------------------------------------------------------

/// "A timeout, an invalid result or a dead process exits 2 with the plugin code. Standard
/// output stays empty, and no `--out` file is created or changed." and "A reporter on a dead
/// process writes nothing.": the plugin dies while it renders. The run exits 2, standard output
/// is empty, a new `--out` path is not created and an existing file keeps its bytes. The plugin
/// codes are asserted in process (`slopvac-plugins` `hooks.rs`, `output.rs`); the timeout is the
/// feature-gated test below.
///
/// PR-justified: a dead plugin process is a real process failure that an in-process fake cannot
/// produce, and no half-written report may replace a user's file.
#[test]
fn heavy_a_failed_render_exits_2_and_creates_and_changes_no_out_file() {
    let world = World::trusted(&listed(""));
    world.script(&json!({ "render": "exit" }));
    let existing = world.project().join("old.out");
    fs::write(&existing, b"previous report\n").unwrap();
    let fresh = world.project().join("fresh.out");

    let new_file = world.lint(&[
        "--format",
        HTML,
        "--out",
        fresh.to_str().unwrap(),
        "clean.md",
    ]);
    let old_file = world.lint(&[
        "--format",
        HTML,
        "--out",
        existing.to_str().unwrap(),
        "clean.md",
    ]);

    assert_stopped(&new_file, "new_file");
    assert_stopped(&old_file, "old_file");
    assert_eq!(world.renders().len(), 2, "each run sent its request");
    assert!(!fresh.exists());
    assert_eq!(fs::read(&existing).unwrap(), b"previous report\n");
}

/// "A timeout, an invalid result or a dead process exits 2 ... no `--out` file is created or
/// changed.": a live plugin answers with an `output` that is not a string. The dispatch refuses
/// it, so an existing `--out` file keeps its bytes and standard output stays empty. The
/// malformed shapes and the code are asserted in `slopvac-plugins` `hooks.rs`; only a real
/// reply proves that the dispatch does not accept one.
///
/// PR-justified: the reply crosses the real wire, and a lenient dispatch would overwrite the
/// user's file with text the reporter never produced.
#[test]
fn heavy_a_malformed_live_reply_exits_2_and_keeps_the_out_file() {
    let world = World::trusted(&listed(""));
    world.script(&json!({ "render": "invalid" }));
    let existing = world.project().join("old.out");
    fs::write(&existing, b"previous report\n").unwrap();

    let out = world.lint(&[
        "--format",
        HTML,
        "--out",
        existing.to_str().unwrap(),
        "clean.md",
    ]);

    assert_stopped(&out, "invalid");
    assert_eq!(world.renders().len(), 1, "the plugin answered the request");
    assert_eq!(fs::read(&existing).unwrap(), b"previous report\n");
}

/// The failed run fixed its input before it rendered: the input keeps the fix and only the
/// report is withheld. The refusal's wording lives in the message registry and is not pinned.
///
/// PR-justified: only the built binary shows that `--fix` writes before the render fails.
#[test]
fn heavy_a_failed_render_after_fix_leaves_the_input_fixed_and_says_only_the_report_is_missing() {
    let world = World::trusted(&listed(
        "\n[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n",
    ));
    world.script(&json!({ "render": "exit" }));
    let input = world.project().join("fix.md");
    fs::write(&input, FIXABLE).unwrap();

    let out = world.lint(&["--fix", "--format", HTML, "fix.md"]);

    assert_stopped(&out, "fix then fail");
    assert_eq!(fs::read(&input).unwrap(), FIXED.as_bytes());
}

/// "The lint verdict otherwise keeps 0, 1 or 2.": a clean run exits 0, a run with findings
/// exits 1, and an incomplete run (a named file that does not exist) exits 2, each rendered by
/// the plugin with the run's `summary.passed`.
#[test]
fn nightly_a_rendered_run_keeps_the_lint_verdict() {
    let world = World::trusted(&listed(""));

    for (case, files, code, passed) in [
        ("clean", &["clean.md"][..], 0, true),
        ("findings", &["sloppy.md"][..], 1, false),
        ("incomplete", &["clean.md", "missing.md"][..], 2, false),
    ] {
        let out = world.lint_as(HTML, files);

        assert_eq!(out.status.code(), Some(code), "{case}: {}", stderr(&out));
        assert_eq!(
            stdout_json(&out),
            json!({"sentinel": "acme-render", "passed": passed}),
            "{case}"
        );
    }
    assert_eq!(world.renders().len(), 3);
}

/// "A timeout ... exits 2 with the plugin code. Standard output stays empty, and no `--out` file
/// is created or changed.": the plugin never answers the render. This needs the test-only feature
/// `test-hook-timeout`, which sets the 30 s hook timer to a compile-time 300 ms:
/// `cargo nextest run -p slopvac --features test-hook-timeout --test hooks_s3_reporter`. The
/// merge queue, the nightly run and the release candidates enable it for this test and the
/// S2 one; a default build compiles it out. The case is a pipe, a new `--out` path and an
/// existing `--out` file.
#[cfg(feature = "test-hook-timeout")]
#[test]
fn a_timed_out_render_exits_2_and_writes_nothing() {
    let world = World::trusted(&listed(""));
    world.script(&json!({ "render": "hang" }));
    let fresh = world.project().join("late.out");
    let existing = world.project().join("old.out");
    fs::write(&existing, b"previous report\n").unwrap();
    let saved_to = |path: &std::path::Path| {
        world.lint(&[
            "--format",
            HTML,
            "--out",
            path.to_str().unwrap(),
            "clean.md",
        ])
    };

    let piped = world.lint_as(HTML, &["clean.md"]);
    let new_file = saved_to(&fresh);
    let old_file = saved_to(&existing);

    for (case, out) in [("piped", &piped), ("new", &new_file), ("old", &old_file)] {
        assert_stopped(out, case);
    }
    assert!(!fresh.exists());
    assert_eq!(fs::read(&existing).unwrap(), b"previous report\n");
    assert_eq!(world.renders().len(), 3);
}

/// `git <args>` in the project of `world`, with no user or system git config.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn git(world: &World, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let status = command
        .current_dir(world.project())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .status_fenced()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A trusted world whose root config lists the reporter, then `extra`, with `b/slopvac.toml`
/// holding `child` and the file `b/y.md` unless `child` is empty, all committed; `clean.md` gains a line when `change`
/// holds, else the work tree stays clean.
#[expect(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
fn scoped_world(extra: &str, child: &str, network: bool, change: bool) -> World {
    let world = World::build(&listed(extra), true, network);
    if !child.is_empty() {
        fs::create_dir_all(world.project().join("b")).unwrap();
        fs::write(world.project().join("b/slopvac.toml"), child).unwrap();
        fs::write(world.project().join("b/y.md"), CLEAN).unwrap();
    }
    git(&world, &["init", "-q"]);
    git(&world, &["add", "."]);
    git(
        &world,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=T",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "base",
        ],
    );
    if change {
        fs::write(
            world.project().join("clean.md"),
            format!("{CLEAN}\nA new line.\n"),
        )
        .unwrap();
    }
    world
}

/// The code of each `error[<code>]` line of standard error, in order.
fn error_codes(out: &Output) -> Vec<String> {
    stderr(out)
        .lines()
        .filter_map(|line| line.strip_prefix("error[")?.split_once(']'))
        .map(|(code, _)| code.to_owned())
        .collect()
}

/// The child config of the diff-scoped tests: a style of a plugin that the run never loads.
const CHILD_STYLE: &str = "schema_version = 3\nstyles = [\"zeta:quiet\"]\n";

/// Review r4, P2: under `--diff-working-tree` a config counts for the reporter only through the
/// inputs that the diff scope keeps (config.md, section 1.3.5). `b/` has a config of its own and
/// its files are unchanged; whether `b/y.md` is named as a file or `b` as a directory, the root
/// config, which lists the reporter, is the one config of the run and the reporter renders the
/// changed `clean.md` alone. Review r5, P2: the unchanged child lists the style `zeta:quiet` of
/// a plugin that no config loads; its styles are not checked, so the run still renders.
///
/// PR-justified: only the built binary shows that the reporter starts and renders under a diff
/// scope; no in-process test covers the scoped choice with a real reporter.
#[test]
fn heavy_a_reporter_over_an_unchanged_second_config_renders_a_diff_scoped_run() {
    for operand in ["b/y.md", "b"] {
        let world = scoped_world("", CHILD_STYLE, false, true);
        world.script(&json!({ "output": "ok" }));

        let out = world.lint(&["--format", HTML, "--diff-working-tree", "clean.md", operand]);

        assert_eq!(out.status.code(), Some(0), "{operand}: {}", stderr(&out));
        let documents: Vec<String> = world.render()["report"]["documents"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["path"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(documents, ["clean.md"], "{operand}");
    }
}

/// Review r5, P2: the unchanged child of
/// [`heavy_a_reporter_over_an_unchanged_second_config_renders_a_diff_scoped_run`] still has its
/// `core:` keys checked (config.md, section 1.3.5): `core:nope` under its `[categories]` stops
/// the run with `config-unknown-category` before any plugin starts.
#[test]
fn nightly_a_reporter_over_an_unchanged_second_config_keeps_its_core_keys_checked() {
    for operand in ["b/y.md", "b"] {
        let world = scoped_world(
            "",
            &format!("{CHILD_STYLE}\n[categories]\n\"core:nope\" = \"off\"\n"),
            false,
            true,
        );

        let out = world.lint(&["--format", HTML, "--diff-working-tree", "clean.md", operand]);

        assert_eq!(out.status.code(), Some(2), "{operand}: {}", stderr(&out));
        assert_eq!(error_codes(&out), ["config-unknown-category"], "{operand}");
        assert_eq!(world.spawns(), 0, "{operand}");
    }
}

/// Review r5, P2 (offline is a safety setting): in a clean work tree the diff scope keeps no
/// input, and the reporter falls back to the root config, the one config of the run. That
/// config sets `[network] offline = true`, so the reporter, which declares `network = true`,
/// is refused with `offline-network-needed` before it starts. The update check of the same run
/// is offline too, which the in-process tests of `engine/reporter.rs` assert.
#[test]
fn heavy_an_offline_fallback_config_refuses_a_network_reporter_in_a_clean_tree() {
    let world = scoped_world("[network]\noffline = true\n", "", true, false);

    let out = world.lint(&["--format", HTML, "--diff-working-tree", "clean.md"]);

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(
        error_codes(&out),
        ["offline-network-needed"],
        "{}",
        stderr(&out)
    );
    assert_eq!(world.spawns(), 0);
}
