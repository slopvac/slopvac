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
//! anything, an input in which any file has an `extends` entry that is absolute, starts with
//! `~`, or lexically leaves `proj/` once resolved against the directory of the file that names
//! it. A pack reference stays. The check reads the final bytes of every file, after the fill
//! and the renaming of the first file to `slopvac.toml`, because a fill can turn a file that
//! does not parse (a bare trailing CR) into one that does. `slopvac_fuzz::extends` holds it.
//!
//! The expected refusal of a valid graph (only `schema_version` and `extends` in each file)
//! comes from `slopvac_fuzz::budget`, which counts as the loader does and holds the limits of
//! `docs/contract/policies.md` as literals: `config-budget-exceeded` for over 32 levels, over
//! 256 applications, over 8 MiB read or over 64 MiB applied, and `config-too-large` for a file
//! over 1 MiB.

#![no_main]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use slopvac_config::{Code, ConfigError, PackFile, Presets, Setting, load};
use slopvac_fuzz::budget::{CONFIG_FILE_BYTES, Expect, Shape, survey};
use slopvac_fuzz::bundle::Bundle;
use slopvac_fuzz::extends::{PadBudget, pad_to};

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
    /// The first other files (`pad_limit`) grow to one byte over `MAX_CONFIG_BYTES`.
    ExtendedOverCap,
    /// The root and the first other files (`pad_limit` in all) grow to exactly
    /// `MAX_CONFIG_BYTES`.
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

/// The codes of a refusal, as text.
fn codes(err: &ConfigError) -> Vec<&'static str> {
    match err {
        // `crates/slopvac-config/src/error.rs`: the root file over the cap.
        ConfigError::TooLarge { .. } => vec![Code::TooLarge.as_str()],
        ConfigError::Rejected(r) => r.diagnostics.iter().map(|d| d.code.as_str()).collect(),
        _ => vec!["other"],
    }
}

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |data: &[u8]| {
    slopvac_fuzz::budget::check_pins();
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
    // The project config is `slopvac.toml`, and a file of that name cannot be a second one.
    let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    // A fill over the whole bundle pads only the first files that the budget needs.
    let mut pads = PadBudget::new();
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
        let cap = usize::try_from(CONFIG_FILE_BYTES).expect("1 MiB fits in usize");
        let is_root = *name == root_name;
        // A TOML comment line is ignored, but the newline in front of it ends an open line, so
        // the guard below runs on the filled bytes.
        match fill {
            Fill::RootAtCap if is_root => pad_to(&mut content, cap),
            Fill::RootOverCap if is_root => pad_to(&mut content, cap + 1),
            Fill::ExtendedOverCap if !is_root && pads.take() => pad_to(&mut content, cap + 1),
            Fill::AllAtCap if pads.take() => pad_to(&mut content, cap),
            _ => {}
        }
        files.insert(rel, content);
    }
    let root = PathBuf::from("slopvac.toml");
    if !files.contains_key(&root) {
        return;
    }
    // Skip an input whose `extends` could reach a host file. The guard reads the final bytes of
    // every file, after the fill and the renaming, and nothing changes them before the write.
    if slopvac_fuzz::extends::escapes(&files) {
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

    let seen = result.as_ref().err().map(codes);
    let only = |code: Code| {
        seen.as_ref()
            .is_some_and(|c| !c.is_empty() && c.iter().all(|x| *x == code.as_str()))
    };
    // The project config is read first, and over the cap it is `config-too-large` whatever
    // it extends (`docs/contract/policies.md:211`).
    if files[&root].len() as u64 > CONFIG_FILE_BYTES {
        let err = result.as_ref().expect_err("a root over 1 MiB is refused");
        assert!(
            matches!(err, ConfigError::TooLarge { .. }),
            "{:?}",
            codes(err)
        );
        return;
    }
    if let Ok(config) = &result {
        // An extended file over the cap is never read into a loaded config.
        assert!(
            files
                .iter()
                .filter(|(p, _)| **p != root)
                .filter(|(_, c)| c.len() as u64 > CONFIG_FILE_BYTES)
                .all(|(p, _)| !config.dependencies().iter().any(|d| d.ends_with(p))),
            "a file over the cap was read"
        );
    }
    match survey(&files, &root) {
        // Every limit as `slopvac_fuzz::budget` counts it: depth over 32, files over 256 (each
        // application counted), bytes read over 8 MiB or bytes applied over 64 MiB are
        // `config-budget-exceeded`; one file over 1 MiB is `config-too-large`.
        Shape::Valid(counts) => match counts.expected() {
            Expect::Loads => assert!(result.is_ok(), "{counts:?}: {seen:?}"),
            Expect::Budget => assert!(only(Code::BudgetExceeded), "{counts:?}: {seen:?}"),
            Expect::TooLarge => assert!(only(Code::TooLarge), "{counts:?}: {seen:?}"),
            Expect::Unknown => assert!(result.is_err(), "{counts:?}"),
        },
        Shape::Missing => assert!(result.is_err(), "an extended file is missing"),
        // A cycle is refused, never followed. A budget can trip before the loop shows, and a
        // file over the cap before either.
        Shape::Cycle => assert!(
            only(Code::ExtendsCycle)
                || only(Code::BudgetExceeded)
                || (fill != Fill::None && result.is_err()),
            "{seen:?}"
        ),
        // The loader runs `validate_config` on a file when it enters it (`load.rs:481-524`), so a
        // file that does not parse or does not validate refuses the load, before or after any
        // other refusal.
        Shape::Invalid => assert!(result.is_err(), "an invalid file was loaded"),
        // A valid file with more than `schema_version` and `extends`: no outcome is predicted.
        Shape::Impure => {}
    }
});
