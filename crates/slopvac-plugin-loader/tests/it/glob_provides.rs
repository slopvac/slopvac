//! A glob in `provides` expands against the files the plugin holds.

#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;

use proptest::prelude::*;
use rstest::rstest;
use slopvac_plugin_loader::{
    DirSource, LoadedPlugin, MANIFEST_FILE, MAX_PLUGIN_FILES, PluginLoadError, PluginSource,
    Plugins, Source, SourceError,
};

fn plugin(genres: &str, files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\ngenres = {genres}\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    for file in files {
        let target = dir.path().join(file);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let stem = target.file_stem().unwrap().to_str().unwrap().to_owned();
        fs::write(&target, format!("schema_version: 3\nid: {stem}\n")).unwrap();
    }
    dir
}

fn genre_ids(dir: &tempfile::TempDir) -> Result<Vec<String>, PluginLoadError> {
    let loaded = LoadedPlugin::load(&DirSource::new(dir.path()), Source::Data)?;
    let plugins = Plugins::new(vec![loaded], &[])?;
    Ok(plugins.genres().map(|g| g.id.clone()).collect())
}

const FILES: [&str; 3] = ["genres/b.yaml", "genres/a.yaml", "genres/sub/c.yaml"];

#[rstest]
#[case::star_stays_in_one_directory(r#"["genres/*.yaml"]"#, &["a", "b"])]
#[case::double_star_crosses_directories(r#"["genres/**/*.yaml"]"#, &["a", "b", "c"])]
#[case::question_mark_is_one_character(r#"["genres/?.yaml"]"#, &["a", "b"])]
#[case::a_listed_file_is_not_repeated(r#"["genres/b.yaml", "genres/*.yaml"]"#, &["b", "a"])]
#[case::no_match_adds_nothing(r#"["genres/*.json"]"#, &[])]
fn a_glob_expands_to_the_files_it_matches(#[case] genres: &str, #[case] ids: &[&str]) {
    let dir = plugin(genres, &FILES);

    assert_eq!(genre_ids(&dir).unwrap(), ids);
}

