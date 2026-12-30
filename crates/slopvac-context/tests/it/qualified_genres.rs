//! Genres from several plugins keep qualified keys `<plugin>:<genre>`.

#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
use rstest::rstest;
use slopvac_context::{GenreRegistry, GenreSpec};

fn spec(plugin: &str, id: &str, extends: &[&str]) -> GenreSpec {
    let list = extends
        .iter()
        .map(|e| format!("\"{e}\""))
        .collect::<Vec<_>>()
        .join(", ");
    GenreSpec::from_yaml(&format!(
        "schema_version: 3\nid: {id}\ndescription: {plugin} {id}\nextends: [{list}]\n"
    ))
    .unwrap()
}

/// `core:base`, `core:howto`, `acme:howto` (extends the bare `base` of core) and `acme:memo`.
fn registry() -> GenreRegistry {
    GenreRegistry::from_plugins(
        vec![
            ("core".into(), spec("core", "base", &[])),
            ("core".into(), spec("core", "howto", &["base"])),
            ("acme".into(), spec("acme", "howto", &["base"])),
            ("acme".into(), spec("acme", "memo", &["howto"])),
        ],
        "core:base",
    )
    .unwrap()
}

#[test]
fn qualified_ids_list_every_genre_in_definition_order() {
    assert_eq!(
        registry().ids(),
        ["core:base", "core:howto", "acme:howto", "acme:memo"]
    );
}

/// The genres of [`registry`], with the core's under their bare ids.
fn bare_core() -> GenreRegistry {
    GenreRegistry::from_plugins_with_bare(
        vec![
            ("core".into(), spec("core", "base", &[])),
            ("core".into(), spec("core", "howto", &["base"])),
            ("acme".into(), spec("acme", "howto", &["base"])),
            ("acme".into(), spec("acme", "memo", &["howto"])),
        ],
        "core:base",
        "core",
    )
    .unwrap()
}

#[test]
fn the_bare_plugin_keeps_bare_keys_and_the_others_stay_qualified() {
    assert_eq!(
        bare_core().ids(),
        ["base", "howto", "acme:howto", "acme:memo"]
    );
    // `acme:memo` extends its own plugin's `howto`, which extends the core's `base`.
    let chain: Vec<_> = bare_core()
        .chain("acme:memo")
        .unwrap()
        .iter()
        .map(|s| s.description.clone().unwrap_or_default())
        .collect();
    assert_eq!(chain, ["core base", "acme howto", "acme memo"]);
}

#[rstest]
#[case::bare_key("base", Some("base"))]
#[case::qualified_core("core:base", Some("base"))]
#[case::qualified_plugin("acme:howto", Some("acme:howto"))]
#[case::bare_unique_plugin("memo", Some("acme:memo"))]
#[case::bare_key_of_two("howto", Some("howto"))]
#[case::unknown("acme:base", None)]
fn a_reference_resolves_to_its_registry_key(#[case] reference: &str, #[case] key: Option<&str>) {
    assert_eq!(bare_core().key(reference), key);
}

#[rstest]
#[case::core("core:howto", "howto")]
#[case::other_plugin("acme:howto", "howto")]
#[case::unique_bare("memo", "memo")]
fn a_qualified_or_unique_name_finds_its_genre(#[case] key: &str, #[case] id: &str) {
    assert_eq!(registry().spec(key).unwrap().id, id);
}

#[rstest]
#[case::missing_plugin("zed:howto")]
#[case::missing_genre("core:memo")]
#[case::unknown("nothing")]
#[case::other_plugin_than_the_bare_claim("missing:base")]
#[case::bare_claim_in_another_plugin("acme:base")]
fn an_unknown_name_finds_nothing(#[case] key: &str) {
    assert!(registry().spec(key).is_none());
}

#[test]
fn a_bare_name_that_two_plugins_define_finds_nothing_and_lists_both_claims() {
    let r = registry();
    assert!(r.spec("howto").is_none());
    assert_eq!(r.claims("howto"), ["core:howto", "acme:howto"]);
}

#[test]
fn a_bare_parent_names_a_genre_of_the_same_plugin_first() {
    // `acme:memo` extends the bare `howto`: acme's own, not core's, though both exist.
    let chain: Vec<Option<String>> = registry()
        .chain("acme:memo")
        .unwrap()
        .iter()
        .map(|s| s.description.clone())
        .collect();
    let expected = ["core base", "acme howto", "acme memo"].map(|d| Some(d.to_owned()));
    assert_eq!(chain, expected);
}

#[test]
fn the_same_genre_twice_in_one_plugin_is_refused() {
    let err = GenreRegistry::from_plugins(
        vec![
            ("core".into(), spec("core", "base", &[])),
            ("core".into(), spec("core", "base", &[])),
        ],
        "core:base",
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("defined twice"), "{err}");
}

#[test]
fn a_parent_no_plugin_supplies_is_refused() {
    let err = GenreRegistry::from_plugins(
        vec![("core".into(), spec("core", "base", &["missing"]))],
        "core:base",
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("extends unknown genre"), "{err}");
}

#[rstest]
#[case::qualified("core:base")]
#[case::bare("base")]
fn contexts_added_for_a_genre_follow_it_under_any_reference(#[case] reference: &str) {
    let r = registry().with_contexts(reference, &["security"]).unwrap();

    // Declared on `core:base`, so `core:howto`, which extends it, inherits the tag.
    assert_eq!(r.contexts("core:howto").unwrap(), ["security"]);
    assert_eq!(r.contexts("core:base").unwrap(), ["security"]);
    assert!(
        r.contexts("acme:memo")
            .unwrap()
            .contains(&"security".to_owned())
    );
}

#[test]
fn contexts_added_to_one_plugin_genre_do_not_reach_a_same_named_genre_of_another() {
    let r = registry().with_contexts("acme:howto", &["legal"]).unwrap();

    assert_eq!(r.contexts("acme:howto").unwrap(), ["legal"]);
    assert_eq!(r.contexts("core:howto").unwrap(), Vec::<String>::new());
}

#[rstest]
#[case::other_plugin("missing:consumer", false)]
#[case::the_core_plugin("core:consumer", true)]
#[case::bare("consumer", true)]
fn a_qualified_reference_to_the_builtin_genres_is_exact(
    #[case] reference: &str,
    #[case] found: bool,
) {
    let r = slopvac_context::builtin_genres().unwrap();

    assert_eq!(r.spec(reference).is_some(), found);
}

#[rstest]
#[case::any_plugin("core:base")]
#[case::other_plugin("acme:base")]
fn a_registry_that_names_no_plugin_resolves_no_qualified_reference(#[case] reference: &str) {
    let r = GenreRegistry::new(vec![spec("core", "base", &[])], "base").unwrap();

    assert!(r.spec(reference).is_none());
    assert!(r.spec("base").is_some());
}

#[test]
fn naming_the_plugin_of_a_registry_makes_its_qualified_references_resolve() {
    let r = GenreRegistry::new(vec![spec("core", "base", &[])], "base")
        .unwrap()
        .in_plugin("core")
        .unwrap();

    assert!(r.spec("core:base").is_some());
    assert!(r.spec("acme:base").is_none());
}
