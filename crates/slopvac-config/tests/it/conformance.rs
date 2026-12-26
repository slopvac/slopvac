//! The shared conformance corpus (`schemas/v3/conformance/`) run through the validator.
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

    use slopvac_config::tree::{parse_toml, parse_yaml};
    use slopvac_config::{Diagnostic, validate_config, validate_frontmatter};

    fn corpus(kind: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/v3/conformance")
            .join(kind)
    }

    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.extension().is_some_and(|x| x == "toml" || x == "yaml")
                    && !p.ends_with("cases.toml")
            })
            .collect();
        out.sort();
        out
    }

    fn cases(dir: &Path) -> BTreeMap<String, String> {
        let text = fs::read_to_string(dir.join("cases.toml")).unwrap();
        let root = parse_toml(&text).unwrap();
        let json = root.to_json();
        json.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
            .collect()
    }

    fn run(kind: &str, path: &Path) -> Vec<Diagnostic> {
        let text = fs::read_to_string(path).unwrap();
        match kind {
            "config" => validate_config(&parse_toml(&text).unwrap(), &text),
            _ => validate_frontmatter(&parse_yaml(&text).unwrap(), &text),
        }
    }

    fn check_valid(kind: &str) {
        for path in files(&corpus(kind).join("valid")) {
            let diags = run(kind, &path);
            assert!(
                diags.is_empty(),
                "{} should be valid, got {diags:#?}",
                path.display()
            );
        }
    }

    /// Case id -> the pointer the Rust reader reports where it is a child of
    /// the schema pointer in the published corpus. Other cases match the corpus.
    const READER_POINTERS: &[(&str, &str)] = &[
        ("legacy-vale-table.toml", "/vale"),
        ("unknown-top-key.toml", "/profil"),
        ("profile-unknown-key.toml", "/profile/thresholds"),
        ("rule-key-uppercase-pack.toml", "/rules/Core:no-dash"),
        ("category-unknown-field.toml", "/categories/ste-words/tier"),
        ("override-guidance.toml", "/overrides/0/guidance"),
        ("override-vale.toml", "/overrides/0/vale"),
        ("network-unknown-key.toml", "/network/telemetry"),
        ("rule-key-trailing-newline.toml", "/rules/core:no-dash\n"),
        ("packs-list-retired.toml", "/packs"),
        ("index-in-override.toml", "/overrides/0/index"),
        ("index-unknown-key.toml", "/index/mirror"),
        ("formats-unknown-id.toml", "/formats/pdf"),
        ("formats-in-override.toml", "/overrides/0/formats"),
        ("unknown-key.yaml", "/slopvac/gnre"),
        ("guidance-not-allowed.yaml", "/slopvac/guidance"),
        ("terms-files.yaml", "/slopvac/terms/files"),
    ];

    fn check_invalid(kind: &str) {
        let dir = corpus(kind).join("invalid");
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
            let pointer = READER_POINTERS
                .iter()
                .find(|(id, _)| *id == name)
                .map_or(expected[&name].as_str(), |(_, p)| *p);
            let got: Vec<String> = run(kind, &path).iter().map(Diagnostic::pointer).collect();
            if !got.iter().any(|g| g == pointer) {
                misses.push(format!("{name}: expected `{pointer}`, got {got:?}"));
            }
        }
        assert!(misses.is_empty(), "{misses:#?}");
    }

    /// Conformance: V1
    #[test]
    fn valid_configs_pass() {
        check_valid("config");
    }

    /// Conformance: V1
    #[test]
    fn invalid_configs_fail_at_the_listed_pointer() {
        check_invalid("config");
    }

    /// Conformance: V1
    #[test]
    fn valid_front_matter_passes() {
        check_valid("frontmatter");
    }

    /// Conformance: V1
    #[test]
    fn invalid_front_matter_fails_at_the_listed_pointer() {
        check_invalid("frontmatter");
    }
}
