//! Conformance row V10 (policies.md section 4): each 2.x setting in the mapping table of
//! config.md, section 5.2, maps in `slopvac migrate` or produces `config-legacy-dropped`. One test
//! per disposition of section 5.1 (preserve, migrate, remove, remove lossless, remove with a
//! notice, none, and preserve of a rejection). The locale rows are in
//! `crates/slopvac/tests/it/migrate_locale.rs`. The tests assert on the structured result of
//! `migrate_config`: the parsed document, the dropped records and the removal records.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use slopvac_migrate::{
    Dropped, Error, Options, Plan, RenameTable, Rewrite, apply, migrate_config, plan,
};

fn migrate(text: &str) -> Result<Rewrite, Error> {
    migrate_config(
        text,
        "slopvac.toml",
        &RenameTable::bundled(),
        Options::default(),
    )
}

fn migrated(text: &str) -> toml::Table {
    let rewrite = migrate(text).unwrap_or_else(|e| panic!("{text:?} does not migrate: {e:?}"));
    toml::from_str(&rewrite.text).expect("the migrated text is TOML")
}

/// The `(key, line)` of each setting that stops the migration, in order.
fn dropped(text: &str) -> Vec<(String, usize)> {
    match migrate(text) {
        Err(Error::Dropped(d)) => d.into_iter().map(|d| (d.key, d.line)).collect(),
        other => panic!("expected a dropped setting for {text:?}, got {other:?}"),
    }
}

const STEERING: &str = "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n";

fn write(root: &Path, name: &str, text: &str) {
    fs::write(root.join(name), text).expect("write a project file");
}

fn plan_of(root: &Path) -> Result<Plan, Error> {
    plan(root, &RenameTable::bundled(), Options::default(), STEERING)
}

fn applied(root: &Path) {
    let p = plan_of(root).expect("plans");
    let cache = tempfile::tempdir().expect("cache");
    apply(root, &p, cache.path()).expect("applies");
}

fn keys(records: &[Dropped]) -> Vec<(&str, usize)> {
    records.iter().map(|d| (d.key.as_str(), d.line)).collect()
}

/// The value at a `/`-separated path of `doc`; an all-digit segment indexes an array.
fn at<'a>(doc: &'a toml::Table, path: &str) -> Option<&'a toml::Value> {
    let mut parts = path.split('/');
    let mut value = doc.get(parts.next()?)?;
    for part in parts {
        value = match part.parse::<usize>() {
            Ok(i) => value.get(i)?,
            Err(_) => value.get(part)?,
        };
    }
    Some(value)
}

/// A TOML value from its literal text.
fn lit(text: &str) -> toml::Value {
    toml::from_str::<toml::Table>(&format!("v = {text}"))
        .expect("a TOML literal")
        .remove("v")
        .expect("v")
}

// The tables below hold the rows of config.md section 5.2, with expectations written from the
// table's text and not from the code's allowlists.

