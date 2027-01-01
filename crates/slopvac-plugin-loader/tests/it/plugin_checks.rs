//! The loader checks what the schema states beyond field types, and the genre graph it builds.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::num::NonZeroUsize;

use rstest::rstest;
use slopvac_config::Presets;
use slopvac_plugin_loader::{
    ArtifactFault, DirSource, LoadedPlugin, MANIFEST_FILE, PluginLoadError, Plugins, Source,
};

fn plugin(id: &str, provides: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n[provides]\n{provides}\n"
    );
    fs::write(dir.path().join(MANIFEST_FILE), manifest).unwrap();
    for (name, text) in files {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, text).unwrap();
    }
    dir
}

fn load(dir: &tempfile::TempDir, origin: Source) -> Result<LoadedPlugin, PluginLoadError> {
    LoadedPlugin::load(&DirSource::new(dir.path()), origin)
}

fn genre(id: &str, extends: &str) -> String {
    format!("schema_version: 3\nid: {id}\nextends: [{extends}]\n")
}

#[rstest]
#[case::bad_id("schema_version: 3\nid: Bad_Id\n")]
#[case::wrong_version("schema_version: 2\nid: g\n")]
#[case::empty_title("schema_version: 3\nid: g\ntitle: \"\"\n")]
#[case::repeated_parent("schema_version: 3\nid: g\nextends: [a, a]\n")]
#[case::negative_weight("schema_version: 3\nid: g\ncategories:\n  c:\n    weight: -1\n")]
fn a_genre_that_breaks_a_schema_rule_is_refused(#[case] text: &str) {
    let dir = plugin("acme", "genres = [\"g.yaml\"]", &[("g.yaml", text)]);

    let error = load(&dir, Source::Data).unwrap_err();

    assert!(
        matches!(
            error,
            PluginLoadError::Artifact {
                fault: ArtifactFault::Invalid,
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn a_genre_that_does_not_fit_the_schema_is_refused_with_its_position_and_no_file_text() {
    let text = "schema_version: 3\nid: g\nrules:\n  r: fatal\n";
    let dir = plugin("acme", "genres = [\"g.yaml\"]", &[("g.yaml", text)]);

    let error = load(&dir, Source::Data).unwrap_err();

    assert!(
        matches!(
            error,
            PluginLoadError::Artifact {
                fault: ArtifactFault::Schema { at: Some((4, 3)) },
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "`g.yaml` does not load: the file does not match its schema at line 4, column 3"
    );
}

#[rstest]
#[case::confidence_out_of_range(
    "schema_version: 3\nid: t\ntag: procedure\nconfidence: 2\nmatch:\n  - pattern: 'a'\n"
)]
#[case::bad_tag("schema_version: 3\nid: t\ntag: Not_A_Tag\nmatch:\n  - pattern: 'a'\n")]
fn a_core_tagger_that_breaks_a_schema_rule_is_refused(#[case] text: &str) {
    let dir = plugin("core", "taggers = [\"t.yaml\"]", &[("t.yaml", text)]);

    let error = load(&dir, Source::Core).unwrap_err();

    assert!(matches!(error, PluginLoadError::Artifact { .. }), "{error}");
}

fn plugins_with(genres: &[(&str, &str)]) -> Result<Plugins, PluginLoadError> {
    let files: Vec<(String, String)> = genres
        .iter()
        .map(|(id, extends)| (format!("{id}.yaml"), genre(id, extends)))
        .collect();
    let list = files
        .iter()
        .map(|(n, _)| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let dir = plugin("acme", &format!("genres = [{list}]"), &refs);
    Plugins::new(vec![load(&dir, Source::Data).unwrap()], &[])
}

#[rstest]
#[case::self_loop(&[("a", "a")])]
#[case::two_step(&[("a", "b"), ("b", "a")])]
#[case::three_step(&[("a", "b"), ("b", "c"), ("c", "a")])]
fn a_genre_cycle_is_refused(#[case] genres: &[(&str, &str)]) {
    let error = plugins_with(genres).unwrap_err();

    assert!(
        matches!(error, PluginLoadError::GenreCycle { .. }),
        "{error}"
    );
}

#[rstest]
#[case::bare(&[("a", "gone")])]
#[case::qualified(&[("a", "acme:gone")])]
fn a_missing_parent_is_refused(#[case] genres: &[(&str, &str)]) {
    let error = plugins_with(genres).unwrap_err();

    assert!(
        matches!(error, PluginLoadError::MissingParent { .. }),
        "{error}"
    );
}

/// A parent in another plugin's namespace is foreign, whether or not any plugin supplies it.
#[test]
fn a_parent_in_another_namespace_is_refused_as_foreign() {
    let error = plugins_with(&[("a", "nopack:gone")]).unwrap_err();

    assert!(
        matches!(error, PluginLoadError::PresetParentForeign { .. }),
        "{error}"
    );
}

/// A plugin genre whose `styles` names a style of another namespace, core included, is foreign,
/// and one that names a style no plugin supplies is refused at the `styles` key. A bare name names
/// a style of the genre's own plugin.
#[rstest]
#[case::core("[core:docs]", Some("foreign"))]
#[case::other_plugin("[nopack:s]", Some("foreign"))]
#[case::missing("[gone]", Some("missing"))]
#[case::qualified_missing("[acme:gone]", Some("missing"))]
#[case::own_bare("[s]", None)]
#[case::own_qualified("[acme:s]", None)]
fn a_plugin_genre_may_activate_only_its_own_plugin_styles(
    #[case] styles: &str,
    #[case] refused: Option<&str>,
) {
    let genre = format!("schema_version: 3\nid: g\nstyles: {styles}\n");
    let dir = plugin(
        "acme",
        "genres = [\"g.yaml\"]\nstyles = [\"s.toml\"]",
        &[("g.yaml", &genre), ("s.toml", "schema_version = 3\n")],
    );

    let result = Plugins::new(vec![load(&dir, Source::Data).unwrap()], &[]);

    let outcome = match result {
        Ok(_) => None,
        Err(PluginLoadError::PresetParentForeign { .. }) => Some("foreign"),
        Err(PluginLoadError::UnresolvedStyle { line, column, .. }) => {
            assert_eq!((line, column), (Some(3), Some(1)));
            Some("missing")
        }
        Err(_) => Some("other"),
    };
    assert_eq!(outcome, refused);
}

/// A plugin genre whose `styles` reach a style that does not resolve, through a missing,
/// ambiguous or cyclic parent, is refused at its `styles` key. The valid style listed beside it
/// does not let the genre load with no styles.
#[rstest]
#[case::missing_parent(&[("bad.toml", "schema_version = 3\nextends = [\"gone\"]\n")], false)]
#[case::ambiguous_parent(&[("bad.toml", "schema_version = 3\nextends = [\"p\"]\n"), ("p.toml", "schema_version = 3\n")], true)]
#[case::cyclic_parent(&[("bad.toml", "schema_version = 3\nextends = [\"loop\"]\n"), ("loop.toml", "schema_version = 3\nextends = [\"bad\"]\n")], false)]
fn a_genre_style_whose_parents_do_not_resolve_is_refused(
    #[case] styles: &[(&str, &str)],
    #[case] other_supplies_p: bool,
) {
    let genre = "schema_version: 3\nid: g\nstyles: [strict, bad]\n";
    let strict = "schema_version = 3\n[rules]\n\"c.r\" = \"error\"\n";
    let mut files = vec![("g.yaml", genre), ("strict.toml", strict)];
    files.extend_from_slice(styles);
    let listed: Vec<String> = files[1..].iter().map(|(n, _)| format!("\"{n}\"")).collect();
    let provides = format!("genres = [\"g.yaml\"]\nstyles = [{}]", listed.join(", "));
    let dir = plugin("acme", &provides, &files);
    let other = plugin(
        "other",
        "styles = [\"p.toml\"]",
        &[("p.toml", "schema_version = 3\n")],
    );
    let mut loaded = vec![load(&dir, Source::Data).unwrap()];
    if other_supplies_p {
        loaded.push(load(&other, Source::Data).unwrap());
    }

    let result = Plugins::new(loaded, &[]);

    match result {
        Err(PluginLoadError::UnresolvedStyle { line, column, .. }) => {
            assert_eq!((line, column), (Some(3), Some(1)));
        }
        Err(e) => panic!("refused for another reason: {e}"),
        Ok(_) => panic!("the genre loaded"),
    }
}

/// A style that a genre's `styles` lists applies once, at its place in the list, however a later
/// style spells it as a parent: a bare `base` and `acme:base` are one style. So `strict`, listed
/// after `base`, still wins over it.
#[rstest]
#[case::bare("base")]
#[case::qualified("acme:base")]
fn a_listed_style_keeps_its_place_when_a_later_style_extends_it(#[case] parent: &str) {
    let leaf = format!("schema_version = 3\nextends = [\"{parent}\"]\n");
    let dir = plugin(
        "acme",
        "genres = [\"g.yaml\"]\nstyles = [\"base.toml\", \"strict.toml\", \"leaf.toml\"]",
        &[
            (
                "g.yaml",
                "schema_version: 3\nid: g\nstyles: [base, strict, leaf]\n",
            ),
            (
                "base.toml",
                "schema_version = 3\n[rules]\n\"c.r\" = \"warning\"\n",
            ),
            (
                "strict.toml",
                "schema_version = 3\n[rules]\n\"c.r\" = \"error\"\n",
            ),
            ("leaf.toml", &leaf),
        ],
    );
    let plugins = Plugins::new(vec![load(&dir, Source::Data).unwrap()], &[]).unwrap();

    let chain = plugins.genre_chain("g");

    let levels: Vec<&str> = chain
        .iter()
        .flatten()
        .filter(|s| s.path.first().is_some_and(|h| h == "rules"))
        .map(|s| s.value.as_str().unwrap_or_default())
        .collect();
    assert_eq!(levels, ["warning", "error"], "{chain:?}");
}

#[test]
fn a_diamond_of_parents_is_not_a_cycle() {
    let plugins = plugins_with(&[("a", "b, c"), ("b", "d"), ("c", "d"), ("d", "")]).unwrap();

    assert_eq!(plugins.genres().count(), 4);
}

/// A genre setting keeps the line and column of its key. A bare category or rule key names the
/// one of the plugin that supplies the genre. The short form `prose: error` has no `weight` key,
/// so its location is that of the deepest key the file has, `prose`.
#[rstest]
#[case::category_dial(
    "categories:\n  prose:\n    weight: 2\n",
    &[(&["categories", "acme:prose", "weight"][..], (6, 5))]
)]
#[case::category_short_form(
    "categories:\n  prose: error\n",
    &[(&["categories", "acme:prose", "severity"][..], (5, 3))]
)]
#[case::rule_level("rules:\n  acme:r: off\n", &[(&["rules", "acme:r"][..], (5, 3))])]
#[case::category_then_rule(
    "categories:\n  prose:\n    weight: 2\nrules:\n  acme:r: off\n",
    &[
        (&["categories", "acme:prose", "weight"][..], (6, 5)),
        (&["rules", "acme:r"][..], (8, 3)),
    ]
)]
fn a_genre_setting_keeps_the_line_and_column_of_its_key(
    #[case] body: &str,
    #[case] expected: &[(&[&str], (usize, usize))],
) {
    let text = format!("schema_version: 3\nid: g\nprofile: strict\n{body}");
    let dir = plugin(
        "acme",
        "genres = [\"g.yaml\"]",
        &[("g.yaml", text.as_str())],
    );
    let plugins = Plugins::new(vec![load(&dir, Source::Data).unwrap()], &[]).unwrap();

    let chain = plugins.genre_chain("g");

    // A plugin genre's profile is a global setting, so the chain leaves it out.
    assert!(
        chain
            .iter()
            .flatten()
            .all(|s| s.path.first().is_none_or(|h| h != "profile")),
        "{chain:?}"
    );
    for &(path, (line, column)) in expected {
        let s = chain
            .iter()
            .flatten()
            .find(|s| s.path == path)
            .unwrap_or_else(|| panic!("no setting {path:?} in {chain:?}"));
        assert_eq!(
            (
                s.source.line.map(NonZeroUsize::get),
                s.source.column.map(NonZeroUsize::get)
            ),
            (Some(line), Some(column)),
            "{path:?}"
        );
    }
}
