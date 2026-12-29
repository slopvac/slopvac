//! Config rewrite behavior.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_migrate::{Error, Options, RenameTable, migrate_config};

/// The pointer that each removal notice ends with: the table at the tag of this release.
fn removed_pointer() -> String {
    let tag = slopvac_migrate::release_tag();
    format!(
        "see removed-rules.toml at https://github.com/slopvac/slopvac/blob/{tag}/docs/contract/compat/removed-rules.toml"
    )
}

fn migrate(text: &str) -> Result<String, Error> {
    migrate_config(
        text,
        "slopvac.toml",
        &RenameTable::bundled(),
        Options::default(),
    )
    .map(|r| r.text)
}

fn dropped(text: &str) -> Vec<(String, usize)> {
    match migrate(text) {
        Err(Error::Dropped(d)) => d.into_iter().map(|d| (d.key, d.line)).collect(),
        other => panic!("expected Dropped, got {other:?}"),
    }
}

#[test]
fn adds_schema_version_and_keeps_comments() {
    let out = migrate("# Project gate\nprofile = \"strict\" # tier\nmode = \"prose\"\n").unwrap();
    assert!(out.contains("# Project gate\nprofile = \"strict\" # tier\nmode = \"prose\"\n"));
    assert!(out.contains("schema_version = 3"));
}

#[test]
fn renames_categories_and_collapses_severity_only_tables() {
    let out = migrate(
        "[categories]\n# keep quiet\nprose-format = \"off\"\n[categories.prose-craft]\nseverity = \"warning\"\n[categories.ai-residue]\nweight = 2.0\nmax_per_100_words = 1.5\n",
    )
    .unwrap();
    assert!(
        out.contains("# keep quiet\n\"core:prose-format\" = \"off\""),
        "{out}"
    );
    assert!(out.contains("\"core:prose-craft\" = \"warning\""), "{out}");
    assert!(out.contains("[categories.\"core:ai-residue\"]"), "{out}");
    assert!(out.contains("weight = 2.0"), "{out}");
}

#[test]
fn rules_table_form_becomes_bare_level() {
    let out = migrate("[rules.\"prose-format.no-unicode-dash\"]\nseverity = \"off\"\n").unwrap();
    assert!(
        out.contains("\"core:prose-format.no-unicode-dash\" = \"off\""),
        "{out}"
    );
    assert!(!out.contains("[rules."), "{out}");
}

#[test]
fn the_removed_spelling_rule_is_dropped() {
    let out = migrate("[rules]\n\"ste-words.spelling\" = \"off\"\n").unwrap();
    assert!(!out.contains("spelling"), "{out}");
}

#[test]
fn locale_and_vocabulary_move() {
    let out = migrate(
        "[locale]\ndefault = \"en-GB\"\nallow = [\"colour\"]\n[vocabulary]\npath = \"words.toml\"\n",
    )
    .unwrap();
    assert!(out.contains("locale = \"en-GB\""), "{out}");
    assert!(out.contains("[terms]"), "{out}");
    assert!(out.contains("allow = [\"colour\"]"), "{out}");
    assert!(out.contains("blocklists = [\"words.toml\"]"), "{out}");
    assert!(
        !out.contains("[vocabulary]") && !out.contains("[locale]"),
        "{out}"
    );
}

#[test]
fn override_locale_moves_to_override_terms() {
    let out = migrate(
        "[[overrides]]\nfiles = [\"docs/**\", \"!docs/keep.md\"]\n[overrides.locale]\ndefault = \"en-US\"\nallow = [\"x\"]\n",
    )
    .unwrap();
    assert!(
        out.contains("files = [\"docs/**\", \"!docs/keep.md\"]"),
        "{out}"
    );
    assert!(out.contains("locale = \"en-US\""), "{out}");
    assert!(out.contains("[overrides.terms]"), "{out}");
}

#[test]
fn disabled_vale_table_is_deleted() {
    let out = migrate("[vale]\nenabled = false\nbinary = \"vale\"\n").unwrap();
    assert!(!out.contains("vale"), "{out}");
}

#[test]
fn enabled_vale_stops_the_migration_with_line_numbers() {
    let d = dropped("profile = \"normal\"\n[vale]\nenabled = true\nbinary = \"x\"\n");
    assert_eq!(
        d,
        vec![
            ("vale.enabled".to_owned(), 3),
            ("vale.binary".to_owned(), 4)
        ]
    );
}

