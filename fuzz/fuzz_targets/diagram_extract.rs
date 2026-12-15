//! A diagram source or a PNG that embeds one must be read or refused with a typed status,
//! never panic, and hold the caps of `docs/contract/threat-model.md` section 5.6.
//!
//! The first byte picks the format (Mermaid, `PlantUML`, Excalidraw, draw.io, draw.io SVG and
//! the three PNG forms), the second the base offset and whether to repair the PNG checksums,
//! and the rest is the file (`slopvac_fuzz::diagram::Case`). The target calls
//! `extract_bytes`, `extract` and `sniff_png`. Every extraction must keep its spans inside
//! the file, stay under the fragment and retained-byte caps, and name only a listed cap. The
//! text and byte entry points must agree, and `sniff_png` must tell the same story as the
//! three PNG formats.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::diagram::{Case, check};
use slopvac_fuzz::pins;

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |data: &[u8]| {
    pins::diagram_sink();
    if let Some(case) = Case::decode(data) {
        check(case.format, &case.bytes, case.base);
    }
});
