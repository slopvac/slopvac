//! The bytes of `slopvac lsp` standard input must never allocate past the document cap, and
//! the messages they decode into must reach the server.
//!
//! `slopvac_lsp::frame::read_message`, the reader of `slopvac_lsp::run`, decodes the input
//! into messages and caps a frame at `MAX_FRAME_BYTES`, a header line at `MAX_HEADER_LINE`, the
//! header count at `MAX_HEADERS` and each body read at `BODY_CHUNK`. A counting global
//! allocator records the largest single allocation of each read, and the target asserts that
//! it is at most the 64 MiB document cap (`MAX_DOCUMENT_BYTES`, pinned in `slopvac_fuzz::lsp`)
//! plus a stated slack. Then `Server::serve` serves the decoded messages over
//! `Connection::memory`, after a handshake when the first message is not `initialize`, with
//! the properties of `slopvac_fuzz::lsp`.
//!
//! Input: the raw bytes of standard input. A document uri in a seed starts with
//! `file:///fuzz-root`, which the case swaps for its own temporary directory.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::{lsp, lsp_wire};

#[global_allocator]
static ALLOC: lsp_wire::LargestAlloc = lsp_wire::LargestAlloc;

fuzz_target!(init: {
        slopvac_fuzz::known_panics::install();
        lsp::warm();
    }, |data: &[u8]| {
    lsp::check_contract();
    let decoded = lsp_wire::decode(data);
    lsp_wire::assert_allocation_within_cap(decoded.largest_alloc);
    let _ = lsp::run_case(lsp_wire::session(decoded.messages));
});
