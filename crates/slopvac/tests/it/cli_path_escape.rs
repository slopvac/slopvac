//! A path or config text that holds a control character reaches the terminal escaped, in the
//! messages of `init`, `terms`, `setup`, `prime` and `plugins new`. A backslash in a name is
//! escaped once.

use std::fs;
use std::path::Path;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

use crate::stderr_mode;

/// A name with a terminal title sequence in it.
const ESC_RAW: &str = "a\u{1b}]0;x\u{7}b";
const ESC_SAFE: &str = "a\\u{1b}]0;x\\u{7}b";

/// Run `slopvac <args>` in `dir` and return (stdout, stderr), after checking that neither holds
/// a raw ESC or BEL.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn slopvac(dir: &Path, args: &[&str]) -> (String, String) {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "SLOPVAC_RST_CONVERTER",
    ] {
        cmd = cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd = cmd.env_remove(var);
    }
    let assert = cmd
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(30))
        .args(args)
        .assert();
    let out = assert.get_output();
    let text = |bytes: &[u8]| {
        let text = String::from_utf8(bytes.to_vec()).expect("utf8");
        assert!(!text.contains('\u{1b}'), "raw ESC in {text:?}");
        assert!(!text.contains('\u{7}'), "raw BEL in {text:?}");
        text
    };
    (text(&out.stdout), text(&out.stderr))
}

#[test]
fn init_writes_an_escaped_name_on_stdout() {
    let dir = tempfile::tempdir().expect("dir");
    let file = format!("{ESC_RAW}.toml");
    let (out, _) = slopvac(dir.path(), &["init", "--skip-agents", "--path", &file]);
    assert!(
        out.starts_with(&format!("wrote {ESC_SAFE}.toml\n")),
        "{out}"
    );
}

#[test]
fn init_refuses_a_directory_with_an_escaped_name() {
    let dir = tempfile::tempdir().expect("dir");
    fs::create_dir(dir.path().join(ESC_RAW)).expect("mkdir");
    let (_, err) = slopvac(dir.path(), &["init", "--skip-agents", "--path", ESC_RAW]);
    assert_eq!(
        err,
        format!("error[usage]: --path {ESC_SAFE} is a directory.\n")
    );
}

#[test]
fn init_names_an_unwritable_file_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    fs::write(dir.path().join("blocker"), "x").expect("write");
    let file = format!("blocker/{ESC_RAW}.toml");
    let (_, err) = slopvac(dir.path(), &["init", "--skip-agents", "--path", &file]);
    assert!(err.contains(&format!("{ESC_SAFE}.toml")), "{err}");
}

#[test]
fn terms_names_a_bad_file_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    let file = format!("{ESC_RAW}.toml");
    fs::write(dir.path().join(&file), "not = [valid").expect("write");
    let (_, err) = slopvac(dir.path(), &["terms", "list", "--files", &file]);
    assert!(
        err.starts_with(&format!("error[terms-parse]: cannot parse {ESC_SAFE}.toml")),
        "{err}"
    );
}

#[test]
fn setup_names_a_malformed_steering_file_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    fs::create_dir(dir.path().join(ESC_RAW)).expect("mkdir");
    fs::write(
        dir.path().join(ESC_RAW).join("AGENTS.md"),
        "<!-- slopvac:begin -->\n",
    )
    .expect("write");
    let (_, err) = slopvac(dir.path(), &["setup", "agents", "--root", ESC_RAW]);
    assert!(
        err.starts_with(&format!(
            "error[steering-malformed]: malformed or ambiguous slopvac markers in {ESC_SAFE}/AGENTS.md;"
        )),
        "{err}"
    );
}

#[test]
fn prime_names_a_missing_config_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    let file = format!("{ESC_RAW}.toml");
    let (_, err) = slopvac(dir.path(), &["prime", "--config", &file]);
    assert_eq!(
        err,
        format!("error[config-io]: cannot read {ESC_SAFE}.toml: no such file\n")
    );
}

