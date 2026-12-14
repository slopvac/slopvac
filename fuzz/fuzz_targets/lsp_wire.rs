//! The bytes of `slopvac lsp` standard input must never allocate past the document cap, and
//! the messages they decode into must reach the server.
//!
//! `lsp_server::Message::read`, the reader of `slopvac_lsp::run`, decodes the input into
//! messages. The reader it reads from records the largest buffer it is asked to fill, and the
//! target asserts that it is at most the 64 MiB document cap (`MAX_DOCUMENT_BYTES`, pinned in
//! `slopvac_fuzz::lsp`). Then `Server::serve` serves the decoded messages over
//! `Connection::memory`, after a handshake when the first message is not `initialize`, with
//! the properties of `slopvac_fuzz::lsp`.
//!
//! Input: the raw bytes of standard input. A document uri in a seed starts with
//! `file:///fuzz-root`, which the case swaps for its own temporary directory.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::{lsp, lsp_wire};

fuzz_target!(|data: &[u8]| {
    lsp::check_contract();
    let decoded = lsp_wire::decode(data);
    lsp_wire::assert_fill_within_cap(decoded.largest_fill);
    assert!(decoded.consumed <= data.len());
    let _ = lsp::run_case(lsp_wire::session(decoded.messages));
});
