//! The upgrade advice of a refusal: the command of the install channel that owns the running
//! binary, or the releases page when no channel can be proven.
//!
//! [`super::detect`] guesses a channel from the directory layout, which is enough for a report.
//! A command that a refusal tells the user to run must come from evidence that the channel put
//! this binary in place, and it must upgrade that same install, so each check here reads that
//! channel's own record of the install and binds the command to it. Any doubt gets the releases
//! page: a wrong command is worse than no command.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{MAX_RECEIPT_BYTES, WheelTool, dist_info_records, installer_owns, read_text, resolved};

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
/// A message shows no absolute path outside the project, so a command names no such path.
/// A command is named only on proof of ownership, and only when it upgrades this install:
/// - the cargo-dist install receipt lists `exe` among its binaries, the same check that
///   `slopvac self update` makes, and `slopvac` on `PATH` is `exe`, so `slopvac self update`
///   runs this binary (`slopvac self update`);
/// - `exe` is in a Homebrew keg whose `INSTALL_RECEIPT.json` names the `slopvac/tap` tap, and
///   the `brew` on `PATH` is the one of the prefix whose `Cellar` holds that keg;
/// - one wheel `RECORD` lists `exe`, uv's tool receipt at the environment root requires
///   `slopvac`, and the environment sits in the tool store that `uv` uses in this run;
/// - one wheel `RECORD` lists `exe` from `lib/pythonX.Y/site-packages`, the interpreter
///   `bin/pythonX.Y` of that same prefix exists under `cwd` and is Python X.Y, and the command
///   runs that interpreter by its path from `cwd`, so a binary in an inactive environment never
///   gets another one's command.
///
/// Anything else, a mise, uvx or cargo install included, gets [`UpgradeAdvice::Releases`].
#[must_use]
pub fn upgrade_advice(
    exe: &Path,
    cwd: &Path,
    var: &dyn Fn(&str) -> Option<String>,
) -> UpgradeAdvice {
    let exe = &super::strip_verbatim_prefix(exe);
    if installer_owns(exe, var)
        && first_on_path("slopvac", var).is_some_and(|found| same(&found, exe))
    {
        return UpgradeAdvice::Command("slopvac self update".to_owned());
    }
    if homebrew_owns(exe, var) {
        return UpgradeAdvice::Command("brew upgrade slopvac/tap/slopvac".to_owned());
    }
    wheel_command(exe, cwd, var).map_or(UpgradeAdvice::Releases, UpgradeAdvice::Command)
}

/// The first file named `program`, with the platform's executable suffix, in a `PATH`
/// directory: the one a command line that starts with `program` runs.
fn first_on_path(program: &str, var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let path = var("PATH")?;
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path)
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

