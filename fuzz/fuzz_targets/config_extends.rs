//! `slopvac_config::load` over a tree of config files must load it or refuse it, never panic,
//! never follow a cycle, and hold the `extends` budgets.
//!
//! The input is a `slopvac_fuzz::bundle::Bundle`. The first file is the project's
//! `slopvac.toml` whatever its name, and the others sit beside it under their own names. The
//! files and their `extends` entries are the fuzzed text. See the "Inputs of the config
//! target" section of `fuzz/README.md` for the byte values that fill the files.
//!
//! The harness never reads a host file. `docs/contract/config.md` section 2.1 (and line 139,
//! the `<external>` form of a target above the root) lets the loader follow an `extends` path
//! above the config root, so the target asserts no refusal. It skips, before it writes
//! anything, an input in which any file of the bundle has an `extends` entry that is absolute,
//! starts with `~`, or lexically leaves `proj/` once resolved against the directory of the
//! file that names it. A pack reference stays. A file that does not parse cannot name a path.
//! `slopvac_fuzz::extends` holds the check.

#![no_main]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use slopvac_config::tree::{Value, parse_toml};
use slopvac_config::{
    Code, ConfigError, MAX_CONFIG_BYTES, MAX_EXTENDS_BYTES, MAX_EXTENDS_DEPTH, MAX_EXTENDS_FILES,
    PackFile, Presets, Setting, load,
};
use slopvac_fuzz::bundle::Bundle;

/// No packs behind the loader: the target fuzzes the file graph alone.
struct NoPresets;

impl Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn pack_config(&self, _name: &str) -> Option<PackFile> {
        None
    }
}

/// The private directory of this process, made as in `config_load.rs`. The project sits in
/// `proj/` below it. `proj/` is the root of the escape check, and each input removes and
/// rebuilds it, so the check and the tree always agree.
fn scratch() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let mut builder = tempfile::Builder::new();
        builder.prefix("slopvac-fuzz-extends-");
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        builder
            .tempdir()
            .expect("create the private scratch directory")
            .keep()
    })
}

/// The fill of the files: how the first byte of the input pads them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fill {
    /// Every file as written.
    None,
    /// The project config grows to exactly `MAX_CONFIG_BYTES`.
    RootAtCap,
    /// The project config grows to one byte over `MAX_CONFIG_BYTES`.
    RootOverCap,
    /// Every other file grows to one byte over `MAX_CONFIG_BYTES`.
    ExtendedOverCap,
    /// Every file grows to exactly `MAX_CONFIG_BYTES`.
    AllAtCap,
}

impl Fill {
    /// 0 to 3 pick a fill, and the other 12 of 16 values of a byte leave the files as written.
    fn from_byte(byte: u8) -> Self {
        match byte % 16 {
            0 => Self::RootAtCap,
            1 => Self::RootOverCap,
            2 => Self::ExtendedOverCap,
            3 => Self::AllAtCap,
            _ => Self::None,
        }
    }
}

/// A relative path with plain components only, which is safe to create under the scratch
/// directory. The target only filters what it writes. What an `extends` entry names is the
/// loader's business.
fn writable(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let plain = path.components().all(|c| matches!(c, Component::Normal(_)))
        && path.components().next().is_some();
    plain.then(|| path.to_path_buf())
}

/// What the oracle reads from a config file that holds nothing but `schema_version` and
/// `extends`.
fn pure_edges(bytes: &[u8]) -> Option<Vec<String>> {
    let tree = parse_toml(std::str::from_utf8(bytes).ok()?).ok()?;
    let Value::Table(entries) = &tree.value else {
        return None;
    };
    let mut edges = Vec::new();
    let mut versioned = false;
    for entry in entries {
        // `schema_version = 3` is the one other key a config file needs.
        if entry.key == "schema_version" && entry.node.value == Value::Int(3) {
            versioned = true;
            continue;
        }
        if entry.key != "extends" {
            return None;
        }
        let Value::Array(items) = &entry.node.value else {
            return None;
        };
        for item in items {
            edges.push(item.as_str()?.to_owned());
        }
    }
    // A file with no `schema_version` is a 2.x config (`config-legacy-version`).
    versioned.then_some(edges)
}

/// The `extends` graph as an oracle that does not share code with the loader's walk.
#[derive(Default)]
struct Walk {
    cycle: bool,
    missing: bool,
    impure: bool,
    truncated: bool,
    deepest: usize,
    applications: usize,
}

/// Follow the entries of `at` in order, depth first. A file counts once for each time it
/// applies, as in the budget of `crates/slopvac-config/src/read.rs:25`.
fn walk(files: &BTreeMap<PathBuf, Vec<u8>>, at: &Path, stack: &mut Vec<PathBuf>, out: &mut Walk) {
    out.applications += 1;
    if out.applications > 1000 {
        out.truncated = true;
        return;
    }
    stack.push(at.to_path_buf());
    out.deepest = out.deepest.max(stack.len());
    let Some(edges) = pure_edges(&files[at]) else {
        out.impure = true;
        stack.pop();
        return;
    };
    let dir = at.parent().unwrap_or(Path::new(""));
    for name in edges {
        if name.contains(':') {
            // A pack reference: `NoPresets` has no pack, so the load refuses it.
            out.missing = true;
            continue;
        }
        let target = slopvac_fs::lexical_normalize(&dir.join(&name));
        if stack.contains(&target) {
            out.cycle = true;
        } else if files.contains_key(&target) {
            walk(files, &target, stack, out);
        } else {
            out.missing = true;
        }
        if out.truncated {
            break;
        }
    }
    stack.pop();
}

