//! Standard base64 (RFC 4648 section 4) with padding and no line breaks, the encoding of a
//! binary document's `bytes` (plugin-protocol.md section 5.5.2). Only decoding is needed, and
//! the core takes no dependency for it.

/// The value of one alphabet character.
fn sextet(c: u8) -> Option<u32> {
    let v = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(v))
}

/// Decode `text`, or `None` when it is not canonical padded base64: a length that is not a
/// multiple of four, a character outside the alphabet, padding anywhere but at the end, or
/// padding bits that are not zero.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let (quads, rest) = text.as_bytes().as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(quads.len() * 3);
    let last = quads.len().checked_sub(1);
    for (i, &[first, second, third, fourth]) in quads.iter().enumerate() {
        let pad = match (third, fourth) {
            (b'=', b'=') => 2,
            (_, b'=') => 1,
            _ => 0,
        };
        if pad > 0 && Some(i) != last {
            return None;
        }
        let low = if pad == 2 { 0 } else { sextet(third)? << 6 };
        let lowest = if pad >= 1 { 0 } else { sextet(fourth)? };
        let n = (sextet(first)? << 18) | (sextet(second)? << 12) | low | lowest;
        let [_, x, y, z] = n.to_be_bytes();
        match pad {
            0 => out.extend_from_slice(&[x, y, z]),
            1 if z == 0 => out.extend_from_slice(&[x, y]),
            2 if y == 0 && z == 0 => out.push(x),
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[rstest::rstest]
    #[case("", Some(&b""[..]))]
    #[case("AA==", Some(&b"\0"[..]))]
    #[case("AAA=", Some(&b"\0\0"[..]))]
    #[case("AAAA", Some(&b"\0\0\0"[..]))]
    #[case("aGk=", Some(&b"hi"[..]))]
    #[case("+/+/", Some(&[0xfb, 0xff, 0xbf][..]))]
    #[case("AAA", None)]
    #[case("AA=A", None)]
    #[case("AA==AAAA", None)]
    #[case("AB==", None)]
    #[case("AAB=", None)]
    #[case("AA\nA", None)]
    #[case("-_==", None)]
    fn decodes_only_canonical_padded_base64(#[case] text: &str, #[case] want: Option<&[u8]>) {
        assert_eq!(decode(text).as_deref(), want);
    }
}
