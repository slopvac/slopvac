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
use slopvac_config::validate_config;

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

/// Fail unless the limits of the shipped loader are the literals of this module. The campaign
/// never passes a limit to the loader, so a changed constant is otherwise caught by the oracle
/// only on the inputs that cross it. Runs once per process, on the first input.
///
/// # Panics
/// When a `MAX_*` limit of `slopvac_config` differs from its contract literal.
pub fn check_pins() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use slopvac_config as c;
        assert_eq!(
            CONFIG_FILE_BYTES,
            c::MAX_CONFIG_BYTES,
            "config file cap drifted"
        );
        assert_eq!(EXTENDS_DEPTH, c::MAX_EXTENDS_DEPTH, "extends depth drifted");
        assert_eq!(
            EXTENDS_FILES,
            c::MAX_EXTENDS_FILES as u64,
            "extends files drifted"
        );
        assert_eq!(EXTENDS_BYTES, c::MAX_EXTENDS_BYTES, "extends bytes drifted");
        assert_eq!(
            EXTENDS_APPLIED_BYTES,
            c::MAX_EXTENDS_APPLIED_BYTES,
            "extends applied bytes drifted"
        );
    });
}

/// What a fuzzed config graph is, for the oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// Every reachable file holds nothing but `schema_version` and `extends`, every entry names
    /// a file that exists, and nothing loops.
    Valid(Counts),
    /// The loader meets an `extends` entry that reaches a file on the way to itself before any
    /// other refusal.
    Cycle,
    /// The loader meets an entry that names a pack, or a file that does not exist, first.
    Missing,
    /// The loader meets a file that does not parse or that `validate_config` rejects, first. It
    /// refuses, whatever the file extends.
    Invalid,
    /// The loader meets a file that holds more than `schema_version` and `extends` and that
    /// passes `validate_config`, first. Its outcome is not predicted.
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

/// What one file is, as the loader meets it when it enters the file.
enum Purity {
    /// The string entries of a file that holds nothing but `schema_version = 3` and `extends`,
    /// and that `validate_config` accepts.
    Edges(Vec<String>),
    /// The loader refuses the file when it enters it: it does not parse, or `validate_config`
    /// reports a diagnostic (`load.rs:481-524`). That check runs on the whole file, before the
    /// file's `extends` are walked, so an empty `extends` entry refuses the file first.
    Invalid,
    /// The file is valid, or not predicted, and holds more than `schema_version` and `extends`.
    Rich,
}

/// Parse a file the way the loader does (`parse_toml`, then `validate_config`, `load.rs:481-524`)
/// and take its `extends` entries when it holds nothing else.
fn purity(bytes: &[u8]) -> Purity {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Purity::Rich;
    };
    let Ok(tree) = parse_toml(text) else {
        return Purity::Invalid;
    };
    if !validate_config(&tree, text).is_empty() {
        return Purity::Invalid;
    }
    let Value::Table(entries) = &tree.value else {
        return Purity::Rich;
    };
    let mut edges = Vec::new();
    let mut versioned = false;
    for entry in entries {
        if entry.key == "schema_version" && entry.node.value == Value::Int(3) {
            versioned = true;
            continue;
        }
        if entry.key != "extends" {
            return Purity::Rich;
        }
        let Value::Array(items) = &entry.node.value else {
            return Purity::Rich;
        };
        for item in items {
            match item.as_str() {
                Some(name) => edges.push(name.to_owned()),
                None => return Purity::Rich,
            }
        }
    }
    // A file with no `schema_version` is a 2.x config (`config-legacy-version`).
    if versioned {
        Purity::Edges(edges)
    } else {
        Purity::Rich
    }
}

#[derive(Clone, Copy)]
struct Node {
    height: usize,
    applications: u64,
    applied: u64,
}

/// The first refusal the loader meets while it walks the graph depth first. The loader stops at
/// the first one, so a later refusal never shows: a file is validated when it is entered
/// (`load.rs:466-534`, `load_text`), before its own `extends` are walked, and the entries of a
/// file are walked in order (`load.rs:895-990`, `extend`): a pack or a missing file is
/// `config-extends-missing`, a target on the stack is `config-extends-cycle` (`load.rs:957`).
/// A file that was loaded before is cached and cannot refuse again (`load.rs:970`).
#[derive(Default)]
struct Flags {
    first: Option<Shape>,
}

