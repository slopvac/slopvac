//! Write the style reference pages under a directory.
//!
//! `cargo run -p slopvac-styles --example slopvac_styles_reference -- <out-dir>` writes
//! `styles/index.md` and one page per bundled preset below `<out-dir>`.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: slopvac_styles_reference <out-dir>"),
    );
    for (path, text) in slopvac_styles::reference_pages() {
        let file = out.join(path);
        std::fs::create_dir_all(file.parent().expect("page paths have a directory"))?;
        std::fs::write(file, text)?;
    }
    Ok(())
}
