//! The list words of slopvac-2jwf.6, from the shipped core data: words a closed-class list
//! lacked. Each row is an input and the texts the rule must match.

use crate::pos_movers::check;

#[test]
fn dead_opener_takes_the_contracted_there_is() {
    check(
        "prose-craft",
        "dead-opener",
        &[
            ("There's a flag for that.", &["There's"]),
            ("Run it. There’s no second pass.", &["There’s"]),
            ("There is a flag for that.", &["There is"]),
            ("The flag is there, and it works.", &[]),
        ],
    );
}

#[test]
fn contrastive_appositive_takes_any_each_and_every() {
    check(
        "ai-tells-structure",
        "contrastive-appositive",
        &[
            (
                "Any failed check is a warning, not an error.",
                &["Any failed check is a warning, not an error"],
            ),
            (
                "Each row is a record, not a file.",
                &["Each row is a record, not a file"],
            ),
            (
                "Every change is a patch, not a rewrite.",
                &["Every change is a patch, not a rewrite"],
            ),
            ("Each row is a record with a key.", &[]),
        ],
    );
}

#[test]
fn omitted_conjunction_that_takes_the_pronoun_i() {
    check(
        "ste-practices",
        "omitted-conjunction-that",
        &[
            ("Make sure I have access before the run.", &["Make sure I"]),
            ("Confirm I can log in.", &["Confirm I"]),
            ("Make sure that I have access before the run.", &[]),
            ("Confirm I/O has finished.", &[]),
            ("Ensure i stays below the length.", &[]),
        ],
    );
}

#[test]
fn instruction_not_imperative_takes_each_every_and_all() {
    check(
        "ste-procedural",
        "instruction-not-imperative",
        &[
            ("Each request must carry a token.", &["Each request must"]),
            (
                "Every retry budget policy should be reviewed.",
                &["Every retry budget policy should"],
            ),
            ("All workers should drain first.", &["All workers should"]),
            ("Each request carries a token.", &[]),
        ],
    );
}

#[test]
fn nominalized_verb_takes_some_any_another_and_every() {
    check(
        "prose-inflation",
        "nominalized-verb",
        &[
            (
                "The job performs another validation of the input.",
                &["performs another validation"],
            ),
            (
                "The gate repeats nothing and does every verification.",
                &["does every verification"],
            ),
            ("Take another look at the log.", &["Take another look"]),
            (
                "The bot gives some approval to the change.",
                &["gives some approval"],
            ),
            (
                "The bot does not give any approval.",
                &["give any approval"],
            ),
            (
                "The patch does some refactoring.",
                &["does some refactoring"],
            ),
            ("Make every attempt to retry.", &["Make every attempt"]),
            ("The job runs another check.", &[]),
        ],
    );
}

#[test]
fn verb_used_as_noun_takes_each_every_no_and_any() {
    check(
        "ste-words",
        "verb-used-as-noun",
        &[
            ("Each install takes a minute.", &["Each install"]),
            ("Every rerun costs money.", &["Every rerun"]),
            ("No install is needed.", &["No install"]),
            ("Any deploy can fail.", &["Any deploy"]),
            // `that` counts only as a determiner.
            ("The step waits for that deploy.", &["that deploy"]),
            ("These are the methods that solve it.", &[]),
            ("Tools that install their own copy are skipped.", &[]),
            ("You can install it any time.", &[]),
        ],
    );
}

#[test]
fn device_assumption_takes_click_a_in_and_that() {
    check(
        "prose-inclusive",
        "device-assumption",
        &[
            ("Click a row to open it.", &["Click a "]),
            ("Click in the search box.", &["Click in "]),
            ("Click that button to save.", &["Click that "]),
            ("Double click in the editor.", &["click in "]),
            ("Count each click of the button.", &[]),
            // Silent: `click` as a noun before a new alternative.
            ("You will hear a click in the relay.", &[]),
            ("The click that follows means the latch closed.", &[]),
            ("Each mouse click a user makes is logged.", &[]),
        ],
    );
}
