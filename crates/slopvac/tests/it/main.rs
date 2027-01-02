//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

#[allow(
    clippy::panic,
    reason = "shared test support: a panic is a failed test"
)]
mod binary_run;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod gh_layout;
#[allow(
    clippy::format_push_string,
    reason = "shared test support: it builds small fixture texts"
)]
mod hooks_s2_support;
mod hooks_s4;
mod hooks_s5;
mod hooks_s6;
mod isolated_home;
mod lint_renamed_rule;
mod own_process;
mod renamed_rule_target;
mod review_plugin;
mod stderr_mode;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod support;

// Shared with other crates' tests by path. Declared once here, so no module of the binary loads
// the same file twice.
#[path = "../../../../test-support/child_writer.rs"]
mod child_writer;
#[path = "../../../slopvac-plugins/tests/it/plugins_output/mod.rs"]
#[allow(
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod plugins_output;
#[path = "../../../slopvac-plugins/tests/it/signed_fixture/mod.rs"]
mod signed_fixture;
#[path = "../../../slopvac-plugins/tests/it/pyenv/wheel_fixture/mod.rs"]
mod wheel_fixture;

mod agents_wire;
mod characterize_lint_output;
mod claims;
mod cli;
mod cli_args;
mod cli_env_non_utf8;
mod cli_io_messages;
mod cli_message_text;
mod cli_origin_escape;
mod cli_path_escape;
mod cli_run_bytes;
mod code_list;
mod config_mode;
mod config_rejected_label;
mod config_source_labels;
mod conformance_log_paths;
mod conformance_output;
mod conformance_versions;
mod contract_codes;
mod core_casing_id;
mod decision_record_genre;
mod default_exclude_walk;
mod deleted_cwd;
mod doctor;
mod doctor_corpus;
mod doctor_text;
mod enclosing_exclude;
mod engine_diagram_unchecked;
mod engine_owners_messages;
mod error_codes_page;
mod excluded_directory;
mod explain_config_catalogue_keys;
mod explain_config_corpus;
mod explain_config_json;
mod explain_config_redaction;
mod format_shorthands;
mod full_cli;
mod genre_assignments;
mod golden;
mod hooks_s2_extractor;
mod hooks_s2_scorer;
mod hooks_s2_tagger;
mod hooks_s2_timeout;
mod hooks_s3_reporter;
mod hooks_s4_caps;
mod hooks_s4_enable;
mod hooks_s4_lock_swap;
mod hooks_s4_merge;
mod hooks_s4_preview;
mod hooks_s4_protected;
mod hooks_s4_select;
mod hooks_s4_shutdown;
mod hooks_s5_journal;
mod hooks_s5_paths;
mod hooks_s5_write;
mod hooks_s6_list;
mod hooks_s6_plan;
mod hooks_s6_select;
mod init;
mod input_caps;
mod inspect;
mod inspect_lint_agreement;
mod json_path_escape;
mod legacy_genre_contexts;
mod lint_binary_formats;
mod lint_binary_routing;
mod lint_binary_threats;
mod lint_blocklists_notice;
mod lint_category_weights;
mod lint_comments;
mod lint_compat;
mod lint_conditional_messages;
mod lint_default_terms_file;
mod lint_diagram_rules;
mod lint_diagram_unchecked;
mod lint_diff_scope;
mod lint_engine;
mod lint_fix;
mod lint_fix_unsafe;
mod lint_fix_withheld;
mod lint_formats;
mod lint_formats_routing;
mod lint_human_format;
mod lint_match_limit;
mod lint_outside_root;
mod lint_parser_panic;
mod lint_refusal_escape;
mod lint_rule_kinds;
mod lint_settings_layers;
mod lint_style_conflict;
mod lint_summary_passed;
mod lint_synced_plugins;
mod lint_table_cell_sentences;
mod lint_term_patterns;
mod lint_text_html;
mod lint_verbose;
mod lsp_document_cap;
mod lsp_framing;
mod lsp_project;
mod lsp_synced_plugins;
mod managed_python;
mod managed_python_routes;
mod messages_registry;
mod migrate;
mod migrate_blocklist;
mod migrate_blocklist_levels;
mod migrate_cr_directives;
mod migrate_enclosing;
mod migrate_home_ceiling;
mod migrate_lint_sides;
mod migrate_locale;
mod migrate_override_lines;
mod migrate_plugin_category;
mod migrate_review_checklist;
mod migrate_sanitize;
mod migrate_settings;
mod migrate_synced_genres;
mod migration_e2e;
mod nested_config_failure;
mod nested_config_place;
mod network_sandbox;
mod no_internal_ids;
mod onboard;
mod open;
mod open_cwd;
mod opt_in_rules;
mod out_links;
mod output_failure;
mod owners;
mod per_file_config;
mod per_file_plugins;
mod per_file_plugins_hooks;
mod perf_budget;
mod plugin_category_summary;
mod plugin_env;
mod plugin_routes;
mod plugin_start;
mod plugins;
mod plugins_author;
mod plugins_build;
mod plugins_publish;
mod plugins_tree_budget;
mod prime_report;
mod reference;
mod reference_pages;
mod report;
mod report_consent;
mod report_forms;
mod report_issue;
mod report_messages;
mod report_text;
mod report_unattended;
mod review;
mod review_provider;
mod rules_output_bytes;
mod rules_output_schema;
mod setup_compat;
mod setup_output_corpus;
mod setup_shared_skill;
mod severity_terms_messages;
mod stdin;
mod ste_default_off;
mod synced_signature;
mod terms_wiring;
mod testing_toolkit;
mod unicode_dash_ceiling;
mod update_notice;
mod validate_genre;
mod validate_plugins_terms;
mod validate_walk_parity;
mod validation_plugins;
mod version_schema;
mod workflow_stderr;
mod writing_plugins_walkthrough;
