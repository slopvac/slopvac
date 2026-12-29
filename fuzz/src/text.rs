//! Text from fuzz bytes.
//!
//! The `terms_import` target and the `claims_compare` property use it.

/// The longest valid UTF-8 prefix of `bytes`, which is how `arbitrary` reads a trailing
/// `&str`, so a seed is a plain text file.
#[must_use]
pub fn prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => bytes
            .get(..error.valid_up_to())
            .and_then(|valid| std::str::from_utf8(valid).ok())
            .unwrap_or(""),
    }
}

#[cfg(test)]
mod tests {
    use super::prefix;

    #[test]
    fn keeps_the_text_up_to_the_first_invalid_byte() {
        assert_eq!(prefix(b"abc"), "abc");
        assert_eq!(prefix(b"ab\xFFc"), "ab");
        assert_eq!(prefix("é".as_bytes()), "é");
        assert_eq!(prefix(&"é".as_bytes()[..1]), "");
        assert_eq!(prefix(b""), "");
    }
}
