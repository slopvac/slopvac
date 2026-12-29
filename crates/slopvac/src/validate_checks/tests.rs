//! The genre catalogues of a `slopvac validate` run: one core catalogue for the run, and the
//! plugin-sets limit of a lint run across the plugin configs.

use std::fs;
use std::path::Path;

use slopvac_config::frontmatter::{self, Policy};
use slopvac_config::validate::ContentChecks;
use slopvac_config::{Discovery, LoadedConfig, UpgradeHelp, directives};

use super::RunLoaders;
use crate::engine::plugin_sets::MAX_PLUGIN_SETS;
use crate::rule_catalog::loads;

/// A document that names the genre `nosuch`, which no registry holds.
const DOC: &str = "---\nslopvac:\n  v: 3\n  genre: nosuch\n---\n# Title\n\nText.\n";

/// Write the config `config` and the document `doc.md` in `dir`, and return the loaded config.
fn project(root: &Path, dir: &str, config: &str) -> std::sync::Arc<LoadedConfig> {
    let dir = root.join(dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("slopvac.toml"), config).unwrap();
    fs::write(dir.join("doc.md"), DOC).unwrap();
    Discovery::new(crate::lint_settings::presets())
        .nearest(&dir)
        .unwrap()
        .expect("the project has a config")
}

/// The finding of the genre check of `dir/doc.md` under `config`.
fn genre_finding(
    loaders: &RunLoaders,
    root: &Path,
    dir: &str,
    config: &LoadedConfig,
) -> Option<slopvac_config::validate::Finding> {
    let file = root.join(dir).join("doc.md");
    let policy = Policy::from_config(config);
    let front_matter = frontmatter::read(DOC, "doc.md", &policy);
    let inline = directives::read(DOC, "doc.md", &policy);
    loaders.document_genre(Some(config), &file, &front_matter, &inline)
}

/// Two configs that list no plugin both check their documents against the run's one core
/// catalogue: the run builds the core rules once.
#[test]
fn two_plugin_free_configs_build_the_core_once() {
    let dir = tempfile::tempdir().unwrap();
    let a = project(dir.path(), "a", "schema_version = 3\n");
    let b = project(dir.path(), "b", "schema_version = 3\n");
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    loads::take();

    let found_a = genre_finding(&loaders, dir.path(), "a", &a).expect("a genre finding");
    let found_b = genre_finding(&loaders, dir.path(), "b", &b).expect("a genre finding");

    assert_eq!(loads::take(), 1, "one core catalogue for the run");
    for found in [&found_a, &found_b] {
        assert!(!found.unreadable, "{}", found.rendered);
        assert!(
            found.rendered.contains("names no registered genre"),
            "{}",
            found.rendered
        );
    }
}

/// A run checks the plugins of at most [`MAX_PLUGIN_SETS`] configs: with every slot taken, the
/// document of the next plugin config is refused with `config-budget-exceeded`, once, before
/// its plugins are read.
#[test]
fn a_plugin_config_past_the_plugin_sets_limit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let plain = project(dir.path(), "plain", "schema_version = 3\n");
    let listed = project(
        dir.path(),
        "listed",
        "schema_version = 3\n\n[[plugins]]\nid = \"alpha\"\nsource = \"plugins/alpha\"\n",
    );
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    genre_finding(&loaders, dir.path(), "plain", &plain).expect("a genre finding");
    loaders
        .sets
        .get()
        .expect("the first genre built the sets")
        .as_ref()
        .unwrap()
        .borrow_mut()
        .occupy(MAX_PLUGIN_SETS);

    let refused = genre_finding(&loaders, dir.path(), "listed", &listed).expect("a refusal");

    assert!(refused.unreadable, "{}", refused.rendered);
    assert!(
        refused.rendered.contains("config-budget-exceeded"),
        "{}",
        refused.rendered
    );
    assert_eq!(refused.file, "listed/doc.md");
    assert!(
        genre_finding(&loaders, dir.path(), "listed", &listed).is_none(),
        "one refusal for the config"
    );
}

