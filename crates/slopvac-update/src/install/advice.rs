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

use super::{MAX_RECEIPT_BYTES, WheelTool, dist_info_records, read_text, receipt_dir};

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
/// - the cargo-dist install receipt lists `exe` among its binaries, and `slopvac` on `PATH` is
///   `exe`, so `slopvac self update` runs this binary (`slopvac self update`);
/// - `exe` is in a Homebrew keg whose `INSTALL_RECEIPT.json` names the `slopvac/tap` tap;
/// - one wheel `RECORD` lists `exe`, uv's tool receipt at the environment root requires
///   `slopvac`, and the environment sits in the tool store that `uv` uses in this run;
/// - one wheel `RECORD` lists `exe` from `lib/pythonX.Y/site-packages`, the interpreter
///   `bin/pythonX.Y` of that same prefix exists under `cwd`, and the command runs that
///   interpreter by its path from `cwd`, so a binary in an inactive environment never gets
///   another one's command.
///
/// Anything else, a mise, uvx or cargo install included, gets [`UpgradeAdvice::Releases`].
#[must_use]
pub fn upgrade_advice(
    exe: &Path,
    cwd: &Path,
    var: &dyn Fn(&str) -> Option<String>,
) -> UpgradeAdvice {
    let exe = &super::strip_verbatim_prefix(exe);
    if installer_owns(exe, var) && first_on_path(exe, var) {
        return UpgradeAdvice::Command("slopvac self update".to_owned());
    }
    if homebrew_owns(exe) {
        return UpgradeAdvice::Command("brew upgrade slopvac/tap/slopvac".to_owned());
    }
    wheel_command(exe, cwd, var).map_or(UpgradeAdvice::Releases, UpgradeAdvice::Command)
}

/// The parts of a cargo-dist install receipt that the ownership check reads.
#[derive(Debug, Deserialize)]
struct InstallerReceipt {
    install_prefix: PathBuf,
    #[serde(default)]
    binaries: Vec<String>,
    #[serde(default)]
    install_layout: Option<String>,
    source: InstallerSource,
}

#[derive(Debug, Deserialize)]
struct InstallerSource {
    app_name: String,
}

/// Whether the cargo-dist receipt lists `exe` as a binary it put in place: one of its
/// `binaries`, in the directory its `install_layout` puts binaries in, is `exe` once both paths
/// resolve.
fn installer_owns(exe: &Path, var: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(dir) = receipt_dir(var) else {
        return false;
    };
    let Some(text) = read_text(&dir.join("slopvac-receipt.json"), MAX_RECEIPT_BYTES) else {
        return false;
    };
    let Ok(receipt) = serde_json::from_str::<InstallerReceipt>(&text) else {
        return false;
    };
    if receipt.source.app_name != "slopvac" {
        return false;
    }
    let prefix = super::strip_verbatim_prefix(&receipt.install_prefix);
    // axoupdater's layouts: `flat` puts binaries in the prefix, the others in `prefix/bin`. An
    // older receipt names no layout.
    let dirs = match receipt.install_layout.as_deref() {
        Some("flat") => vec![prefix],
        Some("hierarchical" | "cargo-home") => vec![prefix.join("bin")],
        None => vec![prefix.join("bin"), prefix],
        Some(_) => return false,
    };
    let Some(exe) = resolved(exe) else {
        return false;
    };
    dirs.iter().any(|dir| {
        receipt
            .binaries
            .iter()
            .flat_map(|name| binary_names(name))
            .any(|name| resolved(&dir.join(name)).is_some_and(|listed| listed == exe))
    })
}

/// The file names a receipt's binary `name` can have: as listed, and with the platform's
/// executable suffix.
fn binary_names(name: &str) -> Vec<String> {
    let suffix = std::env::consts::EXE_SUFFIX;
    if suffix.is_empty() || name.ends_with(suffix) {
        vec![name.to_owned()]
    } else {
        vec![name.to_owned(), format!("{name}{suffix}")]
    }
}