/// The codes of a refusal, as text.
fn codes(err: &ConfigError) -> Vec<&'static str> {
    match err {
        // `crates/slopvac-config/src/error.rs`: the root file over the cap.
        ConfigError::TooLarge { .. } => vec![Code::TooLarge.as_str()],
        ConfigError::Rejected(r) => r.diagnostics.iter().map(|d| d.code.as_str()).collect(),
        _ => vec!["other"],
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let fill = Fill::from_byte(first);
    let bundle = Bundle::decode(rest);
    let Some((root_name, _)) = bundle.files().first() else {
        return;
    };
    let root_name = root_name.clone();
    let proj = scratch().join("proj");
    // Skip an input whose `extends` could reach a host file. Only regular files are written.
    for (name, content) in bundle.files() {
        let rel = if *name == root_name {
            Some(PathBuf::from("slopvac.toml"))
        } else {
            writable(name)
        };
        let dir = rel
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        if slopvac_fuzz::extends::entries(content)
            .iter()
            .any(|entry| slopvac_fuzz::extends::leaves_root(dir, entry))
        {
            return;
        }
    }
    // The project config is `slopvac.toml`, and a file of that name cannot be a second one.
    let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    for (name, content) in bundle.files() {
        let rel = if *name == root_name {
            PathBuf::from("slopvac.toml")
        } else if let Some(p) = writable(name) {
            p
        } else {
            continue;
        };
        if name != &root_name && rel == Path::new("slopvac.toml") {
            continue;
        }
        let mut content = content.clone();
        let cap = usize::try_from(MAX_CONFIG_BYTES).expect("1 MiB fits in usize");
        let is_root = *name == root_name;
        // A TOML comment line is ignored, so the fill never changes what a file means.
        let pad = |content: &mut Vec<u8>, to: usize| {
            if content.len() < to {
                content.push(b'\n');
                content.resize(to, b'#');
            }
        };
        match fill {
            Fill::RootAtCap if is_root => pad(&mut content, cap),
            Fill::RootOverCap if is_root => pad(&mut content, cap + 1),
            Fill::ExtendedOverCap if !is_root => pad(&mut content, cap + 1),
            Fill::AllAtCap => pad(&mut content, cap),
            _ => {}
        }
        files.insert(rel, content);
    }
    let root = PathBuf::from("slopvac.toml");
    if !files.contains_key(&root) {
        return;
    }
    let _ = fs::remove_dir_all(&proj);
    // A name that the operating system refuses (a NUL, a file below a file, a long name) is
    // left out, so the oracle only sees files that exist.
    files.retain(|rel, content| {
        let path = proj.join(rel);
        path.parent().is_none_or(|p| fs::create_dir_all(p).is_ok())
            && fs::write(&path, content).is_ok()
    });
    if !files.contains_key(&root) {
        return;
    }
    let result = load(&proj.join("slopvac.toml"), &NoPresets);
    let _ = fs::remove_dir_all(&proj);

    let root_len = files[&root].len() as u64;
    // Config files over 1 MiB (`read.rs:11`): `config-too-large`.
    if root_len > MAX_CONFIG_BYTES {
        let err = result.as_ref().expect_err("a root over 1 MiB is refused");
        assert!(
            matches!(err, ConfigError::TooLarge { .. }),
            "{:?}",
            codes(err)
        );
        return;
    }
    match &result {
        Ok(config) => {
            // An extended file over the cap is never read into a loaded config.
            assert!(
                files
                    .iter()
                    .filter(|(p, _)| **p != root)
                    .filter(|(_, c)| c.len() as u64 > MAX_CONFIG_BYTES)
                    .all(|(p, _)| !config.dependencies().iter().any(|d| d.ends_with(p))),
                "a file over the cap was read"
            );
            // 8 MiB read in total (`read.rs:29`): the extended files, root excluded.
            let read: u64 = config
                .dependencies()
                .iter()
                .skip(1)
                .filter_map(|d| fs::metadata(d).ok().map(|m| m.len()))
                .sum();
            assert!(read <= MAX_EXTENDS_BYTES, "read {read} bytes");
            assert!(config.dependencies().len() <= MAX_EXTENDS_FILES + 1);
        }
        Err(err) => {
            if fill == Fill::ExtendedOverCap || fill == Fill::RootAtCap {
                // Nothing here is over the cap, or only the extended files are.
                assert!(
                    !matches!(err, ConfigError::TooLarge { .. }),
                    "the root is not over the cap"
                );
            }
        }
    }

    // The oracle needs every reachable file to hold nothing but `schema_version` and `extends`.
    let mut out = Walk::default();
    walk(&files, &root, &mut Vec::new(), &mut out);
    if out.impure || out.truncated || fill != Fill::None {
        return;
    }
    let seen = result.as_ref().err().map(codes);
    let only = |code: Code| {
        seen.as_ref()
            .is_some_and(|c| !c.is_empty() && c.iter().all(|x| *x == code.as_str()))
    };
    let levels = out.deepest.saturating_sub(1);
    if out.missing {
        assert!(result.is_err(), "an extended file is missing");
    } else if out.cycle {
        // A cycle is refused, never followed. A budget can trip before the loop shows.
        assert!(
            only(Code::ExtendsCycle) || only(Code::BudgetExceeded),
            "{seen:?}"
        );
    } else if levels > MAX_EXTENDS_DEPTH || out.applications > MAX_EXTENDS_FILES {
        // `read.rs:21`, `read.rs:25`: over 32 levels or 256 files is `config-budget-exceeded`.
        if levels > MAX_EXTENDS_DEPTH {
            assert!(only(Code::BudgetExceeded), "{levels} levels: {seen:?}");
        }
    } else if out.applications + 8 < MAX_EXTENDS_FILES {
        assert!(
            result.is_ok(),
            "{levels} levels, {} files: {seen:?}",
            out.applications
        );
    }
});
