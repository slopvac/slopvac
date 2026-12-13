//! What `slopvac_config::load` must do with a valid `extends` graph, counted the way the
//! loader counts (`crates/slopvac-config/src/load.rs`), against limits pinned from the
//! contract.
//!
//! The limits are literals of `docs/contract/policies.md`, not the `MAX_*` constants of the
//! crate under test, so a limit that drifts in the crate fails the oracle. Unit tests pin them
//! to the crate's constants.
//!
//! The loader counts as follows, and [`survey`] does the same:
//!
//! - Depth: a file that is not cached must not sit more than 32 levels below the project
//!   config (`load.rs:801`, `stack.len() > MAX_EXTENDS_DEPTH`). The project config is level 0.
//! - Files: `files.len() + pending() + 1` over 256 refuses (`load.rs:804`, and for an applied
//!   expansion `load.rs:820`). `pending()` is `stack.len() - 1` (`load.rs:795`), so the project
//!   config is the one file that the budget leaves out, and a file that several files extend
//!   counts once for each time it applies, a cached one included.
//! - Bytes read: `bytes` starts at the length of the project config (`load.rs:285`, root
//!   included) and grows by the body of each file that is read (`load.rs:979`, checked at
//!   `load.rs:980`). A cached file is not read
//!   again (`load.rs:970`), so each existing file counts once. Over 8 MiB refuses.
//! - Bytes applied: the body of each extended file once for each application
//!   (`load.rs:824`, `load.rs:988`), root left out. Over 64 MiB refuses.
//! - One file: an extended file over 1 MiB is `config-too-large` when it is read
//!   (`load.rs:864`), and the project config is checked before anything else
//!   (`load.rs:266`).
//!
//! Only files that exist at load time are counted: the caller passes the files that were
//! written.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use slopvac_config::tree::{Value, parse_toml};

/// `docs/contract/policies.md:211`: a config file over this is `config-too-large`.
pub const CONFIG_FILE_BYTES: u64 = 1024 * 1024;
/// `docs/contract/policies.md:230`: `extends` nesting, in levels.
pub const EXTENDS_DEPTH: usize = 32;
/// `docs/contract/policies.md:231`: file applications of one graph.
pub const EXTENDS_FILES: u64 = 256;
/// `docs/contract/policies.md:232`: bytes read from one graph.
pub const EXTENDS_BYTES: u64 = 8 * 1024 * 1024;
/// `docs/contract/policies.md:233`: bytes of config applied from one graph.
pub const EXTENDS_APPLIED_BYTES: u64 = 64 * 1024 * 1024;

/// What a fuzzed config graph is, for the oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// Every reachable file holds nothing but `schema_version` and `extends`, every entry names
    /// a file that exists, and nothing loops.
    Valid(Counts),
    /// An `extends` entry reaches a file on the way to itself.
    Cycle,
    /// An entry names a pack, or a file that does not exist.
    Missing,
    /// A reachable file holds more than `schema_version` and `extends`, or does not parse.
    Impure,
}

/// The counts of a valid graph, as the loader counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Levels below the project config.
    pub levels: usize,
    /// Extended file applications, each application of one file counted, the root left out.
    pub applications: u64,
    /// Bytes read: the root and each reachable file once.
    pub read: u64,
    /// Bytes applied: each extended file once for each application.
    pub applied: u64,
    /// The length of the project config.
    pub root_len: u64,
    /// The length of the longest reachable extended file.
    pub largest_extended: u64,
}

/// What the loader must do with a valid graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// It loads.
    Loads,
    /// Every refusal is `config-budget-exceeded`.
    Budget,
    /// Every refusal is `config-too-large`.
    TooLarge,
    /// A budget and a file over the cap both trip, and the order of the walk decides.
    Unknown,
}

impl Counts {
    /// The refusal that the contract names for these counts.
    #[must_use]
    pub fn expected(&self) -> Expect {
        if self.root_len > CONFIG_FILE_BYTES {
            return Expect::TooLarge;
        }
        let budget = self.levels > EXTENDS_DEPTH
            || self.applications > EXTENDS_FILES
            || self.read > EXTENDS_BYTES
            || self.applied > EXTENDS_APPLIED_BYTES;
        match (budget, self.largest_extended > CONFIG_FILE_BYTES) {
            (false, false) => Expect::Loads,
            (true, false) => Expect::Budget,
            (false, true) => Expect::TooLarge,
            (true, true) => Expect::Unknown,
        }
    }
}

