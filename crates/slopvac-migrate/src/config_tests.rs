//! The repository bounds of an `extends` file compare its canonical path.

use std::fs;

use super::*;

/// A resolved path that reaches the repository through a spelling the bounds do not share,
/// here `x/..`, is canonicalized before the prefix check, so a file inside the repository is
/// read and not reported as outside it.
#[test]
fn the_repository_prefix_check_compares_the_canonical_path() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    fs::create_dir_all(top.join("repo/proj/shared")).unwrap();
    fs::create_dir_all(top.join("x")).unwrap();
    fs::write(top.join("repo/proj/shared/base.toml"), "").unwrap();
    let bounds = Bounds::of(fs::canonicalize(top.join("repo/proj")).unwrap());

    let spelled = top
        .join("x")
        .join("..")
        .join("repo")
        .join("proj")
        .join("shared")
        .join("base.toml");
    let checked = bounds.check_resolved(&spelled, &spelled).unwrap();
    assert_eq!(
        checked,
        fs::canonicalize(top.join("repo/proj/shared/base.toml")).unwrap()
    );
}

/// A panic in the TOML parser is a parse error with the fixed text and no line, not a panic
/// out of `migrate_config`.
#[test]
fn a_parser_panic_in_migrate_config_is_a_parse_error() {
    crate::nesting::inject::next_check_panics();
    let err = migrate_config(
        "[profile]\nname = \"x\"\n",
        "slopvac.toml",
        &RenameTable::bundled(),
        Options::default(),
    )
    .unwrap_err();
    assert!(
        matches!(&err, Error::Parse { file, message }
            if file == "slopvac.toml"
                && message == crate::messages::MigratePhrase::ParserFailed.as_static()),
        "{err:?}"
    );
}