#[test]
fn a_glob_that_does_not_parse_is_refused() {
    let dir = plugin(r#"["genres/[.yaml"]"#, &FILES);

    let err = genre_ids(&dir).unwrap_err();

    assert!(matches!(err, PluginLoadError::Glob { .. }), "{err}");
}

#[test]
fn a_link_in_a_plugin_that_a_glob_lists_is_refused() {
    let dir = plugin(r#"["genres/*.yaml"]"#, &FILES);
    symlink(
        dir.path().join("genres/a.yaml"),
        dir.path().join("genres/link.yaml"),
    )
    .unwrap();

    let err = genre_ids(&dir).unwrap_err();

    assert!(
        matches!(err, PluginLoadError::Source(SourceError::Link { .. })),
        "{err}"
    );
}

#[test]
fn a_plugin_over_the_file_cap_is_refused_before_a_file_is_read() {
    let names: Vec<String> = (0..=MAX_PLUGIN_FILES)
        .map(|i| format!("genres/g{i}.yaml"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let dir = plugin(r#"["genres/*.yaml"]"#, &refs);
    // Unreadable content proves the cap is checked first.
    for name in &names {
        fs::write(dir.path().join(name), "not: a genre\n").unwrap();
    }

    let err = genre_ids(&dir).unwrap_err();

    assert!(
        matches!(
            err,
            PluginLoadError::Budget {
                budget: slopvac_rules::PluginBudget::Files,
                ..
            }
        ),
        "{err}"
    );
}

/// A manifest entry holding `glob` as a TOML literal string, which needs no escapes.
fn hostile(glob: &str) -> tempfile::TempDir {
    plugin(&format!("['{glob}']"), &[])
}

#[rstest]
#[case::deep_braces("{".repeat(300))]
#[case::deep_brackets("[".repeat(300))]
#[case::nesting_just_over_the_limit("{a,".repeat(9) + &"}".repeat(9))]
#[case::many_alternatives(format!("{{{}}}", vec!["a"; 400].join(",")))]
#[case::long_pattern("a*".repeat(300))]
#[case::long_wildcards("*".repeat(600))]
fn a_hostile_glob_is_refused_with_a_typed_error(#[case] glob: String) {
    let err = genre_ids(&hostile(&glob)).unwrap_err();

    assert!(matches!(err, PluginLoadError::GlobTooComplex), "{err}");
    assert_eq!(err.code(), Some("plugin-glob-too-complex"));
}

/// `]` right after `{` is a literal to globset, so a scan that counts brackets sees depth 1 while
/// the regex nests 128 groups deep. The compile itself must refuse it.
#[test]
fn hidden_nesting_behind_literal_brackets_is_refused_not_a_panic() {
    let glob = "{]".repeat(128) + "a" + &"}".repeat(128);

    let err = genre_ids(&hostile(&glob)).unwrap_err();

    assert!(matches!(err, PluginLoadError::GlobTooComplex), "{err}");
}

#[test]
fn a_glob_at_the_limits_still_compiles() {
    let nested = "{a,".repeat(8) + "b" + &"}".repeat(8);
    let alternatives = format!("{{{}}}", vec!["a"; 200].join(","));

    for glob in [nested, alternatives, "*".repeat(500)] {
        assert_eq!(genre_ids(&hostile(&glob)).unwrap(), Vec::<String>::new());
    }
}

proptest! {
    /// No glob, however built, makes `provides` expansion panic: it loads or it is refused.
    #[test]
    fn expansion_never_panics_on_an_arbitrary_glob(
        glob in proptest::collection::vec(
            proptest::sample::select(vec!['{', '}', '[', ']', '*', '?', ',', '!', '-', '^', 'a', 'b', '/', '.']),
            0..700,
        )
    ) {
        let glob: String = glob.into_iter().collect();
        prop_assume!(!glob.is_empty() && !glob.starts_with('/') && !glob.split('/').any(|s| s == ".."));
        let outcome = genre_ids(&hostile(&glob));
        prop_assert!(outcome.is_ok() || outcome.is_err());
    }


    /// Runs of opening and closing brackets in any mix never panic expansion.
    #[test]
    fn bracket_runs_never_panic_expansion(
        runs in proptest::collection::vec(
            (proptest::sample::select(vec!["{", "[", "]", "}", "{]", "[!", "{a,", "\\\\"]), 1..140_usize),
            1..6,
        )
    ) {
        let glob: String = runs.iter().map(|(t, n)| t.repeat(*n)).collect::<String>() + "a";
        prop_assume!(glob.len() <= 600);
        let outcome = genre_ids(&hostile(&glob));
        prop_assert!(outcome.is_ok() || outcome.is_err());
    }

    /// Whatever files a directory holds, `dir/*.yaml` loads exactly those files, in path order.
    #[test]
    fn a_star_glob_loads_exactly_the_matching_files(
        stems in proptest::collection::btree_set("[a-z][a-z0-9]{0,5}", 0..8),
        other in proptest::collection::btree_set("[a-z][a-z0-9]{0,5}", 0..4),
    ) {
        let yaml: Vec<String> = stems.iter().map(|s| format!("genres/{s}.yaml")).collect();
        let text: Vec<String> = other.iter().map(|s| format!("genres/{s}.txt")).collect();
        let refs: Vec<&str> = yaml.iter().chain(&text).map(String::as_str).collect();
        let dir = plugin(r#"["genres/*.yaml"]"#, &refs);

        let ids = genre_ids(&dir).unwrap();

        let expected: Vec<String> = stems.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect();
        prop_assert_eq!(ids, expected);
    }
}

/// `to_string_lossy` would spell the name below as `genres/a\u{fffd}.yaml`, the same as a
/// file that exists next to it, and the listing would hold one path twice.
#[cfg(unix)]
#[test]
fn a_file_name_that_is_not_utf8_is_refused_by_the_listing() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = plugin(r#"["genres/*.yaml"]"#, &["genres/a\u{fffd}.yaml"]);
    let raw = dir
        .path()
        .join("genres")
        .join(OsStr::from_bytes(b"a\xff.yaml"));
    if fs::write(raw, "schema_version: 3\nid: b\n").is_err() {
        // macOS refuses a name that is not UTF-8, so only a file system that takes one can
        // run this test.
        return;
    }

    let err = DirSource::new(dir.path()).files().unwrap_err();

    assert_eq!(err.code(), Some("plugin-file-not-text"), "{err}");
}