impl Flags {
    fn note(&mut self, shape: Shape) {
        self.first.get_or_insert(shape);
    }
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
    let edges = match purity(&files[at]) {
        Purity::Edges(edges) => edges,
        Purity::Invalid => {
            flags.note(Shape::Invalid);
            return node;
        }
        Purity::Rich => {
            flags.note(Shape::Impure);
            return node;
        }
    };
    stack.push(at.to_path_buf());
    let dir = at.parent().unwrap_or(Path::new(""));
    for name in edges {
        if flags.first.is_some() {
            break;
        }
        if name.contains(':') {
            // A pack reference: the harness has no pack behind the loader.
            flags.note(Shape::Missing);
            continue;
        }
        let target = slopvac_fs::lexical_normalize(&dir.join(&name));
        if stack.contains(&target) {
            flags.note(Shape::Cycle);
        } else if !files.contains_key(&target) {
            flags.note(Shape::Missing);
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
    if let Some(first) = flags.first {
        return first;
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
    fn the_pins_hold_for_the_shipped_limits() {
        check_pins();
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
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Invalid);
        // A valid setting is more than a pure file, and the loader does not refuse it.
        g.insert(
            PathBuf::from("leaf0.toml"),
            b"schema_version = 3\nlocale = \"en-US\"\n".to_vec(),
        );
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Impure);
    }

    /// The root extends `first` and `second` in that order, and `a.toml` loops back to the root.
    fn loop_and_bad(first: &str, second: &str) -> Graph {
        let mut g = Graph::new();
        put(
            &mut g,
            "slopvac.toml",
            &[first.to_owned(), second.to_owned()],
        );
        put(&mut g, "a.toml", &["slopvac.toml".to_owned()]);
        g.insert(
            PathBuf::from("bad.toml"),
            b"schema_version = 3\n[x]\n".to_vec(),
        );
        g
    }

    #[test]
    fn an_invalid_child_before_a_back_edge_wins() {
        let g = loop_and_bad("bad.toml", "a.toml");
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Invalid);
        // The loader meets the invalid child first (`load.rs:466-534`): no loop is reported.
        let got = run(&g).expect_err("refused");
        assert!(
            !got.is_empty() && !got.contains(&Code::ExtendsCycle.as_str()),
            "{got:?}"
        );
    }

    #[test]
    fn a_back_edge_before_an_invalid_child_wins() {
        let g = loop_and_bad("a.toml", "bad.toml");
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Cycle);
        assert_eq!(run(&g), Err(vec![Code::ExtendsCycle.as_str()]));
    }

    /// `validate_config` rejects an empty `extends` entry (`schema.rs:163-165`), and the loader
    /// runs it on a file before it walks the file's `extends` (`load.rs:508-524`): the root
    /// that extends itself, then `""`, then a missing file is refused for the empty entry.
    #[test]
    fn an_empty_entry_refuses_the_file_before_its_cycle() {
        let mut g = Graph::new();
        put(
            &mut g,
            "slopvac.toml",
            &[
                "slopvac.toml".to_owned(),
                String::new(),
                "missing.toml".to_owned(),
            ],
        );
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Invalid);
        // `Invalid` is a refusal of the real loader, and not a loop.
        let got = run(&g).expect_err("refused");
        assert!(
            !got.is_empty()
                && !got.contains(&Code::ExtendsCycle.as_str())
                && !got.contains(&Code::ExtendsMissing.as_str()),
            "{got:?}"
        );
    }

    #[test]
    fn a_nested_invalid_key_before_a_back_edge_refuses_the_load() {
        let mut g = Graph::new();
        put(&mut g, "slopvac.toml", &["a.toml".to_owned()]);
        g.insert(
            PathBuf::from("a.toml"),
            b"schema_version = 3\nbogus_key = 1\nextends = [\"slopvac.toml\"]\n".to_vec(),
        );
        assert_eq!(survey(&g, Path::new("slopvac.toml")), Shape::Invalid);
        let got = run(&g).expect_err("refused");
        assert!(
            !got.is_empty() && !got.contains(&Code::ExtendsCycle.as_str()),
            "{got:?}"
        );
    }

    /// One file of 1 MiB applied `n` times, through `n` small files that extend it. The first
    /// small file is padded so that the applied bytes are `cap + over`.
    fn applied_at(n: usize, over: u64) -> Graph {
        let mut g = Graph::new();
        let mids = names("mid", n);
        put(&mut g, "slopvac.toml", &mids);
        for mid in &mids {
            put(&mut g, mid, &["big.toml".to_owned()]);
        }
        put(&mut g, "big.toml", &[]);
        pad_to(
            g.get_mut(Path::new("big.toml")).expect("big"),
            MAX_CONFIG_BYTES as usize,
        );
        let mid_len = g[Path::new("mid0.toml")].len() as u64;
        let others: u64 = (1..n).map(|_| mid_len).sum();
        let want = EXTENDS_APPLIED_BYTES + over - n as u64 * MAX_CONFIG_BYTES - others;
        pad_to(
            g.get_mut(Path::new("mid0.toml")).expect("mid"),
            want as usize,
        );
        g
    }

    #[test]
    fn applied_bytes_over_64_mib_is_a_budget_refusal() {
        // 63 applications of a 1 MiB file, through 63 small files, one of them padded: the
        // depth is 2, the applications 126, the bytes read about 2 MiB, and no file is over
        // 1 MiB, so only the applied-bytes cap can trip.
        let at = applied_at(63, 0);
        let c = counts(&at);
        assert_eq!(c.applied, EXTENDS_APPLIED_BYTES);
        assert!(c.levels <= 2 && c.applications <= EXTENDS_FILES);
        assert!(c.read <= EXTENDS_BYTES && c.largest_extended <= CONFIG_FILE_BYTES);
        agree(&at, Expect::Loads);
        let over = applied_at(63, 1);
        assert_eq!(counts(&over).applied, EXTENDS_APPLIED_BYTES + 1);
        agree(&over, Expect::Budget);
    }
}