/// `link/../x.toml` reads the parent of the link's target, outside the project. The error names
/// the file the read reached, so a missing external file is not labelled as a project file.
#[cfg(unix)]
#[test]
fn prime_labels_a_config_behind_a_link_by_where_the_read_lands() {
    let top = tempfile::tempdir().expect("dir");
    let project = top.path().join("project");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::create_dir_all(top.path().join("outside/inner")).expect("outside");
    std::os::unix::fs::symlink(top.path().join("outside/inner"), project.join("link"))
        .expect("link");
    let (_, err) = slopvac(&project, &["prime", "--config", "link/../x.toml"]);
    assert_eq!(
        err,
        "error[config-io]: cannot read <external>/x.toml: no such file\n"
    );
}

#[test]
fn a_backslash_in_a_name_is_escaped_once() {
    let dir = tempfile::tempdir().expect("dir");
    let (_, err) = slopvac(dir.path(), &["prime", "--config", "a\\b.toml"]);
    assert_eq!(
        err,
        "error[config-io]: cannot read a\\\\b.toml: no such file\n"
    );
}

#[test]
fn plugins_new_names_an_existing_directory_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    let target = format!("d{ESC_RAW}");
    let (out, _) = slopvac(dir.path(), &["plugins", "new", "foo", "--dir", &target]);
    assert!(out.starts_with(&format!("wrote d{ESC_SAFE}/")), "{out}");
    let (_, err) = slopvac(dir.path(), &["plugins", "new", "foo", "--dir", &target]);
    assert!(
        err.contains(&format!("d{ESC_SAFE} already exists")),
        "{err}"
    );
}

#[test]
fn doctor_names_a_config_file_escaped() {
    let dir = tempfile::tempdir().expect("dir");
    let file = format!("{ESC_RAW}.toml");
    fs::write(dir.path().join(&file), "schema_version = 3\n").expect("write");
    let (out, _) = slopvac(dir.path(), &["doctor", "--config", &file]);
    assert!(out.contains(&format!("{ESC_SAFE}.toml")), "{out}");
}

#[test]
fn plugins_validate_escapes_a_backslash_once() {
    let dir = tempfile::tempdir().expect("dir");
    fs::create_dir(dir.path().join("a\\b")).expect("mkdir");
    let (out, err) = slopvac(dir.path(), &["plugins", "validate", "a\\b"]);
    let both = format!("{out}{err}");
    assert!(both.contains("error[plugin-invalid]: a\\\\b: "), "{both}");
}

/// `rules --config` refuses a missing file under its escaped name: the severity loader builds
/// this message, apart from the lint engine.
#[test]
fn rules_refuses_a_missing_config_with_an_escaped_name() {
    let dir = tempfile::tempdir().expect("dir");
    let file = format!("{ESC_RAW}.toml");
    let (_, err) = slopvac(dir.path(), &["rules", "--config", &file]);
    assert!(
        err.contains(&format!(
            "error[config-not-found]: --config {ESC_SAFE}.toml"
        )),
        "{err}"
    );
}

#[test]
fn setup_status_lines_escape_the_root() {
    let dir = tempfile::tempdir().expect("dir");
    fs::create_dir(dir.path().join(ESC_RAW)).expect("mkdir");
    let (out, _) = slopvac(dir.path(), &["setup", "agents", "--root", ESC_RAW]);
    assert!(
        out.contains(&format!("updated {ESC_SAFE}/AGENTS.md")),
        "{out}"
    );
}

#[test]
fn setup_escapes_a_malformed_config_once_and_keeps_its_layout() {
    let dir = tempfile::tempdir().expect("dir");
    fs::create_dir(dir.path().join(ESC_RAW)).expect("mkdir");
    fs::write(
        dir.path().join(ESC_RAW).join("slopvac.toml"),
        "schema_version = 3\n\n[categories]\n\"no\\u001bpe\" = \"off\"\n",
    )
    .expect("write");
    let (_, err) = slopvac(dir.path(), &["setup", "agents", "--root", ESC_RAW]);
    assert!(
        err.starts_with("error[config-invalid-value]: `no\u{241b}pe` is not a valid rule"),
        "{err}"
    );
    assert!(err.contains("\n --> slopvac.toml:4:1\n  |\n"), "{err}");
    assert!(err.contains("4 | \"no\\\\u001bpe\" = \"off\"\n"), "{err}");
}
