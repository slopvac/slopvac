//! `slopvac plugins add`: the config edit. It appends one `[[plugins]]` entry to the text of the
//! project config and keeps every other byte of the file as it was, comments and order
//! included (config.md, section 1.3.1).

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};

/// Why the entry could not be appended to the config text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendError {
    /// The text is not a TOML document. The config loaded before the command ran, so only a
    /// file changed in between gets here.
    NotToml,
    /// `plugins` is a key that holds neither an array of tables nor an array of inline tables.
    NotAList,
}

thread_local! {
    static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether the current thread is inside the contained TOML parse of `plugins add`, so a
/// panic here is caught and reported as [`AppendError::NotToml`]. A panic hook uses this to
/// print nothing for it.
#[must_use]
pub fn panic_is_contained() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

/// Restores the depth on every exit path, including an unwind.
struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

#[cfg(test)]
thread_local! {
    static INJECT_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Parse `text` as TOML. `toml_edit` can panic on odd input, and the payload can hold the
/// text, so a panic is dropped and reported like any other text that is not TOML.
fn parse_contained(text: &str) -> Result<DocumentMut, AppendError> {
    DEPTH.with(|d| d.set(d.get().saturating_add(1)));
    let _guard = Guard;
    let parsed = std::panic::catch_unwind(|| {
        #[cfg(test)]
        assert!(
            !INJECT_PANIC.with(|f| f.replace(false)),
            "injected panic with secret text at /home/user/x"
        );
        text.parse::<DocumentMut>()
    });
    parsed
        .map_err(|_| AppendError::NotToml)?
        .map_err(|_| AppendError::NotToml)
}

/// The fields of the new entry, as the config spells them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NewEntry<'a> {
    pub(crate) id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) version: Option<&'a str>,
}

/// `text` with `entry` appended to its `plugins` list. A file with no `plugins` key gets a
/// `[[plugins]]` table at its end. A file that writes the list as an inline array keeps that
/// form and gets one more inline table.
pub(crate) fn append_entry(text: &str, entry: NewEntry<'_>) -> Result<String, AppendError> {
    let mut doc = parse_contained(text)?;
    match doc.get_mut("plugins") {
        None => {
            let mut list = ArrayOfTables::new();
            list.push(table_of(entry));
            doc.insert("plugins", Item::ArrayOfTables(list));
        }
        Some(Item::ArrayOfTables(list)) => list.push(table_of(entry)),
        Some(Item::Value(Value::Array(list))) => push_inline(list, entry)?,
        Some(_) => return Err(AppendError::NotAList),
    }
    let mut out = doc.to_string();
    if !text.is_empty() && !text.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn table_of(entry: NewEntry<'_>) -> Table {
    let mut table = Table::new();
    table.decor_mut().set_prefix("\n");
    table.insert("id", value(entry.id));
    table.insert("source", value(entry.source));
    if let Some(version) = entry.version {
        table.insert("version", value(version));
    }
    table
}

fn push_inline(list: &mut Array, entry: NewEntry<'_>) -> Result<(), AppendError> {
    if list.iter().any(|v| !v.is_inline_table()) {
        return Err(AppendError::NotAList);
    }
    let mut table = InlineTable::new();
    table.insert("id", entry.id.into());
    table.insert("source", entry.source.into());
    if let Some(version) = entry.version {
        table.insert("version", version.into());
    }
    list.push_formatted(Value::InlineTable(table));
    list.fmt();
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::*;

    const ENTRY: NewEntry<'static> = NewEntry {
        id: "acme",
        source: "oci://ghcr.io/acme/plugins/acme",
        version: Some("^1.2"),
    };

    #[test]
    fn a_file_with_no_list_gets_a_table_at_its_end() {
        let text = "# project config\nschema_version = 3 # pinned\n\n[guidance]\nwrite = \"on\"\n";
        let out = append_entry(text, ENTRY).unwrap();
        assert_eq!(
            out,
            format!(
                "{text}\n[[plugins]]\nid = \"acme\"\nsource = \"oci://ghcr.io/acme/plugins/acme\"\nversion = \"^1.2\"\n"
            )
        );
    }

    #[test]
    fn an_existing_list_keeps_its_entries_and_comments() {
        let text = "schema_version = 3\n\n# first\n[[plugins]]\nid = \"first\" # kept\nsource = \"plugins/first\"\n\n[network]\noffline = false\n";
        let out = append_entry(
            text,
            NewEntry {
                version: None,
                ..ENTRY
            },
        )
        .unwrap();
        assert_eq!(
            out,
            "schema_version = 3\n\n# first\n[[plugins]]\nid = \"first\" # kept\nsource = \"plugins/first\"\n\n[[plugins]]\nid = \"acme\"\nsource = \"oci://ghcr.io/acme/plugins/acme\"\n\n[network]\noffline = false\n"
        );
        let doc: DocumentMut = out.parse().unwrap();
        let list = doc["plugins"].as_array_of_tables().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list.get(1).unwrap()["id"].as_str(), Some("acme"));
        assert!(list.get(1).unwrap().get("version").is_none());
    }

    #[test]
    fn an_inline_list_stays_inline() {
        let text = "schema_version = 3\nplugins = [{ id = \"first\", source = \"plugins/first\" }] # list\n";
        let out = append_entry(text, ENTRY).unwrap();
        let doc: DocumentMut = out.parse().unwrap();
        let list = doc["plugins"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert!(out.contains("# list"), "{out}");
        assert!(out.starts_with("schema_version = 3\nplugins = ["), "{out}");
    }

    #[test]
    fn a_value_with_quotes_is_escaped() {
        let out = append_entry(
            "schema_version = 3\n",
            NewEntry {
                source: "plugins/a\"b",
                version: None,
                ..ENTRY
            },
        )
        .unwrap();
        let doc: DocumentMut = out.parse().unwrap();
        let list = doc["plugins"].as_array_of_tables().unwrap();
        assert_eq!(
            list.get(0).unwrap()["source"].as_str(),
            Some("plugins/a\"b")
        );
    }

    #[test]
    fn a_file_without_a_final_newline_gets_one() {
        let out = append_entry("schema_version = 3", ENTRY).unwrap();
        assert!(out.starts_with("schema_version = 3\n"), "{out}");
        assert!(out.ends_with('\n'));
    }

    #[test]
    fn a_parser_panic_is_contained_and_reported_as_not_toml() {
        INJECT_PANIC.with(|f| f.set(true));
        assert_eq!(
            append_entry("schema_version = 3\n", ENTRY),
            Err(AppendError::NotToml)
        );
        assert!(!panic_is_contained());
        // The injection fired once; the same text parses on the next call.
        assert!(append_entry("schema_version = 3\n", ENTRY).is_ok());
    }

    #[test]
    fn a_plugins_key_that_is_no_list_is_refused() {
        assert_eq!(
            append_entry("plugins = \"x\"\n", ENTRY),
            Err(AppendError::NotAList)
        );
        assert_eq!(
            append_entry("plugins = [1]\n", ENTRY),
            Err(AppendError::NotAList)
        );
        assert_eq!(
            append_entry("[plugins]\nid = \"x\"\n", ENTRY),
            Err(AppendError::NotAList)
        );
    }

    #[test]
    fn text_that_is_not_toml_is_refused() {
        assert_eq!(append_entry("[[", ENTRY), Err(AppendError::NotToml));
    }
}
