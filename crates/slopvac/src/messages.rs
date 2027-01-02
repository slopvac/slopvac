//! The registry of every message catalog in the workspace.
//!
//! Each crate that reports user-facing text derives `Catalog` in its own `messages.rs` and
//! lists it in [`ALL`]. Tests check the list as one registry (unique codes, summaries,
//! placeholders), compare it with `docs/reference/error-codes.lock`, and the reference
//! example writes it to the docs site.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slopvac_messages::{Entry, Kind};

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
    ("slopvac-extract", slopvac_extract::message_entries),
    ("slopvac-extract-phrases", slopvac_extract::phrase_entries),
    ("slopvac-model", slopvac_model::message_entries),
    ("slopvac-model-errors", slopvac_model::error_entries),
    ("slopvac-model-phrases", slopvac_model::phrase_entries),
    ("report", slopvac_report::message_entries),
    ("slopvac-lsp", slopvac_lsp::message_entries),
    ("slopvac-parse", slopvac_parse::message_entries),
    (
        "slopvac-plugin-loader",
        slopvac_plugin_loader::message_entries,
    ),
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
    ("diff scope reason", diff_scope_reason_entries),
    ("lint settings", lint_settings_entries),
    ("lsp lint reason", lsp_lint_reason_entries),
    ("init", crate::init::message_entries),
    (
        "slopvac-plugin-loader-source-phrases",
        slopvac_plugin_loader::source_phrase_entries,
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
    ("rule catalog notices", crate::rule_catalog::notice_entries),
    (
        "rule catalog claimants",
        crate::rule_catalog::claimant_entries,
    ),
    (
        "rule catalog hook claims",
        crate::rule_catalog::hook_claim_entries,
    ),
    (
        "rule catalog hook failures",
        crate::rule_catalog::hook_failure_entries,
    ),
    (
        "rule catalog hook suffixes",
        crate::rule_catalog::hook_suffix_entries,
    ),
    ("engine", crate::engine::message_entries),
    ("engine phrases", crate::engine::phrase_entries),
    ("owners", crate::owners::message_entries),
    ("plugin authoring", crate::plugin_author::message_entries),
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

fn diff_scope_reason_entries() -> &'static [Entry] {
    <crate::lint_messages::DiffScopeReason as slopvac_messages::Catalog>::entries()
}

fn lint_settings_entries() -> &'static [Entry] {
    <crate::lint_messages::LintSettingsText as slopvac_messages::Catalog>::entries()
}

fn lsp_lint_reason_entries() -> &'static [Entry] {
    <crate::lint_messages::LspLintReason as slopvac_messages::Catalog>::entries()
}

/// A code that no longer exists. Its meaning stays reserved and the reference page keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retired {
    /// The retired code.
    pub code: &'static str,
    /// The kind the code had, as the lock records it.
    pub kind: Kind,
    /// Why it went away and what replaces it.
    pub note: &'static str,
}

