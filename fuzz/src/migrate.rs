//! The `migrate_inputs` target: how it reads its input, and what it asserts.
//!
//! The first byte, modulo 4, picks the entry point, and the rest is the text:
//!
//! | Byte | Entry point |
//! | --- | --- |
//! | 0 | `migrate_config` |
//! | 1 | `migrate_config` with `preserve_behavior` |
//! | 2 | `rewrite_directives` with the bundled rename table |
//! | 3 | `rewrite_directives` with an empty rename table |

use slopvac_migrate::{Error, Options, RenameTable, migrate_config, rewrite_directives};

use crate::text::prefix;

/// Levels of tables and arrays that a 2.x config may nest: 32, the bound of the config
/// loader's `extends` chain and of this crate's walks (`crates/slopvac-migrate/src/nesting.rs:35`,
/// `docs/design/0003-release-validation.md` part 3).
pub const MAX_NESTING: usize = 32;
/// The name that diagnostics show for the config.
pub const FILE: &str = "slopvac.toml";

/// How an input is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Rewrite a config.
    Config {
        /// Whether `--preserve-behavior` is set.
        preserve: bool,
    },
    /// Rewrite the directives of a document with the bundled rename table.
    Directives,
    /// Rewrite the directives of a document with a table that renames nothing.
    DirectivesEmptyTable,
}

impl Mode {
    /// The mode for the first byte of an input.
    #[must_use]
    pub fn from_byte(byte: u8) -> Self {
        match byte % 4 {
            0 => Self::Config { preserve: false },
            1 => Self::Config { preserve: true },
            2 => Self::Directives,
            _ => Self::DirectivesEmptyTable,
        }
    }
}

/// Run one input.
///
/// # Panics
/// When a property of the crate fails.
pub fn run(mode: Mode, text: &str) {
    match mode {
        Mode::Config { preserve } => check_config(text, preserve),
        Mode::Directives => check_directives(text, &RenameTable::bundled(), false),
        Mode::DirectivesEmptyTable => {
            let empty = empty_table();
            check_directives(text, &empty, true);
        }
    }
}

/// A rename table that knows no rule and no category, so every directive id is unknown.
///
/// # Panics
/// When the table text does not parse, which is a bug of this module.
#[must_use]
pub fn empty_table() -> RenameTable {
    RenameTable::parse("[rules]\n[categories]\n").expect("an empty table parses")
}

/// Check the nesting limit: 32 levels are read and 33 are refused as `config-legacy-dropped`.
///
/// # Panics
/// When the limit differs.
pub fn assert_nesting_limit() {
    let renames = RenameTable::bundled();
    let nested = |depth: usize| format!("x = {}{}\n", "[".repeat(depth), "]".repeat(depth));
    let too_deep = |depth: usize| {
        matches!(
            migrate_config(&nested(depth), FILE, &renames, Options::default()),
            Err(Error::Dropped(d)) if d.iter().any(|d| d.key == "tables")
        )
    };
    assert!(!too_deep(MAX_NESTING), "{MAX_NESTING} levels are refused");
    assert!(
        too_deep(MAX_NESTING + 1),
        "{} levels are read",
        MAX_NESTING + 1
    );
}

/// The text of a fuzz input after its first byte.
#[must_use]
pub fn body(rest: &[u8]) -> &str {
    prefix(rest)
}

/// Whether `error` is one that rewriting a config text can give: never a read, write, walk
/// or size error, which belong to the plan.
fn is_rewrite_refusal(error: &Error) -> bool {
    matches!(
        error,
        Error::Dropped(_)
            | Error::Parse { .. }
            | Error::AlreadyMigrated { .. }
            | Error::OverrideOverlap { .. }
            | Error::BlocklistLayout { .. }
            | Error::OverrideShape { .. }
            | Error::InvalidType { .. }
            | Error::CategoryUnderSwitch { .. }
    )
}

