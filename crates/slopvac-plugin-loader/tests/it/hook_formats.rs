//! The `formats` key of a plugin hook (plugin-protocol.md, `HookDecl`): a `binary-extractor`
//! hook must list the binary formats it reads, and no other hook kind may set the key.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::path::Path;

use slopvac_plugin_loader::{BINARY_EXTRACTOR_KIND, BINARY_FORMATS, Manifest};

fn manifest(hook: &str) -> String {
    format!(
        "schema_version = 3\nid = \"t\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n\
         [plugin]\ncommand = \"bin/x\"\nnetwork = false\nfeatures = {{ required = [], optional = [] }}\n\n\
         [[plugin.hooks]]\n{hook}\n"
    )
}

#[test]
fn the_format_list_is_the_protocol_schema_list() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/plugin-protocol.schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read the schema"))
            .expect("the schema parses");
    let listed: Vec<&str> = schema["$defs"]["BinaryFormat"]["enum"]
        .as_array()
        .expect("BinaryFormat enum")
        .iter()
        .map(|v| v.as_str().expect("a format id"))
        .collect();
    assert_eq!(listed, BINARY_FORMATS);
}

#[test]
fn a_binary_extractor_hook_keeps_its_formats_in_order() {
    let text = manifest(&format!(
        "kind = \"{BINARY_EXTRACTOR_KIND}\"\nid = \"office\"\nformats = [\"pptx\", \"docx\"]"
    ));
    let manifest = Manifest::parse(&text).expect("the manifest loads");
    let hooks = &manifest.plugin.expect("a plugin table").hooks;
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].kind, BINARY_EXTRACTOR_KIND);
    assert_eq!(hooks[0].formats, ["pptx", "docx"]);
}

#[test]
fn every_listed_format_is_accepted() {
    for format in BINARY_FORMATS {
        let text = manifest(&format!(
            "kind = \"binary-extractor\"\nid = \"x\"\nformats = [\"{format}\"]"
        ));
        if let Err(e) = Manifest::parse(&text) {
            panic!("{format}: {e}");
        }
    }
}

#[test]
fn another_hook_kind_has_no_formats() {
    let manifest =
        Manifest::parse(&manifest("kind = \"tagger\"\nid = \"a\"\ntags = [\"a\"]")).expect("loads");
    let formats = &manifest.plugin.expect("a plugin table").hooks[0].formats;
    assert_eq!(formats, &Vec::<String>::new());
}

#[test]
fn a_non_string_format_is_refused_at_its_item() {
    let text = manifest("kind = \"binary-extractor\"\nid = \"x\"\nformats = [\"docx\", 3]");
    let err = Manifest::parse(&text).expect_err("refused");
    assert_eq!(err.pointer(), Some("/plugin/hooks/0/formats/1"), "{err}");
}
