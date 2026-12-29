//! The managed Python runtime of a plugin (`python`, `command`, `args`), built from the
//! `[plugin]` fields that the plugin loader read.
//!
//! This crate parses no manifest. The plugin loader in `slopvac-plugin-loader` owns the one manifest
//! reader: it hands the gate the runtime on each verified plugin, and it implements
//! [`ManifestReader`] for sync and status, which hold only the bytes that the hash pass read.
//! The manifest bytes are part of the trust hash, so an edit changes nothing without a new trust
//! decision.

use std::path::{Path, PathBuf};

use slopvac_sanitize::line as esc;

use super::{ManagedEnv, PyEnvError};
use crate::messages::pyenv::PyenvPhrase;

/// File name of the manifest at the root of a plugin.
pub const MANIFEST_FILE: &str = "slopvac-plugin.toml";

/// Why a manifest cannot select a managed Python environment.
///
/// No variant holds manifest text. `Display` escapes the message once with
/// [`slopvac_sanitize::line`] (the sanitizing exception to derived `Display`), and
/// [`RuntimeError::unescaped`] gives the text before escaping, for a caller that builds a larger
/// message and escapes it once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeError {
    /// The manifest breaks the plugin manifest contract. The plugin loader reports where.
    Invalid,
    /// The `python` value is not a plain version request.
    NotARequest,
    /// The `command` value is not a relative script path inside the plugin.
    NotAScript,
    /// A requirement has a pre-release suffix, which PEP 440 cannot express.
    PreRelease,
    /// A comparator is not a version of one to three numbers.
    BadVersion,
    /// A number does not fit in 64 bits.
    NumberTooLarge,
    /// The translated requirement is over 64 bytes.
    TooLong,
}

/// Result of selecting or translating a runtime.
pub type RuntimeResult<T> = std::result::Result<T, RuntimeError>;

impl RuntimeError {
    /// The message as built, before escaping. Do not print it.
    #[must_use]
    pub fn unescaped(&self) -> String {
        let phrase = match self {
            Self::Invalid => PyenvPhrase::ManifestInvalid,
            Self::NotARequest => PyenvPhrase::PythonNotARequest,
            Self::NotAScript => PyenvPhrase::CommandNotAScript,
            Self::PreRelease => PyenvPhrase::PreRelease,
            Self::BadVersion => PyenvPhrase::BadVersion,
            Self::NumberTooLarge => PyenvPhrase::NumberTooLarge,
            Self::TooLong => PyenvPhrase::RequestTooLong,
        };
        phrase.as_static().into()
    }
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&esc(&self.unescaped()))
    }
}

/// Selects the managed runtime from manifest bytes, for sync and status, which hold the bytes
/// that the pass that hashed a tree read and no parsed manifest. The binary implements it with
/// the plugin loader's manifest reader, so this crate never parses a manifest.
pub trait ManifestReader: std::fmt::Debug {
    /// The runtime that `manifest` selects, or `None` for a data plugin and a native plugin.
    ///
    /// # Errors
    /// [`RuntimeError::Invalid`] for bytes that break the manifest contract, and the errors of
    /// [`PythonRuntime::from_parts`] for a Python plugin whose request or script it refuses.
    fn python_runtime(&self, manifest: &[u8]) -> RuntimeResult<Option<PythonRuntime>>;
}

/// A plugin that runs in a managed Python environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonRuntime {
    /// The interpreter request as a PEP 440 specifier set that uv takes, for
    /// example `3.12` or `>=3.12,<4` (see [`pep440_specifier`]). The environment
    /// store keys on this value.
    pub python: String,
    /// The script to run, relative to the plugin tree.
    pub command: String,
    /// Arguments after the script.
    pub args: Vec<String>,
}

impl PythonRuntime {
    /// The runtime of a plugin whose manifest has `runtime = "python"`, from its `python`
    /// request (the manifest's semver form), its `command` and its `args`. The request is
    /// translated with [`pep440_specifier`].
    ///
    /// # Errors
    /// [`RuntimeError::NotARequest`] for a request that is not a plain version request before or
    /// after translation, the errors of [`pep440_specifier`], and [`RuntimeError::NotAScript`]
    /// for a `command` that is not a relative script path inside the plugin.
    pub fn from_parts(python: &str, command: &str, args: &[String]) -> RuntimeResult<Self> {
        if !super::is_python_request(python) {
            return Err(RuntimeError::NotARequest);
        }
        let python = pep440_specifier(python)?;
        if !super::is_python_request(&python) {
            return Err(RuntimeError::NotARequest);
        }
        if !is_script_path(command) {
            return Err(RuntimeError::NotAScript);
        }
        Ok(Self {
            python,
            command: command.to_owned(),
            args: args.to_vec(),
        })
    }

    /// The runtime that `reader` selects from `manifest`, the content of the manifest at the
    /// root of `root` as the pass that hashed the tree read it. Opens no file.
    ///
    /// # Errors
    /// [`PyEnvError::Manifest`] naming the manifest under `root`, with the [`RuntimeError`] of
    /// the reader as its source.
    pub fn select(
        reader: &dyn ManifestReader,
        root: &Path,
        manifest: &[u8],
    ) -> std::result::Result<Option<Self>, PyEnvError> {
        reader
            .python_runtime(manifest)
            .map_err(|source| PyEnvError::Manifest {
                path: root.join(MANIFEST_FILE).into(),
                source,
            })
    }

