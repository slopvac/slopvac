//! Several named files in one fuzz input.
//!
//! The `config_extends` property, `plugin_load` and `plugin_index` targets use it. An input is a list of
//! records. A record is a file name, the byte [`FIELD`] and the file content, and the byte
//! [`RECORD`] ends it. No length field is involved, so a mutation that edits one file never
//! breaks the framing of the others, and a seed is a plain `printf` and `cat`:
//!
//! ```sh
//! { printf 'slopvac.toml\037'; cat a.toml; printf '\036b.toml\037'; cat b.toml; } > seed
//! ```
//!
//! A record without a [`FIELD`] byte, or whose name is not UTF-8, is dropped. A file name that
//! occurs twice keeps its last content. The content of a file can be any bytes except
//! [`RECORD`].

use std::collections::BTreeMap;

/// Ends a record. ASCII record separator.
pub const RECORD: u8 = 0x1E;
/// Separates a name from the content. ASCII unit separator.
pub const FIELD: u8 = 0x1F;

/// The files of one input, in the order of their first record.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Bundle {
    files: Vec<(String, Vec<u8>)>,
}

impl Bundle {
    /// Split `bytes` into files.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Self {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for record in bytes.split(|b| *b == RECORD) {
            let Some(at) = record.iter().position(|b| *b == FIELD) else {
                continue;
            };
            let Ok(name) = std::str::from_utf8(&record[..at]) else {
                continue;
            };
            let content = record[at + 1..].to_vec();
            match files.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = content,
                None => files.push((name.to_owned(), content)),
            }
        }
        Self { files }
    }

    /// The files, in the order of their first record.
    #[must_use]
    pub fn files(&self) -> &[(String, Vec<u8>)] {
        &self.files
    }

    /// The content of the file called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| c.as_slice())
    }

    /// The files as a map from name to content.
    #[must_use]
    pub fn into_map(self) -> BTreeMap<String, Vec<u8>> {
        self.files.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_records_and_keeps_the_order() {
        let b = Bundle::decode(b"b\x1fone\x1ea\x1ftwo\x1f2");
        assert_eq!(
            b.files(),
            [
                ("b".to_owned(), b"one".to_vec()),
                ("a".to_owned(), b"two\x1f2".to_vec())
            ]
        );
    }

    #[test]
    fn the_last_record_of_a_name_wins() {
        let b = Bundle::decode(b"a\x1f1\x1eb\x1f2\x1ea\x1f3");
        assert_eq!(b.get("a"), Some(&b"3"[..]));
        assert_eq!(b.files()[0].0, "a");
        assert_eq!(b.files().len(), 2);
    }

    #[test]
    fn drops_a_record_with_no_field_or_a_bad_name() {
        let b = Bundle::decode(b"junk\x1e\xff\x1fx\x1e\x1e");
        assert!(b.files().is_empty());
        assert_eq!(Bundle::decode(b"").files().len(), 0);
    }

    #[test]
    fn an_empty_name_and_empty_content_are_kept() {
        let b = Bundle::decode(b"\x1f");
        assert_eq!(b.files(), [(String::new(), Vec::new())]);
    }
}
