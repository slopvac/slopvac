//! The lint report and `--explain-config` label each config file the same way, and two
//! external files that share a name get two labels (config.md, section 1.4.1).
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

fn json(dir: &Path, extra: &[&str]) -> Value {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(extra)
        .arg("a.md")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

/// `work/slopvac.toml` extends `base.toml` of two sibling directories.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let work = guard.path().join("work");
    for dir in ["work", "x", "y"] {
        fs::create_dir(guard.path().join(dir)).unwrap();
    }
    for dir in ["x", "y"] {
        fs::write(
            guard.path().join(dir).join("base.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
    }
    fs::write(
        work.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../x/base.toml\", \"../y/base.toml\"]\n",
    )
    .unwrap();
    fs::write(work.join("a.md"), "# Title\n\nThe cat sat on the mat.\n").unwrap();
    (guard, work)
}

fn files(sources: &Value) -> Vec<&str> {
    sources
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["file"].as_str())
        .collect()
}

const WANT: [&str; 3] = [
    "<external>/base.toml",
    "<external>/2/base.toml",
    "slopvac.toml",
];

#[test]
fn the_lint_report_labels_external_parents_apart_and_without_dotdot() {
    let (_guard, work) = fixture();
    let report = json(&work, &[]);
    assert_eq!(files(&report["documents"][0]["config_sources"]), WANT);
}

#[test]
fn explain_config_uses_the_labels_of_the_lint_report() {
    let (_guard, work) = fixture();
    let explain = json(&work, &["--explain-config"]);
    assert_eq!(files(&explain["inputs"][0]["config_sources"]), WANT);
}

/// The plain-text `--explain-config` output of `a.md` in `dir`.
fn text(dir: &Path) -> String {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--explain-config", "a.md"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn the_text_explanation_labels_headers_origins_and_replaced_origins() {
    let (guard, work) = fixture();
    for dir in ["x", "y"] {
        fs::write(
            guard.path().join(dir).join("base.toml"),
            format!("schema_version = 3\nexclude = [\"{dir}\"]\n"),
        )
        .unwrap();
    }
    fs::write(
        work.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../x/base.toml\", \"../y/base.toml\"]\nexclude = [\"z\"]\n",
    )
    .unwrap();
    let out = text(&work);
    assert!(!out.contains(".."), "{out}");
    // The header lines, the winning origin and both replaced origins.
    assert!(out.contains("<external>/base.toml"), "{out}");
    assert!(out.contains("<external>/2/base.toml"), "{out}");
    let lines: Vec<&str> = out.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("exclude = "))
        .unwrap();
    assert!(lines[at].contains("project slopvac.toml:"), "{out}");
    let replaced: Vec<&&str> = lines[at + 1..]
        .iter()
        .take_while(|l| l.starts_with(' '))
        .filter(|l| l.contains("[extends"))
        .collect();
    assert_eq!(replaced.len(), 2, "{out}");
    assert!(replaced[0].contains("<external>/2/base.toml:"), "{out}");
    assert!(replaced[1].contains("<external>/base.toml:"), "{out}");
}

#[test]
fn a_base_applied_twice_keeps_one_label() {
    let guard = tempfile::tempdir().unwrap();
    let work = guard.path().join("work");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir(guard.path().join("x")).unwrap();
    fs::write(guard.path().join("x/base.toml"), "schema_version = 3\n").unwrap();
    for name in ["left", "right"] {
        fs::write(
            work.join(format!("{name}.toml")),
            "schema_version = 3\nextends = [\"../x/base.toml\"]\n",
        )
        .unwrap();
    }
    fs::write(
        work.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"left.toml\", \"right.toml\"]\n",
    )
    .unwrap();
    fs::write(work.join("a.md"), "# Title\n\nThe cat sat on the mat.\n").unwrap();
    let report = json(&work, &[]);
    let got = files(&report["documents"][0]["config_sources"]);
    assert!(!got.contains(&"<external>/2/base.toml"), "{got:?}");
    assert!(got.iter().all(|f| !f.contains('#')), "{got:?}");
    // Both applications of the base show the one label.
    assert_eq!(
        got.iter().filter(|f| **f == "<external>/base.toml").count(),
        2,
        "{got:?}"
    );
}

#[test]
fn an_in_root_link_to_an_external_config_is_external() {
    let (guard, work) = fixture();
    std::os::unix::fs::symlink(guard.path().join("x/base.toml"), work.join("link.toml")).unwrap();
    fs::write(
        work.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"link.toml\"]\n",
    )
    .unwrap();
    let report = json(&work, &[]);
    let got = files(&report["documents"][0]["config_sources"]);
    assert_eq!(got, ["<external>/link.toml", "slopvac.toml"]);
}