    /// The program and arguments of the plugin spec: the environment's
    /// interpreter, then [`super::PYTHON_FLAGS`], the script and its
    /// arguments. The script path is relative; the plugin runs from its tree.
    #[must_use]
    pub fn launch(&self, env: &ManagedEnv) -> (PathBuf, Vec<String>) {
        let rest: Vec<String> = std::iter::once(self.command.clone())
            .chain(self.args.iter().cloned())
            .collect();
        (env.python(), env.args(&rest))
    }
}

/// What the `PluginPath` def of the plugin-manifest schema accepts, minus a
/// leading dash (the interpreter would read it as an option): relative,
/// forward slashes, no drive letter, no `..` segment. A NUL cannot reach an
/// argument list, so it is refused as well.
fn is_script_path(command: &str) -> bool {
    let drive =
        command.as_bytes().get(1) == Some(&b':') && command.as_bytes()[0].is_ascii_alphabetic();
    !command.is_empty()
        && !command.starts_with(['-', '/', '\\'])
        && !drive
        && !command.contains(['\\', '\0'])
        && !command.split('/').any(|s| s == "..")
}

/// Translate a `python` value of the manifest (the `VersionReq` def of the
/// plugin-manifest schema, semver rules) into the PEP 440 specifier set that uv
/// takes as `--python`.
///
/// The grammar is comma-separated comparators, each an optional operator
/// (`^ ~ = >= <= > <`) and a version of one to three numeric parts, with an
/// optional `-` pre-release suffix. Rules, with semver's partial-version
/// meaning:
///
/// | Manifest | PEP 440 |
/// | --- | --- |
/// | `3.12`, `3.12.4` alone | unchanged (uv reads `3.12` as any 3.12.x) |
/// | `=3.12`, `=3`, `=3.12.4` | `==3.12.*`, `==3.*`, `==3.12.4` |
/// | `^3.12`, `^3`, `^0.2.3`, `^0.0.3` | `>=3.12,<4`, `>=3,<4`, `>=0.2.3,<0.3`, `>=0.0.3,<0.0.4` |
/// | `~3.12`, `~3.12.4`, `~3` | `>=3.12,<3.13`, `>=3.12.4,<3.13`, `>=3,<4` |
/// | `>=3.12`, `<3.13` | unchanged |
/// | `>3.12`, `>3`, `>3.12.4` | `>=3.13`, `>=4`, `>3.12.4` |
/// | `<=3.12`, `<=3`, `<=3.12.4` | `<3.13`, `<4`, `<=3.12.4` |
///
/// In a list, a bare version means `=`. Comma-separated parts join with `,`.
///
/// # Errors
/// [`RuntimeError`] for a pre-release suffix (PEP 440 interpreter requests
/// cannot express it), a part that is not a number, a list entry that is empty, a number too
/// large, or a result over 64 bytes. The error holds no part of the request.
pub fn pep440_specifier(req: &str) -> RuntimeResult<String> {
    let parts: Vec<&str> = req.split(',').map(str::trim).collect();
    if let [only] = parts[..]
        && let Ok((None, _)) = comparator(only)
    {
        return Ok(only.to_owned());
    }
    let mut out = Vec::new();
    for part in &parts {
        let (op, v) = comparator(part)?;
        out.extend(clauses(op.unwrap_or("="), &v)?);
    }
    let joined = out.join(",");
    if joined.len() > 64 {
        return Err(RuntimeError::TooLong);
    }
    Ok(joined)
}

fn comparator(part: &str) -> RuntimeResult<(Option<&'static str>, Vec<u64>)> {
    let (op, rest) = ["<=", ">=", "^", "~", "=", ">", "<"]
        .iter()
        .find_map(|o| part.strip_prefix(o).map(|r| (Some(*o), r)))
        .unwrap_or((None, part));
    let rest = rest.trim();
    if rest.contains('-') {
        return Err(RuntimeError::PreRelease);
    }
    let nums: Vec<u64> = rest
        .split('.')
        .map(|n| {
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return Err(RuntimeError::BadVersion);
            }
            n.parse().map_err(|_| RuntimeError::NumberTooLarge)
        })
        .collect::<RuntimeResult<_>>()?;
    if nums.is_empty() || nums.len() > 3 {
        return Err(RuntimeError::BadVersion);
    }
    Ok((op, nums))
}

fn dotted(v: &[u64]) -> String {
    v.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

/// `v` with the number at `idx` raised by one and the later parts dropped.
fn bumped(v: &[u64], idx: usize) -> RuntimeResult<String> {
    let mut head = v[..=idx].to_vec();
    head[idx] = head[idx]
        .checked_add(1)
        .ok_or(RuntimeError::NumberTooLarge)?;
    Ok(dotted(&head))
}

fn clauses(op: &str, v: &[u64]) -> RuntimeResult<Vec<String>> {
    let n = v.len();
    let ver = dotted(v);
    let bump = |idx| bumped(v, idx);
    Ok(match op {
        "=" if n == 3 => vec![format!("=={ver}")],
        "=" => vec![format!("=={ver}.*")],
        ">=" | "<" => vec![format!("{op}{ver}")],
        ">" if n == 3 => vec![format!(">{ver}")],
        ">" => vec![format!(">={}", bump(n - 1)?)],
        "<=" if n == 3 => vec![format!("<={ver}")],
        "<=" => vec![format!("<{}", bump(n - 1)?)],
        "~" => vec![
            format!(">={ver}"),
            format!("<{}", bump(usize::from(n > 1))?),
        ],
        // "^": the leftmost non-zero number stays; a trailing all-zero version
        // keeps its last given number.
        _ => {
            let idx = v
                .iter()
                .position(|x| *x != 0)
                .map_or(n - 1, |i| i.min(n - 1));
            vec![format!(">={ver}"), format!("<{}", bump(idx)?)]
        }
    })
}
