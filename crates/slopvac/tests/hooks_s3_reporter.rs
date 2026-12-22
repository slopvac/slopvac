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
//! binary wrote. An error code is read from the `error[<code>]:` line on standard error, the
//! one channel a non-JSON format leaves for it. Nothing in the binary is replaced.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use snapbox::cmd::{Command, cargo_bin};

const REPORTER: &str = include_str!("fixtures/hooks/s3/reporter.py");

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
fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("python3"))
        .find(|cand| {
            std::process::Command::new(cand)
                .env_clear()
                .args(["-c", "import json"])
                .status()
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
                 args = ['{}']\nnetwork = false\nhooks = {HOOKS}\n\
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

/// The codes of the `error[<code>]:` lines on standard error.
fn error_codes(out: &Output) -> Vec<String> {
    stderr(out)
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once("]:"))
        .map(|(code, _)| code.to_owned())
        .collect()
}

/// The run exited 2 with `code` as its one error, and wrote nothing to standard output.
fn assert_stopped(out: &Output, code: &str, case: &str) {
    assert_eq!(out.status.code(), Some(2), "{case}: {}", stderr(out));
    assert_eq!(error_codes(out), [code], "{case}: {}", stderr(out));
    assert!(
        out.stdout.is_empty(),
        "{case}: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Standard output as JSON.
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

fn has_byte(bytes: &[u8], b: u8) -> bool {
    bytes.contains(&b)
}

// ---------------------------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------------------------

/// "`[hooks] reporters = ["acme:html"]`, then `lint --format plugin:acme:html`." and "the
/// route table resolves the hook": the listed reporter renders the run, its `output` is what the
/// run prints, the request names the hook, and the plugin starts once ("Each routed plugin starts
/// once per run at most.").
#[test]
fn a_listed_reporter_selected_by_format_renders_the_run() {
    let world = World::trusted(&listed(""));

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        stdout_json(&out),
        json!({"sentinel": "acme-render", "passed": true})
    );
    assert_eq!(world.render()["reporter"], "html");
    assert_eq!(world.spawns(), 1);
}

/// "The parser accepts those and the `plugin:` form": a built-in name still parses beside a
/// reporters list and starts no plugin. Two names stand for the 12, since the parser's list of
/// names is unchanged and each run of the binary costs about half a second.
#[test]
fn built_in_format_names_still_parse_and_start_no_plugin() {
    let world = World::trusted(&listed(""));

    for name in ["text", "html"] {
        let out = world.lint_as(name, &["clean.md"]);

        assert_eq!(out.status.code(), Some(0), "{name}: {}", stderr(&out));
    }
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.renders(), Vec::<Value>::new());
}

/// "The parser accepts those and the `plugin:` form": a value that is neither a built-in name
/// nor `plugin:<plugin>:<hook>` with two non-empty parts is a usage error, and starts nothing.
#[test]
fn a_malformed_plugin_format_is_a_usage_error() {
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

        assert_stopped(&out, "usage", value);
    }
    assert_eq!(world.spawns(), 0);
}

/// "`--format` always names the reporter, and `[hooks]` sets no default.": with a reporter
/// listed, a run without `--format` and a `--format json` run start no plugin, and the JSON run
/// prints the lint report.
#[test]
fn a_listed_reporter_is_not_a_default_format() {
    let world = World::trusted(&listed(""));

    let plain = world.lint(&["clean.md"]);
    let as_json = world.lint_as("json", &["clean.md"]);

    assert_eq!(plain.status.code(), Some(0), "{}", stderr(&plain));
    assert_eq!(as_json.status.code(), Some(0), "{}", stderr(&as_json));
    assert_eq!(stdout_json(&as_json)["schema_version"], 3);
    assert_eq!(world.spawns(), 0);
    assert_eq!(world.renders(), Vec::<Value>::new());
}

/// "`[hooks.options."acme:html"]` becomes `RenderParams.options`."
#[test]
fn the_options_table_of_the_reporter_is_sent_as_options() {
    let world = World::trusted(&listed(
        "\n[hooks.options.\"acme:html\"]\ntitle = \"Weekly\"\ndepth = 3\n\
         tags = [\"a\", \"b\"]\n\n[hooks.options.\"acme:html\".theme]\ndark = true\n",
    ));

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(
        world.render()["options"],
        json!({"title": "Weekly", "depth": 3, "tags": ["a", "b"], "theme": {"dark": true}})
    );
}

