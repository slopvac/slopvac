//! The upgrade advice of a refusal: the command of the install channel that owns the running
//! binary, or the releases page when no channel can be proven.
//!
//! [`super::detect`] guesses a channel from the directory layout, which is enough for a report.
//! A command that a refusal tells the user to run must come from evidence that the channel put
//! this binary in place, so each check here reads that channel's own record of the install.

use std::path::Path;

use serde::Deserialize;

use super::{MAX_RECEIPT_BYTES, WheelTool, dist_info_tool, read_text, receipt_owns};

/// How to upgrade the running binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeAdvice {
    /// The command that upgrades this install, from the record of the channel that owns it.
    Command(String),
    /// No channel is proven to own the binary: get a release from [`super::RELEASES_URL`].
    Releases,
}

/// The upgrade advice for the binary at `exe`, the resolved path of the running executable, in
/// a run whose resolved working directory is `cwd`. `var` reads the environment.
///
/// A command is named only on proof of ownership:
/// - the cargo-dist install receipt names `exe` (`slopvac self update`);
/// - `exe` is in a Homebrew keg whose `INSTALL_RECEIPT.json` names the `slopvac/tap` tap;
/// - the wheel's `RECORD` lists `exe` and uv's tool receipt sits at the environment root;
/// - the wheel's `RECORD` lists `exe` and an interpreter sits next to it, under `cwd`, and the
///   command runs that interpreter by its path from `cwd`, so a binary in an inactive
///   environment never gets another one's command. A message shows no absolute path outside
///   the project, so an interpreter outside `cwd` cannot be named and gets the releases page.
///
/// Anything else, a mise, uvx or cargo install included, gets [`UpgradeAdvice::Releases`].
#[must_use]
pub fn upgrade_advice(
    exe: &Path,
    cwd: &Path,
    var: &dyn Fn(&str) -> Option<String>,
) -> UpgradeAdvice {
    let exe = &super::strip_verbatim_prefix(exe);
    if receipt_owns(exe, var) {
        return UpgradeAdvice::Command("slopvac self update".to_owned());
    }
    if homebrew_owns(exe) {
        return UpgradeAdvice::Command("brew upgrade slopvac/tap/slopvac".to_owned());
    }
    wheel_command(exe, cwd).map_or(UpgradeAdvice::Releases, UpgradeAdvice::Command)
}

/// The tap that publishes the slopvac formula.
const TAP: &str = "slopvac/tap";

/// The parts of a Homebrew keg's `INSTALL_RECEIPT.json` that the check reads.
#[derive(Debug, Deserialize)]
struct KegReceipt {
    source: KegSource,
}

#[derive(Debug, Deserialize)]
struct KegSource {
    tap: Option<String>,
}

/// Whether `exe` is `bin/slopvac` of a `slopvac` keg that Homebrew installed from the tap. A
/// directory named `Cellar` proves nothing; the keg's install receipt does.
fn homebrew_owns(exe: &Path) -> bool {
    let Some(keg) = exe.parent().and_then(Path::parent) else {
        return false;
    };
    let formula = keg.parent().and_then(Path::file_name);
    if formula.is_none_or(|name| name != "slopvac") {
        return false;
    }
    let Some(text) = read_text(&keg.join("INSTALL_RECEIPT.json"), MAX_RECEIPT_BYTES) else {
        return false;
    };
    serde_json::from_str::<KegReceipt>(&text)
        .is_ok_and(|receipt| receipt.source.tap.as_deref() == Some(TAP))
}

/// The command of a wheel install whose `RECORD` lists `exe`, run from `cwd`.
fn wheel_command(exe: &Path, cwd: &Path) -> Option<String> {
    let tool = dist_info_tool(exe)?;
    if tool == WheelTool::Uv {
        return Some("uv tool upgrade slopvac".to_owned());
    }
    let python = exe.parent()?.join("python");
    if !python.is_file() {
        return None;
    }
    let relative = python
        .strip_prefix(super::strip_verbatim_prefix(cwd))
        .ok()?;
    // A bare name would be looked up on `PATH`, which is the other interpreter.
    let python = Path::new(".").join(relative);
    let python = python.to_string_lossy();
    Some(match tool {
        WheelTool::UvPip => command_line(&[
            "uv",
            "pip",
            "install",
            "--python",
            &python,
            "--upgrade",
            "slopvac",
        ]),
        WheelTool::Pip | WheelTool::Uv | WheelTool::Uvx => {
            command_line(&[&python, "-m", "pip", "install", "--upgrade", "slopvac"])
        }
    })
}

