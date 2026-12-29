//! The workspace message registry as one unit: valid entries, a lock file that only grows,
//! and a Fluent export that covers every code.

use std::collections::BTreeSet;

use slopvac_cli::messages::{ALL, RETIRED, Retired, catalogs, check_lock};
use slopvac_messages::{Entry, Kind, audit, to_ftl};

const LOCK: &str = include_str!("../../../../docs/reference/error-codes.lock");

const fn entry(code: &'static str, kind: Kind) -> Entry {
    Entry::new(code, kind, "E::V", "text", &[], "Summary.")
}

#[rstest::rstest]
#[case::in_progress("update-in-progress")]
#[case::lock_unsafe("update-lock-unsafe")]
#[case::interrupted("update-interrupted")]
#[case::version_unknown("update-version-unknown")]
fn a_self_update_refusal_code_is_registered_as_an_error(#[case] code: &str) {
    let entry = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .find(|e| e.code == code)
        .unwrap_or_else(|| panic!("`{code}` is not in the registry"));
    assert_eq!(entry.kind, Kind::Error);
}

/// `genre` exits 2 with this code, so the registry lists it as an error and the reference,
/// which leaves wording out, lists it too.
#[test]
fn the_genre_code_comments_refusal_is_registered_as_an_error() {
    let entry = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .find(|e| e.code == "genre-code-comments-mode")
        .expect("`genre-code-comments-mode` is not in the registry");
    assert_eq!(entry.kind, Kind::Error);
}

/// Every code that a typed notice `data` names reaches users, so the registry lists it with the
/// kind its sites report it as. A budget refusal is an error, as `config-budget-exceeded` is.
#[rstest::rstest]
#[case::rule_kind("rule-kind-not-implemented", Kind::Notice)]
#[case::rule_style("rule-style-not-implemented", Kind::Notice)]
#[case::comment_rules("comment-rules-not-run", Kind::Notice)]
#[case::comment_rule_named("comment-rule-named-not-run", Kind::Notice)]
#[case::cases_rule("cases-rule-unchecked", Kind::Notice)]
#[case::extract_unsupported("extract-unsupported", Kind::Notice)]
#[case::extract_budget("extract-budget", Kind::Notice)]
#[case::context_budget("context-budget-exceeded", Kind::Error)]
#[case::config_budget("config-budget-exceeded", Kind::Error)]
#[case::unknown_rule("config-unknown-rule", Kind::Notice)]
#[case::renamed_rule("config-renamed-rule", Kind::Notice)]
#[case::blocklists_unused("config-blocklists-unused", Kind::Notice)]
#[case::model_same("review-model-same", Kind::Notice)]
#[case::model_mismatch("review-model-reported-mismatch", Kind::Notice)]
fn a_notice_data_code_is_registered_with_its_kind(#[case] code: &str, #[case] kind: Kind) {
    let found = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .find(|e| e.code == code)
        .map(|e| e.kind);
    assert_eq!(found, Some(kind), "`{code}`");
}

/// The codes and text ids that said `plugin` say `plugin`. The old ids stay retired, never
/// registered again.
#[rstest::rstest]
#[case::name_ambiguous("pack-name-ambiguous", "plugin-name-ambiguous", Kind::Error)]
#[case::extends_no_plugin("config-extends-no-pack", "config-extends-no-plugin", Kind::Text)]
#[case::noun_any_plugin_id("config-noun-pack-id", "config-noun-any-plugin-id", Kind::Text)]
#[case::sync_plugin_env("plugins-sync-pack-env", "plugins-sync-plugin-env", Kind::Text)]
#[case::update_unknown_plugin(
    "plugins-update-unknown-pack",
    "plugins-update-unknown-plugin",
    Kind::Text
)]
fn a_plugin_code_is_renamed_to_plugin_and_the_old_code_retired(
    #[case] old: &str,
    #[case] new: &str,
    #[case] kind: Kind,
) {
    let registered = |code: &str| {
        catalogs()
            .into_iter()
            .flat_map(|(_, entries)| entries.iter())
            .find(|e| e.code == code)
            .map(|e| e.kind)
    };
    assert_eq!(registered(new), Some(kind), "`{new}`");
    assert_eq!(registered(old), None, "`{old}`");
    let retired = RETIRED.iter().find(|r| r.code == old);
    assert_eq!(
        retired.map(|r| r.kind),
        Some(kind),
        "`{old}` is not retired"
    );
    assert!(
        retired.is_some_and(|r| r.note.contains(new)),
        "the note of `{old}` names `{new}`"
    );
}