#[test]
fn vale_without_enabled_false_is_dropped() {
    assert_eq!(
        dropped("[vale]\nstyles = [\"a\"]\n"),
        vec![("vale.styles".to_owned(), 2)]
    );
}

#[test]
fn reports_every_dropped_setting_at_once() {
    let d = dropped(
        "bogus = 1\n[thresholds]\nmax_errors = 0\nweird = 2\n[[overrides]]\nfiles = [\"a\"]\n[overrides.guidance]\nwrite = \"off\"\n",
    );
    assert_eq!(
        d,
        vec![
            ("bogus".to_owned(), 1),
            ("thresholds.weird".to_owned(), 4),
            ("overrides[0].guidance".to_owned(), 7),
        ]
    );
}

#[rstest::rstest]
#[case::array_tables(
    "[thresholds]\nmax_errors = 0\n\n[[overrides]]\nfiles = [\"a\"]\n\n[[overrides]]\nfiles = [\"b\"]\nthresholds.odd = 1\n[overrides.vale]\nenabled = true\n",
    &[("overrides[1].thresholds.odd", 9), ("overrides[1].vale.enabled", 11)],
)]
#[case::inline_tables(
    "overrides = [\n  { files = [\"a\"] },\n  { files = [\"b\"], thresholds = { odd = 1 } },\n]\n[vale]\nenabled = true\n",
    &[("overrides[1].thresholds.odd", 3), ("vale.enabled", 6)],
)]
#[case::quoted_name_with_a_dot(
    "[[overrides]]\nfiles = [\"a\"]\n[[overrides]]\nfiles = [\"b\"]\n[overrides.categories]\n\"no.such\" = \"off\"\n",
    &[("overrides[1].categories.no.such", 6)],
)]
fn nested_settings_are_reported_at_their_lines(
    #[case] text: &str,
    #[case] expected: &[(&str, usize)],
) {
    let expected: Vec<(String, usize)> = expected
        .iter()
        .map(|(key, line)| ((*key).to_owned(), *line))
        .collect();
    assert_eq!(dropped(text), expected);
}

#[test]
fn unknown_names_are_dropped() {
    let cases = [
        ("[rules]\n\"Not A Rule\" = \"off\"\n", "rules.Not A Rule"),
        (
            "[rules]\n\"prose-craft.no-such-rule\" = \"off\"\n",
            "rules.prose-craft.no-such-rule",
        ),
        (
            "[categories]\nno-such-category = \"off\"\n",
            "categories.no-such-category",
        ),
        // 3.0 names that no 2.x config can hold: the spelling rule and its category.
        (
            "[rules]\n\"spelling.locale-variant\" = \"off\"\n",
            "rules.spelling.locale-variant",
        ),
        ("[categories]\nspelling = \"off\"\n", "categories.spelling"),
    ];
    for (text, key) in cases {
        assert_eq!(dropped(text), vec![(key.to_owned(), 2)], "{text}");
    }
}

/// A caller-supplied label is stored once for the run, so a long label costs its size once,
/// not once per blocker (slopvac-8l4.16.74).
#[test]
fn every_blocker_shares_one_copy_of_the_label() {
    use std::fmt::Write as _;
    let label = "l".repeat(100_000);
    let mut text = String::from("[rules]\n");
    for i in 0..150 {
        writeln!(text, "\"no-such-rule-{i}\" = \"off\"").unwrap();
    }
    let blockers = match migrate_config(&text, &label, &RenameTable::bundled(), Options::default())
    {
        Err(Error::Dropped(d)) => d,
        other => panic!("expected Dropped, got {other:?}"),
    };
    let named: Vec<_> = blockers.iter().filter(|d| d.suppressed == 0).collect();
    assert_eq!(named.len(), 100);
    let first = named[0].file.as_os_str().as_encoded_bytes().as_ptr();
    for d in &named {
        assert_eq!(d.file.as_os_str().len(), label.len());
        assert_eq!(d.file.as_os_str().as_encoded_bytes().as_ptr(), first);
    }
}

#[test]
fn already_migrated_is_detected() {
    assert!(matches!(
        migrate("schema_version = 3\n"),
        Err(Error::AlreadyMigrated { .. })
    ));
}

#[test]
fn migration_is_idempotent() {
    let once = migrate("profile = \"strict\"\n[categories]\nprose-craft = \"off\"\n").unwrap();
    assert!(matches!(migrate(&once), Err(Error::AlreadyMigrated { .. })));
}

