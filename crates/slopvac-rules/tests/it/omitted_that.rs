//! The 3.x pattern of `ste-practices.omitted-conjunction-that` against the clause and direct-object
//! shapes it was written for. The pattern is a 3.x-only override of the frozen 2.x rule
//! (`scripts/contract/v3_rule_overrides.json`), so the 2.x tests do not cover it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::manifest;
use slopvac_model::{PluginId, RuleId};
use slopvac_rules::{CompileOptions, RuleSet};

fn core() -> RuleSet {
    let dir = manifest().join("../slopvac-plugin-loader/core/categories");
    let options = CompileOptions {
        trusted_patterns: true,
        jit: true,
        ..CompileOptions::default()
    };
    RuleSet::load_dir(&PluginId::new("core").unwrap(), &dir, &options)
        .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
}

/// `(text, the rule fires)`. A reporting verb with a direct object omits no conjunction; one
/// with a clause does.
const CASES: &[(&str, bool)] = &[
    // Direct objects: no conjunction is missing.
    ("Show the user the target.", false),
    ("Compare versions and recommend the upgrade.", false),
    ("Show the user who owns the file.", false),
    ("Show you how it works.", false),
    ("Check the files listed below.", false),
    ("Recommend the approach described here.", false),
    ("Verify the checksums.", false),
    ("Show it as a table.", false),
    ("Recommend it to the team.", false),
    ("Check these files for errors.", false),
    ("Check the release notes.", false),
    ("Verify the results.", false),
    // A plural object followed by a preposition (#247).
    ("Check the error messages in the output.", false),
    ("Verify the error messages in the output.", false),
    ("Show the recent changes to the team.", false),
    ("Check the open issues on the tracker.", false),
    ("Show the recent alerts from the monitor.", false),
    ("Check the API docs for details.", false),
    ("Check the failing jobs with the retry label.", false),
    // Clauses with the conjunction dropped.
    ("Make sure you restart the worker.", true),
    ("Ensure the build succeeds.", true),
    ("Make sure the new default timeout value is set.", true),
    ("Verify the build passed.", true),
    ("Verify the build ran.", true),
    ("Verify the tests pass.", true),
    ("Verify the service starts.", true),
    ("Verify the job failed in CI.", true),
    ("Note the build failed here.", true),
    ("Confirm you need admin access.", true),
    ("Check it works.", true),
    ("Note this is required.", true),
    ("The dashboard shows the queue is empty.", true),
    ("We recommend the team ships the fix today.", true),
    // A listed verb before a preposition still counts as the verb.
    ("Check the service runs on port 80.", true),
    ("Verify the file exists in the bucket.", true),
    ("Check the hook depends on the build step.", true),
    ("Check the agent connects to the server.", true),
    ("Check the user needs to sign in again.", true),
    ("Check the process exits with code 0.", true),
    ("Check the pod restarts on failure.", true),
    ("Check the page loads\nin under two seconds.", true),
    // A noun object, then words that are not a finite verb.
    ("A terminal shows the escape instead of its effect.", false),
    (
        "The server shows the refusal as a diagnostic and keeps running.",
        false,
    ),
    ("A PNG signature means a PNG format.", false),
    ("Exit 1 means a breaking finding.", false),
    ("The command shows the cache and exits 2.", false),
    (
        "The loader checks the size before it parses the file.",
        false,
    ),
    (
        "It checks the layer stack against the embedded core plugin.",
        false,
    ),
    ("Check the cached signature files again.", false),
    ("Check the sample files under the docs folder.", false),
    ("Check the error messages about the timeout.", false),
    ("Verify the error messages in logs.", false),
    // "Mean" with a clause.
    ("An exit of 125 means the sandbox failed.", true),
    ("Exit 1 means a gate failed.", true),
    ("Exit 2 means the result cannot establish a pass.", true),
    ("Exit 1 means a case or example failed.", true),
    ("The test shows the transport needs no async runtime.", true),
    // Accepted trade-offs, documented in the rule's provenance note: a listed
    // verb used as a plural noun, an unlisted verb before a preposition, an
    // unlisted base verb after a plural noun, and a plural at the end of a
    // sentence after "verify".
    ("Check the workflow runs in CI.", true),
    ("Check the URL redirects to the login page.", false),
    ("It means the credentials grant write access.", false),
    ("It means the credentials lack write access.", true),
    ("Done means these hold:", true),
    ("Verify the release notes.", true),
];

fn check(cases: &[(&str, bool)]) {
    let set = core();
    let rule = set
        .get(&RuleId::new("core:ste-practices.omitted-conjunction-that").unwrap())
        .expect("the rule loads");
    let wrong: Vec<_> = cases
        .iter()
        .filter(|(text, fires)| rule.find_all(text).unwrap().is_empty() == *fires)
        .map(|(text, fires)| format!("{text:?} should {}fire", if *fires { "" } else { "not " }))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_reporting_verb_needs_a_clause_not_a_direct_object() {
    check(CASES);
}

/// "Hold" modifies "times" here, so "that" would make the sentence wrong. "Done means these
/// hold:" is the clause shape the branch exists for.
/// A clause that ends the sentence with a listed finite verb fires, as it did in 2.x, and a
/// direct object does not. "A green light means the service runs." and "A green light means a
/// successful run." differ only in the last word.
#[test]
fn a_listed_verb_that_ends_the_clause_still_fires() {
    check(&[
        ("A green light means the service runs.", true),
        ("A green light means a successful run.", false),
        ("The log shows the job fails.", true),
        ("Check the release notes.", false),
        ("Check the error messages.", false),
    ]);
}

#[test]
fn these_hold_as_a_noun_compound_is_not_a_clause() {
    check(&[
        ("The report shows these hold times.", false),
        ("The report shows these apply rules.", false),
        ("Done means these hold:", true),
        ("Verify these apply.", true),
        ("Verify these apply to every build.", true),
    ]);
}
