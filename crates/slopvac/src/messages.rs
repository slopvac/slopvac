//! The registry of every message catalog in the workspace.
//!
//! Each crate that reports user-facing text derives `Catalog` in its own `messages.rs` and
//! lists it in [`ALL`]. Tests check the list as one registry (unique codes, summaries,
//! placeholders), compare it with `docs/reference/error-codes.lock`, and the reference
//! example writes it to the docs site.

use slopvac_messages::Entry;

/// A catalog's name and a function that returns its entries.
pub type Registered = (&'static str, fn() -> &'static [Entry]);

/// Every catalog in the workspace, by name. Crates add themselves here as they adopt the
/// message registry.
pub static ALL: &[Registered] = &[
    ("slopvac-agents", slopvac_agents::message_entries),
    ("slopvac-config", slopvac_config::error_entries),
    ("slopvac-config-text", slopvac_config::text_entries),
    ("slopvac-config-phrases", slopvac_config::phrase_entries),
    ("slopvac-context", slopvac_context::message_entries),
    ("slopvac-diagrams", slopvac_diagrams::message_entries),
    ("slopvac-diagrams-phrases", slopvac_diagrams::phrase_entries),
    ("slopvac-engine-text", slopvac_engine::text_entries),
    ("slopvac-engine-details", slopvac_engine::detail_entries),
    ("slopvac-engine-phrases", slopvac_engine::phrase_entries),
    ("slopvac-engine-notices", slopvac_engine::notice_entries),
    ("slopvac-engine-refusals", slopvac_engine::refusal_entries),
    ("slopvac-model", slopvac_model::message_entries),
    ("slopvac-model-phrases", slopvac_model::phrase_entries),
    ("report", slopvac_report::message_entries),
    ("slopvac-lsp", slopvac_lsp::message_entries),
    ("slopvac-parse", slopvac_parse::message_entries),
    ("slopvac-packs", slopvac_packs::message_entries),
    ("slopvac-plugins", slopvac_plugins::message_entries),
    ("slopvac-pos", slopvac_pos::message_entries),
    ("slopvac-rules", slopvac_rules::message_entries),
    ("slopvac-styles", slopvac_styles::message_entries),
    ("slopvac-terms", slopvac_terms::message_entries),
    ("slopvac-terms-text", slopvac_terms::text_entries),
    ("slopvac-terms-phrases", slopvac_terms::phrase_entries),
    ("slopvac-text", slopvac_text::message_entries),
    ("report issue", report_entries),
    ("report phrases", crate::report::messages::phrase_entries),
    ("report text", crate::report::messages::text_entries),
    ("report consent", crate::report::consent::text_entries),
    ("report state", crate::report::consent::state_entries),
    ("slopvac-migrate", slopvac_migrate::error_entries),
    ("slopvac-migrate-text", slopvac_migrate::text_entries),
    ("slopvac-migrate-phrases", slopvac_migrate::phrase_entries),
    ("cli io", crate::cli_messages::entries),
    ("cli phrases", crate::cli_messages::phrase_entries),
    ("lint options", lint_option_entries),
    ("lint fix", lint_fix_entries),
    ("lint fix reason", lint_fix_reason_entries),
    ("lint settings", lint_settings_entries),
    ("init", crate::init::message_entries),
    (
        "slopvac-packs-source-phrases",
        slopvac_packs::source_phrase_entries,
    ),
    ("self update", slopvac_update::error_entries),
    ("self update text", slopvac_update::text_entries),
    ("self update phrases", slopvac_update::phrase_entries),
    ("doctor config", crate::doctor::config::message_entries),
    ("doctor text", crate::doctor::message_entries),
    ("severity", crate::severity::messages::message_entries),
    ("lint terms", crate::lint_terms::messages::message_entries),
    (
        "plugin loader",
        crate::plugin_loader::messages::message_entries,
    ),
    ("inspect", crate::inspect::message_entries),
    ("rule catalog", crate::rule_catalog::message_entries),
    ("engine", crate::engine::message_entries),
    ("engine phrases", crate::engine::phrase_entries),
    ("owners", crate::owners::message_entries),
    ("onboard", crate::onboard::message_entries),
    ("reference", crate::reference::message_entries),
];

fn report_entries() -> &'static [Entry] {
    <crate::report::messages::ReportError as slopvac_messages::Catalog>::entries()
}

fn lint_option_entries() -> &'static [Entry] {
    <crate::lint_messages::LintOptionError as slopvac_messages::Catalog>::entries()
}

fn lint_fix_entries() -> &'static [Entry] {
    <crate::lint_messages::LintFixMessage as slopvac_messages::Catalog>::entries()
}

fn lint_fix_reason_entries() -> &'static [Entry] {
    <crate::lint_messages::LintFixReason as slopvac_messages::Catalog>::entries()
}

fn lint_settings_entries() -> &'static [Entry] {
    <crate::lint_messages::LintSettingsText as slopvac_messages::Catalog>::entries()
}