#[test]
fn a_config_the_version_gate_accepts_or_finds_newer_is_already_migrated() {
    assert!(
        matches!(
            migrate("schema_version = 4\n"),
            Err(Error::AlreadyMigrated { .. })
        ),
        "a newer version counts as migrated"
    );
}

#[test]
fn a_2x_config_migrates_to_one_the_version_gate_accepts() {
    for text in ["profile = \"strict\"\n", "schema_version = 2\n"] {
        let out = migrate(text).unwrap();
        let root = slopvac_config::tree::parse_toml(&out).unwrap();
        assert!(
            slopvac_config::version::check_version(&root, &out).is_ok(),
            "{out}"
        );
    }
}

#[test]
fn guidance_and_thresholds_copy() {
    let src = "[thresholds]\nmax_errors = 2\nmin_score = 80.0\n[guidance]\nwrite = \"auto\"\nreview_depth = \"self\"\n";
    let out = migrate(src).unwrap();
    assert!(out.contains(src), "{out}");
}

#[test]
fn schema_version_two_is_rewritten_to_three() {
    let out = migrate("schema_version = 2\nprofile = \"strict\"\n").unwrap();
    assert_eq!(out, "schema_version = 3\nprofile = \"strict\"\n");
}

#[test]
fn other_schema_versions_are_not_a_2x_config() {
    assert_eq!(
        dropped("schema_version = 1\nprofile = \"strict\"\n"),
        vec![("schema_version".to_owned(), 1)]
    );
}

#[test]
fn a_vocabulary_comment_below_other_tables_stays_above_the_terms_key() {
    let out = migrate(
        "[thresholds]\nmax_errors = 2\n\n# Our word list\n[vocabulary]\npath = \"words.toml\"\n",
    )
    .unwrap();
    assert!(
        out.contains("[terms]\n# Our word list\nblocklists = "),
        "{out}"
    );
    assert!(!out.starts_with('#'), "{out}");
}

#[test]
fn a_vocabulary_comment_after_a_disabled_vale_table_stays_above_the_terms_key() {
    let out = migrate(
        "[vale]\nenabled = false\n\n# Our word list\n[vocabulary]\npath = \"words.toml\"\n",
    )
    .unwrap();
    assert!(
        out.contains("[terms]\n# Our word list\nblocklists = "),
        "{out}"
    );
    assert!(!out.starts_with('#'), "{out}");
}

#[test]
fn a_vocabulary_comment_after_schema_version_leads_the_file() {
    let out = migrate("schema_version = 2\n# Our word list\n[vocabulary]\npath = \"words.toml\"\n")
        .unwrap();
    assert!(out.starts_with("# Our word list\n"), "{out}");
    assert!(out.contains("[terms]\nblocklists = "), "{out}");
}

#[test]
fn vocabulary_comments_follow_the_path_to_blocklists() {
    let out =
        migrate("# Our word list\n[vocabulary]\n# the file\npath = \"words.toml\" # relative\n")
            .unwrap();
    assert_eq!(
        out,
        format!(
            "# Our word list\n\nschema_version = 3\n\n[terms]\n# the file\nblocklists = [\"words.toml\"] # relative\n{VOCABULARY_ON}"
        )
    );
}