/// A setting that `migrate` rewrites: the row, the 2.x input, and each `(path in the migrated
/// document, TOML literal of its value)` the row states.
type Row<T> = (&'static str, &'static str, &'static [T]);

const REWRITTEN: &[Row<(&str, &str)>] = &[
    (
        "mode",
        "mode = \"code-comments\"\n",
        &[("mode", "\"code-comments\"")],
    ),
    (
        "profile",
        "profile = \"strict\"\n",
        &[("profile", "\"strict\"")],
    ),
    (
        "exclude, in order",
        "exclude = [\"*.md\", \"keep/\"]\n",
        &[("exclude", "[\"*.md\", \"keep/\"]")],
    ),
    (
        "negated globs in exclude",
        "exclude = [\"build/**\", \"!build/api/\"]\n",
        &[("exclude", "[\"build/**\", \"!build/api/\"]")],
    ),
    (
        "categories.<name> as a bare level",
        "[categories]\nprose-craft = \"warning\"\n",
        &[("categories/core:prose-craft", "\"warning\"")],
    ),
    (
        "categories.<name>.severity",
        "[categories.prose-craft]\nseverity = \"warning\"\nweight = 2\n",
        &[
            ("categories/core:prose-craft/severity", "\"warning\""),
            ("categories/core:prose-craft/weight", "2"),
        ],
    ),
    (
        "categories.<name>.minimum_severity",
        "[categories.prose-craft]\nminimum_severity = \"error\"\n",
        &[("categories/core:prose-craft/minimum_severity", "\"error\"")],
    ),
    (
        "categories.<name>.minimum_severity = off",
        "[categories.prose-craft]\nminimum_severity = \"off\"\n",
        &[("categories/core:prose-craft/minimum_severity", "\"off\"")],
    ),
    (
        "categories.<name>.max_per_100_words",
        "[categories.prose-craft]\nmax_per_100_words = 1.5\n",
        &[("categories/core:prose-craft/max_per_100_words", "1.5")],
    ),
    (
        "categories.<name>.weight",
        "[categories.prose-craft]\nweight = 3\n",
        &[("categories/core:prose-craft/weight", "3")],
    ),
    (
        "rules.<id> as a bare level",
        "[rules]\n\"prose-format.no-unicode-dash\" = \"off\"\n",
        &[("rules/core:prose-format.no-unicode-dash", "\"off\"")],
    ),
    (
        "rules.<id>.severity as a table",
        "[rules.\"prose-format.no-unicode-dash\"]\nseverity = \"error\"\n",
        &[("rules/core:prose-format.no-unicode-dash", "\"error\"")],
    ),
    (
        "thresholds/max_total_per_100_words",
        "[thresholds]\nmax_total_per_100_words = 4.5\n",
        &[("thresholds/max_total_per_100_words", "4.5")],
    ),
    (
        "thresholds/max_errors",
        "[thresholds]\nmax_errors = 2\n",
        &[("thresholds/max_errors", "2")],
    ),
    (
        "thresholds/max_warnings",
        "[thresholds]\nmax_warnings = 7\n",
        &[("thresholds/max_warnings", "7")],
    ),
    (
        "thresholds/min_score",
        "[thresholds]\nmin_score = 80.5\n",
        &[("thresholds/min_score", "80.5")],
    ),
    (
        "thresholds/max_unicode_dashes",
        "[thresholds]\nmax_unicode_dashes = 2\n",
        &[("thresholds/max_unicode_dashes", "2")],
    ),
    (
        "locale.default = en-US",
        "[locale]\ndefault = \"en-US\"\n",
        &[("locale", "\"en-US\"")],
    ),
    (
        "locale.default = en-GB",
        "[locale]\ndefault = \"en-GB\"\n",
        &[("locale", "\"en-GB\"")],
    ),
    (
        "locale.default = und",
        "[locale]\ndefault = \"und\"\n",
        &[("locale", "\"und\"")],
    ),
    (
        "locale/allow",
        "[locale]\nallow = [\"foo\", \"bar\"]\n",
        &[("terms/allow", "[\"foo\", \"bar\"]")],
    ),
    (
        "vocabulary/path",
        "[vocabulary]\npath = \"words.toml\"\n",
        &[("terms/blocklists", "[\"words.toml\"]")],
    ),
    (
        "guidance/write",
        "[guidance]\nwrite = \"auto\"\n",
        &[("guidance/write", "\"auto\"")],
    ),
    (
        "guidance/review",
        "[guidance]\nreview = \"auto\"\n",
        &[("guidance/review", "\"auto\"")],
    ),
    (
        "guidance/review_depth",
        "[guidance]\nreview_depth = \"self\"\n",
        &[("guidance/review_depth", "\"self\"")],
    ),
    (
        "guidance/report",
        "[guidance]\nreport = \"auto\"\n",
        &[("guidance/report", "\"auto\"")],
    ),
    (
        "overrides[].files, negated globs in order",
        "[[overrides]]\nfiles = [\"a/**\", \"!a/b/\"]\n",
        &[("overrides/0/files", "[\"a/**\", \"!a/b/\"]")],
    ),
    (
        "overrides[].profile",
        "[[overrides]]\nfiles = [\"a\"]\nprofile = \"normal\"\n",
        &[("overrides/0/profile", "\"normal\"")],
    ),
    (
        "overrides[].categories",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.categories]\nprose-craft = \"off\"\n",
        &[("overrides/0/categories/core:prose-craft", "\"off\"")],
    ),
    (
        "overrides[].rules",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.rules.\"prose-format.no-unicode-dash\"]\nseverity = \"off\"\n",
        &[(
            "overrides/0/rules/core:prose-format.no-unicode-dash",
            "\"off\"",
        )],
    ),
    (
        "overrides[].thresholds",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.thresholds]\nmax_errors = 0\n",
        &[("overrides/0/thresholds/max_errors", "0")],
    ),
    (
        "overrides[].locale.default",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.locale]\ndefault = \"en-GB\"\n",
        &[("overrides/0/locale", "\"en-GB\"")],
    ),
    (
        "overrides[].locale.allow",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.locale]\nallow = [\"bar\"]\n",
        &[("overrides/0/terms/allow", "[\"bar\"]")],
    ),
    (
        "overrides[].vocabulary.path",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.vocabulary]\npath = \"w.toml\"\n",
        &[("overrides/0/terms/blocklists", "[\"w.toml\"]")],
    ),
];

