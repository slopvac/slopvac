//! CRC-32 (IEEE 802.3), the checksum of ZIP entries and PNG chunks.
//!
//! The `diagram_extract` and `office_extract` targets recompute it, so that a mutated input
//! still passes the checksum and reaches the decoder behind it. The same function builds the
//! containers of the unit tests.

/// The CRC-32 of the concatenation of `parts`: reflected polynomial `0xEDB88320`, initial
/// value and final XOR `0xFFFF_FFFF`.
#[must_use]
pub fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = u32::MAX;
    for byte in parts.iter().flat_map(|part| part.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn matches_the_published_check_value() {
        // The CRC-32 catalogue entry of "123456789" (ITU-T V.42, ISO 3309).
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
    }

    #[test]
    fn parts_equal_their_concatenation() {
        assert_eq!(crc32(&[b"1234", b"56789"]), crc32(&[b"123456789"]));
        assert_eq!(crc32(&[]), 0);
    }

    // The two PNG chunk CRCs that every PNG writer produces for an empty IEND chunk.
    #[test]
    fn the_iend_chunk_has_its_well_known_crc() {
        assert_eq!(crc32(&[b"IEND"]), 0xAE42_6082);
    }
}