/// Whether `a` and `b` are the same file once both resolve.
fn same(a: &Path, b: &Path) -> bool {
    resolved(a).is_some_and(|a| Some(a) == resolved(b))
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

/// Whether `exe` is `bin/slopvac` of a `slopvac` keg that Homebrew installed from the tap, and
/// `brew upgrade` on `PATH` upgrades that keg. A directory named `Cellar` proves nothing; the
/// keg's install receipt does. Two Homebrew prefixes can each hold slopvac, so the `brew` on
/// `PATH` must resolve to the `bin/brew` of the prefix whose `Cellar` holds the keg.
fn homebrew_owns(exe: &Path, var: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(keg) = exe.parent().and_then(Path::parent) else {
        return false;
    };
    let Some(formula) = keg.parent() else {
        return false;
    };
    if formula.file_name().is_none_or(|name| name != "slopvac") {
        return false;
    }
    let Some(cellar) = formula.parent() else {
        return false;
    };
    if cellar.file_name().is_none_or(|name| name != "Cellar") {
        return false;
    }
    let Some(text) = read_text(&keg.join("INSTALL_RECEIPT.json"), MAX_RECEIPT_BYTES) else {
        return false;
    };
    if !serde_json::from_str::<KegReceipt>(&text)
        .is_ok_and(|receipt| receipt.source.tap.as_deref() == Some(TAP))
    {
        return false;
    }
    let Some(prefix) = cellar.parent() else {
        return false;
    };
    let brew = format!("brew{}", std::env::consts::EXE_SUFFIX);
    first_on_path("brew", var).is_some_and(|found| same(&found, &prefix.join("bin").join(brew)))
}

/// The command of a wheel install whose `RECORD` lists `exe`, run from `cwd`. More than one
/// record that lists `exe` leaves the owner in doubt, so it gets none.
fn wheel_command(exe: &Path, cwd: &Path, var: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let [record] = <[_; 1]>::try_from(dist_info_records(exe)).ok()?;
    let prefix = exe.parent()?.parent()?;
    if record.tool == WheelTool::Uv {
        return uv_tool_owns(prefix, var).then(|| "uv tool upgrade slopvac".to_owned());
    }
    // The interpreter whose own `site-packages` holds the record, by the name of its `lib`
    // directory. A `bin/python` beside it can be another version, with another `site-packages`.
    let python = prefix.join("bin").join(&record.python);
    if !python.is_file() || !is_python(&python, prefix, &record.python) {
        return None;
    }
    let relative = python
        .strip_prefix(super::strip_verbatim_prefix(cwd))
        .ok()?;
    // A bare name would be looked up on `PATH`, which is the other interpreter.
    let python = Path::new(".").join(relative);
    let python = python.to_string_lossy();
    Some(match record.tool {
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

/// Whether the interpreter at `python`, in the environment at `prefix`, is the Python of `name`,
/// such as `python3.13`, without running it. A link named `python3.13` can lead to a 3.12
/// interpreter, which reads another `site-packages`. In a virtual environment, the `version` or
/// `version_info` of its `pyvenv.cfg` must be that version. The resolved file name must be
/// `name` too, unless it names no `X.Y` version, as `python3` does.
fn is_python(python: &Path, prefix: &Path, name: &str) -> bool {
    let Some(wanted) = name.strip_prefix("python") else {
        return false;
    };
    let Some(target) = resolved(python) else {
        return false;
    };
    let real = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if real != name && real.strip_prefix("python").is_some_and(is_major_minor) {
        return false;
    }
    let cfg = prefix.join("pyvenv.cfg");
    if cfg.exists() {
        let Some(text) = read_text(&cfg, MAX_RECEIPT_BYTES) else {
            return false;
        };
        return venv_version(&text).is_some_and(|version| version == wanted);
    }
    real == name
}

/// Whether `text` is a `X.Y` version.
fn is_major_minor(text: &str) -> bool {
    text.split_once('.').is_some_and(|(major, minor)| {
        [major, minor]
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
    })
}

/// The `X.Y` version that a `pyvenv.cfg` records in `version` (venv) or `version_info` (uv and
/// virtualenv). A file that records both with different versions gives `None`.
fn venv_version(text: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !matches!(key.trim(), "version" | "version_info") {
            continue;
        }
        let mut parts = value.trim().split('.');
        let version = format!("{}.{}", parts.next()?, parts.next()?);
        if !is_major_minor(&version) || found.as_ref().is_some_and(|f| *f != version) {
            return None;
        }
        found = Some(version);
    }
    found
}

/// Whether `env` is the `uv tool` environment of slopvac in the store that `uv tool upgrade`
/// reads in this run: its receipt requires `slopvac`, it is the store's `slopvac` directory,
/// and the store is the one `UV_TOOL_DIR` or uv's default names.
fn uv_tool_owns(env: &Path, var: &dyn Fn(&str) -> Option<String>) -> bool {
    if env.file_name().is_none_or(|name| name != "slopvac") {
        return false;
    }
    let receipt = read_text(&env.join("uv-receipt.toml"), MAX_RECEIPT_BYTES).unwrap_or_default();
    if !uv_receipt_names_slopvac(&receipt) {
        return false;
    }
    let (Some(store), Some(current)) = (env.parent(), uv_tool_dir(var)) else {
        return false;
    };
    resolved(store).is_some_and(|store| Some(store) == resolved(&current))
}

/// The tool store that `uv tool` uses: `UV_TOOL_DIR`, else `tools` in uv's data directory.
fn uv_tool_dir(var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = set("UV_TOOL_DIR") {
        return Some(dir);
    }
    let data = if cfg!(windows) {
        set("APPDATA").map(|dir| dir.join("uv/data"))
    } else {
        set("XDG_DATA_HOME")
            .filter(|dir| dir.is_absolute())
            .or_else(|| set("HOME").map(|home| home.join(".local/share")))
            .map(|dir| dir.join("uv"))
    };
    data.map(|dir| dir.join("tools"))
}

/// The parts of uv's tool receipt that the check reads.
#[derive(Debug, Deserialize)]
struct UvReceipt {
    tool: UvTool,
}

#[derive(Debug, Deserialize)]
struct UvTool {
    #[serde(default)]
    requirements: Vec<UvRequirement>,
}

/// One requirement of a uv tool: a table with a `name`, or a PEP 508 string.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum UvRequirement {
    Table { name: String },
    Text(String),
}

/// Whether uv's tool receipt `text` lists `slopvac` under `requirements` in its `[tool]` table,
/// by name after PEP 503 normalisation. A receipt that is not valid TOML, a duplicate key
/// included, reads as no.
fn uv_receipt_names_slopvac(text: &str) -> bool {
    let Ok(receipt) = toml::from_str::<UvReceipt>(text) else {
        return false;
    };
    receipt
        .tool
        .requirements
        .iter()
        .filter_map(|requirement| match requirement {
            UvRequirement::Table { name } => Some(name.clone()),
            UvRequirement::Text(text) => requirement_name(text),
        })
        .any(|name| normalised(&name) == "slopvac")
}

/// The package name at the start of a PEP 508 requirement, such as `slopvac>=3`.
fn requirement_name(text: &str) -> Option<String> {
    let name: String = text
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
        .collect();
    (!name.is_empty()).then_some(name)
}

/// `name` normalised as PEP 503 does: lower case, each run of `-`, `_` and `.` as one `-`.
fn normalised(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if "-_.".contains(c) {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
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
    const UV_RECEIPT: &str = "[tool]\nrequirements = [{ name = \"slopvac\" }]\nentrypoints = [\n    { name = \"slopvac\", install-path = \"/home/u/.local/bin/slopvac\", from = \"slopvac\" },\n]\n";

    fn none(_: &str) -> Option<String> {
        None
    }

    /// The variables `pairs`, and no other.
    fn vars(pairs: Vec<(&'static str, String)>) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone())
        }
    }

    /// A wheel environment at `root` for `python`, such as `python3.13`, whose `RECORD` lists
    /// `bin/slopvac`, written by `installer`.
    fn wheel_env_for(root: &Path, python: &str, installer: &str) -> PathBuf {
        let info = root.join(format!(
            "lib/{python}/site-packages/slopvac-3.0.0.dist-info"
        ));
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("RECORD"), LISTS_EXE).unwrap();
        std::fs::write(info.join("INSTALLER"), installer).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin/slopvac");
        std::fs::write(&exe, "").unwrap();
        exe
    }

    fn wheel_env(root: &Path, installer: &str) -> PathBuf {
        wheel_env_for(root, "python3.13", installer)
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

    /// An installer receipt under `root/cfg` for `prefix` in `layout` that lists `binaries`, and
    /// the binary it places, which exists.
    fn installer(root: &Path, layout: &str, binaries: &[&str]) -> PathBuf {
        let prefix = root.join("home/.cargo");
        let json = serde_json::json!({
            "binaries": binaries,
            "install_layout": layout,
            "install_prefix": prefix,
            "source": {"app_name": "slopvac"},
        });
        let dir = root.join("cfg/slopvac");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("slopvac-receipt.json"), json.to_string()).unwrap();
        let bin = if layout == "flat" {
            prefix
        } else {
            prefix.join("bin")
        };
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(format!("slopvac{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&exe, "").unwrap();
        exe
    }

    /// The variables of a run whose receipts sit under `root/cfg` and whose `PATH` is `path`.
    fn installer_vars(root: &Path, path: &[&Path]) -> impl Fn(&str) -> Option<String> + use<> {
        let path = std::env::join_paths(path)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let cfg = root.join("cfg").display().to_string();
        vars(vec![
            ("XDG_CONFIG_HOME", cfg.clone()),
            ("LOCALAPPDATA", cfg),
            ("PATH", path),
        ])
    }

    #[rstest::rstest]
    #[case::flat("flat")]
    #[case::cargo_home("cargo-home")]
    #[case::hierarchical("hierarchical")]
    fn an_installer_receipt_that_lists_the_binary_first_on_path_gives_self_update(
        #[case] layout: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let exe = installer(tmp.path(), layout, &["slopvac"]);
        let var = installer_vars(tmp.path(), &[exe.parent().unwrap()]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("slopvac self update")
        );
    }

    #[rstest::rstest]
    #[case::no_binary(&[])]
    #[case::another_binary(&["slopvac-lsp"])]
    fn an_installer_receipt_that_does_not_list_the_binary_gives_the_releases_page(
        #[case] binaries: &[&str],
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let exe = installer(tmp.path(), "cargo-home", binaries);
        let var = installer_vars(tmp.path(), &[exe.parent().unwrap()]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
    }

    #[test]
    fn an_installer_receipt_for_another_layout_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        // The receipt says the binaries sit in the prefix, but this one is in `prefix/bin`.
        let exe = installer(tmp.path(), "cargo-home", &["slopvac"]);
        let receipt = tmp.path().join("cfg/slopvac/slopvac-receipt.json");
        let text = std::fs::read_to_string(&receipt).unwrap();
        std::fs::write(&receipt, text.replace("cargo-home", "flat")).unwrap();
        let var = installer_vars(tmp.path(), &[exe.parent().unwrap()]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
    }

    /// A receipt that names the prefix through a symlink owns the resolved binary, for
    /// `slopvac self update` (`detect`) and for the advice alike.
    #[cfg(unix)]
    #[test]
    fn an_installer_receipt_with_a_symlinked_prefix_owns_the_binary_for_both_checks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = installer(&root, "cargo-home", &["slopvac"]);
        let link = root.join("link");
        std::os::unix::fs::symlink(root.join("home/.cargo"), &link).unwrap();
        let receipt = root.join("cfg/slopvac/slopvac-receipt.json");
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
        json["install_prefix"] = serde_json::json!(link);
        std::fs::write(&receipt, json.to_string()).unwrap();
        let var = installer_vars(&root, &[&link.join("bin")]);
        assert_eq!(
            super::super::detect(&exe, &var),
            super::super::InstallMethod::Installer
        );
        assert_eq!(
            upgrade_advice(&exe, &root, &var),
            command("slopvac self update")
        );
    }

    #[test]
    fn another_slopvac_first_on_path_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = installer(tmp.path(), "cargo-home", &["slopvac"]);
        let other = tmp.path().join("other/bin");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join(format!("slopvac{}", std::env::consts::EXE_SUFFIX)),
            "",
        )
        .unwrap();
        let var = installer_vars(tmp.path(), &[&other, exe.parent().unwrap()]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
        let var = installer_vars(tmp.path(), &[&other]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
    }

    const TAP_RECEIPT: &str = r#"{"source":{"tap":"slopvac/tap","spec":"stable"}}"#;

    /// The `brew` of the Homebrew prefix `root`, and the directory that holds it.
    fn brew(root: &Path) -> PathBuf {
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            bin.join(format!("brew{}", std::env::consts::EXE_SUFFIX)),
            "",
        )
        .unwrap();
        bin
    }

    /// The variables of a run whose `PATH` is `path`.
    fn path_vars(path: &[&Path]) -> impl Fn(&str) -> Option<String> + use<> {
        let path = std::env::join_paths(path)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        vars(vec![("PATH", path)])
    }

    #[test]
    fn a_keg_from_the_tap_gives_brew_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = keg(tmp.path(), "slopvac", Some(TAP_RECEIPT));
        let var = path_vars(&[&brew(tmp.path())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("brew upgrade slopvac/tap/slopvac")
        );
        // No `brew` on `PATH` runs no upgrade.
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    /// slopvac in an Intel and an ARM Homebrew: `brew upgrade` is named only when the first
    /// `brew` on `PATH` is the one of the prefix whose `Cellar` holds the running keg.
    #[test]
    fn a_keg_gets_brew_upgrade_only_from_the_brew_of_its_own_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let intel = tmp.path().join("usr/local");
        let arm = tmp.path().join("opt/homebrew");
        let intel_exe = keg(&intel, "slopvac", Some(TAP_RECEIPT));
        let arm_exe = keg(&arm, "slopvac", Some(TAP_RECEIPT));
        let intel_first = path_vars(&[&brew(&intel), &brew(&arm)]);
        let arm_first = path_vars(&[&brew(&arm), &brew(&intel)]);
        let upgrade = command("brew upgrade slopvac/tap/slopvac");
        assert_eq!(
            upgrade_advice(&arm_exe, tmp.path(), &intel_first),
            UpgradeAdvice::Releases
        );
        assert_eq!(upgrade_advice(&arm_exe, tmp.path(), &arm_first), upgrade);
        assert_eq!(
            upgrade_advice(&intel_exe, tmp.path(), &arm_first),
            UpgradeAdvice::Releases
        );
        assert_eq!(
            upgrade_advice(&intel_exe, tmp.path(), &intel_first),
            upgrade
        );
    }

    /// Intel Homebrew links `bin/brew` to `Homebrew/bin/brew`; a `PATH` directory that links to
    /// the prefix's `bin` finds the same `brew`.
    #[cfg(unix)]
    #[test]
    fn a_linked_brew_of_the_kegs_prefix_gives_brew_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let prefix = tmp.path().join("usr/local");
        let exe = keg(&prefix, "slopvac", Some(TAP_RECEIPT));
        let repo = prefix.join("Homebrew/bin");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("brew"), "").unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::os::unix::fs::symlink(repo.join("brew"), prefix.join("bin/brew")).unwrap();
        let shim = tmp.path().join("shim");
        std::os::unix::fs::symlink(prefix.join("bin"), &shim).unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &path_vars(&[&shim])),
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
        let var = path_vars(&[&brew(tmp.path())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
    }

    /// A `uv tool` environment of slopvac in the store `tools`, with `receipt` as its receipt.
    fn uv_tool(tools: &Path, receipt: &str) -> PathBuf {
        let env = tools.join("slopvac");
        let exe = wheel_env(&env, "uv\n");
        std::fs::write(env.join("uv-receipt.toml"), receipt).unwrap();
        exe
    }

    #[test]
    fn a_uv_tool_environment_in_the_current_store_gives_uv_tool_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("tools");
        let exe = uv_tool(&tools, UV_RECEIPT);
        let var = vars(vec![("UV_TOOL_DIR", tools.display().to_string())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("uv tool upgrade slopvac")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn the_default_uv_store_is_under_the_data_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = uv_tool(&tmp.path().join("data/uv/tools"), UV_RECEIPT);
        let data = tmp.path().join("data").display().to_string();
        let var = vars(vec![("XDG_DATA_HOME", data)]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("uv tool upgrade slopvac")
        );
        let home = tmp.path().join("home");
        let exe = uv_tool(&home.join(".local/share/uv/tools"), UV_RECEIPT);
        let var = vars(vec![("HOME", home.display().to_string())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("uv tool upgrade slopvac")
        );
    }

    #[test]
    fn a_uv_tool_environment_in_another_store_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = uv_tool(&tmp.path().join("tools"), UV_RECEIPT);
        let other = tmp.path().join("other-tools");
        std::fs::create_dir_all(&other).unwrap();
        let var = vars(vec![("UV_TOOL_DIR", other.display().to_string())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    #[rstest::rstest]
    #[case::empty_tool("[tool]\n")]
    #[case::another_requirement("[tool]\nrequirements = [{ name = \"ruff\" }]\n")]
    #[case::requirement_in_another_table("[other]\nrequirements = [{ name = \"slopvac\" }]\n")]
    #[case::name_in_a_comment("[tool]\nrequirements = [] # { name = \"slopvac\" }\n")]
    #[case::corrupt("[tool\nrequirements = [{ name = \"slopvac\" }]\n")]
    #[case::another_package("[tool]\nrequirements = [{ name = \"slopvac-extra\" }]\n")]
    #[case::unclosed("[tool]\nrequirements = [{ name = \"slopvac\" }\n")]
    #[case::duplicate_key(
        "[tool]\nrequirements = [{ name = \"slopvac\" }]\nrequirements = [{ name = \"ruff\" }]\n"
    )]
    #[case::duplicate_table("[tool]\nrequirements = [{ name = \"slopvac\" }]\n[tool]\n")]
    fn a_uv_receipt_that_does_not_name_slopvac_gives_the_releases_page(#[case] receipt: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("tools");
        let exe = uv_tool(&tools, receipt);
        let var = vars(vec![("UV_TOOL_DIR", tools.display().to_string())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            UpgradeAdvice::Releases
        );
    }

    #[rstest::rstest]
    #[case::table(
        "[tool]\nrequirements = [\n    { name = \"ruff\" },\n    { name = \"SlopVac\", extras = [\"a\"] },\n]\n"
    )]
    #[case::string("[tool]\nrequirements = [\"slopvac>=3\"]\n")]
    #[case::literal_string("[tool]\nrequirements = ['slopvac']\n")]
    fn a_uv_receipt_that_names_slopvac_among_its_requirements_gives_uv_tool_upgrade(
        #[case] receipt: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("tools");
        let exe = uv_tool(&tools, receipt);
        let var = vars(vec![("UV_TOOL_DIR", tools.display().to_string())]);
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &var),
            command("uv tool upgrade slopvac")
        );
    }

    #[test]
    fn a_pip_environment_runs_its_own_interpreter() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env(&env, "pip\n");
        std::fs::write(env.join("bin/python3.13"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("./venv/bin/python3.13 -m pip install --upgrade slopvac")
        );
    }

    #[test]
    fn an_interpreter_of_another_python_than_the_record_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        // A Python 3.13 wheel, with the environment's interpreters at 3.12.
        let exe = wheel_env_for(&env, "python3.13", "pip\n");
        std::fs::write(env.join("bin/python"), "").unwrap();
        std::fs::write(env.join("bin/python3.12"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    /// A stale 3.13 `RECORD` beside a `bin/python3.13` that links to the environment's 3.12
    /// interpreter: the interpreter reads the 3.12 `site-packages`, so it does not own the record.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::venv(Some("home = /usr/bin\nversion = 3.12.4\n"))]
    #[case::uv_venv(Some("home = /usr/bin\nversion_info = 3.12.4\n"))]
    #[case::plain_prefix(None)]
    fn an_interpreter_link_to_another_python_gives_the_releases_page(#[case] cfg: Option<&str>) {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env_for(&env, "python3.13", "pip\n");
        if let Some(cfg) = cfg {
            std::fs::write(env.join("pyvenv.cfg"), cfg).unwrap();
        }
        std::fs::write(env.join("bin/python3.12"), "").unwrap();
        std::os::unix::fs::symlink("python3.12", env.join("bin/python3.13")).unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    /// A venv's `bin/python3.13` that links to a base `python3` names no version, so the
    /// `pyvenv.cfg` version decides.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::same("version = 3.13.1\n", true)]
    #[case::other("version = 3.12.4\n", false)]
    #[case::disagreeing("version = 3.13.1\nversion_info = 3.12.4\n", false)]
    fn a_venv_version_decides_for_an_interpreter_link_without_a_version(
        #[case] cfg: &str,
        #[case] owns: bool,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env_for(&env, "python3.13", "pip\n");
        std::fs::write(env.join("pyvenv.cfg"), cfg).unwrap();
        let base = tmp.path().join("base/bin");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("python3"), "").unwrap();
        std::os::unix::fs::symlink(base.join("python3"), env.join("bin/python3.13")).unwrap();
        let expected = if owns {
            command("./venv/bin/python3.13 -m pip install --upgrade slopvac")
        } else {
            UpgradeAdvice::Releases
        };
        assert_eq!(upgrade_advice(&exe, tmp.path(), &none), expected);
    }

    #[test]
    fn two_records_that_list_the_binary_give_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join(".local");
        wheel_env_for(&env, "python3.12", "pip\n");
        let exe = wheel_env_for(&env, "python3.13", "pip\n");
        std::fs::write(env.join("bin/python3.12"), "").unwrap();
        std::fs::write(env.join("bin/python3.13"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            UpgradeAdvice::Releases
        );
    }

    #[test]
    fn an_interpreter_outside_the_working_directory_gives_the_releases_page() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join("venv");
        let exe = wheel_env(&env, "pip\n");
        std::fs::write(env.join("bin/python3.13"), "").unwrap();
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
        std::fs::write(env.join("bin/python3.13"), "").unwrap();
        assert_eq!(
            upgrade_advice(&exe, tmp.path(), &none),
            command("uv pip install --python ./venv/bin/python3.13 --upgrade slopvac")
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
