//! No linked tree-sitter grammar ships an external scanner.
//!
//! A scanner is hand-written C that runs on every parse and keeps its own state in raw
//! memory. The F#, Kotlin and Swift scanners hung or corrupted memory on hostile input,
//! so this crate links only grammars that are generated tables with no scanner, and
//! reads every other language with the pure-Rust lexer.
//!
//! The check fails closed. A grammar crate whose source directory is missing or cannot
//! be read is an error, not a pass, and every linked grammar must show a `parser.c`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Grammar crates that may be linked. Each has `src/parser.c` only.
const ALLOWED: &[&str] = &[
    "tree-sitter-c",
    "tree-sitter-go",
    "tree-sitter-java",
    "tree-sitter-proto",
];

/// The workspace `Cargo.lock`.
fn lock() -> toml::Table {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    text.parse().expect("Cargo.lock is TOML")
}

/// `name` and `version` of a lock `dependencies` entry, which reads `name` or
/// `name version` or `name version (source)`.
fn dependency_key(entry: &str) -> (String, Option<String>) {
    let mut parts = entry.split(' ');
    let name = parts.next().expect("name").to_owned();
    (name, parts.next().map(str::to_owned))
}

/// Every package `slopvac-comments` can link, direct or not, as `(name, version)`.
/// The lock lists optional dependencies whether or not a feature is on, so this is the
/// largest set a build could link.
fn linked_packages(lock: &toml::Table) -> Vec<(String, String, Option<String>)> {
    let packages = lock["package"].as_array().expect("packages");
    let version_of = |name: &str, wanted: Option<&str>| -> String {
        packages
            .iter()
            .filter(|p| p["name"].as_str() == Some(name))
            .map(|p| p["version"].as_str().expect("version").to_owned())
            .find(|version| wanted.is_none_or(|w| w == version))
            .unwrap_or_else(|| panic!("{name} is not in Cargo.lock"))
    };
    let mut seen = BTreeSet::new();
    let mut stack = vec![(
        "slopvac-comments".to_owned(),
        version_of("slopvac-comments", None),
    )];
    while let Some((name, version)) = stack.pop() {
        if !seen.insert((name.clone(), version.clone())) {
            continue;
        }
        let package = packages
            .iter()
            .find(|p| p["name"].as_str() == Some(&name) && p["version"].as_str() == Some(&version))
            .expect("package");
        for entry in package
            .get("dependencies")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            let (dep, wanted) = dependency_key(entry.as_str().expect("dependency"));
            let dep_version = version_of(&dep, wanted.as_deref());
            stack.push((dep, dep_version));
        }
    }
    seen.into_iter()
        .map(|(name, version)| {
            let source = packages
                .iter()
                .find(|p| {
                    p["name"].as_str() == Some(&name) && p["version"].as_str() == Some(&version)
                })
                .and_then(|p| p.get("source"))
                .and_then(toml::Value::as_str)
                .map(str::to_owned);
            (name, version, source)
        })
        .collect()
}

/// The only source this check can resolve exactly: the crates.io index.
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// The cache directory Cargo uses for the crates.io git index. The name is the host plus a
/// hash of the index URL, so it is fixed for `https://github.com/rust-lang/crates.io-index`.
/// Any other `github.com-*` directory belongs to a different GitHub-hosted registry.
const GIT_INDEX_DIR: &str = "github.com-1ecc6299db9ec823";