/// A repository whose `app/slopvac.toml` extends `vendor/private/base.toml`, which sets
/// `locale`. `nested` gives `vendor` its own `.git`; `linked` reaches the base through the link
/// `app/link.toml` rather than a `..` path.
fn repository(nested: bool, linked: bool) -> (tempfile::TempDir, std::path::PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let repo = guard.path();
    let app = repo.join("app");
    fs::create_dir(repo.join(".git")).unwrap();
    fs::create_dir(&app).unwrap();
    fs::create_dir_all(repo.join("vendor/private")).unwrap();
    if nested {
        fs::create_dir(repo.join("vendor/.git")).unwrap();
    }
    let base = repo.join("vendor/private/base.toml");
    fs::write(&base, "schema_version = 3\nlocale = \"en-GB\"\n").unwrap();
    let extends = if linked {
        std::os::unix::fs::symlink(&base, app.join("link.toml")).unwrap();
        "link.toml"
    } else {
        "../vendor/private/base.toml"
    };
    fs::write(
        app.join("slopvac.toml"),
        format!("schema_version = 3\nextends = [\"{extends}\"]\n"),
    )
    .unwrap();
    fs::write(app.join("a.md"), "# Title\n\nThe cat sat on the mat.\n").unwrap();
    (guard, app)
}

/// Assert that the lint report and `--explain-config` of `a.md` in `app` both label the base
/// `want`, and that the origin of its `locale` setting names the same label.
fn assert_base_label(app: &Path, want: &str) {
    let report = json(app, &[]);
    assert_eq!(
        files(&report["documents"][0]["config_sources"]),
        [want, "slopvac.toml"],
        "{report}"
    );
    let explain = json(app, &["--explain-config"]);
    let input = &explain["inputs"][0];
    assert_eq!(
        files(&input["config_sources"]),
        [want, "slopvac.toml"],
        "{explain}"
    );
    let locale = input["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "locale")
        .unwrap();
    assert_eq!(
        locale["source"],
        serde_json::json!({"layer": "extends", "file": want, "line": 2, "column": 1}),
        "{explain}"
    );
}

/// A base in a repository nested below the root's repository is in another repository, so it
/// is external, whether it is reached by a `..` path or by a link.
#[rstest::rstest]
#[case::by_path(false, "<external>/base.toml")]
#[case::by_link(true, "<external>/link.toml")]
fn heavy_a_base_in_a_nested_repository_is_external(#[case] linked: bool, #[case] want: &str) {
    let (_guard, app) = repository(true, linked);
    assert_base_label(&app, want);
}

/// A base elsewhere in the root's repository shows relative to the root, in both reports,
/// whether it is reached by a `..` path or by a link.
#[rstest::rstest]
#[case::by_path(false)]
#[case::by_link(true)]
fn heavy_a_base_elsewhere_in_the_same_repository_shows_relative_to_the_root(#[case] linked: bool) {
    let (_guard, app) = repository(false, linked);
    assert_base_label(&app, "../vendor/private/base.toml");
}

/// A base in a repository nested below the config root is in another repository too, so it
/// is external, whether the root config names `vendor/private/base.toml` or a link in the root
/// to it (config.md, section 1).
#[rstest::rstest]
#[case::by_path(false, "<external>/base.toml")]
#[case::by_link(true, "<external>/link.toml")]
fn heavy_a_base_in_a_nested_repository_below_the_root_is_external(
    #[case] linked: bool,
    #[case] want: &str,
) {
    let guard = tempfile::tempdir().unwrap();
    let repo = guard.path();
    fs::create_dir(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("vendor/private")).unwrap();
    fs::create_dir(repo.join("vendor/.git")).unwrap();
    let base = repo.join("vendor/private/base.toml");
    fs::write(&base, "schema_version = 3\nlocale = \"en-GB\"\n").unwrap();
    let extends = if linked {
        std::os::unix::fs::symlink(&base, repo.join("link.toml")).unwrap();
        "link.toml"
    } else {
        "vendor/private/base.toml"
    };
    fs::write(
        repo.join("slopvac.toml"),
        format!("schema_version = 3\nextends = [\"{extends}\"]\n"),
    )
    .unwrap();
    fs::write(repo.join("a.md"), "# Title\n\nThe cat sat on the mat.\n").unwrap();
    assert_base_label(repo, want);
}
