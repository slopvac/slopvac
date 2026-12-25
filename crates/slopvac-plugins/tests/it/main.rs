//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod acceptance;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod common;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod log_capture;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod oci_server;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod plugins_output;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod revocations;
mod signed_fixture;
mod stand_in;
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod support;

// Shared with other crates' tests by path. Declared once here, so no module of the binary loads
// it twice.
#[path = "../../../../test-support/child_writer.rs"]
mod child_writer;

mod add;
mod apply;
mod binary_extract;
mod binary_host_budget;
mod command;
mod core_driver_edge;
mod doc_blocks_headings;
mod extract;
mod ghcr_live;
mod host;
mod host_wire;
mod index;
mod index_cache;
mod index_fetch;
mod index_publish;
mod index_signed;
mod interrupt;
mod launcher;
mod launcher_not_installed;
mod limits;
mod lock_conformance;
mod lock_hardening;
mod lock_model;
mod lock_read;
mod oci;
mod oci_wire;
mod positions_vectors;
mod protocol_acceptance;
mod protocol_host_text;
mod publish;
mod pyenv;
mod read_hardening;
mod revoke;
mod rpc_codes;
mod run_error_code;
mod runner_start;
mod sanitize;
mod scratch;
mod sdk_hooks;
mod sign;
mod spawn_lint;
mod sync;
mod sync_git;
mod teardown;
mod trust;
mod trust_snapshot;
mod update;
