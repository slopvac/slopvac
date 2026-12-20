//! Installed-binary tests for the command tree, exit codes and global settings.

mod stderr_mode;
mod support;

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn slopvac() -> Command {
    slopvac_at(Command::cargo_bin("slopvac").unwrap().get_program())
}

fn slopvac_at(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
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

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn doc(contents: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("doc.md");
    fs::write(&path, contents).expect("write");
    (dir, path)
}

#[test]
fn bare_path_lints_like_the_lint_command() {
    let (_dir, path) = doc(b"# Title\n\nPlain text.\n");
    slopvac().arg(&path).assert().code(0);
    slopvac().arg("lint").arg(&path).assert().code(0);
}

#[test]
fn bare_path_works_after_global_flags() {
    let (_dir, path) = doc(b"hello\n");
    slopvac()
        .args(["--offline", "--color", "never"])
        .arg(&path)
        .assert()
        .code(0);
}

#[test]
fn missing_file_is_an_incomplete_run() {
    slopvac()
        .arg("/nonexistent/slopvac/doc.md")
        .assert()
        .code(2);
}

#[test]
fn invalid_utf8_is_an_incomplete_run() {
    let (_dir, path) = doc(&[0x66, 0xff, 0x6f]);
    slopvac()
        .arg(&path)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not valid UTF-8"));
}

#[test]
fn no_input_is_incomplete() {
    slopvac().arg("lint").assert().code(2);
}

#[test]
fn unknown_option_is_a_usage_error_with_exit_2() {
    slopvac().args(["lint", "--bogus"]).assert().code(2);
}

#[test]
fn version_and_help_exit_0() {
    slopvac()
        .arg("--version")
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("slopvac "));
    slopvac().arg("--help").assert().code(0);
}

#[test]
fn removed_options_point_at_the_replacement() {
    let (_dir, path) = doc(b"x\n");
    let cases = [
        (vec!["--profile", "strict"], "slopvac migrate"),
        (vec!["--rules-dir", "rules"], "slopvac migrate"),
        (vec!["--no-vale"], "Vale is gone"),
        (vec!["--comments"], "--mode code-comments"),
    ];
    for (args, expect) in cases {
        slopvac()
            .arg("lint")
            .args(&args)
            .arg(&path)
            .assert()
            .code(2)
            .stderr(predicate::str::contains(expect));
    }
}

#[test]
fn removed_commands_are_unknown() {
    for name in ["compile", "cache"] {
        let (_dir, path) = doc(b"x\n");
        // A removed command word is read as a path, so the lint fails to find it.
        slopvac().arg(name).arg(&path).assert().code(2);
    }
}

#[test]
fn help_offers_no_way_to_turn_offline_off() {
    let out = slopvac().arg("--help").output().expect("run");
    let help = String::from_utf8_lossy(&out.stdout).to_lowercase();
    assert!(help.contains("--offline"));
    for flag in ["--online", "--no-offline", "--allow-network"] {
        assert!(!help.contains(flag), "{flag}");
    }
}

#[test]
fn log_stays_off_without_slopvac_log() {
    let (_dir, path) = doc(b"x\n");
    slopvac()
        .arg(&path)
        .assert()
        .code(0)
        .stderr(predicate::str::is_empty());
}

#[test]
fn trace_logging_never_copies_document_text() {
    let sentinel = "ZX9-SENTINEL-4471";
    let (dir, path) = doc(format!("# {sentinel}\n\nBody {sentinel}\n").as_bytes());
    let out = slopvac()
        .env("SLOPVAC_LOG", "trace")
        .arg(&path)
        .output()
        .expect("run");
    let all = [out.stdout, out.stderr].concat();
    let all = String::from_utf8_lossy(&all);
    assert!(!all.contains(sentinel), "sentinel leaked: {all}");
    assert!(
        !all.contains(&dir.path().display().to_string()),
        "absolute path leaked: {all}"
    );
}

#[test]
fn logging_emits_on_stderr_and_leaves_stdout_unchanged() {
    let (_dir, path) = doc(b"x\n");
    let quiet = slopvac().arg(&path).output().expect("run");
    let logged = slopvac()
        .env("SLOPVAC_LOG", "debug")
        .arg(&path)
        .output()
        .expect("run");
    assert_eq!(logged.status.code(), Some(0));
    assert_eq!(logged.stdout, quiet.stdout);
    assert!(String::from_utf8_lossy(&logged.stderr).contains("lint start"));
}

#[test]
fn completions_cover_every_shell() {
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        slopvac()
            .args(["completions", shell])
            .assert()
            .code(0)
            .stdout(predicate::str::contains("slopvac"));
    }
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// The completion scripts offer none of the removed 2.x options. The fish script keys each line
/// by subcommand, so each command is checked on its own, with a live option of the same command
/// as the control.
/// The stdout of `slopvac completions <shell>`.
fn completion_script(shell: &str) -> String {
    let assert = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .args(["completions", shell])
        .assert()
        .success();
    String::from_utf8(assert.get_output().stdout.clone()).expect("utf8 script")
}

#[rstest::rstest]
#[case::lint("lint", &["profile", "rules-dir", "no-vale", "comments"], "verbose")]
#[case::rules("rules", &["profile", "rules-dir"], "kind")]
#[case::explain("explain", &["profile", "rules-dir"], "format")]
#[case::init("init", &["profile"], "force")]
#[case::prime("prime", &["rules-dir"], "level")]
#[case::doctor("doctor", &["binary"], "format")]
#[case::reference("reference", &["rules-dir"], "check")]
fn completions_leave_out_removed_options(
    #[case] command: &str,
    #[case] removed: &[&str],
    #[case] live: &str,
) {
    let script = completion_script("fish");
    let key = format!("__fish_slopvac_using_subcommand {command}\"");
    let options: Vec<&str> = script.lines().filter(|l| l.contains(&key)).collect();
    let offers = |name: &str| {
        let flag = format!(" -l {name} ");
        options.iter().any(|l| l.contains(&flag))
    };
    assert!(offers(live), "{command} lacks --{live}");
    for name in removed {
        assert!(!offers(name), "{command} offers --{name}");
    }
}

