//! `genre_settings`: a core style can turn the genre layer off, and a plugin style cannot set
//! the key (docs/contract/config.md, section 1.1).
#![allow(clippy::panic, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_config::{Presets, Setting};
use slopvac_styles::{MapSource, Style, StyleError, StyleFile, StylePresets};

const OFF: &str = "schema_version = 3\ngenre_settings = false\n";
const ON: &str = "schema_version = 3\ngenre_settings = true\n";

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn a_core_style_can_turn_the_genre_layer_off() {
    let style = Style::parse("legacy", OFF).unwrap_or_else(|e| panic!("{e}"));
    assert!(!style.genre_settings);
}

#[rstest]
#[case::genre_settings(OFF, "/genre_settings")]
#[case::unknown_key("schema_version = 3\nfoo = false\n", "/foo")]
fn a_plugin_style_that_sets_genre_settings_is_refused_as_an_unknown_key(
    #[case] text: &str,
    #[case] pointer: &str,
) {
    let file = StyleFile::new("acme", "styles/house.toml");
    let Err(StyleError::Invalid { problems, .. }) = Style::parse_plugin("house", file, text) else {
        panic!("the plugin style loaded");
    };
    assert_eq!(
        problems,
        [("config-unknown-key".to_owned(), pointer.to_owned())]
    );
}

#[rstest]
#[case::off_alone(&["legacy"], false)]
#[case::a_later_style_cannot_turn_it_back_on(&["legacy", "later"], false)]
#[case::an_earlier_style_does_not_turn_it_back_on(&["later", "legacy"], false)]
#[case::on(&["later", "plain"], true)]
fn any_listed_style_that_turns_the_genre_layer_off_turns_it_off(
    #[case] listed: &[&str],
    #[case] expected: bool,
) {
    let source = MapSource::new()
        .with("legacy", OFF)
        .with("later", ON)
        .with("plain", "schema_version = 3\n");
    assert_eq!(
        StylePresets(source).genre_settings(&names(listed)),
        expected
    );
}

/// A style whose parent is not found adds no style layer, so its `genre_settings = false`
/// does not turn the genre layer off either.
#[test]
fn a_style_whose_parent_is_missing_leaves_the_genre_layer_on() {
    let source = MapSource::new().with(
        "legacy",
        "schema_version = 3\nextends = [\"missing\"]\ngenre_settings = false\n",
    );
    let presets = StylePresets(source);
    let listed = names(&["legacy"]);
    assert_eq!(presets.style_layers(&listed), Vec::<Vec<Setting>>::new());
    assert!(presets.genre_settings(&listed));
}

/// A parent's `genre_settings = false` counts only when the config lists the parent too. A
/// child that extends it keeps the default, so listing only the child leaves the layer on.
#[rstest]
#[case::only_the_child(&["child"], true)]
#[case::the_child_and_the_parent(&["child", "parent"], false)]
fn a_parent_turns_the_genre_layer_off_only_when_it_is_listed(
    #[case] listed: &[&str],
    #[case] expected: bool,
) {
    let source = MapSource::new()
        .with("parent", OFF)
        .with("child", "schema_version = 3\nextends = [\"parent\"]\n");
    assert_eq!(
        StylePresets(source).genre_settings(&names(listed)),
        expected
    );
}
