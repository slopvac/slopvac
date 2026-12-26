//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

mod support;

mod blocklists;
mod config;
mod conformance_fixture;
mod conformance_v10;
mod depth;
mod directive_lines;
mod directive_placement;
mod engine_accepts;
mod extends_bounds;
mod guide;
mod hardening;
mod home_ceiling;
mod io_failures;
mod io_hardening;
mod json_output;
mod lint;
mod lint_errors;
mod lint_limits;
mod override_access;
mod preserve;
mod preserve_2x;
mod project;
mod relative_root;
mod safe_apply;
mod steering;
