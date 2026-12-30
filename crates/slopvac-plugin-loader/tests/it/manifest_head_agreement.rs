//! The plugin host reads three manifest fields itself, in `slopvac_plugins::ManifestHead`, and
//! `Manifest::from_reader` validates the whole manifest. For every manifest of the conformance
//! corpus that the validator accepts, both readers give the same kind, runtime and command, and
//! the same native command, which decides the executable set of an archive.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::PathBuf;

use rstest::rstest;
use slopvac_plugin_loader::{Manifest, PluginKind, PluginRuntime};
use slopvac_plugins::ManifestHead;

#[rstest]
fn the_head_reader_agrees_with_the_validator(
    #[files("../../schemas/v3/conformance/plugin-manifest/valid/*.toml")] path: PathBuf,
) {
    let bytes = fs::read(&path).unwrap();
    let manifest = Manifest::from_reader(bytes.as_slice()).unwrap();
    let head = ManifestHead::parse(&"x".parse().unwrap(), Some(&bytes)).unwrap();
    let name = path.display();

    let kind = match manifest.kind {
        PluginKind::Data => "data",
        PluginKind::Code => "code",
        other => panic!("{name}: a kind this test does not know: {other:?}"),
    };
    assert_eq!(head.kind(), kind, "{name}");
    let table = manifest.plugin.as_ref();
    let runtime = table.map(|t| match t.runtime {
        PluginRuntime::Native => "native",
        PluginRuntime::Python => "python",
        other => panic!("{name}: a runtime this test does not know: {other:?}"),
    });
    assert_eq!(
        table.map(|_| head.runtime().unwrap_or("native")),
        runtime,
        "{name}"
    );
    assert_eq!(head.command(), table.map(|t| t.command.as_str()), "{name}");
    let native = table
        .filter(|t| manifest.kind == PluginKind::Code && t.runtime == PluginRuntime::Native)
        .map(|t| t.command.as_str());
    assert_eq!(head.native_command(), native, "{name}");
}