/// "`[hooks.options."acme:html"]` becomes `RenderParams.options`.", absence case: without a
/// table the request carries no option, as an absent or empty `options`.
#[test]
fn without_an_options_table_the_request_carries_no_option() {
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
/// `hook-not-allowed` with exit 2, before any spawn.": no `[hooks]` table, an empty list, another
/// reporter listed, a hook listed under another kind, and a plugin the config does not list.
#[test]
fn an_unlisted_reporter_pick_is_hook_not_allowed_before_any_spawn() {
    let world = World::trusted("");

    for (case, extra, format) in [
        ("no_hooks_table", "", HTML),
        ("empty_list", "[hooks]\nreporters = []\n", HTML),
        (
            "other_reporter_listed",
            "[hooks]\nreporters = [\"acme:other\"]\n",
            HTML,
        ),
        (
            "listed_as_tagger",
            "[hooks]\ntaggers = [\"acme:sentinel\"]\n",
            "plugin:acme:sentinel",
        ),
        (
            "unlisted_plugin",
            "[hooks]\nreporters = [\"acme:html\"]\n",
            "plugin:nobody:html",
        ),
    ] {
        world.write_config(extra);

        let out = world.lint_as(format, &["clean.md"]);

        assert_stopped(&out, "hook-not-allowed", case);
    }
    assert_eq!(world.spawns(), 0);
}

/// "`[hooks.options."<p>:<h>"]` enables nothing. A table for a hook that `reporters` or
/// `recipes` does not list is `config-hook-options-invalid`.": an options table for `acme:html`
/// while only `acme:other` is listed.
#[test]
fn an_options_table_for_an_unlisted_reporter_is_refused() {
    let world = World::trusted(
        "[hooks]\nreporters = [\"acme:other\"]\n\n[hooks.options.\"acme:html\"]\ntitle = \"x\"\n",
    );

    let out = world.lint_as("plugin:acme:other", &["clean.md"]);

    assert_stopped(&out, "config-hook-options-invalid", "options_for_unlisted");
    assert_eq!(world.spawns(), 0);
}

/// "Only `Trusted` and `TrustedByEnv` pass. `Untrusted` is `plugin-untrusted`" and "A failed
/// check stops the command with its code and exit 2 before any document is linted.": a listed
/// reporter of a plugin that is not trusted.
#[test]
fn a_listed_reporter_of_an_untrusted_plugin_stops_before_any_spawn() {
    let world = World::new(&listed(""), false);

    let out = world.lint_as(HTML, &["clean.md"]);

    assert_stopped(&out, "plugin-untrusted", "untrusted");
    assert_eq!(world.spawns(), 0);
}

/// "the manifest declares each routed hook with the kind the route needs" and "The codes are
/// ... `config-hook-unclaimed`": a reporters entry that names a tagger hook, or a hook the
/// manifest does not declare.
#[test]
fn a_reporter_route_the_manifest_does_not_claim_stops_before_any_spawn() {
    let world = World::trusted("");

    for (case, hook) in [("tagger_kind", "sentinel"), ("undeclared", "nope")] {
        world.write_config(&format!("[hooks]\nreporters = [\"acme:{hook}\"]\n"));

        let out = world.lint_as(&format!("plugin:acme:{hook}"), &["clean.md"]);

        assert_stopped(&out, "config-hook-unclaimed", case);
    }
    assert_eq!(world.spawns(), 0);
}

/// "A routed hook that the reply omits fails each route to it with `plugin-hook-missing`. That
/// fails the affected documents, or the whole command for a reporter or recipe.": the
/// `initialize` reply offers only `acme:other`.
#[test]
fn a_reporter_the_initialize_reply_omits_fails_the_whole_command() {
    let world = World::trusted(&listed(""));
    world.script(&json!({"offer_hooks": [{"kind": "reporter", "id": "other"}]}));

    let out = world.lint_as(HTML, &["clean.md", "sloppy.md"]);

    assert_stopped(&out, "plugin-hook-missing", "omitted");
    assert_eq!(world.renders(), Vec::<Value>::new());
}

// ---------------------------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------------------------

/// "**Input.** The same schema-3 report that `--format json` writes."
#[test]
fn the_reporter_receives_the_report_that_format_json_writes() {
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
/// `output`.": a pipe gets exactly the escaped text.
#[test]
fn standard_output_is_the_terminal_escaped_output() {
    let stdout = rendered_stdout(HOSTILE);

    assert_eq!(
        String::from_utf8(stdout).unwrap(),
        slopvac_sanitize::terminal(HOSTILE)
    );
}

/// "Every control character other than newline and tab becomes `\u{..}`": ESC, BEL, CR, DEL
/// and a C1 control are written as escapes, and the tab and newlines stay.
#[test]
fn standard_output_escapes_control_characters_but_keeps_newline_and_tab() {
    let stdout = rendered_stdout(HOSTILE);

    for b in [0x1b, 0x07, b'\r', 0x7f] {
        assert!(!has_byte(&stdout, b), "raw byte {b:#x} on stdout");
    }
    let text = String::from_utf8(stdout).unwrap();
    assert!(!text.contains('\u{9b}'), "{text:?}");
    assert!(
        text.contains("a\\u{1b}[31mred\\u{7}\tz\\u{d}\n"),
        "{text:?}"
    );
    assert_eq!(text.matches('\n').count(), HOSTILE.matches('\n').count());
}

/// "a backslash becomes `\\`"
#[test]
fn standard_output_doubles_each_backslash() {
    let text = String::from_utf8(rendered_stdout("C:\\dir\\file\n")).unwrap();

    assert_eq!(text, "C:\\\\dir\\\\file\n");
}

/// "each `::` that starts a line and each `##[` is escaped": no line of standard output starts
/// with `::`, also after spaces, no `##[` is left, and a `::` inside a line stays.
#[test]
fn standard_output_escapes_workflow_command_introducers() {
    let text = String::from_utf8(rendered_stdout(HOSTILE)).unwrap();

    for line in text.lines() {
        assert!(!line.trim_start().starts_with("::"), "{line:?}");
    }
    assert!(!text.contains("##["), "{text:?}");
    assert!(text.contains("keep a::b"), "{text:?}");
}

/// "`--out <file>` is the only raw path. The host writes `output` byte for byte.": the file
/// holds the exact bytes of `output`, and no raw control byte reaches standard output.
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
    assert!(!has_byte(&out.stdout, 0x1b));
    assert_eq!(world.spawns(), 1);
}

/// "`--open` with a plugin format is a usage error": with and without `--out`, the run exits 2
/// with `usage`, starts no plugin and writes no file.
#[test]
fn open_with_a_plugin_format_is_a_usage_error() {
    let world = World::trusted(&listed(""));
    let target = world.project().join("report.html");

    let with_out = world.lint(&[
        "--open",
        "--format",
        HTML,
        "--out",
        target.to_str().unwrap(),
        "clean.md",
    ]);
    let without_out = world.lint(&["--open", "--format", HTML, "clean.md"]);

    assert_stopped(&with_out, "usage", "with_out");
    assert_eq!(world.spawns(), 0);
    // The same run without `--open` renders, so the refusal is the flag's.
    let control = world.lint(&["--format", HTML, "clean.md"]);
    assert_eq!(control.status.code(), Some(0), "{}", stderr(&control));
    assert_stopped(&without_out, "usage", "without_out");
    assert!(!target.exists());
}

/// "`media_type` ... changes nothing.": two media types give the same standard output and the
/// same `--out` bytes.
#[test]
fn media_type_changes_neither_stdout_nor_the_out_file() {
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

/// The failure scripts with the code each must report: a dead process, an `output` that is not
/// a string, and a result without `media_type`.
const FAILURES: [(&str, &str); 3] = [
    ("exit", "plugin-exited"),
    ("invalid", "plugin-output-invalid"),
    ("no_media_type", "plugin-output-invalid"),
];

/// "A timeout, an invalid result or a dead process exits 2 with the plugin code." The timeout
/// case is not run here: its 30 s hook timer is out of a pull-request test's budget.
#[test]
fn a_failed_render_exits_2_with_the_plugin_code() {
    let world = World::trusted(&listed(""));

    for (how, code) in FAILURES {
        world.script(&json!({ "render": how }));

        let out = world.lint_as(HTML, &["clean.md"]);

        assert_eq!(out.status.code(), Some(2), "{how}: {}", stderr(&out));
        assert!(
            error_codes(&out).iter().any(|c| c == code),
            "{how}: want {code}: {}",
            stderr(&out)
        );
    }
}

/// "Standard output stays empty"
#[test]
fn a_failed_render_leaves_standard_output_empty() {
    let world = World::trusted(&listed(""));

    for (rendered, (how, _)) in FAILURES.into_iter().enumerate() {
        world.script(&json!({ "render": how }));

        let out = world.lint_as(HTML, &["clean.md"]);

        assert_eq!(out.status.code(), Some(2), "{how}: {}", stderr(&out));
        assert_eq!(
            world.renders().len(),
            rendered + 1,
            "{how}: no render request"
        );
        assert!(
            out.stdout.is_empty(),
            "{how}: {:?}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

/// "no `--out` file is created or changed" and "A reporter on a dead process writes nothing.":
/// after each failure, a new `--out` path does not exist and an existing file keeps its bytes.
#[test]
fn a_failed_render_creates_and_changes_no_out_file() {
    let world = World::trusted(&listed(""));
    let existing = world.project().join("old.out");
    fs::write(&existing, b"previous report\n").unwrap();
    let mut rendered = 0;

    for (how, _) in FAILURES {
        world.script(&json!({ "render": how }));
        let fresh = world.project().join(format!("{how}.out"));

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

        assert_eq!(
            new_file.status.code(),
            Some(2),
            "{how}: {}",
            stderr(&new_file)
        );
        rendered += 2;
        assert_eq!(world.renders().len(), rendered, "{how}: no render request");
        assert_eq!(
            old_file.status.code(),
            Some(2),
            "{how}: {}",
            stderr(&old_file)
        );
        assert!(!fresh.exists(), "{how}: {} was created", fresh.display());
        assert_eq!(fs::read(&existing).unwrap(), b"previous report\n", "{how}");
    }
}

/// "The lint verdict otherwise keeps 0, 1 or 2.": a clean run exits 0, a run with findings
/// exits 1, and an incomplete run (a named file that does not exist) exits 2, each rendered by
/// the plugin with the run's `summary.passed`.
#[test]
fn a_rendered_run_keeps_the_lint_verdict() {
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
