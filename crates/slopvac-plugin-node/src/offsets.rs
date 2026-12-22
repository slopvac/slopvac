//! Offsets between the wire and JavaScript. The wire counts UTF-8 bytes (positions.md);
//! a JavaScript string counts UTF-16 code units, which `String.prototype.slice` and
//! `indexOf` take and return. The binding converts every text span at the boundary, so a
//! handler works in string indices only. Binary spans index bytes and are not converted.
//!
//! Each conversion sorts its offsets and walks the text once, so a document with many spans
//! costs one pass, not one per span.

/// An offset that names no position, such as an index inside a surrogate pair or past the
/// end. The driver's span check refuses it, so the handler's result is `internal-error`.
pub(crate) const INVALID: u64 = u64::MAX;

/// Convert each offset of `from` units to `to` units over `text`. `unit` gives a character's
/// length in (from, to) units. An offset that does not fall on a character boundary maps to
/// [`INVALID`].
fn convert(text: &str, offsets: &[u64], unit: impl Fn(char) -> (u64, u64)) -> Vec<u64> {
    let mut order: Vec<usize> = (0..offsets.len()).collect();
    order.sort_by_key(|&i| offsets[i]);
    let mut out = vec![INVALID; offsets.len()];
    let mut chars = text.chars();
    let (mut from, mut to) = (0u64, 0u64);
    for i in order {
        let want = offsets[i];
        while from < want {
            let Some(c) = chars.next() else { break };
            let (f, t) = unit(c);
            from += f;
            to += t;
        }
        if from == want {
            out[i] = to;
        }
    }
    out
}

fn utf16_and_utf8(c: char) -> (u64, u64) {
    (c.len_utf16() as u64, c.len_utf8() as u64)
}

/// Byte offsets of `units`, UTF-16 offsets into `text`.
#[must_use]
pub(crate) fn bytes_of(text: &str, units: &[u64]) -> Vec<u64> {
    convert(text, units, utf16_and_utf8)
}

/// UTF-16 offsets of `bytes`, byte offsets into `text`.
#[must_use]
pub(crate) fn units_of(text: &str, bytes: &[u64]) -> Vec<u64> {
    convert(text, bytes, |c| {
        let (u, b) = utf16_and_utf8(c);
        (b, u)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // "a" is 1 unit and 1 byte, "é" 1 unit and 2 bytes, "😀" 2 units and 4 bytes.
    const TEXT: &str = "aé😀b";

    #[test]
    fn string_indices_map_to_byte_offsets_in_any_order() {
        assert_eq!(bytes_of(TEXT, &[5, 0, 2, 1, 4]), vec![8, 0, 3, 1, 7]);
    }

    #[test]
    fn byte_offsets_map_back_to_string_indices() {
        assert_eq!(units_of(TEXT, &[0, 1, 3, 7, 8]), vec![0, 1, 2, 4, 5]);
    }

    #[test]
    fn an_index_inside_a_surrogate_pair_or_past_the_end_is_invalid() {
        assert_eq!(bytes_of(TEXT, &[3, 6]), vec![INVALID, INVALID]);
    }

    #[test]
    fn a_byte_offset_inside_a_character_is_invalid() {
        assert_eq!(units_of(TEXT, &[2, 4]), vec![INVALID, INVALID]);
    }

    #[test]
    fn repeated_offsets_each_convert() {
        assert_eq!(bytes_of(TEXT, &[2, 2]), vec![3, 3]);
    }
}
