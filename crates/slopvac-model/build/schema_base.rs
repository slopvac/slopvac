// `schema_base` from `docs/site.toml`, for `build.rs`. The crate's unit tests include this
// file too, so the parsing is tested without running the build script.

/// `schema_base` from the result of reading `docs/site.toml`.
///
/// `Ok(None)` when the file is not found or has no `schema_base`, and the crate keeps its
/// shipped base. Any other read error, a TOML error or a malformed value is an `Err` that
/// names the problem.
pub(crate) fn schema_base(read: std::io::Result<String>) -> Result<Option<String>, String> {
    let text = match read {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read the file: {error}")),
    };
    let table: toml::Table = text
        .parse()
        .map_err(|error| format!("not valid TOML: {error}"))?;
    let Some(value) = table.get("schema_base") else {
        return Ok(None);
    };
    match value.as_str() {
        Some(base)
            if base.starts_with("https://")
                && base.ends_with("/schemas/v3/")
                && !base.contains(|c: char| c.is_control() || c == '"') =>
        {
            Ok(Some(base.to_owned()))
        }
        _ => Err(format!(
            "schema_base must be an https URL ending in /schemas/v3/, got {value}"
        )),
    }
}