/// Codes removed from the catalogs. Never reuse one.
pub static RETIRED: &[Retired] = &[
    Retired {
        code: "plugins-strict-phrase-expecting",
        kind: Kind::Text,
        note: "The strict JSON reader moved into the slopvac-plugin core, whose visitors never show what they expect: every JSON value is one they take.",
    },
    Retired {
        code: "lsp-failed",
        kind: Kind::Error,
        note: "Replaced in 3.0 by the server's own codes: lsp-setup-failed, lsp-io-failed and the codes of a server failure, such as lsp-initialize-invalid.",
    },
    Retired {
        code: "engine-locale-unknown",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-category",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-load",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-source-label",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-rule-name",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-rule-message",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-rule-fix",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-citation",
        kind: Kind::Text,
        note: "The generated spelling rule (core:spelling.locale-variant) left in 3.0.",
    },
    Retired {
        code: "engine-locale-no-substitutions",
        kind: Kind::Text,
        note: "A terms.allow that exempts every spelling now builds no spelling rule instead of failing the load.",
    },
    Retired {
        code: "pack-name-ambiguous",
        kind: Kind::Error,
        note: "Renamed to plugin-name-ambiguous before 3.0: slopvac names a plugin a plugin.",
    },
    Retired {
        code: "config-extends-no-pack",
        kind: Kind::Text,
        note: "Renamed to config-extends-no-plugin before 3.0: slopvac names a plugin a plugin.",
    },
    Retired {
        code: "config-noun-pack-id",
        kind: Kind::Text,
        note: "Renamed to config-noun-any-plugin-id before 3.0, because config-noun-plugin-id names an id that may not be core.",
    },
    Retired {
        code: "plugins-sync-pack-env",
        kind: Kind::Text,
        note: "Renamed to plugins-sync-plugin-env before 3.0: slopvac names a plugin a plugin.",
    },
    Retired {
        code: "plugins-update-unknown-pack",
        kind: Kind::Text,
        note: "Renamed to plugins-update-unknown-plugin before 3.0: slopvac names a plugin a plugin.",
    },
    Retired {
        code: "plugins-pyenv-manifest-not-regular",
        kind: Kind::Text,
        note: "The plugin loader, not the host, reads the manifest file for the Python runtime.",
    },
    Retired {
        code: "plugins-pyenv-manifest-too-large",
        kind: Kind::Text,
        note: "The plugin loader, not the host, caps the size of the manifest file for the Python runtime.",
    },
    Retired {
        code: "plugins-pyenv-missing-field",
        kind: Kind::Text,
        note: "The plugin loader reports a missing `python` request. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "plugins-pyenv-python-without-runtime",
        kind: Kind::Text,
        note: "The plugin loader reports `python` without `runtime = \"python\"`. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "plugins-pyenv-runtime-needs-code-kind",
        kind: Kind::Text,
        note: "The plugin loader returns an error for a `[plugin]` table in a data plugin. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "plugins-pyenv-toml-at",
        kind: Kind::Text,
        note: "The plugin loader reports manifest syntax. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "plugins-pyenv-toml-syntax",
        kind: Kind::Text,
        note: "The plugin loader reports manifest syntax. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "plugins-pyenv-unknown-runtime",
        kind: Kind::Text,
        note: "The plugin loader reports an unknown runtime. See plugins-pyenv-manifest-invalid.",
    },
    Retired {
        code: "config-invalid-toml",
        kind: Kind::Error,
        note: "Merged into config-parse.",
    },
    Retired {
        code: "review-same-model",
        kind: Kind::Error,
        note: "A reviewer on the author's model no longer stops a review. See review-model-same.",
    },
    Retired {
        code: "migrate-comment-switch-blocks",
        kind: Kind::Text,
        note: "migrate --preserve-behavior folds each profile switch into the override block that selects the profile, so it writes no switch block.",
    },
    Retired {
        code: "migrate-note-added-switch-blocks",
        kind: Kind::Text,
        note: "Replaced by migrate-note-merged-switch.",
    },
    Retired {
        code: "plugins-sync-opening",
        kind: Kind::Text,
        note: "Sync extracts from a verified private copy of the archive and opens no file by path at that step, so the text has no use.",
    },
    Retired {
        code: "plugin-category-id-collision",
        kind: Kind::Error,
        note: "A plugin category may share a bare id with a core category, because the engine keys categories by plugin and id. A shared rule id is still refused with plugin-rule-id-collision.",
    },
    Retired {
        code: "config-explain-front-matter",
        kind: Kind::Text,
        note: "Front matter takes part in resolution, so the explain output has no such line.",
    },
    Retired {
        code: "update-policy-too-large",
        kind: Kind::Error,
        note: "The command preflight reads the config through the config layer. An oversized config reports config-too-large.",
    },
    Retired {
        code: "update-policy-at-path",
        kind: Kind::Text,
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "update-policy-not-regular",
        kind: Kind::Text,
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "update-policy-unreadable",
        kind: Kind::Text,
        note: "The command preflight reads the config through the config layer, which words its own read failures under config-io.",
    },
    Retired {
        code: "config-unreadable",
        kind: Kind::Error,
        note: "The command preflight reads the config through the config layer. A config that cannot be read reports config-io.",
    },
    Retired {
        code: "plugins-trust-namespace-bound",
        kind: Kind::Text,
        note: "Replaced by the error code namespace-bound, which names the registry host.",
    },
    Retired {
        code: "plugins-trust-not-pinned",
        kind: Kind::Text,
        note: "Replaced by the error code namespace-not-pinned, which names the registry host.",
    },
    Retired {
        code: "plugins-trust-rotation-refused",
        kind: Kind::Text,
        note: "Replaced by the error codes rotation-invalid and rotation-rollback.",
    },
    Retired {
        code: "plugins-trust-revoked",
        kind: Kind::Text,
        note: "Replaced by the error code rotation-key-revoked.",
    },
    Retired {
        code: "plugins-trust-revoked-key",
        kind: Kind::Text,
        note: "Replaced by the error code rotation-key-revoked.",
    },
    Retired {
        code: "plugins-revoke-phrase-temp-cache",
        kind: Kind::Text,
        note: "The cache write now goes through slopvac-fs, whose error carries no operation phrase; a failed write reports plugins-revoke-phrase-replace-cache.",
    },
    Retired {
        code: "plugins-revoke-phrase-secure-cache",
        kind: Kind::Text,
        note: "The cache write now goes through slopvac-fs, whose error carries no operation phrase; a failed write reports plugins-revoke-phrase-replace-cache.",
    },
    Retired {
        code: "plugins-revoke-phrase-write-cache",
        kind: Kind::Text,
        note: "The cache write now goes through slopvac-fs, whose error carries no operation phrase; a failed write reports plugins-revoke-phrase-replace-cache.",
    },
    Retired {
        code: "plugins-revoke-phrase-sync-cache",
        kind: Kind::Text,
        note: "The cache write now goes through slopvac-fs, whose error carries no operation phrase; a failed write reports plugins-revoke-phrase-replace-cache.",
    },
    Retired {
        code: "diagram-reason-png-format-not-read",
        kind: Kind::Text,
        note: "Every PNG source format is read now: a PlantUML PNG is read like a draw.io or Excalidraw PNG.",
    },
    Retired {
        code: "plugins-sync-signature-not-text",
        kind: Kind::Text,
        note: "A cached signature blob that is not UTF-8 is now reported as signature-invalid, not as a layout error.",
    },
    Retired {
        code: "terms-defines-nothing",
        kind: Kind::Text,
        note: "A blocklist without an `entries` array no longer lists the keys it defines, because a key is the file's own text (policies section 1.7).",
    },
    Retired {
        code: "plugins-fetch-failed",
        kind: Kind::Error,
        note: "No command reported it: a registry that cannot be listed reports the code of the failure, such as sync-fetch.",
    },
    Retired {
        code: "migrate-note-superficial-ing-lowered",
        kind: Kind::Text,
        note: "superficial-ing-analysis is back at error under core:legacy-strict and core:legacy-normal, as in 2.x, so migrate has no lowered level to note.",
    },
];

