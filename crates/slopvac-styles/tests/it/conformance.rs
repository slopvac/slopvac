//! The shared style conformance corpus (`schemas/v3/conformance/style/`) through the loader.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[allow(
    clippy::module_inception,
    reason = "the module keeps the name of the former test file"
)]
mod conformance {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use slopvac_config::tree::parse_toml;
    use slopvac_styles::{Style, StyleError};

    fn corpus() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/conformance/style")
    }

    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml") && !p.ends_with("cases.toml"))
            .collect();
        out.sort();
        out
    }

    fn cases(dir: &Path) -> BTreeMap<String, String> {
        let text = fs::read_to_string(dir.join("cases.toml")).unwrap();
        let json = parse_toml(&text).unwrap().to_json();
        json.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
            .collect()
    }

    /// Conformance: V1
    #[test]
    fn valid_styles_load() {
        let found = files(&corpus().join("valid"));
        assert_eq!(found.len(), 6, "the valid corpus has six files");
        for path in found {
            let text = fs::read_to_string(&path).unwrap();
            if let Err(e) = Style::parse("sample", &text) {
                panic!("{} should load: {e}", path.display());
            }
        }
    }

    /// Case id -> the pointer the Rust reader reports where it differs from the
    /// schema pointer in the published corpus. Other cases match the corpus.
    const READER_POINTERS: &[(&str, &str)] = &[
        ("unknown-key.toml", "/tiers"),
        ("dials-unknown-key.toml", "/categories/prose-craft/budget"),
        ("id-key.toml", "/id"),
    ];

    /// Conformance: V1
    #[test]
    fn invalid_styles_fail_at_the_listed_pointer() {
        let dir = corpus().join("invalid");
        let expected = cases(&dir);
        let found = files(&dir);
        assert_eq!(
            found.len(),
            expected.len(),
            "cases.toml lists every invalid file"
        );
        let mut misses = Vec::new();
        for path in found {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).unwrap();
            let Err(StyleError::Invalid { problems, .. }) = Style::parse("sample", &text) else {
                panic!("{name} should be rejected as invalid");
            };
            let pointer = READER_POINTERS
                .iter()
                .find(|(id, _)| *id == name)
                .map_or(expected[&name].as_str(), |(_, p)| *p);
            if !problems.iter().any(|(_, p)| p == pointer) {
                misses.push(format!("{name}: expected `{pointer}`, got {problems:?}"));
            }
        }
        assert!(misses.is_empty(), "{misses:#?}");
    }

    #[test]
    fn the_full_valid_style_keeps_every_field() {
        let text = fs::read_to_string(corpus().join("valid/full.toml")).unwrap();
        let style = Style::parse("sample", &text).unwrap();
        assert_eq!(style.extends, ["core:plain"]);
        assert_eq!(style.conflicts, ["marketing"]);
        assert_eq!(style.terms.allow, Some(vec!["slopvac".to_owned()]));
        assert_eq!(
            style.terms.blocklists,
            Some(vec!["blocklist.toml".to_owned()])
        );
        assert_eq!(style.rules.len(), 1);
        assert_eq!(style.categories.len(), 2);
    }
}