/// A row after which the migrated document holds no value at a path.
const ABSENT: &[Row<&str>] = &[
    (
        "locale.allow leaves no `locale` table",
        "[locale]\nallow = [\"foo\"]\n",
        &["locale"],
    ),
    (
        "vocabulary.path leaves no `vocabulary` table",
        "[vocabulary]\npath = \"words.toml\"\n",
        &["vocabulary"],
    ),
    (
        "vale.enabled = false deletes the table, with every other vale key",
        "[vale]\nenabled = false\nbinary = \"v\"\nconfig = \"c\"\nstyles = [\"s\"]\n",
        &["vale"],
    ),
    (
        "overrides[].vale lossless like the project-level rows",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.vale]\nenabled = false\nbinary = \"v\"\n",
        &["overrides/0/vale"],
    ),
    (
        "guidance.level is not written",
        "[guidance]\nwrite = \"auto\"\n",
        &["guidance/level"],
    ),
];

/// A setting that stops the migration: the row, the 2.x input, and the `(key, line)` records.
const STOPPED: &[Row<(&str, usize)>] = &[
    (
        "vale.enabled = true",
        "[vale]\nenabled = true\n",
        &[("vale.enabled", 2)],
    ),
    (
        "vale.binary alone",
        "[vale]\nbinary = \"v\"\n",
        &[("vale.binary", 2)],
    ),
    (
        "vale.config alone",
        "[vale]\nconfig = \"c\"\n",
        &[("vale.config", 2)],
    ),
    (
        "vale.styles alone",
        "[vale]\nstyles = [\"s\"]\n",
        &[("vale.styles", 2)],
    ),
    (
        "vale.binary beside enabled = true",
        "[vale]\nenabled = true\nbinary = \"v\"\n",
        &[("vale.enabled", 2), ("vale.binary", 3)],
    ),
    (
        "overrides[].vale.enabled = true",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.vale]\nenabled = true\n",
        &[("overrides[0].vale.enabled", 4)],
    ),
    (
        "overrides[].vale.styles alone",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.vale]\nstyles = [\"s\"]\n",
        &[("overrides[0].vale.styles", 4)],
    ),
    (
        "locale.default outside en-US, en-GB and und",
        "[locale]\ndefault = \"de-DE\"\n",
        &[("locale.default", 2)],
    ),
    (
        "overrides[].locale.default outside the supported set",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.locale]\ndefault = \"fr-FR\"\n",
        &[("overrides[0].locale.default", 4)],
    ),
    (
        "overrides[].guidance, which 2.x rejected",
        "[[overrides]]\nfiles = [\"a\"]\n[overrides.guidance]\nwrite = \"off\"\n",
        &[("overrides[0].guidance", 3)],
    ),
    ("an unknown key", "bogus = 1\n", &[("bogus", 1)]),
    (
        "an unknown threshold",
        "[thresholds]\nmax_bogus = 1\n",
        &[("thresholds.max_bogus", 2)],
    ),
    (
        "an unknown guidance key",
        "[guidance]\nbogus = 1\n",
        &[("guidance.bogus", 2)],
    ),
];

mod conformance {
    use super::*;

