//! ZIP archives for the tests of wheels: the tests of sync's environment here, and the tests
//! of `plugins build` in the `slopvac` crate, which include this file by path.
#![allow(
    dead_code,
    unreachable_pub,
    clippy::unwrap_used,
    reason = "shared across test binaries"
)]

/// A stored (uncompressed) ZIP archive. `declared` overrides the
/// uncompressed size the central directory states for every entry.
pub fn zip_with(files: &[(&str, &[u8])], declared: Option<u32>) -> Vec<u8> {
    let (mut out, mut cd) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let len = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        let offset = u32::try_from(out.len()).unwrap();
        // Version 20, no flags, stored, 1980-01-01 00:00.
        let common = |v: &mut Vec<u8>, size: u32| {
            for x in [20u16, 0, 0, 0, 0x21] {
                v.extend(x.to_le_bytes());
            }
            v.extend(crc.sum().to_le_bytes());
            v.extend(len.to_le_bytes());
            v.extend(size.to_le_bytes());
            v.extend(name_len.to_le_bytes());
            v.extend(0u16.to_le_bytes());
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out, len);
        out.extend(name.as_bytes());
        out.extend(*data);
        cd.extend(0x0201_4b50u32.to_le_bytes());
        cd.extend(20u16.to_le_bytes());
        common(&mut cd, declared.unwrap_or(len));
        for x in [0u16, 0, 0] {
            cd.extend(x.to_le_bytes());
        }
        cd.extend(0u32.to_le_bytes());
        cd.extend(offset.to_le_bytes());
        cd.extend(name.as_bytes());
    }
    let n = u16::try_from(files.len()).unwrap();
    let cd_offset = u32::try_from(out.len()).unwrap();
    let cd_len = u32::try_from(cd.len()).unwrap();
    out.extend(cd);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for x in [0u16, 0, n, n] {
        out.extend(x.to_le_bytes());
    }
    out.extend(cd_len.to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}
