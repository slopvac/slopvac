//! Conformance row V10 (policies.md section 4): each 2.x setting in the mapping table of
//! config.md, section 5.2, maps in `slopvac migrate` or produces `config-legacy-dropped`. One test
//! per disposition of section 5.1 (preserve, migrate, remove, remove lossless, remove with a
//! notice, none, and preserve of a rejection). The locale rows are in
//! `crates/slopvac/tests/migrate_locale.rs`. The tests assert on the structured result of
//! `migrate_config`: the parsed document, the dropped records and the removal records.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use slopvac_migrate::{Dropped, Error, Options, RenameTable, Rewrite, migrate_config};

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

fn keys(records: &[Dropped]) -> Vec<(&str, usize)> {
    records.iter().map(|d| (d.key.as_str(), d.line)).collect()
}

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
}