/// A code that no longer exists. Its meaning stays reserved and the reference page keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retired {
    /// The retired code.
    pub code: &'static str,
    /// Why it went away and what replaces it.
    pub note: &'static str,
}

/// Codes removed from the catalogs. Never reuse one.
pub static RETIRED: &[Retired] = &[
    Retired {
        code: "config-invalid-toml",
        note: "Merged into config-parse.",
    },
    Retired {
        code: "review-same-model",
        note: "A reviewer on the author's model no longer stops a review. See review-model-same.",
    },
    Retired {
        code: "migrate-comment-switch-blocks",
        note: "migrate --preserve-behavior folds each profile switch into the override block that selects the profile, so it writes no switch block.",
    },
    Retired {
        code: "migrate-note-added-switch-blocks",
        note: "Replaced by migrate-note-merged-switch.",
    },
    Retired {
        code: "plugins-sync-opening",
        note: "Sync extracts from a verified private copy of the archive and opens no file by path at that step, so the text has no use.",
    },
    Retired {
        code: "plugin-category-id-collision",
        note: "A plugin category may share a bare id with a core category, because the engine keys categories by plugin and id. A shared rule id is still refused with plugin-rule-id-collision.",
    },
    Retired {
        code: "config-explain-front-matter",
        note: "Front matter takes part in resolution, so the explain output has no such line.",
    },
    Retired {
        code: "update-policy-too-large",
        note: "The command preflight reads the config through the config layer. An oversized config reports config-too-large.",
    },
    Retired {
        code: "update-policy-at-path",
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "update-policy-not-regular",
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "update-policy-unreadable",
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "config-unreadable",
        note: "The command preflight reads the config through the config layer. A config that cannot be read reports config-io.",
    },
    Retired {
        code: "plugins-trust-namespace-bound",
        note: "Replaced by the error code namespace-bound, which names the registry host.",
    },
    Retired {
        code: "plugins-trust-not-pinned",
        note: "Replaced by the error code namespace-not-pinned, which names the registry host.",
    },
    Retired {
        code: "plugins-trust-rotation-refused",
        note: "Replaced by the error codes rotation-invalid and rotation-rollback.",
    },
    Retired {
        code: "plugins-trust-revoked",
        note: "Replaced by the error code rotation-key-revoked.",
    },
    Retired {
        code: "plugins-trust-revoked-key",
        note: "Replaced by the error code rotation-key-revoked.",
    },
];

/// The entries of [`ALL`], paired with their catalog names.
#[must_use]
pub fn catalogs() -> Vec<(&'static str, &'static [Entry])> {
    ALL.iter()
        .map(|&(name, entries)| (name, entries()))
        .collect()
}

/// Check the lock file against the registry and the retired list; return one problem per
/// broken rule, empty when all hold.
///
/// The lock has one `code kind` line per code that ever shipped, sorted by code with no
/// duplicates. Every registered code appears with its kind. Every locked code is registered
/// or retired. A retired code stays locked and is not registered again.
#[must_use]
pub fn check_lock(lock: &str, catalogs: &[(&str, &[Entry])], retired: &[Retired]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut locked: Vec<(&str, &str)> = Vec::new();
    for line in lock
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        match line.split_once(' ') {
            Some((code, kind)) => locked.push((code, kind)),
            None => problems.push(format!("lock line {line:?} is not `code kind`")),
        }
    }
    for pair in locked.windows(2) {
        match pair[0].0.cmp(pair[1].0) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => {
                problems.push(format!("`{}` is locked twice", pair[0].0));
            }
            std::cmp::Ordering::Greater => {
                problems.push(format!(
                    "the lock is unsorted: `{}` before `{}`",
                    pair[0].0, pair[1].0
                ));
            }
        }
    }
    let kind_of = |code: &str| locked.iter().find(|(c, _)| *c == code).map(|&(_, k)| k);
    let registered = |code: &str| {
        catalogs
            .iter()
            .flat_map(|(_, entries)| entries.iter())
            .any(|e| e.code == code)
    };
    for entry in catalogs.iter().flat_map(|(_, entries)| entries.iter()) {
        match kind_of(entry.code) {
            None => problems.push(format!(
                "`{}` is not in the lock; add `{} {}`",
                entry.code,
                entry.code,
                entry.kind.name()
            )),
            Some(kind) if kind != entry.kind.name() => problems.push(format!(
                "`{}` is locked as {kind} but registered as {}; a code never changes kind",
                entry.code,
                entry.kind.name()
            )),
            Some(_) => {}
        }
    }
    for &(code, _) in &locked {
        if !registered(code) && !retired.iter().any(|r| r.code == code) {
            problems.push(format!(
                "`{code}` left the catalogs; list it in RETIRED instead of deleting it"
            ));
        }
    }
    for r in retired {
        if kind_of(r.code).is_none() {
            problems.push(format!("retired `{}` is not in the lock", r.code));
        }
        if registered(r.code) {
            problems.push(format!(
                "retired `{}` is registered again; never reuse a code",
                r.code
            ));
        }
    }
    problems
}