/// `argv` as one POSIX shell command line.
fn command_line(argv: &[&str]) -> String {
    argv.iter()
        .map(|word| shell_word(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `word` as one POSIX shell word: as it is when it holds only safe characters, else in single
/// quotes.
fn shell_word(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%,=".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const LISTS_EXE: &str = "../../../bin/slopvac,sha256=y,99\n";

    fn none(_: &str) -> Option<String> {
        None
    }

    /// A wheel environment at `root` whose `RECORD` lists `bin/slopvac`, written by `installer`.
    fn wheel_env(root: &Path, installer: &str) -> PathBuf {
        let info = root.join("lib/python3.13/site-packages/slopvac-3.0.0.dist-info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("RECORD"), LISTS_EXE).unwrap();
        std::fs::write(info.join("INSTALLER"), installer).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin/slopvac");
        std::fs::write(&exe, "").unwrap();
        exe
    }

    fn keg(root: &Path, formula: &str, receipt: Option<&str>) -> PathBuf {
        let keg = root.join("Cellar").join(formula).join("3.0.0");
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        if let Some(receipt) = receipt {
            std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
        }
        keg.join("bin/slopvac")
    }

    fn command(text: &str) -> UpgradeAdvice {
        UpgradeAdvice::Command(text.to_owned())
    }

    #[test]
    fn the_installer_receipt_gives_self_update() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("home/.cargo");
        super::super::tests::write_receipt(&tmp.path().join("cfg/slopvac"), &prefix, "slopvac");
        let cfg = tmp.path().join("cfg").display().to_string();
        let var = move |name: &str| (name == "XDG_CONFIG_HOME").then(|| cfg.clone());
        assert_eq!(
            upgrade_advice(&prefix.join("bin/slopvac"), tmp.path(), &var),
            command("slopvac self update")
        );
    }

    #[test]
    fn a_keg_from_the_tap_gives_brew_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = keg(
            tmp.path(),
            "slopvac",
            Some(r#"{"source":{"tap":"slopvac/tap","spec":"stable"}}"#),
        );
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("brew upgrade slopvac/tap/slopvac")
        );
    }

    #[rstest::rstest]
    #[case::no_receipt("slopvac", None)]
    #[case::another_tap("slopvac", Some(r#"{"source":{"tap":"someone/tap"}}"#))]
    #[case::no_tap("slopvac", Some(r#"{"source":{"path":"/x.rb"}}"#))]
    #[case::another_formula("other", Some(r#"{"source":{"tap":"slopvac/tap"}}"#))]
    #[case::corrupt_receipt("slopvac", Some("{nope"))]
    fn a_cellar_without_the_taps_receipt_gives_the_releases_page(
        #[case] formula: &str,
        #[case] receipt: Option<&str>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let exe = keg(tmp.path(), formula, receipt);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    #[test]
    fn a_uv_tool_environment_gives_uv_tool_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("tools/slopvac");
        let exe = wheel_env(&env, "uv\n");
        std::fs::write(env.join("uv-receipt.toml"), "[tool]\n").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("uv tool upgrade slopvac")
        );
    }

    #[test]
    fn a_pip_environment_runs_its_own_interpreter() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env(&env, "pip\n");
        std::fs::write(env.join("bin/python"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("./venv/bin/python -m pip install --upgrade slopvac")
        );
    }

    #[test]
    fn an_interpreter_outside_the_working_directory_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env(&env, "pip\n");
        std::fs::write(env.join("bin/python"), "").unwrap();
        let project = tmp.path().join("project");
        assert_eq!(
            upgrade_advice(&exe, &project, &none),
            UpgradeAdvice::Releases
        );
    }

    #[test]
    fn a_uv_pip_environment_names_its_interpreter_to_uv() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env(&env, "uv\n");
        std::fs::write(env.join("bin/python"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("uv pip install --python ./venv/bin/python --upgrade slopvac")
        );
    }

    #[test]
    fn a_pip_record_without_an_interpreter_beside_the_binary_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = wheel_env(&tmp.path().join(".local"), "pip\n");
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    #[test]
    fn an_interpreter_beside_a_binary_no_record_lists_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        std::fs::create_dir_all(env.join("bin")).unwrap();
        std::fs::write(env.join("pyvenv.cfg"), "").unwrap();
        std::fs::write(env.join("bin/python"), "").unwrap();
        assert_eq!(
            upgrade_advice(&env.join("bin/slopvac"), tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    #[rstest::rstest]
    #[case::mise("/home/u/.local/share/mise/installs/slopvac/3.0.0/bin/slopvac")]
    #[case::uvx("/home/u/.cache/uv/archive-v0/abc/bin/slopvac")]
    #[case::cargo("/home/u/.cargo/bin/slopvac")]
    #[case::unknown("/opt/tools/slopvac")]
    fn a_layout_without_a_record_gives_the_releases_page(#[case] exe: &str) {
        assert_eq!(
            upgrade_advice(Path::new(exe), Path::new("/home/u"), &none),
            UpgradeAdvice::Releases
        );
    }

    #[rstest::rstest]
    #[case::plain("./venv/bin/python", "./venv/bin/python")]
    #[case::space("./my venv/bin/python", "'./my venv/bin/python'")]
    #[case::quote("./it's/python", r"'./it'\''s/python'")]
    fn an_interpreter_path_is_one_shell_word(#[case] path: &str, #[case] word: &str) {
        assert_eq!(shell_word(path), word);
    }
}