/// Whether the first `slopvac` on `PATH` is `exe`, so a command that starts with `slopvac` runs
/// this binary.
fn first_on_path(exe: &Path, var: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(path) = var("PATH") else {
        return false;
    };
    let name = format!("slopvac{}", std::env::consts::EXE_SUFFIX);
    let Some(found) = std::env::split_paths(&path)
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
    else {
        return false;
    };
    resolved(&found).is_some_and(|found| Some(found) == resolved(exe))
}

/// `path` with every link resolved, in the form a receipt compares with.
fn resolved(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .ok()
        .map(|p| super::strip_verbatim_prefix(&p))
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
    if !python.is_file() {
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

/// Whether uv's tool receipt `text` lists `slopvac` under `requirements` in its `[tool]` table,
/// by name after PEP 503 normalisation. The scan reads only the shape uv writes; any other
/// shape reads as no.
fn uv_receipt_names_slopvac(text: &str) -> bool {
    let mut table = None;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let line = without_comment(line);
        let line = line.trim();
        if line.starts_with('[') {
            let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) else {
                return false;
            };
            table = Some(name.trim().to_owned());
            continue;
        }
        if table.as_deref() != Some("tool") {
            continue;
        }
        let Some(value) = line
            .strip_prefix("requirements")
            .and_then(|rest| rest.trim_start().strip_prefix('='))
        else {
            continue;
        };
        let mut array = value.trim().to_owned();
        while !balanced(&array) {
            let Some(next) = lines.next() else {
                return false;
            };
            array.push('\n');
            array.push_str(&without_comment(next));
        }
        let Some(items) = array
            .trim()
            .strip_prefix('[')
            .and_then(|a| a.strip_suffix(']'))
        else {
            return false;
        };
        return split_top_level(items)
            .iter()
            .filter_map(|item| requirement_name(item))
            .any(|name| normalised(&name) == "slopvac");
    }
    false
}

/// Each character of `text`, with whether it is outside a TOML string. A quote counts as
/// inside its string.
fn scan(text: &str) -> impl Iterator<Item = (char, bool)> + '_ {
    let mut quote = None;
    let mut escaped = false;
    text.chars().map(move |c| {
        let outside = match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' && q == '"' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
                false
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                false
            }
            None => true,
        };
        (c, outside)
    })
}

/// `line` up to a `#` outside a string.
fn without_comment(line: &str) -> String {
    scan(line)
        .take_while(|&(c, outside)| !(outside && c == '#'))
        .map(|(c, _)| c)
        .collect()
}

/// The change in nesting depth of `c`, a character outside a string.
fn depth_change(c: char) -> i32 {
    match c {
        '[' | '{' => 1,
        ']' | '}' => -1,
        _ => 0,
    }
}

/// Each element of the array body `items`, split at the commas outside strings, brackets and
/// braces.
fn split_top_level(items: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut depth = 0;
    for (c, outside) in scan(items) {
        if outside {
            depth += depth_change(c);
            if c == ',' && depth == 0 {
                parts.push(String::new());
                continue;
            }
        }
        if let Some(part) = parts.last_mut() {
            part.push(c);
        }
    }
    parts
        .into_iter()
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Whether every bracket and brace of `text` outside a string is closed.
fn balanced(text: &str) -> bool {
    scan(text)
        .filter(|&(_, outside)| outside)
        .map(|(c, _)| depth_change(c))
        .sum::<i32>()
        == 0
}

/// The package name of one requirement: `{ name = "x", ... }`, or a PEP 508 string `"x>=1"`.
fn requirement_name(item: &str) -> Option<String> {
    if let Some(table) = item.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
        return split_top_level(table).iter().find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key.trim() == "name").then(|| unquoted(value.trim()))?
        });
    }
    let text = unquoted(item)?;
    let name: String = text
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
        .collect();
    (!name.is_empty()).then_some(name)
}

/// The text of a basic or literal TOML string with no escapes, else `None`.
fn unquoted(value: &str) -> Option<String> {
    ['"', '\''].into_iter().find_map(|q| {
        let inner = value.strip_prefix(q)?.strip_suffix(q)?;
        (!inner.contains(q) && !inner.contains('\\')).then(|| inner.to_owned())
    })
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
