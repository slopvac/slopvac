//! The lock of a nested config's `plugins` list: the root's lock only when the list comes
//! through the root config, unchanged (`docs/contract/config.md`, section 1.3.5).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::fs;
use std::path::Path;

use common::NoPresets;
use rstest::rstest;
use slopvac_config::load;

const ACME: &str = "\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n";

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The plugins root of `pkg/slopvac.toml`, which extends `extends`, under a root config
/// `root` that may extend `base.toml`, which lists acme. `true` when it is the repository root.
fn inherits(root: &str, extends: &str, nested_own: &str) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(top.join(".git")).unwrap();
    write(&top, "slopvac.toml", root);
    write(&top, "base.toml", &format!("schema_version = 3\n{ACME}"));
    write(
        &top,
        "fragment.toml",
        &format!("schema_version = 3\n{ACME}"),
    );
    write(
        &top,
        "pkg/slopvac.toml",
        &format!("schema_version = 3\nextends = {extends}\n{nested_own}"),
    );
    let config = load(&top.join("pkg/slopvac.toml"), &NoPresets).unwrap();
    let plugins_root = config.plugins_root();
    assert!(
        plugins_root == top || plugins_root == top.join("pkg"),
        "{}",
        plugins_root.display()
    );
    plugins_root == top
}

#[rstest]
#[case::extends_the_root_config(&format!("schema_version = 3\n{ACME}"), r#"["../slopvac.toml"]"#, "", true)]
#[case::the_root_list_comes_from_its_own_base(
    "schema_version = 3\nextends = [\"base.toml\"]\n",
    r#"["../slopvac.toml"]"#,
    "",
    true
)]
#[case::a_fragment_beside_the_root("schema_version = 3\n", r#"["../fragment.toml"]"#, "", false)]
#[case::an_identical_fragment_after_the_root(
    &format!("schema_version = 3\n{ACME}"),
    r#"["../slopvac.toml", "../fragment.toml"]"#,
    "",
    false
)]
#[case::a_fragment_with_the_root_list_removed(
    "schema_version = 3\n",
    r#"["../slopvac.toml", "../fragment.toml"]"#,
    "",
    false
)]
#[case::the_nested_config_lists_its_own(
    &format!("schema_version = 3\n{ACME}"),
    r#"["../slopvac.toml"]"#,
    ACME,
    false
)]
fn the_root_lock_applies_only_through_the_root_config(
    #[case] root: &str,
    #[case] extends: &str,
    #[case] nested_own: &str,
    #[case] expected: bool,
) {
    assert_eq!(inherits(root, extends, nested_own), expected);
}

/// A root `slopvac.toml` that is a symlink to `root-config.toml` in the same directory is the
/// project config by the name the nested config extends, so its lock applies. Extending
/// `root-config.toml` by its own name extends a fragment beside the root, whose list keeps the
/// nested lock.
#[cfg(unix)]
#[rstest]
#[case::through_the_project_config_link("../slopvac.toml", true)]
#[case::through_the_link_target("../root-config.toml", false)]
fn a_symlinked_root_config_is_the_project_config_by_its_entry(
    #[case] extends: &str,
    #[case] expected: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(top.join(".git")).unwrap();
    write(
        &top,
        "root-config.toml",
        &format!("schema_version = 3\n{ACME}"),
    );
    std::os::unix::fs::symlink("root-config.toml", top.join("slopvac.toml")).unwrap();
    write(
        &top,
        "pkg/slopvac.toml",
        &format!("schema_version = 3\nextends = [\"{extends}\"]\n"),
    );
    let config = load(&top.join("pkg/slopvac.toml"), &NoPresets).unwrap();
    let expected = if expected { top } else { top.join("pkg") };
    assert_eq!(config.plugins_root(), expected);
}
