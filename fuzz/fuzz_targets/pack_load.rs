//! `LoadedPlugin::load` over an in-memory plugin and `Manifest::parse` must return a plugin or an
//! error on any files, never panic. `Manifest::parse` gets the manifest text alone.
//!
//! The input is a `slopvac_fuzz::bundle::Bundle`: each file is a path of the plugin and its
//! bytes, and `slopvac-plugin-loader`'s `MANIFEST_FILE` is the manifest. The plugin loads once
//! for each origin.

#![no_main]

use libfuzzer_sys::fuzz_target;
use slopvac_fuzz::bundle::Bundle;
use slopvac_plugin_loader::{LoadedPlugin, MANIFEST_FILE, Manifest, MemorySource, Source};

fuzz_target!(init: slopvac_fuzz::known_panics::install(), |data: &[u8]| {
    let bundle = Bundle::decode(data);
    let manifest = bundle
        .get(MANIFEST_FILE)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(Manifest::parse);
    let source = MemorySource::new(bundle.into_map());
    for origin in [Source::Plugin, Source::Plugin, Source::Core] {
        let loaded = LoadedPlugin::load(&source, origin);
        if loaded.is_ok() {
            // A plugin that loads has a manifest that is text. `Manifest::parse` may still
            // refuse it, because it rejects the id `core` that the core plugin's load allows.
            assert!(manifest.is_some());
        }
    }
});