#[test]
fn bash_completions_leave_out_removed_options() {
    let script = completion_script("bash");
    for name in ["profile", "rules-dir", "no-vale", "comments", "binary"] {
        assert!(!script.contains(&format!("--{name}")), "--{name}");
    }
}

#[test]
fn man_page_is_roff() {
    slopvac()
        .arg("man")
        .assert()
        .code(0)
        .stdout(predicate::str::contains(".TH"));
}

#[test]
fn man_out_dir_writes_a_page_per_command() {
    let dir = tempfile::tempdir().expect("tempdir");
    slopvac()
        .args(["man", "--out-dir"])
        .arg(dir.path())
        .assert()
        .code(0);
    for page in ["slopvac.1", "slopvac-lint.1", "slopvac-doctor.1"] {
        assert!(dir.path().join(page).is_file(), "{page}");
    }
}

#[test]
fn density_help_names_the_word_floor_below_which_the_gate_cannot_fail() {
    let out = slopvac().args(["lint", "--help"]).output().expect("run");
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(
        help.contains("A document under 60 words has no density"),
        "{help}"
    );
}

#[test]
fn checked_in_cli_reference_is_current() {
    let generated = slopvac().arg("cli-reference").output().expect("run").stdout;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/reference/cli.md");
    // A Windows checkout may convert the committed file to CRLF.
    let committed = fs::read_to_string(path)
        .expect("docs/reference/cli.md exists")
        .replace("\r\n", "\n");
    assert!(
        String::from_utf8(generated).expect("utf-8") == committed,
        "docs/reference/cli.md is stale; run `cargo run -p slopvac -- cli-reference > docs/reference/cli.md`"
    );
}

/// `--offline` limits slopvac itself. A trusted code plugin is a separate program that keeps the
/// user's network access, so the help must say so (bead slopvac-8l4.23.118).
#[test]
fn offline_help_names_the_trusted_code_plugin_caveat() {
    let out = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(support::neutral_dir())
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let help = String::from_utf8(out)
        .expect("utf-8")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        help.contains(
            "A plugin that declares network use does not start, and a plugin that does start is not network-sandboxed."
        ),
        "help: {help}"
    );
    assert!(!help.contains("keeps your network access"), "help: {help}");
    assert!(!help.contains("Never use the network."), "help: {help}");
}

/// `validate` skips a file that config excludes even when it is named explicitly, whatever its
/// suffix, so the help must say so (bead slopvac-8l4.12.130). Whitespace is normalised so the
/// assertion does not depend on line wrapping.
#[test]
fn validate_help_says_excluded_files_are_skipped_even_when_named() {
    let out = slopvac()
        .args(["validate", "--help"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let help = String::from_utf8(out)
        .expect("utf-8")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        help.contains("Any file that config excludes is skipped, even when named here"),
        "help: {help}"
    );
    assert!(
        help.contains("an .htm file named here is checked"),
        "help: {help}"
    );
}

#[test]
fn failures_carry_stable_bracketed_codes() {
    let (_dir, bad) = doc(&[0xff]);
    let cases: Vec<(Vec<std::ffi::OsString>, &str)> = vec![
        (
            vec![bad.clone().into_os_string()],
            "error[input-not-utf8]: ",
        ),
        (
            vec!["/nonexistent/x.md".into()],
            "error[input-unreadable]: ",
        ),
        (vec!["lint".into(), "--bogus".into()], "error[usage]: "),
    ];
    for (args, prefix) in cases {
        slopvac()
            .args(&args)
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(prefix));
    }
}

#[test]
fn file_errors_never_show_absolute_paths() {
    let (dir, path) = doc(&[0xff]);
    let out = slopvac().arg(&path).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("<external>/doc.md"), "{stderr}");
    assert!(
        !stderr.contains(&dir.path().display().to_string()),
        "{stderr}"
    );
}

#[test]
fn debug_logging_with_forced_colour_does_not_panic() {
    let (_dir, path) = doc(b"x\n");
    slopvac()
        .env("SLOPVAC_LOG", "debug")
        .args(["--color", "always"])
        .arg(&path)
        .assert()
        .code(0)
        .stderr(predicate::str::contains("\u{1b}["));
}