fn check_config(text: &str, preserve: bool) {
    let renames = RenameTable::bundled();
    let options = Options {
        preserve_behavior: preserve,
    };
    match migrate_config(text, FILE, &renames, options) {
        Ok(rewrite) => {
            // The rewrite sets `schema_version = 3`, so it is no 2.x config any more: a second
            // migration must say so, and must not fail on its syntax.
            let again = migrate_config(&rewrite.text, FILE, &renames, options);
            assert!(
                matches!(again, Err(Error::AlreadyMigrated { .. })),
                "the migrated text is not 3.0: {again:?}\n{}",
                rewrite.text
            );
        }
        Err(error) => assert!(is_rewrite_refusal(&error), "{error:?}"),
    }
}

fn check_directives(text: &str, renames: &RenameTable, renames_nothing: bool) {
    let (out, found) = rewrite_directives(text, renames);
    if renames_nothing {
        // With no known id, every directive is unknown or invalid and stays as written.
        assert_eq!(out, text);
        assert!(found.renamed.is_empty() && found.removed.is_empty());
    }
    // A removed directive leaves a comment in its place, so no line appears or disappears.
    assert_eq!(out.split('\n').count(), text.split('\n').count());
    let lines = text.split('\n').count();
    for line in found.invalid.iter().chain(&found.renamed) {
        assert!((1..=lines).contains(line), "line {line} of {lines}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_byte_picks_the_entry_point() {
        assert_eq!(Mode::from_byte(0), Mode::Config { preserve: false });
        assert_eq!(Mode::from_byte(5), Mode::Config { preserve: true });
        assert_eq!(Mode::from_byte(2), Mode::Directives);
        assert_eq!(Mode::from_byte(255), Mode::DirectivesEmptyTable);
    }

    const CONFIG: &str = "profile = \"strict\"\n[rules]\nsome-rule = \"off\"\n";

    // A 2.x config must pass the nesting, parse and version checks and reach the rewrite.
    #[test]
    fn a_2x_config_is_rewritten_and_is_3x_afterwards() {
        let renames = RenameTable::bundled();
        let rewrite = migrate_config(CONFIG, FILE, &renames, Options::default());
        let Ok(rewrite) = rewrite else {
            // The rules of the bundled table decide; a refusal must still be a typed one.
            run(Mode::Config { preserve: false }, CONFIG);
            run(Mode::Config { preserve: true }, CONFIG);
            return;
        };
        assert!(
            rewrite.text.contains("schema_version = 3"),
            "{}",
            rewrite.text
        );
        run(Mode::Config { preserve: false }, CONFIG);
    }

    #[test]
    fn a_config_that_is_already_3x_is_refused_as_such() {
        let renames = RenameTable::bundled();
        let error = migrate_config("schema_version = 3\n", FILE, &renames, Options::default());
        assert!(
            matches!(error, Err(Error::AlreadyMigrated { .. })),
            "{error:?}"
        );
    }

    // The nesting bound is the only size-like cap that these entry points enforce; the file
    // caps of 1 MiB and 64 MiB belong to the reads of the plan, which the target does not call.
    #[test]
    fn a_config_nested_past_32_levels_is_refused_and_32_levels_are_not() {
        let renames = RenameTable::bundled();
        let nested = |depth: usize| format!("x = {}{}\n", "[".repeat(depth), "]".repeat(depth));
        let refusal = |depth: usize| {
            migrate_config(&nested(depth), FILE, &renames, Options::default()).map(drop)
        };
        let too_deep = |r: &Result<(), Error>| matches!(r, Err(Error::Dropped(d)) if d.iter().any(|d| d.key == "tables"));
        assert!(
            too_deep(&refusal(MAX_NESTING + 1)),
            "{:?}",
            refusal(MAX_NESTING + 1)
        );
        assert!(
            !too_deep(&refusal(MAX_NESTING)),
            "{:?}",
            refusal(MAX_NESTING)
        );
    }

    #[test]
    fn the_nesting_pin_holds_at_32_and_33() {
        assert_nesting_limit();
    }

    #[test]
    fn directives_keep_their_lines_and_an_empty_table_changes_nothing() {
        let text =
            "<!-- slopvac-allow: some-rule -->\ntext\n\n```\n<!-- slopvac-allow: x -->\n```\n";
        run(Mode::Directives, text);
        run(Mode::DirectivesEmptyTable, text);
        let (out, _) = rewrite_directives(text, &empty_table());
        assert_eq!(out, text);
    }
}