#[test]
fn locale_comments_follow_their_values() {
    let out = migrate(
        "# Spelling\n[locale]\n# target\ndefault = \"en-GB\" # UK\n# skip these\nallow = [\"x\"]\n",
    )
    .unwrap();
    assert!(
        out.contains("# Spelling\n# target\nlocale = \"en-GB\" # UK\n"),
        "{out}"
    );
    assert!(out.contains("# skip these\nallow = [\"x\"]"), "{out}");
}
/// The ids in the contract file, which is the one list of removed 2.x rules.
fn removed_ids() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/contract/compat/removed-rules.toml");
    let doc: toml::Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    doc["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

fn removed_rule_text(id: &str) -> String {
    format!(
        "[rules]\n\"{id}\" = \"error\"\n\"prose-format.no-unicode-dash\" = \"warning\"\n[[overrides]]\nfiles = [\"docs/**\"]\n[overrides.rules]\n\"{id}\" = \"off\"\n"
    )
}

#[rstest::rstest]
#[case::plain(false)]
#[case::preserve(true)]
fn removed_rules_leave_the_top_level_and_overrides(#[case] preserve_behavior: bool) {
    for id in removed_ids() {
        let r = migrate_config(
            &removed_rule_text(&id),
            "slopvac.toml",
            &RenameTable::bundled(),
            Options { preserve_behavior },
        )
        .unwrap_or_else(|e| panic!("{id}: {e:?}"));
        assert!(!r.text.contains(&id), "{id}: {}", r.text);
        assert!(
            r.text
                .contains("\"core:prose-format.no-unicode-dash\" = \"warning\""),
            "{id}: {}",
            r.text
        );
    }
}

#[rstest::rstest]
#[case::plain(false)]
#[case::preserve(true)]
fn each_removed_rule_gives_one_migrate_rule_removed_notice_per_use(
    #[case] preserve_behavior: bool,
) {
    for id in removed_ids() {
        let r = migrate_config(
            &removed_rule_text(&id),
            "slopvac.toml",
            &RenameTable::bundled(),
            Options { preserve_behavior },
        )
        .unwrap();
        let notices: Vec<String> = r
            .removed_rules
            .iter()
            .map(slopvac_migrate::Dropped::rule_removed_notice)
            .collect();
        let pointer = removed_pointer();
        assert_eq!(
            notices,
            [
                format!(
                    "migrate-rule-removed: slopvac.toml:2: `rules.{id}`: rule no longer exists in 3.0; {pointer}"
                ),
                format!(
                    "migrate-rule-removed: slopvac.toml:7: `overrides[0].rules.{id}`: rule no longer exists in 3.0; {pointer}"
                ),
            ],
            "{id}"
        );
    }
}

#[test]
fn a_legacy_config_that_is_not_valid_toml_reports_config_parse() {
    let err = migrate("profile = \n").unwrap_err();
    assert!(matches!(err, Error::Parse { .. }), "{err:?}");
    assert_eq!(err.code(), "config-parse");
}

/// The four STE vocabulary rules, the only rules that read a word blocklist. STE ships off.
const VOCABULARY_ON: &str = "\n[rules]\n\"core:ste-verbs.verb-form-not-listed\" = \"warning\"\n\
\"core:ste-words.verb-or-adjective-form-not-permitted\" = \"warning\"\n\
\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\"\n\
\"core:ste-words.word-used-in-wrong-part-of-speech\" = \"warning\"\n";

/// A plain migration of `vocabulary.path` turns on the rules that read the blocklist, at their
/// catalogue levels, so the migrated config still checks it.
#[test]
fn a_moved_blocklist_turns_the_vocabulary_rules_on() {
    let out = migrate("[vocabulary]\npath = \"words.toml\"\n").unwrap();
    assert_eq!(
        out,
        format!("schema_version = 3\n\n[terms]\nblocklists = [\"words.toml\"]\n{VOCABULARY_ON}")
    );
}

/// A vocabulary rule or category that the 2.x config already sets keeps its own level.
#[test]
fn a_moved_blocklist_keeps_the_vocabulary_levels_the_config_sets() {
    let out = migrate(
        "[vocabulary]\npath = \"words.toml\"\n[rules]\n\"ste-verbs.verb-form-not-listed\" = \"off\"\n[categories]\nste-words = \"error\"\n",
    )
    .unwrap();
    assert!(
        out.contains("\"core:ste-verbs.verb-form-not-listed\" = \"off\""),
        "{out}"
    );
    assert!(!out.contains("= \"warning\""), "{out}");
}

/// A category that sets no severity (only a weight or a minimum) leaves the rules' levels
/// unset, so the migration still turns the vocabulary rules on. A category or rule that sets a
/// level keeps it.
#[rstest::rstest]
#[case::category_weight_only("[categories.ste-words]\nweight = 2.0\n", false)]
#[case::category_minimum_severity_only(
    "[categories.ste-words]\nminimum_severity = \"warning\"\n",
    false
)]
#[case::category_severity_table("[categories.ste-words]\nseverity = \"error\"\n", true)]
#[case::category_level_string("[categories]\nste-words = \"error\"\n", true)]
fn a_category_without_a_severity_still_gets_the_vocabulary_rules(
    #[case] categories: &str,
    #[case] suppressed: bool,
) {
    let out = migrate(&format!(
        "[vocabulary]\npath = \"words.toml\"\n{categories}"
    ))
    .unwrap();
    assert_eq!(
        out.contains("\"core:ste-words.word-outside-controlled-vocabulary\" = \"warning\""),
        !suppressed,
        "{out}"
    );
}

