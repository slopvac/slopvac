//! The `slopvac` command-line interface.
//!
//! The binary is a thin shell over [`main_with`]. Tests and the reference
//! generators build the same tree through [`cli::command`].
#![allow(
    clippy::allow_attributes_without_reason,
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.12.33"
)]

mod bounded;
pub mod cli;
mod cli_messages;
pub mod color;
pub mod diff_scope;
pub mod doctor;
pub mod engine;
pub mod env;
pub mod errors;
pub mod exit;
pub mod explain_config;
mod explain_label;
pub mod generate;
mod guarded_write;
pub mod init;
pub mod inspect;
pub mod inspect_output;
pub mod lint_messages;
pub mod lint_settings;
pub mod lint_terms;
pub mod logging;
mod lsp_project;
pub mod messages;
mod migrate_lint;
pub mod offline;
mod onboard;
pub mod output;
pub mod owners;
mod plugin_author;
mod plugin_fixers;
mod plugin_hooks;
mod plugin_host;
mod plugin_loader;
mod preflight;
pub mod redact;
mod reference;
pub mod report;
mod report_dispatch;
mod review_provider;
pub mod rule_catalog;
mod run;
mod setup_recipe;
pub mod severity;
pub mod spelling;
pub mod stdin;
pub mod summary;
mod update_notice;
mod upgrade_help;
mod validate_checks;
pub mod versions;
pub mod workflow_stderr;

pub use env::{Env, SystemEnv};
pub use explain_label::panic_is_contained as explain_label_panic_is_contained;
pub use migrate_lint::MigrateConfigure;
pub use run::{
    Globals, main_with, main_with_io, main_with_stdout, resolve_globals, resolve_globals_with,
};
