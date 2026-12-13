//! `Index::parse` and `index::verify_index` must refuse any bytes without a panic, and
//! `Index::parse` must hold its 32 MiB cap.
//!
//! The input is a `slopvac_fuzz::bundle::Bundle`. Its `document` file feeds `Index::parse`.
//! Its `manifest` file is read as an OCI manifest, and its `statement`, `minisig` and
//! `document` files feed `verify_index` with the compiled plugins key. A first byte of the
//! bundle is not special: the fill of `slopvac_fuzz::cap::Pad` comes from the first byte of
//! the `document` file.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::bundle::Bundle;
use slopvac_fuzz::cap::Pad;
use slopvac_plugins::index::{
    Index, IndexArtifact, IndexError, IndexFloor, IndexKey, MAX_INDEX_BYTES, verify_index,
};
use slopvac_plugins::oci::Manifest;

/// What `Index::parse` says to a document one byte over the cap
/// (`crates/slopvac-plugins/src/index/read.rs:92`).
fn over_cap() -> &'static IndexError {
    static ERR: std::sync::OnceLock<IndexError> = std::sync::OnceLock::new();
    ERR.get_or_init(|| {
        Index::parse(&vec![b' '; MAX_INDEX_BYTES + 1])
            .expect_err("a document over the cap is refused")
    })
}

fuzz_target!(|data: &[u8]| {
    let bundle = Bundle::decode(data);
    let mut document = bundle.get("document").unwrap_or_default().to_vec();
    let pad = document.first().map_or(Pad::None, |b| Pad::from_byte(*b));
    // Spaces are JSON whitespace.
    pad.apply(&mut document, MAX_INDEX_BYTES, b' ');

    let parsed = Index::parse(&document);
    if document.len() > MAX_INDEX_BYTES {
        let err = parsed.expect_err("a document over 32 MiB is refused");
        if document.len() == MAX_INDEX_BYTES + 1 {
            assert_eq!(&err, over_cap());
        }
    } else {
        match parsed {
            // `index/model.rs:119`: the model is canonical, so its text parses back to it.
            Ok(index) => assert_eq!(
                Index::parse(index.to_json().as_bytes()).as_ref(),
                Ok(&index)
            ),
            Err(err) => assert_ne!(&err, over_cap()),
        }
    }

    let manifest: Manifest = match bundle.get("manifest").map(serde_json::from_slice) {
        Some(Ok(m)) => m,
        _ => return,
    };
    let Ok(key) = IndexKey::compiled() else {
        return;
    };
    let statement = bundle.get("statement").unwrap_or_default();
    let minisig = String::from_utf8_lossy(bundle.get("minisig").unwrap_or_default());
    let artifact = IndexArtifact {
        manifest: &manifest,
        statement,
        minisig: &minisig,
        document: &document,
    };
    let floor = IndexFloor::new("1.0.0", "2026-01-01T00:00:00Z");
    let _ = verify_index(&artifact, &key, "ghcr.io", None, None);
    let _ = verify_index(&artifact, &key, "ghcr.io", Some(&floor), None);
});
