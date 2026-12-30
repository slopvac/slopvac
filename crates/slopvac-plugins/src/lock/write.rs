use std::fmt::Write as _;

use super::model::Lockfile;
use super::parse::LOCK_SCHEMA_VERSION;

/// A TOML basic string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn write(lock: &Lockfile) -> String {
    let mut out = format!("schema_version = {LOCK_SCHEMA_VERSION}\n");
    if lock.plugins().is_empty() {
        out.push_str("plugins = []\n");
    }
    for plugin in lock.plugins() {
        let _ = write!(
            out,
            "\n[[plugins]]\nid = {}\nkind = {}\nversion = {}\nslopvac_api = {}\nsource = {}\n",
            quote(plugin.id.as_str()),
            quote(plugin.kind.as_str()),
            quote(&plugin.version.to_string()),
            plugin.slopvac_api,
            quote(&plugin.source.to_string()),
        );
        if !plugin.pins_path_only() {
            let _ = writeln!(out, "digest = {}", quote(plugin.digest.as_str()));
        }
        if !plugin.requires.is_empty() {
            let ids: Vec<String> = plugin
                .requires
                .iter()
                .map(|id| quote(id.as_str()))
                .collect();
            let _ = writeln!(out, "requires = [{}]", ids.join(", "));
        }
        if let Some(sig) = &plugin.signature {
            let _ = write!(
                out,
                "\n[plugins.signature]\nkey_id = {}\nnot_before = {}\n",
                quote(sig.key_id.as_str()),
                quote(sig.not_before.as_str()),
            );
        }
    }
    out
}