/// Registry cache directories that hold crates.io sources. The sparse protocol unpacks
/// under `index.crates.io-<hash>`, where the host name is part of the directory name and
/// the hash is 16 lowercase hex digits. The hash differs between Cargo versions, so only
/// its shape is fixed.
fn is_crates_io_cache(dir_name: &str) -> bool {
    let sparse = dir_name
        .strip_prefix("index.crates.io-")
        .is_some_and(|hash| {
            hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    sparse || dir_name == GIT_INDEX_DIR
}

/// Every unpacked copy of the linked package, identified by its `Cargo.lock` source.
///
/// A path or git dependency, a patch, or another registry has a different source, and a
/// cached crates.io copy of the same name and version is not what links. Those fail
/// closed instead of inspecting the wrong files. Copies from both crates.io protocols are
/// the same crate, so the caller inspects all of them; none found is an error.
fn resolve_sources(
    cargo_home: &Path,
    name: &str,
    version: &str,
    source: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    if source != Some(CRATES_IO) {
        return Err(format!(
            "{name} {version}: source {source:?} cannot be resolved; only {CRATES_IO} is supported"
        ));
    }
    let sources = cargo_home.join("registry").join("src");
    let entries = std::fs::read_dir(&sources)
        .map_err(|error| format!("cannot read {}: {error}", sources.display()))?;
    let mut found = Vec::new();
    for entry in entries {
        let index =
            entry.map_err(|error| format!("bad entry in {}: {error}", sources.display()))?;
        if !is_crates_io_cache(&index.file_name().to_string_lossy()) {
            continue;
        }
        let candidate = index.path().join(format!("{name}-{version}"));
        if candidate.is_dir() {
            found.push(candidate);
        }
    }
    if found.is_empty() {
        return Err(format!(
            "{name} {version} is not unpacked under {}",
            sources.display()
        ));
    }
    found.sort();
    Ok(found)
}

fn cargo_home() -> PathBuf {
    std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .expect("neither CARGO_HOME nor HOME is set")
}

/// Whether a directory name holds sources that do not ship in the grammar's library.
fn skipped_dir(name: &str) -> bool {
    matches!(
        name,
        "test" | "tests" | "examples" | "node_modules" | "target"
    )
}

/// Collect every scanner source under `dir`. Any directory or entry that cannot be read
/// is an error: a scanner in an unreadable place would otherwise pass unseen.
fn scanner_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("bad entry in {}: {error}", dir.display()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot stat {}: {error}", path.display()))?;
        if file_type.is_dir() {
            if !skipped_dir(&name) {
                found.extend(scanner_files(&path)?);
            }
        } else if name.starts_with("scanner.") || name.starts_with("scanner_") {
            found.push(path);
        }
    }
    Ok(found)
}

/// Inspect one grammar crate: its sources must be present, and none may be a scanner.
fn inspect(name: &str, dir: &Path) -> Result<(), String> {
    if !dir.join("src").join("parser.c").is_file() {
        return Err(format!(
            "{name}: {} has no src/parser.c, so its sources were not found",
            dir.display()
        ));
    }
    let found = scanner_files(dir)?;
    if found.is_empty() {
        Ok(())
    } else {
        Err(format!("{name}: external scanner {found:?}"))
    }
}

fn grammar_crates() -> Vec<(String, PathBuf)> {
    linked_packages(&lock())
        .into_iter()
        .filter(|(name, _, _)| name.starts_with("tree-sitter-") && name != "tree-sitter-language")
        .flat_map(|(name, version, source)| {
            resolve_sources(&cargo_home(), &name, &version, source.as_deref())
                .unwrap_or_else(|error| panic!("{error}"))
                .into_iter()
                .map(move |dir| (name.clone(), dir))
        })
        .collect()
}

#[test]
fn no_linked_grammar_has_an_external_scanner() {
    let grammars = grammar_crates();
    assert!(
        !grammars.is_empty(),
        "no grammar crate was found to inspect"
    );
    let mut inspected = BTreeSet::new();
    let mut problems = Vec::new();
    for (name, dir) in &grammars {
        match inspect(name, dir) {
            Ok(()) => {
                inspected.insert(name.clone());
            }
            Err(problem) => problems.push(problem),
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    let linked: BTreeSet<String> = grammars.into_iter().map(|(name, _)| name).collect();
    assert_eq!(inspected, linked, "every linked grammar must be inspected");
}

#[test]
fn only_the_allowed_grammar_crates_are_linked() {
    let linked: BTreeSet<String> = grammar_crates().into_iter().map(|(name, _)| name).collect();
    let allowed: BTreeSet<String> = ALLOWED.iter().map(|name| (*name).to_owned()).collect();
    let extra: Vec<_> = linked.difference(&allowed).collect();
    assert!(
        extra.is_empty(),
        "grammar crates outside the allow list: {extra:?}"
    );
}