/// The string entries of a file that holds nothing but `schema_version = 3` and `extends`.
fn pure_edges(bytes: &[u8]) -> Option<Vec<String>> {
    let tree = parse_toml(std::str::from_utf8(bytes).ok()?).ok()?;
    let Value::Table(entries) = &tree.value else {
        return None;
    };
    let mut edges = Vec::new();
    let mut versioned = false;
    for entry in entries {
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

#[derive(Clone, Copy)]
struct Node {
    height: usize,
    applications: u64,
    applied: u64,
}

#[derive(Default)]
struct Flags {
    cycle: bool,
    missing: bool,
    impure: bool,
}

fn visit(
    files: &BTreeMap<PathBuf, Vec<u8>>,
    at: &Path,
    stack: &mut Vec<PathBuf>,
    done: &mut HashMap<PathBuf, Node>,
    flags: &mut Flags,
) -> Node {
    let mut node = Node {
        height: 1,
        applications: 1,
        applied: files[at].len() as u64,
    };
    let Some(edges) = pure_edges(&files[at]) else {
        flags.impure = true;
        return node;
    };
    stack.push(at.to_path_buf());
    let dir = at.parent().unwrap_or(Path::new(""));
    for name in edges {
        if name.contains(':') {
            // A pack reference: the harness has no pack behind the loader.
            flags.missing = true;
            continue;
        }
        let target = slopvac_fs::lexical_normalize(&dir.join(&name));
        if stack.contains(&target) {
            flags.cycle = true;
        } else if !files.contains_key(&target) {
            flags.missing = true;
        } else {
            let child = if let Some(child) = done.get(&target) {
                *child
            } else {
                let child = visit(files, &target, stack, done, flags);
                done.insert(target, child);
                child
            };
            node.height = node.height.max(child.height + 1);
            node.applications = node.applications.saturating_add(child.applications);
            node.applied = node.applied.saturating_add(child.applied);
        }
    }
    stack.pop();
    node
}

/// Count the graph under `root`, a key of `files`.
///
/// # Panics
/// When `root` is not a key of `files`.
#[must_use]
pub fn survey(files: &BTreeMap<PathBuf, Vec<u8>>, root: &Path) -> Shape {
    let mut done = HashMap::new();
    let mut flags = Flags::default();
    let top = visit(files, root, &mut Vec::new(), &mut done, &mut flags);
    if flags.missing {
        return Shape::Missing;
    }
    if flags.cycle {
        return Shape::Cycle;
    }
    if flags.impure {
        return Shape::Impure;
    }
    let root_len = files[root].len() as u64;
    let largest_extended = done
        .keys()
        .map(|p| files[p].len() as u64)
        .max()
        .unwrap_or(0);
    let read = root_len + done.keys().map(|p| files[p].len() as u64).sum::<u64>();
    Shape::Valid(Counts {
        levels: top.height - 1,
        applications: top.applications - 1,
        read,
        applied: top.applied - root_len,
        root_len,
        largest_extended,
    })
}

#[cfg(test)]
mod tests {
    use slopvac_config::{
        Code, ConfigError, MAX_CONFIG_BYTES, MAX_EXTENDS_APPLIED_BYTES, MAX_EXTENDS_BYTES,
        MAX_EXTENDS_DEPTH, MAX_EXTENDS_FILES, PackFile, Presets, Setting, load,
    };

    use super::*;
    use crate::extends::pad_to;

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

    #[test]
    fn the_pinned_limits_are_the_limits_of_the_crate() {
        assert_eq!(CONFIG_FILE_BYTES, MAX_CONFIG_BYTES);
        assert_eq!(EXTENDS_DEPTH, MAX_EXTENDS_DEPTH);
        assert_eq!(EXTENDS_FILES, MAX_EXTENDS_FILES as u64);
        assert_eq!(EXTENDS_BYTES, MAX_EXTENDS_BYTES);
        assert_eq!(EXTENDS_APPLIED_BYTES, MAX_EXTENDS_APPLIED_BYTES);
    }

    type Graph = BTreeMap<PathBuf, Vec<u8>>;

    fn config(extends: &[String]) -> Vec<u8> {
        let list: Vec<String> = extends.iter().map(|e| format!("{e:?}")).collect();
        format!("schema_version = 3\nextends = [{}]\n", list.join(", ")).into_bytes()
    }

    fn put(graph: &mut Graph, name: &str, extends: &[String]) {
        graph.insert(PathBuf::from(name), config(extends));
    }

    fn names(prefix: &str, n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{prefix}{i}.toml")).collect()
    }

    /// The project config extends `n` leaves.
    fn flat(n: usize) -> Graph {
        let mut g = Graph::new();
        let leaves = names("leaf", n);
        put(&mut g, "slopvac.toml", &leaves);
        for leaf in &leaves {
            put(&mut g, leaf, &[]);
        }
        g
    }

    /// The project config extends a chain of `n` files.
    fn chain(n: usize) -> Graph {
        let mut g = Graph::new();
        let link = |i: usize| format!("c{i}.toml");
        put(&mut g, "slopvac.toml", &[link(1)]);
        for i in 1..=n {
            let next = if i < n { vec![link(i + 1)] } else { Vec::new() };
            put(&mut g, &link(i), &next);
        }
        g
    }

    /// `middles` files extend one shared file that extends `leaves` leaves, so one file applies
    /// `middles` times, and the files on disk stay few.
    fn diamond(middles: usize, leaves: usize) -> Graph {
        let mut g = Graph::new();
        let mids = names("mid", middles);
        put(&mut g, "slopvac.toml", &mids);
        for mid in &mids {
            put(&mut g, mid, &["shared.toml".to_owned()]);
        }
        let leaf = names("leaf", leaves);
        put(&mut g, "shared.toml", &leaf);
        for l in &leaf {
            put(&mut g, l, &[]);
        }
        g
    }

    /// The project config extends `n` files of exactly 1 MiB each.
    fn heavy(n: usize) -> Graph {
        let mut g = flat(n);
        for leaf in names("leaf", n) {
            let body = g.get_mut(Path::new(&leaf)).expect("leaf");
            pad_to(body, MAX_CONFIG_BYTES as usize);
        }
        g
    }

    /// The project config extends one file of `size` bytes.
    fn one_big(size: usize) -> Graph {
        let mut g = flat(1);
        pad_to(g.get_mut(Path::new("leaf0.toml")).expect("leaf"), size);
        g
    }

    fn counts(g: &Graph) -> Counts {
        match survey(g, Path::new("slopvac.toml")) {
            Shape::Valid(c) => c,
            other => panic!("{other:?}"),
        }
    }

    /// The codes of a real load of `g`.
    fn run(g: &Graph) -> Result<(), Vec<&'static str>> {
        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, body) in g {
            std::fs::write(dir.path().join(rel), body).expect("write");
        }
        match load(&dir.path().join("slopvac.toml"), &NoPresets) {
            Ok(_) => Ok(()),
            Err(ConfigError::TooLarge { .. }) => Err(vec![Code::TooLarge.as_str()]),
            Err(ConfigError::Rejected(r)) => {
                Err(r.diagnostics.iter().map(|d| d.code.as_str()).collect())
            }
            Err(_) => Err(vec!["other"]),
        }
    }

    /// The model and the loader agree on `g`: it crosses exactly `expect`.
    fn agree(g: &Graph, expect: Expect) {
        let c = counts(g);
        assert_eq!(c.expected(), expect, "{c:?}");
        let got = run(g);
        match expect {
            Expect::Loads => assert_eq!(got, Ok(()), "{c:?}"),
            Expect::Budget => assert_eq!(got, Err(vec!["config-budget-exceeded"]), "{c:?}"),
            Expect::TooLarge => assert_eq!(got, Err(vec!["config-too-large"]), "{c:?}"),
            Expect::Unknown => unreachable!(),
        }
    }

    #[test]
    fn depth_over_32_is_a_budget_refusal() {
        agree(&chain(MAX_EXTENDS_DEPTH), Expect::Loads);
        let over = chain(MAX_EXTENDS_DEPTH + 1);
        assert_eq!(counts(&over).levels, 33);
        agree(&over, Expect::Budget);
    }

    #[test]
    fn files_over_256_is_a_budget_refusal() {
        // The project config is the one file that the budget leaves out.
        agree(&flat(MAX_EXTENDS_FILES), Expect::Loads);
        agree(&flat(MAX_EXTENDS_FILES + 1), Expect::Budget);
    }

    #[test]
    fn one_file_applied_many_times_counts_each_time() {
        // 17 files extend one file that extends 14 leaves: 32 files on disk, but
        // 17 * (1 + 1 + 14) = 272 applications. Counting distinct files gives 32.
        let g = diamond(17, 14);
        let c = counts(&g);
        assert_eq!((c.applications, g.len()), (17 + 17 * 15, 1 + 17 + 1 + 14));
        assert!(c.applications > EXTENDS_FILES);
        agree(&g, Expect::Budget);
        // 16 * (1 + 1 + 14) = 256 applications still load.
        agree(&diamond(16, 14), Expect::Loads);
    }

    #[test]
    fn bytes_read_over_8_mib_is_a_budget_refusal_and_the_root_counts() {
        // The root and 7 files of 1 MiB read 7 MiB and a little: loads.
        agree(&heavy(7), Expect::Loads);
        // Eight files of 1 MiB and the root read more than 8 MiB, with 8 files only.
        let g = heavy(8);
        let c = counts(&g);
        assert_eq!(c.read, 8 * CONFIG_FILE_BYTES + c.root_len);
        assert!(c.applications <= EXTENDS_FILES && c.applied <= EXTENDS_APPLIED_BYTES);
        agree(&g, Expect::Budget);
    }

    #[test]
    fn an_extended_file_over_1_mib_is_a_too_large_refusal() {
        agree(&one_big(MAX_CONFIG_BYTES as usize), Expect::Loads);
        agree(&one_big(MAX_CONFIG_BYTES as usize + 1), Expect::TooLarge);
    }

    #[test]
    fn a_root_over_1_mib_is_a_too_large_refusal() {
        let mut g = flat(1);
        pad_to(
            g.get_mut(Path::new("slopvac.toml")).expect("root"),
            MAX_CONFIG_BYTES as usize + 1,
        );
        agree(&g, Expect::TooLarge);
    }

    #[test]
    fn other_shapes_are_named() {
        let mut g = flat(1);
        put(&mut g, "leaf0.toml", &["slopvac.toml".to_owned()]);
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Cycle);
        put(&mut g, "leaf0.toml", &["nowhere.toml".to_owned()]);
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Missing);
        g.insert(
            PathBuf::from("leaf0.toml"),
            b"schema_version = 3\n[x]\n".to_vec(),
        );
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Impure);
    }
}