/// The pattern count of the terms files that a lint reads comes from the same loads as the
/// check of each file: each file is read once. Five listed files of 64, 64, 64, 64 and 1
/// patterns pass the cap of 256 at the fifth file, and a reader that would hand a second read
/// a malformed file is never asked twice, so the count and each file's check agree.
#[test]
fn the_pattern_count_comes_from_the_one_read_of_each_terms_file() {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    let dir = tempfile::tempdir().unwrap();
    let mut names = Vec::new();
    for f in 0..5 {
        let count = if f < 4 { 64 } else { 1 };
        let mut body = String::from("schema_version = 3\nterms = []\n");
        for i in 0..count {
            writeln!(body, "\n[[patterns]]\npattern = '\\bACME-{f}-{i}-\\d+\\b'").unwrap();
        }
        let name = format!("patterns-{f}.toml");
        fs::write(dir.path().join(&name), body).unwrap();
        names.push(format!("\"{name}\""));
    }
    let config = project(
        dir.path(),
        ".",
        &format!(
            "schema_version = 3\n\n[terms]\nfiles = [{}]\n",
            names.join(", ")
        ),
    );
    let reads: RefCell<BTreeMap<std::path::PathBuf, usize>> = RefCell::default();
    let read = |path: &Path| {
        let mut reads = reads.borrow_mut();
        let seen = reads.entry(path.to_path_buf()).or_insert(0);
        *seen += 1;
        if *seen > 1 {
            return slopvac_terms::TermsFile::parse(&path.display().to_string(), "not toml");
        }
        slopvac_terms::TermsFile::load(path)
    };
    let listed = crate::lint_terms::config_terms_files(&config);
    let listed: Vec<&Path> = listed.iter().map(std::path::PathBuf::as_path).collect();
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    let checked =
        loaders.terms_files_reading(&config, &listed, dir.path(), &read, &super::file_identity);
    assert_eq!(checked.findings.len(), 1, "{:?}", checked.findings);
    assert!(
        checked.findings[0]
            .rendered
            .contains("cap of 256 patterns at pattern 257"),
        "{:?}",
        checked.findings
    );
    assert!(checked.findings[0].file.ends_with("patterns-4.toml"));
    assert_eq!(reads.borrow().len(), 5);
    assert!(
        reads.borrow().values().all(|&n| n == 1),
        "{:?}",
        reads.borrow()
    );
}

/// Each settings group of a config is counted against the cap, and every group, config and
/// check of a terms file reads it once per run: the base list of 64 patterns passes, the
/// override's list of the same file and four more of 64 passes the cap at its fifth file, and a
/// second config that lists the same file reads it no more.
#[test]
fn each_settings_group_is_counted_from_the_one_read_of_each_terms_file() {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    let dir = tempfile::tempdir().unwrap();
    let mut names = Vec::new();
    for f in 0..5 {
        let mut body = String::from("schema_version = 3\nterms = []\n");
        for i in 0..64 {
            writeln!(body, "\n[[patterns]]\npattern = '\\bACME-{f}-{i}-\\d+\\b'").unwrap();
        }
        let name = format!("patterns-{f}.toml");
        fs::write(dir.path().join(&name), body).unwrap();
        names.push(format!("\"{name}\""));
    }
    let config = project(
        dir.path(),
        ".",
        &format!(
            "schema_version = 3\n\n[terms]\nfiles = [\"patterns-0.toml\"]\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n[overrides.terms]\nfiles = [{}]\n",
            names.join(", ")
        ),
    );
    let other = project(
        dir.path(),
        "sub",
        "schema_version = 3\n\n[terms]\nfiles = [\"../patterns-0.toml\"]\n",
    );
    let reads: RefCell<BTreeMap<std::path::PathBuf, usize>> = RefCell::default();
    let read = |path: &Path| {
        let path = fs::canonicalize(path).unwrap();
        *reads.borrow_mut().entry(path.clone()).or_insert(0) += 1;
        slopvac_terms::TermsFile::load(&path)
    };
    let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
    let checked =
        loaders.terms_files_reading(&config, &[], dir.path(), &read, &super::file_identity);
    assert_eq!(checked.findings.len(), 1, "{:?}", checked.findings);
    assert!(
        checked.findings[0]
            .rendered
            .contains("cap of 256 patterns at pattern 257"),
        "{:?}",
        checked.findings
    );
    assert!(checked.findings[0].file.ends_with("patterns-4.toml"));
    let again = loaders.terms_files_reading(&other, &[], dir.path(), &read, &super::file_identity);
    assert_eq!(again.findings, []);
    assert_eq!(reads.borrow().len(), 5);
    assert!(
        reads.borrow().values().all(|&n| n == 1),
        "{:?}",
        reads.borrow()
    );
}