    /// Disposition `preserve`: the key and its value carry over, and the version is added.
    /// Conformance: V10
    #[test]
    fn a_preserved_setting_keeps_its_key_and_value() {
        let doc = migrated(
            "mode = \"prose\"\nprofile = \"strict\"\nexclude = [\"build/**\", \"!build/api/\"]\n\
             [thresholds]\nmax_errors = 2\nmin_score = 80.0\n\
             [guidance]\nwrite = \"auto\"\nreview_depth = \"self\"\n\
             [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n[overrides.thresholds]\nmax_errors = 0\n",
        );
        assert_eq!(doc["schema_version"].as_integer(), Some(3));
        assert_eq!(doc["mode"].as_str(), Some("prose"));
        assert_eq!(doc["profile"].as_str(), Some("strict"));
        let exclude: Vec<&str> = doc["exclude"]
            .as_array()
            .expect("exclude")
            .iter()
            .filter_map(toml::Value::as_str)
            .collect();
        assert_eq!(exclude, ["build/**", "!build/api/"]);
        assert_eq!(doc["thresholds"]["max_errors"].as_integer(), Some(2));
        assert_eq!(doc["thresholds"]["min_score"].as_float(), Some(80.0));
        assert_eq!(doc["guidance"]["write"].as_str(), Some("auto"));
        assert_eq!(doc["guidance"]["review_depth"].as_str(), Some("self"));
        let scope = &doc["overrides"][0];
        assert_eq!(scope["profile"].as_str(), Some("normal"));
        assert_eq!(scope["thresholds"]["max_errors"].as_integer(), Some(0));
    }

    /// Disposition `migrate`: the setting moves to its 3.0 key or form.
    /// Conformance: V10
    #[test]
    fn a_migrated_setting_takes_its_3_0_key_and_form() {
        let doc = migrated(
            "[locale]\nallow = [\"foo\"]\n\
             [rules.\"prose-format.no-unicode-dash\"]\nseverity = \"off\"\n\
             [categories.prose-craft]\nseverity = \"warning\"\n\
             [[overrides]]\nfiles = [\"a/**\"]\n[overrides.locale]\nallow = [\"bar\"]\n",
        );
        assert!(!doc.contains_key("locale"), "{doc:?}");
        assert_eq!(doc["terms"]["allow"][0].as_str(), Some("foo"));
        assert_eq!(
            doc["rules"]["core:prose-format.no-unicode-dash"].as_str(),
            Some("off")
        );
        assert_eq!(
            doc["categories"]["core:prose-craft"].as_str(),
            Some("warning")
        );
        assert_eq!(
            doc["overrides"][0]["terms"]["allow"][0].as_str(),
            Some("bar")
        );
    }

    /// Disposition `remove`: the migration stops with a record that names the key and the line,
    /// and it names every such setting in one run.
    /// Conformance: V10
    #[test]
    fn a_removed_setting_stops_the_migration_with_a_located_record() {
        assert_eq!(
            dropped(
                "[vale]\nenabled = true\nbinary = \"vale\"\nconfig = \"v.ini\"\nstyles = [\"a\"]\n"
            ),
            [
                ("vale.enabled".to_owned(), 2),
                ("vale.binary".to_owned(), 3),
                ("vale.config".to_owned(), 4),
                ("vale.styles".to_owned(), 5),
            ]
        );
        assert_eq!(
            dropped("[vale]\nbinary = \"vale\"\n"),
            [("vale.binary".to_owned(), 2)]
        );
        assert_eq!(
            dropped("[[overrides]]\nfiles = [\"a\"]\n[overrides.vale]\nenabled = true\n"),
            [("overrides[0].vale.enabled".to_owned(), 4)]
        );
    }

    /// Disposition `remove, lossless`: `vale.enabled = false` drops the table and the migration
    /// goes on.
    /// Conformance: V10
    #[test]
    fn a_lossless_removal_deletes_the_table_and_continues() {
        let rewrite = migrate("[vale]\nenabled = false\nbinary = \"vale\"\nstyles = [\"a\"]\n")
            .expect("migrates");
        let doc: toml::Table = toml::from_str(&rewrite.text).expect("TOML");
        assert!(!doc.contains_key("vale"), "{doc:?}");
        assert!(rewrite.removed_rules.is_empty() && rewrite.removed_categories.is_empty());
        assert!(
            rewrite.notes.iter().any(|n| n.contains("vale")),
            "the deletion is listed: {:?}",
            rewrite.notes
        );
    }

