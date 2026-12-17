//! The language server must hold its protocol guarantees over any client session.
//!
//! The input decodes into a sequence of client messages (`slopvac_fuzz::lsp_script` gives the
//! encoding): a handshake, then `didOpen`, `didChange`, `didClose`, `didSave`, code actions,
//! hover, config reloads, arbitrary methods and parameters, `shutdown` and `exit`. Every uri a
//! later message uses is one of eight fixed names, so a code action meets the document an
//! earlier message opened. `Server::serve` runs over `Connection::memory`; the client side
//! closes after the last message, so `serve` ends through `exit` or through the closed
//! connection. A hang before the last answer shows as libFuzzer's `-timeout`, and one after it
//! as a panic once `SERVE_DEADLINE` has passed since that answer, unless the answer came so
//! late that the `-timeout` fires first.
//!
//! It asserts what `slopvac_fuzz::lsp` documents: no panic, the exit status, one response per
//! request with the exact code for an unknown method or bad parameters, and diagnostics that
//! follow the documents. An input with a uri outside the case directory is skipped.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::{lsp, lsp_script};

fuzz_target!(init: {
        slopvac_fuzz::known_panics::install();
        lsp::warm();
    }, |data: &[u8]| {
    let _ = lsp::run_case(lsp_script::decode(data));
});