#[test]
fn colour_flag_colours_help_and_no_color_does_not() {
    slopvac()
        .args(["--color", "always", "--help"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\u{1b}["));
    slopvac()
        .args(["--help", "--no-color"])
        .env("FORCE_COLOR", "1")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\u{1b}[").not());
}

#[test]
fn man_pages_into_an_unwritable_directory_exit_2() {
    let (_dir, file) = doc(b"not a directory");
    slopvac()
        .args(["man", "--out-dir"])
        .arg(&file)
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[output-failed]"));
}

#[test]
fn usage_errors_keep_clap_styling_when_colour_is_forced() {
    slopvac()
        .args(["--color", "always", "lint", "--bogus"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("\u{1b}["))
        .stderr(predicate::str::contains("error[usage]:"));
    slopvac()
        .args(["--color", "never", "lint", "--bogus"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("\u{1b}[").not())
        .stderr(predicate::str::starts_with("error[usage]:"));
}

#[test]
fn version_json_prints_a_document_with_notices() {
    let cache = tempfile::tempdir().unwrap();
    let out = slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .env("SLOPVAC_OFFLINE", "1")
        .args(["--version", "--json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["name"], "slopvac");
    assert_eq!(doc["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["notices"], serde_json::json!([]));
}

#[test]
fn self_update_on_an_unmanaged_install_names_the_upgrade_command() {
    // The test binary is not an installer install, so `self update` explains instead of fetching.
    slopvac()
        .env("SLOPVAC_OFFLINE", "1")
        .env("AXOUPDATER_CONFIG_PATH", "/nonexistent")
        .args(["self", "update"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[self-update-unmanaged]"));
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A project directory with a `slopvac.toml` that holds `network_toml`.
fn project(network_toml: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!("schema_version = 3\n[network]\n{network_toml}"),
    )
    .unwrap();
    dir
}

/// A command with every update opt-out variable removed.
fn update_enabled() -> Command {
    let mut cmd = slopvac();
    enable_updates(&mut cmd);
    cmd
}

fn enable_updates(cmd: &mut Command) {
    for var in [
        "CI",
        "NO_UPDATE_NOTIFIER",
        "SLOPVAC_NO_UPDATE_CHECK",
        "DO_NOT_TRACK",
    ] {
        cmd.env_remove(var);
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A cache directory that says 99.0.0 is out.
fn cache_with_newer_release() -> tempfile::TempDir {
    let dir = controlled_root();
    fs::write(
        dir.path().join("update-check.json"),
        r#"{"checked_at":4102444800,"latest":"99.0.0"}"#,
    )
    .unwrap();
    dir
}

#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Copy the binary under test into `bin`, and return the copy once it runs.
///
/// The copy is probed until it runs: a thread that forks while the copy is open for writing makes
/// an early `exec` fail with `ETXTBSY` (raw os error 26), and once the copy is closed that cannot
/// recur. Only that error is retried; the probe panics on any other failure, a nonzero exit, or
/// when the deadline passes.
fn copy_binary_into(bin: &Path) -> std::path::PathBuf {
    use std::process::Stdio;
    let exe = bin.join("slopvac");
    fs::copy(Command::cargo_bin("slopvac").unwrap().get_program(), &exe).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let spawned = std::process::Command::new(&exe)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Err(e) if e.raw_os_error() == Some(26) => {}
            Err(e) => panic!("the copied binary did not run: {e}"),
            Ok(mut child) => loop {
                if let Some(status) = child.try_wait().expect("waiting on the copied binary") {
                    assert!(status.success(), "the copied binary failed: {status}");
                    return exe;
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the copied binary did not exit within 5s");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            },
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the copied binary is still busy after 5s"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Panic unless `dir` is valid UTF-8 and no component of it matches an install-method rule of
/// `slopvac-update` `install::detect` (`Cellar`, `mise`, wheel environments and the like), which
/// would change the method the byte pins expect.
fn check_copy_root(dir: &Path) {
    assert!(
        dir.to_str().is_some(),
        "the copy root {} is not UTF-8",
        dir.display()
    );
    for c in dir.components() {
        let name = c.as_os_str().to_string_lossy();
        assert!(
            !matches!(
                name.as_ref(),
                "Cellar"
                    | "linuxbrew"
                    | "Homebrew"
                    | "mise"
                    | "uv"
                    | "archive-v0"
                    | "builds-v0"
                    | "environments-v2"
                    | "site-packages"
            ) && !name.ends_with(".dist-info"),
            "the copy root {} has the component {name:?}, which an install-method rule matches",
            dir.display()
        );
    }
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A test-owned directory inside the build tree (executable, unlike a possible `noexec` temp
/// mount), whose canonical path passes [`check_copy_root`].
fn controlled_root() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    check_copy_root(&fs::canonicalize(dir.path()).unwrap());
    dir
}

#[test]
#[should_panic(expected = "an install-method rule matches")]
fn copy_root_rejects_a_homebrew_cellar_path() {
    check_copy_root(Path::new("/var/tmp/Cellar/x"));
}

#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Run the copy of the binary under test, so the path install detection sees is ours.
///
/// Install detection reads the install receipt first (`slopvac-update` `install::detect`), then
/// the Homebrew and mise layouts of the executable path, then wheel environments and the cargo
/// bin directory. The build's target dir may sit under any of those, or hold a non-UTF-8 name,
/// so the copy runs from a UTF-8 directory of the test. The receipt directory and the cargo
/// home point inside `base` as well. With `receipt`, a receipt for the copy's directory makes the method
/// `installer`, which upgrades with `slopvac self update`; without it no rule matches.
fn installed_copy(base: &Path, receipt: bool) -> Command {
    // The CLI canonicalizes its executable, so the receipt prefix must be canonical too.
    let canonical = fs::canonicalize(base).unwrap();
    check_copy_root(&canonical);
    let bin = canonical.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let exe = copy_binary_into(&bin);
    let receipts = base.join("receipts");
    fs::create_dir_all(&receipts).unwrap();
    if receipt {
        fs::write(
            receipts.join("slopvac-receipt.json"),
            serde_json::json!({
                "binaries": ["slopvac"],
                "install_layout": "flat",
                "install_prefix": bin.to_str().expect("the canonical tempdir path is not UTF-8"),
                "provider": {"source": "cargo-dist", "version": "0.34.0"},
                "source": {"app_name": "slopvac", "name": "slopvac", "owner": "slopvac", "release_type": "github"},
                "version": env!("CARGO_PKG_VERSION"),
            })
            .to_string(),
        )
        .unwrap();
    }
    let mut cmd = slopvac_at(&exe);
    cmd.env("AXOUPDATER_CONFIG_PATH", receipts)
        .env("CARGO_HOME", base.join("no-cargo-home"));
    cmd
}

/// A temp root reached through a symlink still reads as an `installer` install.
#[cfg(unix)]
#[test]
fn install_method_survives_a_symlinked_temp_root() {
    let real = controlled_root();
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("root");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    let out = installed_copy(&link, true)
        .env("SLOPVAC_CACHE_DIR", real.path())
        .args(["--offline", "--version", "--json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let doc: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(doc["install_method"], "installer");
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// The `--offline --version --json` document, parsed.
fn offline_version_document() -> serde_json::Value {
    let cache = controlled_root();
    let out = installed_copy(cache.path(), true)
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .args(["--offline", "--version", "--json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap()
}

#[test]
fn version_json_lists_supported_versions_from_the_owning_crates() {
    let doc = offline_version_document();
    assert_eq!(
        doc["schema_versions"],
        serde_json::json!({
            "blocklist": [slopvac_terms::BLOCKLIST_SCHEMA_VERSION],
            "category": [slopvac_model::SchemaVersion::VALUE],
            "claims": [slopvac_model::SchemaVersion::VALUE],
            "config": [slopvac_config::version::SUPPORTED],
            "doctor-report": [slopvac_cli::doctor::SCHEMA_VERSION],
            "explain-config": [slopvac_model::SchemaVersion::VALUE],
            "genre": [slopvac_context::GENRE_SCHEMA_VERSION],
            "lint-report": [slopvac_model::SchemaVersion::VALUE],
            "plugin-manifest": [slopvac_plugin_loader::MANIFEST_SCHEMA_VERSION],
            "plugins-lock": [slopvac_plugins::lock::LOCK_SCHEMA_VERSION],
            "plugins-output": [slopvac_model::SchemaVersion::VALUE],
            "review-plan": [slopvac_model::SchemaVersion::VALUE],
            "rules-output": [slopvac_model::SchemaVersion::VALUE],
            "style": [slopvac_config::version::SUPPORTED],
            "tagger": [slopvac_context::TAGGER_SCHEMA_VERSION],
            "terms": [slopvac_terms::TERMS_SCHEMA_VERSION],
            "version": [slopvac_model::SchemaVersion::VALUE],
        })
    );
    assert_eq!(
        doc["slopvac_api"],
        serde_json::json!(slopvac_model::ApiVersion::SUPPORTED)
    );
}

/// The `schema_version` and `schema_versions` members of this build, in the order they are
/// printed. Every artifact is at version 3, which `docs/contract/policies.md` section 3.2 and the
/// schemas under `schemas/v3` state independently of the code. The list holds the artifacts of
/// section 3.2, and `version`, the document itself.
const SCHEMA_VERSIONS: &str = concat!(
    r#""schema_version":3,"schema_versions":{"blocklist":[3],"category":[3],"claims":[3],"#,
    r#""config":[3],"doctor-report":[3],"explain-config":[3],"genre":[3],"lint-report":[3],"#,
    r#""plugin-manifest":[3],"plugins-lock":[3],"plugins-output":[3],"review-plan":[3],"rules-output":[3],"style":[3],"tagger":[3],"#,
    r#""terms":[3],"version":[3]}"#
);

/// The raw bytes of `--version --json` with the notice array and the build version filled in.
/// The receipt of [`installed_copy`] makes the method `installer`, whose upgrade command
/// is `slopvac self update`, so the notice names it and carries `x-upgrade-command`.
fn expected_version_bytes(method: &str, notices: &str) -> String {
    format!(
        concat!(
            r#"{{"install_method":"{method}","name":"slopvac","notices":{notices},{versions},"#,
            r#""slopvac_api":[1],"version":"{version}"}}"#,
            "\n"
        ),
        method = method,
        notices = notices,
        versions = SCHEMA_VERSIONS,
        version = env!("CARGO_PKG_VERSION"),
    )
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn raw_version_output(mut cmd: Command, cache: &std::path::Path, args: &[&str]) -> String {
    let out = cmd
        .env("SLOPVAC_CACHE_DIR", cache)
        .args(args)
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    String::from_utf8(out).unwrap()
}

#[test]
fn version_json_bytes_offline() {
    let cache = controlled_root();
    let raw = raw_version_output(
        installed_copy(cache.path(), true),
        cache.path(),
        &["--offline", "--version", "--json"],
    );
    assert_eq!(raw, expected_version_bytes("installer", "[]"));
}

#[test]
fn version_json_bytes_online_with_a_cached_newer_release() {
    let cache = cache_with_newer_release();
    let mut cmd = installed_copy(cache.path(), true);
    enable_updates(&mut cmd);
    let raw = raw_version_output(cmd, cache.path(), &["--version", "--json"]);
    let notice = concat!(
        r#"[{"code":"update-available","level":"info","message":"slopvac 99.0.0 is available "#,
        r#"(you have CURRENT). Upgrade with `slopvac self update`. This is a new "#,
        r#"major version. Run `slopvac migrate` to update your configuration.","#,
        r#""x-current":"CURRENT","x-latest":"99.0.0","x-migrate-hint":"This is a new major "#,
        r#"version. Run `slopvac migrate` to update your configuration.","#,
        r#""x-upgrade-command":"slopvac self update"}]"#
    )
    .replace("CURRENT", env!("CARGO_PKG_VERSION"));
    assert_eq!(raw, expected_version_bytes("installer", &notice));
}

/// With no receipt and a path no install-method rule matches, the notice links to Releases and
/// the document carries no `x-upgrade-command`.
#[test]
fn version_json_bytes_unmanaged_install() {
    let cache = cache_with_newer_release();
    let mut cmd = installed_copy(cache.path(), false);
    enable_updates(&mut cmd);
    let raw = raw_version_output(cmd, cache.path(), &["--version", "--json"]);
    let notice = concat!(
        r#"[{"code":"update-available","level":"info","message":"slopvac 99.0.0 is available "#,
        r#"(you have CURRENT). See https://github.com/slopvac/slopvac/releases. This is a new "#,
        r#"major version. Run `slopvac migrate` to update your configuration.","#,
        r#""x-current":"CURRENT","x-latest":"99.0.0","x-migrate-hint":"This is a new major "#,
        r#"version. Run `slopvac migrate` to update your configuration."}]"#
    )
    .replace("CURRENT", env!("CARGO_PKG_VERSION"));
    assert_eq!(raw, expected_version_bytes("unknown", &notice));
}

/// insta: the whole document, with the two values that vary by build and install redacted.
/// Review changes with `cargo insta review`.
#[test]
fn version_json_snapshot() {
    let mut doc = offline_version_document();
    doc["version"] = "[version]".into();
    doc["install_method"] = "[method]".into();
    insta::assert_json_snapshot!(doc);
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
fn version_json(cmd: &mut Command, cache: &std::path::Path) -> serde_json::Value {
    let out = cmd
        .env("SLOPVAC_CACHE_DIR", cache)
        .args(["--version", "--json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap()
}

#[test]
fn project_update_check_false_suppresses_the_notice() {
    let cache = cache_with_newer_release();
    let with_notice = version_json(&mut update_enabled(), cache.path());
    assert_eq!(with_notice["notices"][0]["x-latest"], "99.0.0");

    let dir = project("update_check = false\n");
    let silenced = version_json(update_enabled().current_dir(dir.path()), cache.path());
    assert_eq!(silenced["notices"], serde_json::json!([]));
}

#[test]
fn project_offline_blocks_self_update_before_any_request() {
    // Make the test binary look like an installer install, so only offline mode can stop it.
    let exe = slopvac().get_program().to_owned();
    let prefix = std::path::Path::new(&exe).parent().unwrap().to_owned();
    let receipts = tempfile::tempdir().unwrap();
    fs::write(
        receipts.path().join("slopvac-receipt.json"),
        serde_json::json!({
            "install_prefix": prefix,
            "source": {"app_name": "slopvac"},
        })
        .to_string(),
    )
    .unwrap();
    let dir = project("offline = true\n");
    slopvac()
        .current_dir(dir.path())
        .env("AXOUPDATER_CONFIG_PATH", receipts.path())
        .args(["self", "update"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "error[offline-network-needed]: offline: self update needs the network",
        ));
}

#[test]
fn version_json_accepts_flags_in_any_order() {
    let cache = cache_with_newer_release();
    for args in [
        &["--json", "--version"][..],
        &["--color", "never", "--version", "--json"],
        &["--color=never", "--json", "-V"],
        &["--no-color", "--version", "--json"],
    ] {
        let out = update_enabled()
            .env("SLOPVAC_CACHE_DIR", cache.path())
            .args(args)
            .assert()
            .code(0)
            .get_output()
            .stdout
            .clone();
        let doc: serde_json::Value =
            serde_json::from_slice(&out).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert_eq!(doc["name"], "slopvac", "{args:?}");
    }
}

/// The bytes of a `slopvac.toml` that is not valid UTF-8.
const NOT_UTF8: &[u8] = &[0xff, 0xfe, 0x00];

/// The bytes of a `slopvac.toml` one byte over the 1 MiB config cap.
fn oversize() -> Vec<u8> {
    vec![b'#'; 1024 * 1024 + 1]
}

#[test]
fn a_directory_or_fifo_named_slopvac_toml_is_not_a_config() {
    // Discovery takes only a regular file, so the walk passes over these (config.md, 2.2).
    let mut cases: Vec<tempfile::TempDir> = Vec::new();
    let dir_case = tempfile::tempdir().unwrap();
    fs::create_dir(dir_case.path().join("slopvac.toml")).unwrap();
    cases.push(dir_case);
    #[cfg(unix)]
    {
        let fifo_case = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(fifo_case.path().join("slopvac.toml"))
            .status()
            .expect("mkfifo");
        assert!(status.success());
        cases.push(fifo_case);
    }
    for dir in &cases {
        let cache = tempfile::tempdir().unwrap();
        for args in [&["--version", "--json"][..], &["rules"]] {
            slopvac()
                .current_dir(dir.path())
                .env("SLOPVAC_CACHE_DIR", cache.path())
                .timeout(std::time::Duration::from_secs(20))
                .args(args)
                .assert()
                .code(0);
        }
    }
}

#[rstest::rstest]
#[case::version_json(&["--version", "--json"])]
#[case::self_update(&["self", "update"])]
#[case::rules(&["rules"])]
fn an_oversize_project_config_stops_a_command_with_config_too_large(#[case] args: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), oversize()).unwrap();
    slopvac()
        .current_dir(dir.path())
        .timeout(std::time::Duration::from_secs(20))
        .args(args)
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with(
            "error[config-too-large]: slopvac.toml is larger than 1048576 bytes",
        ));
}

#[rstest::rstest]
#[case::not_toml("{{{\n", "error[config-parse]")]
#[case::unknown_key("schema_version = 3\nbogus = 1\n", "error[config-unknown-key]")]
#[case::legacy("schema_version = 2\n", "error[config-legacy-version]")]
fn version_json_stops_on_a_config_that_does_not_resolve(#[case] body: &str, #[case] code: &str) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), body).unwrap();
    slopvac()
        .current_dir(dir.path())
        .args(["--version", "--json"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with(code));
}

#[test]
fn version_json_reads_update_check_from_an_extended_file() {
    let cache = cache_with_newer_release();
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nextends = [\"base.toml\"]\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("base.toml"),
        "schema_version = 3\n[network]\nupdate_check = false\n",
    )
    .unwrap();
    let doc = version_json(update_enabled().current_dir(dir.path()), cache.path());
    assert_eq!(doc["notices"], serde_json::json!([]));
}

#[test]
fn offline_in_an_extended_file_blocks_self_update_and_a_later_false_does_not_undo_it() {
    // Make the test binary look like an installer install, so only offline mode can stop it.
    let exe = slopvac().get_program().to_owned();
    let prefix = std::path::Path::new(&exe).parent().unwrap().to_owned();
    let receipts = tempfile::tempdir().unwrap();
    fs::write(
        receipts.path().join("slopvac-receipt.json"),
        serde_json::json!({
            "install_prefix": prefix,
            "source": {"app_name": "slopvac"},
        })
        .to_string(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nextends = [\"base.toml\"]\n[network]\noffline = false\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("base.toml"),
        "schema_version = 3\n[network]\noffline = true\n",
    )
    .unwrap();
    slopvac()
        .current_dir(dir.path())
        .env("AXOUPDATER_CONFIG_PATH", receipts.path())
        .args(["self", "update"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "error[offline-network-needed]: offline: self update needs the network",
        ));
}

#[allow(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// A directory whose `slopvac.toml` is not valid UTF-8, with a `doc.md` and a 2.x project in
/// `old/` beside it.
fn broken_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), NOT_UTF8).unwrap();
    fs::create_dir(dir.path().join("old")).unwrap();
    fs::write(
        dir.path().join("old/.slopvac.toml"),
        "profile = \"strict\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("ok.toml"), "schema_version = 3\n").unwrap();
    dir
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
#[rstest::rstest]
#[case::no_arguments(&[])]
#[case::help(&["--help"])]
#[case::short_help(&["-h"])]
#[case::help_command(&["help", "lint"])]
#[case::command_help(&["lint", "--help"])]
#[case::version(&["--version"])]
#[case::short_version(&["-V"])]
#[case::completions(&["completions", "bash"])]
#[case::man(&["man"])]
#[case::cli_reference(&["cli-reference"])]
#[case::init(&["init", "--path", "new.toml", "--skip-agents"])]
#[case::validate(&["validate", "--config", "ok.toml"])]
#[case::migrate(&["migrate", "old"])]
#[case::report(&["report", "consent", "show"])]
fn invocations_that_skip_the_preflight_run_on_a_broken_config(#[case] args: &[&str]) {
    let dir = broken_project();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let out = slopvac()
        .current_dir(dir.path())
        .env("XDG_STATE_HOME", state.path())
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{args:?}: {stderr}");
    assert!(!stderr.contains("error["), "{args:?}: {stderr}");
}

/// A `slopvac lsp` child driven over piped stdio. Each frame it writes to stdout arrives on
/// `frames` as JSON. Dropping it kills the child, so a failed assertion leaves no process.
struct LspChild {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    frames: std::sync::mpsc::Receiver<serde_json::Value>,
    backlog: std::collections::VecDeque<serde_json::Value>,
    stderr: Option<std::thread::JoinHandle<String>>,
}

/// How long the child gets to send an expected frame or to exit.
const LSP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

impl LspChild {
    #[allow(
        clippy::expect_used,
        reason = "test helper: a failed fixture or spawn is a failed test"
    )]
    fn spawn(dir: &Path) -> Self {
        use std::io::Read as _;
        let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"))
            .arg("lsp")
            .current_dir(dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn slopvac");
        let stdin = child.stdin.take();
        let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut err = child.stderr.take().expect("piped stderr");
        let (tx, frames) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            // Ends when stdout closes, which disconnects `frames`.
            while stdout.fill_buf().is_ok_and(|buf| !buf.is_empty()) {
                let body = read_message(&mut stdout);
                let value = serde_json::from_str(&body).expect("a JSON frame");
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let stderr = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        });
        Self {
            child,
            stdin,
            frames,
            backlog: std::collections::VecDeque::new(),
            stderr: Some(stderr),
        }
    }

    #[allow(
        clippy::expect_used,
        reason = "test helper: a failed fixture or spawn is a failed test"
    )]
    fn send(&mut self, body: &str) {
        use std::io::Write as _;
        let stdin = self.stdin.as_mut().expect("stdin open");
        stdin.write_all(frame(body).as_bytes()).expect("write");
        stdin.flush().expect("flush");
    }

    /// The first frame that `wanted` accepts, in the order the child sent them. Frames it
    /// skips stay for a later call, since the order of unrelated frames is not fixed. `None`
    /// when stdout closed or [`LSP_WAIT`] passed first.
    fn next(&mut self, wanted: impl Fn(&serde_json::Value) -> bool) -> Option<serde_json::Value> {
        if let Some(at) = self.backlog.iter().position(&wanted) {
            return self.backlog.remove(at);
        }
        let deadline = std::time::Instant::now() + LSP_WAIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let frame = self.frames.recv_timeout(left).ok()?;
            if wanted(&frame) {
                return Some(frame);
            }
            self.backlog.push_back(frame);
        }
    }

    #[allow(
        clippy::expect_used,
        reason = "test helper: a failed fixture or spawn is a failed test"
    )]
    fn running(&mut self) -> bool {
        self.child.try_wait().expect("wait").is_none()
    }

    #[allow(
        clippy::expect_used,
        reason = "test helper: a failed fixture or spawn is a failed test"
    )]
    /// The exit code, waiting at most [`LSP_WAIT`], and what the child wrote to stderr.
    fn finish(mut self) -> (Option<i32>, String) {
        self.stdin = None;
        let deadline = std::time::Instant::now() + LSP_WAIT;
        let code = loop {
            if let Some(status) = self.child.try_wait().expect("wait") {
                break status.code();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the server did not exit"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let stderr = self.stderr.take().expect("stderr reader");
        (code, stderr.join().expect("stderr reader"))
    }
}

impl Drop for LspChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// The `publishDiagnostics` frame for `uri`, when `frame` is one.
fn diagnostics_for<'a>(
    frame: &'a serde_json::Value,
    uri: &str,
) -> Option<&'a Vec<serde_json::Value>> {
    (frame["method"] == "textDocument/publishDiagnostics" && frame["params"]["uri"] == uri)
        .then(|| frame["params"]["diagnostics"].as_array())
        .flatten()
}

/// config.md section 2.2: `lsp` keeps running while the project config is broken, from
/// startup on. It shows the failure as an error diagnostic on the config file, with the code
/// `lint` reports for it, and reads the config again when that file changes.
#[test]
fn lsp_skips_the_preflight_on_a_broken_config() {
    let dir = broken_project();
    // The server's working directory is the project root, in its canonical form.
    let root = fs::canonicalize(dir.path()).unwrap();
    let config_uri = file_uri(&root.join("slopvac.toml"));
    let doc_uri = file_uri(&root.join("doc.md"));
    let mut lsp = LspChild::spawn(&root);

    lsp.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{"workspace":{"didChangeWatchedFiles":{"dynamicRegistration":true}}}}}"#,
    );
    let answered = lsp.next(|f| f["id"] == 1 && f.get("result").is_some());
    let running = lsp.running();
    assert!(
        answered.is_some() && running,
        "the server answers initialize and keeps running"
    );
    lsp.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);

    // The file holds bytes that are not UTF-8, which `lint` reports as `config-io`
    // (policies.md, the config file row of the read-limit table).
    let shown = lsp
        .next(|f| diagnostics_for(f, &config_uri).is_some())
        .expect("a diagnostic on the config file");
    let shown = diagnostics_for(&shown, &config_uri).unwrap();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0]["code"], "config-io");
    assert_eq!(shown[0]["severity"], 1, "an error");
    assert_eq!(shown[0]["source"], "slopvac");

    let watch = lsp
        .next(|f| f["method"] == "client/registerCapability")
        .expect("the config watch is registered");
    let watchers = &watch["params"]["registrations"][0]["registerOptions"]["watchers"];
    assert!(
        watchers
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["globPattern"] == "**/slopvac.toml"),
        "{watchers}"
    );

    lsp.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{doc_uri}","languageId":"markdown","version":1,"text":"We leverage it.\n"}}}}}}"#
    ));
    let incomplete = lsp
        .next(|f| diagnostics_for(f, &doc_uri).is_some())
        .expect("diagnostics for the open document");
    let items = diagnostics_for(&incomplete, &doc_uri).unwrap();
    assert_eq!(
        items.len(),
        1,
        "the incomplete item, not findings: {items:?}"
    );
    assert_eq!(items[0]["code"], "lsp-lint-incomplete");

    fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    lsp.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles","params":{{"changes":[{{"uri":"{config_uri}","type":2}}]}}}}"#
    ));
    assert!(
        lsp.next(|f| diagnostics_for(f, &config_uri).is_some_and(Vec::is_empty))
            .is_some(),
        "the fixed config clears its diagnostic"
    );
    let linted = lsp.next(|f| {
        diagnostics_for(f, &doc_uri).is_some_and(|items| {
            items
                .iter()
                .any(|i| i["code"] == "core:prose-inflation.slop-lexicon")
        })
    });
    assert!(linted.is_some(), "the document gets findings after the fix");

    lsp.send(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#);
    assert!(
        lsp.next(|f| f["id"] == 2 && f.get("method").is_none())
            .is_some(),
        "the server answers shutdown"
    );
    assert!(lsp.running(), "the server waits for exit after shutdown");
    lsp.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
    let (code, stderr) = lsp.finish();
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!stderr.contains("error["), "{stderr}");
}

/// config.md section 2.2: while a terms file that the config names does not load, each open
/// document shows one `lsp-lint-incomplete` diagnostic instead of findings, and the server
/// keeps running.
#[test]
fn lsp_stays_up_on_a_broken_terms_file_and_lints_no_document() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )
    .unwrap();
    fs::write(root.join("terms.toml"), "this is not [ toml\n").unwrap();
    let doc_uri = file_uri(&root.join("doc.md"));
    let mut lsp = LspChild::spawn(&root);

    lsp.send(INITIALIZE);
    let answered = lsp.next(|f| f["id"] == 1 && f.get("result").is_some());
    let running = lsp.running();
    assert!(
        answered.is_some() && running,
        "the server answers initialize and keeps running"
    );
    lsp.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
    // Without the broken terms file, this text has a lexicon finding.
    lsp.send(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{doc_uri}","languageId":"markdown","version":1,"text":"We leverage it.\n"}}}}}}"#
    ));
    let published = lsp
        .next(|f| diagnostics_for(f, &doc_uri).is_some())
        .expect("diagnostics for the open document");
    let items = diagnostics_for(&published, &doc_uri).unwrap();
    assert_eq!(
        items.len(),
        1,
        "the incomplete item, not findings: {items:?}"
    );
    assert_eq!(items[0]["code"], "lsp-lint-incomplete");

    lsp.send(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#);
    assert!(
        lsp.next(|f| f["id"] == 2 && f.get("method").is_none())
            .is_some(),
        "the server answers shutdown"
    );
    assert!(lsp.running(), "the server waits for exit after shutdown");
    lsp.send(r#"{"jsonrpc":"2.0","method":"exit"}"#);
    let (code, stderr) = lsp.finish();
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!stderr.contains("error["), "{stderr}");
}

#[rstest::rstest]
#[case::not_utf8(NOT_UTF8.to_vec(), "error[config-io]: cannot read {file}: not valid UTF-8")]
#[case::oversize(
    oversize(),
    "error[config-too-large]: {file} is larger than 1048576 bytes"
)]
fn config_read_errors_do_not_print_absolute_paths(#[case] body: Vec<u8>, #[case] line: &str) {
    // policies.md 1.7: paths in errors are relative to the project root, or `<external>/<name>`.
    let base = tempfile::Builder::new()
        .prefix("sentinel-secret-")
        .tempdir()
        .unwrap();
    let sentinel = base
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    fs::write(base.path().join("slopvac.toml"), body).unwrap();
    let sub = base.path().join("sub");
    fs::create_dir(&sub).unwrap();

    for (cwd, file) in [
        // The config sits above the working directory, so it is outside the root.
        (sub.as_path(), "<external>/slopvac.toml"),
        // The config sits in the working directory: shown relative to it.
        (base.path(), "slopvac.toml"),
    ] {
        let err = slopvac()
            .current_dir(cwd)
            .args(["--version", "--json"])
            .assert()
            .code(2)
            .get_output()
            .stderr
            .clone();
        let err = String::from_utf8(err).unwrap();
        assert!(!err.contains(&sentinel), "{err}");
        let want = line.replace("{file}", file);
        assert!(err.starts_with(&want), "{err}\nwant: {want}");
    }
}

fn frame(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

#[test]
fn lsp_answers_initialize_over_stdio_and_exits_0_after_shutdown() {
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ]
    .map(frame)
    .concat();
    slopvac()
        .arg("lsp")
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(30))
        .assert()
        .code(0)
        .stdout(predicate::str::contains(r#""positionEncoding":"utf-16""#))
        .stdout(predicate::str::contains(r#""name":"slopvac""#));
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#;

#[test]
fn lsp_exit_without_shutdown_exits_1() {
    let input = [
        INITIALIZE,
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ]
    .map(frame)
    .concat();
    slopvac()
        .arg("lsp")
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(30))
        .assert()
        .code(1);
}

#[test]
fn lsp_stops_on_a_fatal_error_while_stdin_stays_open() {
    use std::io::Write as _;
    // `params` is a number, so the server cannot read the initialize request and ends in
    // error. The client keeps its end of stdin open, so the reader thread never sees EOF.
    let bad = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":5}"#;
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"))
        .arg("lsp")
        .current_dir(support::neutral_dir())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn slopvac");
    let mut stdin = child.stdin.take().expect("piped stdin");
    stdin.write_all(frame(bad).as_bytes()).expect("write");
    stdin.flush().expect("flush");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break Some(status);
        }
        if std::time::Instant::now() > deadline {
            child.kill().expect("kill");
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    drop(stdin);
    let status = status.expect("the process exits while stdin is open");
    assert_eq!(status.code(), Some(2));
}

#[allow(
    clippy::expect_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Read one framed LSP message body from `reader`.
fn read_message(reader: &mut impl std::io::BufRead) -> String {
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(
            reader.read_line(&mut line).expect("header") > 0,
            "stdout closed"
        );
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.parse().expect("length");
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    String::from_utf8(body).expect("utf-8")
}

/// What one run of the stopped-reader scenario showed.
enum Stopped {
    /// The worker had already written so many diagnostics before the shutdown response that
    /// too few were left to fill the pipe: the run proves nothing.
    NotReached { received: usize },
    /// The scenario held. `code` is the exit code, or `None` if the process was still
    /// running at the deadline.
    Held { code: Option<i32> },
}

/// Size of one `publishDiagnostics` message for a document with the long uri below.
const PUBLISH_BYTES: usize = 2000;
/// Unread diagnostics that must remain when the client stops reading: far more than any
/// OS pipe buffer (64 KiB on Linux, up to 64 KiB on macOS).
const MIN_UNREAD_BYTES: usize = 1 << 20;

#[allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed fixture or spawn is a failed test"
)]
/// Open `documents` documents and ask for shutdown in one write, read until the shutdown
/// response, and stop reading. The worker lints the documents while the main loop answers
/// the shutdown, so diagnostics are still queued behind the response.
fn stopped_reader_run(documents: usize) -> Stopped {
    use std::io::Write as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"))
        .arg("lsp")
        .current_dir(support::neutral_dir())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn slopvac");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let child = Arc::new(std::sync::Mutex::new(child));
    // A hung server must not hang the test run: kill it after a while.
    let finished = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let (child, finished) = (Arc::clone(&child), Arc::clone(&finished));
        std::thread::spawn(move || {
            for _ in 0..1800 {
                if finished.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let _ = child.lock().unwrap().kill();
        })
    };

    let mut input = String::new();
    input.push_str(&frame(INITIALIZE));
    input.push_str(&frame(
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
    ));
    let padding = "a".repeat(PUBLISH_BYTES - 100);
    for n in 0..documents {
        let open = format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///{padding}{n}.md","languageId":"markdown","version":1,"text":"x"}}}}}}"#
        );
        input.push_str(&frame(&open));
    }
    input.push_str(&frame(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#));
    // One write, so the shutdown is read right behind the last document.
    stdin.write_all(input.as_bytes()).expect("write requests");
    stdin.flush().expect("flush");

    // Read up to the shutdown response, then stop reading but keep the pipe open.
    let mut received = 0;
    loop {
        let body = read_message(&mut stdout);
        if body.contains("publishDiagnostics") {
            received += 1;
        } else if body.contains(r#""id":2"#) && !body.contains("method") {
            break;
        }
    }
    let unread = documents.saturating_sub(received);
    let outcome = if unread * PUBLISH_BYTES < MIN_UNREAD_BYTES {
        None
    } else {
        stdin
            .write_all(frame(r#"{"jsonrpc":"2.0","method":"exit"}"#).as_bytes())
            .expect("write exit");
        stdin.flush().expect("flush");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            if let Some(status) = child.lock().unwrap().try_wait().expect("wait") {
                break Some(status.code());
            }
            if std::time::Instant::now() > deadline {
                break Some(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    finished.store(true, Ordering::SeqCst);
    let _ = child.lock().unwrap().kill();
    // Reap the child so discarded attempts leave no zombie behind.
    let _ = child.lock().unwrap().wait();
    watchdog.join().unwrap();
    drop((stdin, stdout));
    match outcome {
        None => Stopped::NotReached { received },
        Some(code) => Stopped::Held { code },
    }
}

#[test]
fn lsp_exits_after_shutdown_although_the_client_stopped_reading_stdout() {
    // The scenario needs diagnostics still queued behind the shutdown response. How many
    // are depends on the machine's speed, so grow the load until the run shows they were.
    let mut seen = Vec::new();
    for documents in [1000, 3000, 8000] {
        match stopped_reader_run(documents) {
            Stopped::Held { code } => {
                assert_eq!(code, Some(0), "the process exits while stdout is unread");
                return;
            }
            Stopped::NotReached { received } => seen.push((documents, received)),
        }
    }
    panic!(
        "the stopped-reader scenario was never reached; (documents, diagnostics read before \
         the shutdown response): {seen:?}"
    );
}

#[test]
fn lsp_publishes_findings_from_the_shipped_rules() {
    let open = r##"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///work/doc.md","languageId":"markdown","version":1,"text":"# T\n\nWe leverage it.\n"}}}"##;
    let input = [
        INITIALIZE,
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
        open,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ]
    .map(frame)
    .concat();
    slopvac()
        .arg("lsp")
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "core:prose-inflation.slop-lexicon",
        ));
}

/// The server runs its engine from the project config path, which loads the term-casing
/// rules. One misspelled built-in term must reach the editor once, not once from the engine
/// and once from a second check.
#[test]
fn lsp_reports_a_misspelled_term_exactly_once() {
    let open = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///work/doc.md","languageId":"markdown","version":1,"text":"We use github daily.\n"}}}"#;
    let input = [
        INITIALIZE,
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
        open,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ]
    .map(frame)
    .concat();
    let output = slopvac()
        .arg("lsp")
        .write_stdin(input)
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let stdout = String::from_utf8(output).expect("utf-8");
    assert_eq!(stdout.matches(r#""code":"core:terms.casing""#).count(), 1);
}