/// A level the project authors beats the entry an override with its own blocklist would get.
#[rstest::rstest]
#[case::project_rule_off_matching_override_with_vocabulary_path_and_weight_only_category(
    "[rules]\n\"ste-verbs.verb-form-not-listed\" = \"off\"\n",
    "[overrides.categories.ste-verbs]\nweight = 2.0\n"
)]
#[case::project_category_off_matching_override_with_vocabulary_path(
    "[categories]\nste-verbs = \"off\"\n",
    "[overrides.categories.ste-verbs]\nweight = 2.0\n"
)]
fn a_project_level_beats_the_override_vocabulary_rules(
    #[case] project: &str,
    #[case] categories: &str,
) {
    let out = migrate(&format!(
        "{project}[[overrides]]\nfiles = [\"docs/**\"]\n[overrides.vocabulary]\npath = \"words.toml\"\n{categories}"
    ))
    .unwrap();
    let (_, tail) = out.split_once("[[overrides]]").unwrap();
    assert!(
        !tail.contains("core:ste-verbs.verb-form-not-listed\" = \"warning\""),
        "{out}"
    );
}

/// `--preserve-behavior` keeps the 2.x levels through the vocabulary companion style, so it
/// adds no `[rules]` entry.
#[test]
fn a_preserved_blocklist_adds_no_vocabulary_rule_entry() {
    let out = migrate_config(
        "[vocabulary]\npath = \"words.toml\"\n",
        "slopvac.toml",
        &RenameTable::bundled(),
        Options {
            preserve_behavior: true,
        },
    )
    .unwrap()
    .text;
    assert!(out.contains("core:legacy-normal-vocabulary"), "{out}");
    assert!(!out.contains("[rules]"), "{out}");
}

/// A dotted key and a quoted key that spells the same dotted path are two keys. A located
/// error names the line of the key it is about, not the line of the other one.
#[test]
fn a_nested_key_and_a_literal_dotted_key_keep_their_own_lines() {
    let text = "profile = \"strict\"\nlocale.bogus = 1\n\"locale.bogus\" = 2\n";
    assert_eq!(
        dropped(text),
        [
            ("locale.bogus".to_owned(), 2),
            ("locale.bogus".to_owned(), 3)
        ]
    );
}

#[test]
fn a_rejected_locale_value_is_in_neither_display_nor_debug() {
    let url = "https://user:s3cret@example.com/x";
    let err = migrate(&format!("[locale]\ndefault = \"{url}\"\n")).unwrap_err();
    for text in [err.to_string(), format!("{err:?}")] {
        assert!(!text.contains(url), "{text}");
        assert!(!text.contains("s3cret"), "{text}");
    }
    assert!(
        err.to_string()
            .contains("expected one of en-US, en-GB, und"),
        "{err}"
    );
}

/// The 2.x rule catalogue that `--preserve-behavior` expands against.
const CATALOGUE: &str = include_str!("../../data/legacy/catalogue.toml");

#[test]
fn every_2x_name_in_the_legacy_catalogue_has_a_rename_or_is_removed() {
    // `core:legacy-<profile>` comes from the style reference whether or not any rule is
    // expanded, so a migrated config cannot show a missing rename. Check the table against
    // the catalogue, which lists each 2.x rule and its defaults per profile.
    let table = RenameTable::bundled();
    let catalogue: toml::Table = CATALOGUE.parse().unwrap();
    let mut names: Vec<&str> = catalogue["rules"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for profile in ["strict", "normal", "relaxed"] {
        names.extend(
            catalogue["defaults"][profile]
                .as_table()
                .unwrap()
                .keys()
                .map(String::as_str),
        );
    }
    assert!(
        names.len() > 100,
        "the catalogue lists few rules: {}",
        names.len()
    );
    let mut categories = std::collections::BTreeSet::new();
    for name in names {
        assert!(
            table.rule(name).is_some() || table.is_removed(name),
            "2.x rule {name} has no rename"
        );
        categories.insert(name.split_once('.').unwrap().0);
    }
    for category in categories {
        assert!(
            table.category(category).is_some() || table.is_removed_category(category),
            "2.x category {category} has no rename"
        );
    }
}

#[test]
fn every_profile_migrates_to_its_legacy_style() {
    for profile in ["strict", "normal", "relaxed"] {
        let out = migrate_config(
            &format!("profile = \"{profile}\"\n"),
            "slopvac.toml",
            &RenameTable::bundled(),
            Options {
                preserve_behavior: true,
            },
        )
        .unwrap_or_else(|e| panic!("{profile}: {e}"))
        .text;
        assert!(
            out.contains(&format!("core:legacy-{profile}")),
            "{profile}: {out}"
        );
    }
}