/// The entries of [`ALL`], paired with their catalog names.
#[must_use]
pub fn catalogs() -> Vec<(&'static str, &'static [Entry])> {
    ALL.iter()
        .map(|&(name, entries)| (name, entries()))
        .collect()
}

/// The kind of a code in the generated code list. Text ids are not codes, so they have no kind
/// here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum CodeKind {
    /// A failure reported with its code.
    Error,
    /// A note to the user that is not a failure.
    Notice,
}

/// Every error and notice code of the registry and every retired one, as the generated file
/// `docs/reference/error-codes.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CodeList {
    /// One row per code, sorted by code.
    pub codes: Vec<CodeRow>,
}

/// One code of the generated code list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CodeRow {
    /// The stable code.
    pub code: String,
    /// Whether the code is an error or a notice.
    pub kind: CodeKind,
    /// The name of the registry catalog that registers the code. Absent for a retired code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// The enum that defines the code, from the `Enum::Variant` key of its entry. Absent for a
    /// retired code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The one-line summary of the entry. Absent for a retired code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Whether the code is retired: it no longer occurs, and it is never reused.
    pub retired: bool,
}

/// The code list of the registry: every error and notice code in [`ALL`] and every retired
/// error or notice code in [`RETIRED`], sorted by code.
#[must_use]
pub fn code_list() -> CodeList {
    let live = catalogs().into_iter().flat_map(|(catalog, entries)| {
        entries.iter().filter_map(move |entry| {
            Some(CodeRow {
                code: entry.code.to_owned(),
                kind: code_kind(entry.kind)?,
                catalog: Some(catalog.to_owned()),
                source: Some(
                    entry
                        .key
                        .split_once("::")
                        .map_or(entry.key, |(source, _)| source)
                        .to_owned(),
                ),
                summary: Some(entry.summary.to_owned()),
                retired: false,
            })
        })
    });
    let retired = RETIRED.iter().filter_map(|r| {
        Some(CodeRow {
            code: r.code.to_owned(),
            kind: code_kind(r.kind)?,
            catalog: None,
            source: None,
            summary: None,
            retired: true,
        })
    });
    let mut codes: Vec<CodeRow> = live.chain(retired).collect();
    codes.sort_by(|a, b| a.code.cmp(&b.code));
    CodeList { codes }
}

/// The code-list kind of a registry kind. A text id is not a code.
fn code_kind(kind: Kind) -> Option<CodeKind> {
    match kind {
        Kind::Error => Some(CodeKind::Error),
        Kind::Notice => Some(CodeKind::Notice),
        _ => None,
    }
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
        match kind_of(r.code) {
            None => problems.push(format!("retired `{}` is not in the lock", r.code)),
            Some(kind) if kind != r.kind.name() => problems.push(format!(
                "retired `{}` is locked as {kind} but listed as {} in RETIRED",
                r.code,
                r.kind.name()
            )),
            Some(_) => {}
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