#[test]
fn the_fluent_export_has_one_message_per_registered_code() {
    let entries: Vec<_> = ALL.iter().flat_map(|(_, f)| f().iter().copied()).collect();
    let ftl = to_ftl(&entries);
    let ids: Vec<&str> = ftl
        .lines()
        .filter(|l| !l.starts_with(['#', ' ']) && !l.is_empty())
        .map(|l| l.split(" = ").next().unwrap_or_default())
        .collect();
    let codes: Vec<&str> = entries.iter().map(|e| e.code).collect();
    assert_eq!(ids, codes);
}

mod lock_rules {
    use super::*;

    const ENTRIES: [Entry; 2] = [entry("alpha", Kind::Error), entry("beta", Kind::Notice)];

    fn check(lock: &str, retired: &[Retired]) -> Vec<String> {
        check_lock(lock, &[("cat", &ENTRIES)], retired)
    }

    #[test]
    fn a_lock_that_lists_every_code_with_its_kind_is_clean() {
        assert_eq!(
            check("# comment\nalpha error\nbeta notice\n", &[]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_registered_code_missing_from_the_lock_is_reported() {
        assert_eq!(
            check("alpha error\n", &[]),
            ["`beta` is not in the lock; add `beta notice`"]
        );
    }

    #[test]
    fn a_lock_entry_with_the_wrong_kind_is_reported() {
        assert_eq!(
            check("alpha error\nbeta error\n", &[]),
            ["`beta` is locked as error but registered as notice; a code never changes kind"]
        );
    }

    #[test]
    fn a_code_removed_without_retirement_is_reported() {
        assert_eq!(
            check("alpha error\nbeta notice\ngamma error\n", &[]),
            ["`gamma` left the catalogs; list it in RETIRED instead of deleting it"]
        );
    }

    #[test]
    fn a_retired_code_is_accepted_while_it_stays_locked() {
        let retired = [Retired {
            code: "gamma",
            kind: Kind::Error,
            note: "Gone.",
        }];
        assert_eq!(
            check("alpha error\nbeta notice\ngamma error\n", &retired),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_retired_code_missing_from_the_lock_is_reported() {
        let retired = [Retired {
            code: "gamma",
            kind: Kind::Error,
            note: "Gone.",
        }];
        assert_eq!(
            check("alpha error\nbeta notice\n", &retired),
            ["retired `gamma` is not in the lock"]
        );
    }

    #[rstest::rstest]
    #[case::error_listed_as_notice("error", Kind::Notice)]
    #[case::text_listed_as_error("text", Kind::Error)]
    fn a_retired_code_listed_with_another_kind_than_its_lock_line_is_reported(
        #[case] locked: &str,
        #[case] listed: Kind,
    ) {
        let retired = [Retired {
            code: "gamma",
            kind: listed,
            note: "Gone.",
        }];
        assert_eq!(
            check(
                &format!("alpha error\nbeta notice\ngamma {locked}\n"),
                &retired
            ),
            [format!(
                "retired `gamma` is locked as {locked} but listed as {} in RETIRED",
                listed.name()
            )]
        );
    }

    #[rstest::rstest]
    #[case::notice(Kind::Notice)]
    #[case::text(Kind::Text)]
    fn a_retired_code_that_is_registered_again_is_reported(#[case] kind: Kind) {
        let entries = [entry("alpha", Kind::Error), entry("beta", kind)];
        let retired = [Retired {
            code: "beta",
            kind,
            note: "Gone.",
        }];
        let lock = format!("alpha error\nbeta {}\n", kind.name());
        assert_eq!(
            check_lock(&lock, &[("cat", &entries)], &retired),
            ["retired `beta` is registered again; never reuse a code"]
        );
    }

    #[rstest::rstest]
    #[case::error("error", Kind::Error)]
    #[case::notice("notice", Kind::Notice)]
    fn a_retired_code_reused_as_a_text_id_is_reported_twice(
        #[case] locked_kind: &str,
        #[case] retired_kind: Kind,
    ) {
        let entries = [entry("alpha", Kind::Error), entry("beta", Kind::Text)];
        let retired = [Retired {
            code: "beta",
            kind: retired_kind,
            note: "Gone.",
        }];
        let lock = format!("alpha error\nbeta {locked_kind}\n");
        assert_eq!(
            check_lock(&lock, &[("cat", &entries)], &retired),
            [
                format!(
                    "`beta` is locked as {locked_kind} but registered as text; a code never changes kind"
                ),
                "retired `beta` is registered again; never reuse a code".to_owned(),
            ]
        );
    }

    #[test]
    fn a_text_id_that_is_not_retired_is_clean() {
        let entries = [entry("alpha", Kind::Error), entry("label", Kind::Text)];
        let retired = [Retired {
            code: "gamma",
            kind: Kind::Error,
            note: "Gone.",
        }];
        assert_eq!(
            check_lock(
                "alpha error\ngamma error\nlabel text\n",
                &[("cat", &entries)],
                &retired
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_duplicate_lock_entry_is_reported() {
        assert_eq!(
            check("alpha error\nalpha error\nbeta notice\n", &[]),
            ["`alpha` is locked twice"]
        );
    }

    #[test]
    fn an_unsorted_lock_is_reported() {
        assert_eq!(
            check("beta notice\nalpha error\n", &[]),
            ["the lock is unsorted: `beta` before `alpha`"]
        );
    }

    #[test]
    fn a_line_without_a_kind_is_reported() {
        assert_eq!(
            check("alpha\nbeta notice\n", &[]),
            [
                "lock line \"alpha\" is not `code kind`",
                "`alpha` is not in the lock; add `alpha error`"
            ]
        );
    }
}

/// Tests of row V6 of policies.md section 4: the codes are unique and kebab-case, and a later
/// release keeps every code of the earlier one. The earlier release is the newest `rc/v3.*` or
/// `v3.*` tag, read with `git show`, which needs no network. A clone without that tag (a shallow
/// checkout) skips the comparison, unless `SLOPVAC_REQUIRE_PREVIOUS_RELEASE_LOCK` is set, as the
/// release gate does: then a missing tag fails the test.
///
/// `SLOPVAC_RELEASE_TAG` names the release the run is for (the gate sets it from `--tag`). The
/// earlier release is the greatest tag that precedes it by version, with every `-rc.N` before
/// its final, so a tagged candidate never compares against its own lock.
mod conformance {
    use super::*;
    use slopvac_fs::fork_fence::FencedCommand as _;

    #[test]
    fn the_registry_passes_the_audit() {
        let problems: Vec<String> = audit(&catalogs()).iter().map(ToString::to_string).collect();
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn every_code_is_kebab_case() {
        let bad: Vec<&str> = ALL
            .iter()
            .flat_map(|(_, f)| f().iter().map(|e| e.code))
            .filter(|code| {
                code.is_empty()
                    || code.split('-').any(|part| {
                        part.is_empty()
                            || !part
                                .chars()
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                    })
            })
            .collect();
        assert!(bad.is_empty(), "codes that are not kebab-case: {bad:?}");
    }

    #[test]
    fn the_committed_lock_keeps_every_shipped_code() {
        assert_eq!(check_lock(LOCK, &catalogs(), RETIRED), Vec::<String>::new());
    }

    /// Every `code kind` line of `previous` is in `current`, and its code is registered or
    /// retired. Returns one problem per line that is not.
    fn dropped_since(previous: &str, current: &str) -> Vec<String> {
        let now: BTreeSet<&str> = current
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let registered: BTreeSet<&str> = ALL
            .iter()
            .flat_map(|(_, f)| f().iter().map(|e| e.code))
            .chain(RETIRED.iter().map(|r| r.code))
            .collect();
        previous
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|line| {
                let code = line.split(' ').next().unwrap_or(line);
                if !now.contains(line) {
                    Some(format!(
                        "`{line}` of the previous release is not in the lock"
                    ))
                } else if !registered.contains(code) {
                    Some(format!(
                        "`{code}` of the previous release is neither registered nor retired"
                    ))
                } else {
                    None
                }
            })
            .collect()
    }

    /// The sort key of an `rc/v3.X.Y-rc.N` or `v3.X.Y` tag: the version, then 0 for an
    /// `-rc.N` (ordered by N) and `u64::MAX` for the final, so an RC precedes its final.
    fn release_key(tag: &str) -> Option<([u64; 3], u64)> {
        let (version, rc) = match tag.strip_prefix("rc/v") {
            Some(rest) => {
                let (v, n) = rest.split_once("-rc.")?;
                (v, n.parse::<u64>().ok().filter(|n| *n > 0)?)
            }
            None => (tag.strip_prefix('v')?, u64::MAX),
        };
        let mut parts = version.split('.').map(|p| p.parse::<u64>().ok());
        let key = [parts.next()??, parts.next()??, parts.next()??];
        (parts.next().is_none() && key[0] == 3).then_some((key, rc))
    }

    /// The greatest tag of `tags` that precedes `release`, or the greatest of all when
    /// `release` is None. A tag that is `release` itself, or follows it, is never chosen.
    fn predecessor<'a>(tags: &[&'a str], release: Option<&str>) -> Option<&'a str> {
        let bound = release.map(release_key);
        if matches!(bound, Some(None)) {
            return None;
        }
        tags.iter()
            .filter_map(|t| release_key(t).map(|k| (k, *t)))
            .filter(|(k, _)| bound.flatten().is_none_or(|b| *k < b))
            .max()
            .map(|(_, t)| t)
    }

    #[test]
    fn an_rc_cut_compares_against_the_rc_before_it_never_itself() {
        let tags = [
            "rc/v3.1.0-rc.1",
            "rc/v3.1.0-rc.2",
            "v3.0.0",
            "rc/v3.0.0-rc.1",
        ];
        assert_eq!(
            predecessor(&tags, Some("rc/v3.1.0-rc.2")),
            Some("rc/v3.1.0-rc.1")
        );
        assert_eq!(predecessor(&tags, Some("rc/v3.1.0-rc.1")), Some("v3.0.0"));
    }

    #[test]
    fn a_final_cut_compares_against_its_last_rc_never_itself() {
        let tags = [
            "v3.1.0",
            "rc/v3.1.0-rc.1",
            "rc/v3.1.0-rc.10",
            "rc/v3.1.0-rc.2",
            "v3.0.0",
        ];
        assert_eq!(predecessor(&tags, Some("v3.1.0")), Some("rc/v3.1.0-rc.10"));
    }

    #[test]
    fn no_release_identity_picks_the_greatest_tag_and_a_bad_one_picks_none() {
        let tags = [
            "v3.0.0",
            "rc/v3.1.0-rc.1",
            "v2.9.0",
            "rc/v3.1.0-rc.0",
            "nightly",
        ];
        assert_eq!(predecessor(&tags, None), Some("rc/v3.1.0-rc.1"));
        assert_eq!(predecessor(&tags, Some("not-a-tag")), None);
        assert_eq!(predecessor(&["v3.0.0"], Some("v3.0.0")), None);
    }

    /// The `docs/reference/error-codes.lock` of the release before `SLOPVAC_RELEASE_TAG`
    /// (or the newest release tag), or why there is none.
    fn previous_release_lock() -> Result<String, String> {
        let git = |args: &[&str]| -> Result<String, String> {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .output_fenced()
                .map_err(|e| format!("git did not run: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into_owned());
            }
            String::from_utf8(out.stdout).map_err(|e| e.to_string())
        };
        let listed = git(&["tag", "--list", "rc/v3.*", "v3.*"])?;
        let tags: Vec<&str> = listed.lines().collect();
        let release = std::env::var("SLOPVAC_RELEASE_TAG")
            .ok()
            .filter(|t| !t.is_empty());
        let tag = predecessor(&tags, release.as_deref()).ok_or_else(|| {
            format!("no release tag precedes {release:?} in this clone; fetch tags")
        })?;
        git(&["show", &format!("{tag}:docs/reference/error-codes.lock")])
    }

    /// Conformance: V6
    #[test]
    fn no_code_of_the_previous_release_is_dropped() {
        let previous = match previous_release_lock() {
            Ok(lock) => lock,
            Err(why) if std::env::var_os("SLOPVAC_REQUIRE_PREVIOUS_RELEASE_LOCK").is_none() => {
                eprintln!("previous release lock unavailable, comparison skipped: {why}");
                return;
            }
            Err(why) => panic!("the previous release lock is required here: {why}"),
        };
        assert!(
            previous.lines().count() > 100,
            "the previous lock looks empty"
        );
        assert_eq!(dropped_since(&previous, LOCK), Vec::<String>::new());
    }
}

/// The codes with a typed `data` shape, as the `allOf` conditions of the notice schema name them.
fn typed_notice_codes() -> BTreeSet<String> {
    let schema =
        serde_json::to_value(schemars::schema_for!(slopvac_model::Notice)).unwrap_or_default();
    schema["allOf"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["if"]["properties"]["code"]["const"].as_str())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_typed_notice_code_is_registered_by_a_catalog() {
    let registered: BTreeSet<&str> = catalogs()
        .into_iter()
        .flat_map(|(_, entries)| entries.iter())
        .filter(|e| e.kind != Kind::Text)
        .map(|e| e.code)
        .collect();
    let typed = typed_notice_codes();
    assert!(
        typed.len() >= 19,
        "the schema names its typed codes: {typed:?}"
    );
    let missing: Vec<&String> = typed
        .iter()
        .filter(|c| !registered.contains(c.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "typed codes no catalog registers: {missing:?}"
    );
}
