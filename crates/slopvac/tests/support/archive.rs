//! A plugin archive for the installed-binary tests.
#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    reason = "shared test support: not every test binary that declares `mod support;` builds \
              plugin archives, and a failed build is a failed test"
)]

use std::io::Write as _;

/// A `.tar.gz` of `files`.
pub(crate) fn targz<T: AsRef<[u8]>>(files: &[(&str, T)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let data = data.as_ref();
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, data).unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}