    /// Disposition `remove, with a notice`: a rule or category that 3.0 removed is dropped with a
    /// record for each use, and the migration succeeds.
    /// Conformance: V10
    #[test]
    fn a_removed_rule_or_category_is_dropped_with_a_notice_record() {
        let removed: toml::Table = toml::from_str(
            &std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../docs/contract/compat/removed-rules.toml"),
            )
            .expect("removed-rules.toml"),
        )
        .expect("TOML");
        let id = removed["rules"][0]["id"].as_str().expect("a rule id");
        let rewrite = migrate(&format!(
            "[categories]\nste-vocabulary = \"error\"\n[rules]\n\"{id}\" = \"error\"\n"
        ))
        .expect("a removal with a notice does not stop the migration");
        assert_eq!(
            keys(&rewrite.removed_rules),
            [(format!("rules.{id}").as_str(), 4)]
        );
        assert_eq!(
            keys(&rewrite.removed_categories),
            [("categories.ste-vocabulary", 2)]
        );
        let doc: toml::Table = toml::from_str(&rewrite.text).expect("TOML");
        let empty = |key: &str| {
            doc.get(key)
                .and_then(toml::Value::as_table)
                .is_none_or(toml::Table::is_empty)
        };
        assert!(empty("rules") && empty("categories"), "{doc:?}");
    }

    /// Disposition `none`: the migration writes no `guidance.level`, which 3.0 adds.
    /// Conformance: V10
    #[test]
    fn a_new_3_0_setting_is_not_written() {
        let doc = migrated("[guidance]\nwrite = \"auto\"\n");
        assert!(doc["guidance"].get("level").is_none(), "{doc:?}");
    }

    /// Disposition `preserve (rejected)`: what 2.x rejected stays an error, with the line.
    /// Conformance: V10
    #[test]
    fn a_setting_that_2x_rejected_is_still_rejected() {
        assert_eq!(
            dropped("[[overrides]]\nfiles = [\"a\"]\n[overrides.guidance]\nwrite = \"off\"\n"),
            [("overrides[0].guidance".to_owned(), 3)]
        );
        assert_eq!(dropped("bogus = 1\n"), [("bogus".to_owned(), 1)]);
    }

    /// Every mapping row of section 5.2 that `migrate` rewrites yields what the row states.
    /// Conformance: V10
    #[test]
    fn every_rewritten_mapping_row_yields_what_config_md_states() {
        let mut failures = Vec::new();
        for (row, input, expected) in REWRITTEN {
            let Ok(rewrite) = migrate(input) else {
                failures.push(format!("{row}: does not migrate"));
                continue;
            };
            let doc: toml::Table = toml::from_str(&rewrite.text).expect("TOML");
            if at(&doc, "schema_version") != Some(&lit("3")) {
                failures.push(format!("{row}: schema_version = 3 is not added"));
            }
            for (path, want) in *expected {
                let got = at(&doc, path);
                if got != Some(&lit(want)) {
                    failures.push(format!("{row}: `{path}` is {got:?}, want {want}"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Rows whose result is a deleted or unwritten key leave nothing at its path.
    /// Conformance: V10
    #[test]
    fn a_row_that_deletes_or_never_writes_a_key_leaves_nothing_there() {
        let mut failures = Vec::new();
        for (row, input, paths) in ABSENT {
            let Ok(rewrite) = migrate(input) else {
                failures.push(format!("{row}: does not migrate"));
                continue;
            };
            let doc: toml::Table = toml::from_str(&rewrite.text).expect("TOML");
            for path in *paths {
                if let Some(got) = at(&doc, path) {
                    failures.push(format!("{row}: `{path}` is {got:?}, want nothing"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Every mapping row of section 5.2 that removes a setting stops the migration with a record
    /// that names the key and its line.
    /// Conformance: V10
    #[test]
    fn every_removed_mapping_row_stops_with_a_located_record() {
        let mut failures = Vec::new();
        for (row, input, expected) in STOPPED {
            let want: Vec<(String, usize)> = expected
                .iter()
                .map(|(k, l)| ((*k).to_owned(), *l))
                .collect();
            match migrate(input) {
                Err(Error::Dropped(d)) => {
                    let got: Vec<(String, usize)> =
                        d.into_iter().map(|d| (d.key, d.line)).collect();
                    if got != want {
                        failures.push(format!("{row}: {got:?}, want {want:?}"));
                    }
                }
                other => failures.push(format!("{row}: expected a stop, got {other:?}")),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Rows `File .slopvac.toml` and `No version field`: the dotfile becomes `slopvac.toml` in its
    /// directory with `schema_version = 3`, and the migration stops when `slopvac.toml` exists.
    /// Conformance: V10
    #[test]
    fn the_dotfile_row_renames_the_file_and_stops_beside_a_slopvac_toml() {
        let dir = tempfile::tempdir().expect("project");
        write(dir.path(), ".slopvac.toml", "profile = \"strict\"\n");
        applied(dir.path());
        assert!(!dir.path().join(".slopvac.toml").exists());
        let new: toml::Table =
            toml::from_str(&fs::read_to_string(dir.path().join("slopvac.toml")).expect("new file"))
                .expect("TOML");
        assert_eq!(new["profile"].as_str(), Some("strict"));
        assert_eq!(new["schema_version"].as_integer(), Some(3));

        let both = tempfile::tempdir().expect("project");
        write(both.path(), ".slopvac.toml", "profile = \"strict\"\n");
        write(both.path(), "slopvac.toml", "schema_version = 3\n");
        assert!(matches!(plan_of(both.path()), Err(Error::Conflict(_))));
    }

    /// Row `[tool.slopvac]`: a new `slopvac.toml` next to `pyproject.toml` holds the table, and the
    /// table leaves `pyproject.toml` with the rest of its content and comments.
    /// Conformance: V10
    #[test]
    fn the_tool_table_row_moves_the_table_to_a_slopvac_toml_beside_pyproject() {
        let dir = tempfile::tempdir().expect("project");
        write(
            dir.path(),
            "pyproject.toml",
            "[project]\nname = \"x\" # keep\n\n[tool.slopvac]\nprofile = \"normal\"\n",
        );
        applied(dir.path());
        let py = fs::read_to_string(dir.path().join("pyproject.toml")).expect("pyproject");
        assert!(
            py.contains("name = \"x\" # keep") && !py.contains("slopvac"),
            "{py}"
        );
        let new: toml::Table =
            toml::from_str(&fs::read_to_string(dir.path().join("slopvac.toml")).expect("new file"))
                .expect("TOML");
        assert_eq!(new["profile"].as_str(), Some("normal"));
        assert_eq!(new["schema_version"].as_integer(), Some(3));
    }

    /// Row `Duplicate override scopes rejected`: two scopes with the same `files` fail with
    /// `config-duplicate-scope`.
    /// Conformance: V10
    #[test]
    fn the_duplicate_scope_row_fails_with_config_duplicate_scope() {
        let dir = tempfile::tempdir().expect("project");
        write(
            dir.path(),
            "slopvac.toml",
            "[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
             [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"strict\"\n",
        );
        let err = plan_of(dir.path()).expect_err("a repeated scope stops the plan");
        assert!(err.to_string().contains("config-duplicate-scope"), "{err}");
    }

    /// Row `vocabulary.path`: the blocklist moves to `terms.blocklists`, its file gets
    /// `schema_version = 3` and keeps `word`, `pos` and `reason`, a `pos` that 3.0 does not accept takes its long
    /// form, and each of the four STE vocabulary rules that no `rules` entry names is set to
    /// `warning`.
    /// Conformance: V10
    #[test]
    fn the_vocabulary_row_rewrites_the_blocklist_and_turns_the_four_rules_on() {
        let dir = tempfile::tempdir().expect("project");
        write(
            dir.path(),
            "slopvac.toml",
            "[vocabulary]\npath = \"words.toml\"\n",
        );
        write(
            dir.path(),
            "words.toml",
            "[[entries]]\nword = \"utilize\"\npos = \" Noun \"\nreason = \"Use `use`.\"\n",
        );
        applied(dir.path());
        let config: toml::Table =
            toml::from_str(&fs::read_to_string(dir.path().join("slopvac.toml")).expect("config"))
                .expect("TOML");
        assert_eq!(
            at(&config, "terms/blocklists"),
            Some(&lit("[\"words.toml\"]"))
        );
        assert!(config.get("vocabulary").is_none(), "{config:?}");
        let warned = config["rules"]
            .as_table()
            .expect("rules")
            .values()
            .filter(|v| v.as_str() == Some("warning"))
            .count();
        assert_eq!(warned, 4, "{config:?}");
        let list: toml::Table =
            toml::from_str(&fs::read_to_string(dir.path().join("words.toml")).expect("list"))
                .expect("TOML");
        assert_eq!(list["schema_version"].as_integer(), Some(3));
        let entry = &list["entries"][0];
        assert_eq!(entry["word"].as_str(), Some("utilize"));
        assert_eq!(entry["pos"].as_str(), Some("noun"));
        assert_eq!(entry["reason"].as_str(), Some("Use `use`."));
    }
}