/// The compiled patterns of a settings group's terms files share one byte budget, as in a lint:
/// two files that each fit it are refused at the pattern of the second that takes their sum
/// past it, and pass a budget of exactly their sum. Each file is read once.
#[test]
fn the_group_byte_budget_sums_the_compiled_sizes_in_rank_order() {
    use std::cell::RefCell;

    let dir = tempfile::tempdir().unwrap();
    let mut sizes = Vec::new();
    for (name, source) in [("a.toml", r"\bACME-\d+\b"), ("b.toml", r"\bPLAT-\d{4}\b")] {
        fs::write(
            dir.path().join(name),
            format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{source}'\n"),
        )
        .unwrap();
        let pattern = slopvac_engine::check_term_pattern(source).unwrap();
        sizes.push(pattern.compiled_size());
    }
    let config = project(
        dir.path(),
        ".",
        "schema_version = 3\n\n[terms]\nfiles = [\"a.toml\", \"b.toml\"]\n",
    );
    let sum: usize = sizes.iter().sum();
    let check = |budget: usize| {
        let reads = RefCell::new(0);
        let read = |path: &Path| {
            *reads.borrow_mut() += 1;
            slopvac_terms::TermsFile::load(path)
        };
        let mut loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
        loaders.term_pattern_bytes = budget;
        let checked =
            loaders.terms_files_reading(&config, &[], dir.path(), &read, &super::file_identity);
        assert_eq!(reads.into_inner(), 2, "one read of each file");
        checked.findings
    };

    assert_eq!(check(sum), []);
    let findings = check(sum - 1);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].file.ends_with("b.toml"), "{findings:?}");
    let refused = slopvac_engine::EngineError::TermPatternBytes {
        limit: sum - 1,
        pattern: 2,
    };
    assert!(
        findings[0].rendered.contains(&refused.to_string()),
        "{findings:?}"
    );
    assert!(!findings[0].unreadable, "{findings:?}");
}

/// The run resolves the identity of each terms file path once: twice the distinct files take
/// twice the lookups, however many files and groups came before.
#[test]
fn each_terms_file_path_is_resolved_once() {
    use std::cell::Cell;

    let lookups = |files: usize| {
        let dir = tempfile::tempdir().unwrap();
        let mut names = Vec::new();
        for f in 0..files {
            let name = format!("terms-{f}.toml");
            fs::write(dir.path().join(&name), "schema_version = 3\nterms = []\n").unwrap();
            names.push(format!("\"{name}\""));
        }
        let config = project(
            dir.path(),
            ".",
            &format!(
                "schema_version = 3\n\n[terms]\nfiles = [{}]\n",
                names.join(", ")
            ),
        );
        let count = Cell::new(0);
        let resolve_path = |path: &Path| {
            count.set(count.get() + 1);
            super::file_identity(path)
        };
        let loaders = RunLoaders::new(dir.path().to_path_buf(), UpgradeHelp::default());
        let checked = loaders.terms_files_reading(
            &config,
            &[],
            dir.path(),
            &slopvac_terms::TermsFile::load,
            &resolve_path,
        );
        assert_eq!(checked.findings, []);
        count.get()
    };

    assert_eq!((lookups(8), lookups(16)), (8, 16));
}
