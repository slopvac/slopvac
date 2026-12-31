//! `slopvac migrate` does not load synced plugins, so a comparison that a listed plugin would
//! change stops as incomplete instead of reading each document with the core genres alone
//! (config.md, sections 1.3.1 and 3).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[cfg(unix)]
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

use crate::isolated_home;
use isolated_home::TestHome;

/// A 2.x config that gives the migration something to plan.
const CONFIG_2X: &str = "schema_version = 2\nprofile = \"normal\"\n";

/// The 3.0 root config: it lists data plugin `acme` and assigns `doc.md` the bare genre
/// `security`, which both the core and `acme` define.
const ROOT_CONFIG: &str = "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\n\
                           source = \"plugins/acme\"\n\n[[genres]]\nfiles = [\"doc.md\"]\n\
                           genre = \"security\"\n";

/// A document whose front matter picks another genre, `core:consumer`. The `[[genres]]` block
/// still matches it, so its bare `security` decides the run.
const DOC: &str = "---\nslopvac:\n  v: 3\n  genre: core:consumer\n---\n# Title\n\nPlain text.\n";

/// A project and the per-user directories of one test.
struct Sandbox {
    dir: tempfile::TempDir,
    home: TestHome,
}

impl Sandbox {
    /// The root config and `doc.md`, data plugin `acme` with the genre `security` locked and
    /// synced, and a 2.x config in `legacy/`.
    fn new() -> Self {
        let sandbox = Self {
            dir: tempfile::tempdir().unwrap(),
            home: TestHome::new().expect("create the private home"),
        };
        let project = sandbox.project();
        write(&project.join("slopvac.toml"), ROOT_CONFIG);
        write(&project.join("doc.md"), DOC);
        write(&project.join("legacy/slopvac.toml"), CONFIG_2X);
        write(&project.join("legacy/notes.md"), "# Notes\n\nPlain text.\n");
        let plugin = project.join("plugins/acme");
        write(
            &plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ngenres = [\"genres/g.yaml\"]\n",
        );
        write(
            &plugin.join("genres/g.yaml"),
            "schema_version: 3\nid: security\n",
        );
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        write(
            &project.join(".slopvac/plugins.lock"),
            &format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        );
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        // A data plugin's content changes lint results, so the user trusts it, as for code.
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success();
        sandbox
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn slopvac(&self) -> Command {
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        self.home.snapbox(
            cmd.current_dir(self.project())
                .env("NO_COLOR", "1")
                .env("SLOPVAC_NO_UPDATE_CHECK", "1"),
        )
    }

    fn run(&self, args: &[&str]) -> Output {
        self.slopvac().args(args).output().unwrap()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The control: `slopvac lint` refuses the document, because the block's bare `security`
/// names a genre of the core and one of `acme`.
#[test]
fn lint_refuses_the_bare_genre_that_the_core_and_the_plugin_define() {
    let sandbox = Sandbox::new();

    let out = sandbox.run(&["lint", "--format", "json", "doc.md"]);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(
        text(&out).contains("plugin-name-ambiguous"),
        "{}",
        text(&out)
    );
}

/// The migration comparison does not read `doc.md` with the core's `security` genre: it does
/// not load the plugin that the root config lists, so it stops as incomplete, exits 2 and
/// names the config. With `--write` it writes nothing.
#[test]
fn heavy_migrate_stops_as_incomplete_instead_of_using_the_core_genre() {
    let sandbox = Sandbox::new();

    for args in [&["migrate", "."][..], &["migrate", "--write", "."]] {
        let out = sandbox.run(args);

        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[migrate-lint-failed]"), "{shown}");
        assert!(
            shown.contains("slopvac.toml: the comparison does not load the synced plugins"),
            "{shown}"
        );
        assert!(!shown.contains("Findings:"), "{shown}");
    }
    assert_eq!(
        fs::read_to_string(sandbox.project().join("legacy/slopvac.toml")).unwrap(),
        CONFIG_2X
    );
}

/// The config of `legacy/`, the root of a run over it, lists no plugin, so its comparison
/// completes.
#[test]
fn migrate_of_a_directory_whose_configs_list_no_plugin_completes() {
    let sandbox = Sandbox::new();

    let out = sandbox.run(&["migrate", "legacy"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

/// The plugin list of the root config, with no `[[genres]]` block.
const PLUGINS_ONLY: &str =
    "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n";

/// A plugin-free nested config that assigns `doc.md` the bare genre `security`.
const NESTED_GENRES: &str =
    "schema_version = 3\n\n[[genres]]\nfiles = [\"doc.md\"]\ngenre = \"security\"\n";

/// The comparison reports `listed` as the config whose plugins it does not load, exits 2 for
/// a preview and for `--write`, and writes nothing.
fn assert_stops_naming(sandbox: &Sandbox, listed: &str) {
    for args in [&["migrate", "."][..], &["migrate", "--write", "."]] {
        let out = sandbox.run(args);

        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[migrate-lint-failed]"), "{shown}");
        let message = format!("{listed}: the comparison does not load the synced plugins");
        // A longer path that ends in `listed`, such as `sub/slopvac.toml`, is another file.
        assert!(
            shown.contains(&message) && !shown.contains(&format!("/{message}")),
            "{shown}"
        );
        assert!(!shown.contains("Findings:"), "{shown}");
    }
    assert_eq!(
        fs::read_to_string(sandbox.project().join("legacy/slopvac.toml")).unwrap(),
        CONFIG_2X
    );
}

/// In a data-plugin run, lint loads the plugins that a nested config lists for the files under
/// it (config.md, section 1.3.5), so a nested `[[plugins]]` list stops the comparison as the
/// root's does, and the refusal names the nested file.
#[test]
fn heavy_a_nested_plugin_list_stops_the_comparison() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(&project.join("slopvac.toml"), "schema_version = 3\n");
    write(&project.join("nested/slopvac.toml"), PLUGINS_ONLY);
    write(&project.join("nested/notes.md"), "# Notes\n\nPlain text.\n");

    assert_stops_naming(&sandbox, "nested/slopvac.toml");
}

/// The root config lists the plugin and a plugin-free nested config holds the `[[genres]]`
/// block, so no document takes the root config. In a data-plugin run the document takes its
/// own config, which lists no plugin, so lint accepts the bare genre (config.md, section
/// 1.3.5). The comparison still stops on the root config's list, which it checks for every
/// comparison.
#[test]
fn heavy_migrate_stops_on_the_root_plugin_list_when_every_document_has_a_nearer_config() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(&project.join("slopvac.toml"), PLUGINS_ONLY);
    fs::remove_file(project.join("doc.md")).unwrap();
    write(&project.join("sub/slopvac.toml"), NESTED_GENRES);
    write(&project.join("sub/doc.md"), DOC);

    let lint = sandbox.run(&["lint", "--format", "json", "sub/doc.md"]);
    assert_eq!(lint.status.code(), Some(0), "{}", text(&lint));
    let report: serde_json::Value = serde_json::from_slice(&lint.stdout).expect("a JSON report");
    let docs: Vec<&str> = report["documents"]
        .as_array()
        .expect("a document list")
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert_eq!(docs, ["sub/doc.md"], "{report}");
    assert_eq!(report["notices"], serde_json::json!([]), "{report}");

    assert_stops_naming(&sandbox, "slopvac.toml");
}

/// The root config inherits its plugin list from an `extends` file, which lint honours, so the
/// comparison stops and names the file that supplied the list.
#[test]
fn heavy_migrate_stops_on_an_inherited_plugin_list_and_names_its_file() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(
        &project.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"shared/plugins.toml\"]\n\n[[genres]]\n\
         files = [\"doc.md\"]\ngenre = \"security\"\n",
    );
    write(&project.join("shared/plugins.toml"), PLUGINS_ONLY);

    let lint = sandbox.run(&["lint", "--format", "json", "doc.md"]);
    assert_eq!(lint.status.code(), Some(2), "{}", text(&lint));
    assert!(
        text(&lint).contains("plugin-name-ambiguous"),
        "{}",
        text(&lint)
    );

    assert_stops_naming(&sandbox, "shared/plugins.toml");
}

/// The project has no root config, and a config above it lists the plugin. Lint takes that
/// config for the run, so the comparison stops and names it, as `config.md` section 5 promises
/// for a config above the project root. The file lies outside the project, so its label is
/// `<external>/slopvac.toml`, not a `slopvac.toml` of the project, which does not exist.
#[test]
fn migrate_stops_on_a_plugin_list_in_a_config_above_the_project() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    fs::remove_file(project.join("slopvac.toml")).unwrap();
    write(&sandbox.dir.path().join("slopvac.toml"), PLUGINS_ONLY);

    assert_stops_naming(&sandbox, "<external>/slopvac.toml");
}

/// The stop comes before any write (config.md, section 5): a preview and `--write` add, remove
/// and change no file, under the project or above it, each compared on its own. The same project
/// without the plugin list above it makes `--write` rewrite the 2.x config as a 3.0 one, so the
/// stopped run had a file to write.
#[cfg(unix)]
#[test]
fn migrate_that_stops_on_a_plugin_list_adds_and_changes_no_file() {
    // The stop reads the plugin list alone, so no plugin is installed here.
    let sandbox = Sandbox {
        dir: tempfile::tempdir().unwrap(),
        home: TestHome::new().expect("create the private home"),
    };
    let project = sandbox.project();
    let words = project.join("words/slopvac.toml");
    write(
        &words,
        "schema_version = 2\nprofile = \"normal\"\n\n[vocabulary]\npath = \"words.toml\"\n",
    );
    write(
        &project.join("words/words.toml"),
        "[[entries]]\nword = \"utilize\"\npos = \"verb\"\nreason = \"Use `use`.\"\n",
    );
    let above = sandbox.dir.path().join("slopvac.toml");
    write(&above, PLUGINS_ONLY);
    let before = snapshot(sandbox.dir.path());

    for args in [
        &["migrate", "--format", "json", "."][..],
        &["migrate", "--format", "json", "--write", "."],
    ] {
        let out = sandbox.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
        assert_eq!(report["error"]["code"], "migrate-lint-failed", "{report}");
        assert_eq!(snapshot(sandbox.dir.path()), before, "{args:?}");
    }

    fs::remove_file(&above).unwrap();
    let ready = snapshot(sandbox.dir.path());
    let out = sandbox.run(&["migrate", "--write", "."]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let migrated = snapshot(sandbox.dir.path());
    assert_ne!(
        migrated.get(&words),
        ready.get(&words),
        "--write left the config"
    );
    assert!(
        fs::read_to_string(&words)
            .unwrap()
            .starts_with("schema_version = 3\n"),
        "--write did not migrate the config"
    );
}

/// A root config replaces the config above it, so a plugin list above does not stop a project
/// whose own root config lists none.
#[test]
fn heavy_a_plugin_list_above_does_not_stop_a_project_with_its_own_root_config() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(&project.join("slopvac.toml"), "schema_version = 3\n");
    write(&sandbox.dir.path().join("slopvac.toml"), PLUGINS_ONLY);

    let out = sandbox.run(&["migrate", "."]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

/// The project has no root config and a nested config covers every document, so only the
/// check of the run's root config reads the config above the project. That config extends a
/// file outside the checkout, given relative to the config's own directory. Migrate refuses
/// the file before it opens it (`config.md`, section 5): the file has no read permission, so
/// an open would fail with another error.
#[cfg(unix)]
#[test]
fn migrate_refuses_an_extends_file_outside_the_checkout_of_a_config_above_the_project() {
    use std::os::unix::fs::PermissionsExt as _;

    let sandbox = Sandbox::new();
    let checkout = sandbox.dir.path();
    fs::create_dir(checkout.join(".git")).unwrap();
    let project = sandbox.project();
    fs::remove_file(project.join("slopvac.toml")).unwrap();
    fs::remove_file(project.join("doc.md")).unwrap();
    let outside = tempfile::tempdir_in(checkout.parent().unwrap()).unwrap();
    let layer = outside.path().join("layer.toml");
    write(&layer, PLUGINS_ONLY);
    fs::set_permissions(&layer, fs::Permissions::from_mode(0o000)).unwrap();
    let name = outside.path().file_name().unwrap().to_str().unwrap();
    write(
        &checkout.join("slopvac.toml"),
        &format!("schema_version = 3\nextends = [\"../{name}/layer.toml\"]\n"),
    );

    let before = snapshot(&project);
    for args in [&["migrate", "."][..], &["migrate", "--write", "."]] {
        let out = sandbox.run(args);

        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[migrate-unsafe-path]"), "{shown}");
        assert!(shown.contains("layer.toml"), "{shown}");
        assert!(!shown.contains("Findings:"), "{shown}");
    }
    assert_eq!(snapshot(&project), before);
    fs::set_permissions(&layer, fs::Permissions::from_mode(0o600)).unwrap();
}

/// Each file and symlink under `dir`: a file's bytes, or a symlink's target, so a change to
/// either shows.
#[cfg(unix)]
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            let kind = fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                out.insert(path, target.into_os_string().into_encoded_bytes());
            } else if kind.is_dir() {
                pending.push(path);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// The comparison stops as incomplete on `link`, a config that is a symlink, for a preview
/// and for `--write`, and no file under the project changes.
#[cfg(unix)]
fn assert_stops_on_symlink(sandbox: &Sandbox, link: &str) {
    let before = snapshot(&sandbox.project());
    for args in [&["migrate", "."][..], &["migrate", "--write", "."]] {
        let out = sandbox.run(args);

        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[migrate-lint-failed]"), "{shown}");
        let message = format!(
            "{link}: this path is a symlink, and migrate refuses the comparison through one"
        );
        assert!(
            shown.contains(&message) && !shown.contains(&format!("/{message}")),
            "{shown}"
        );
        assert!(!shown.contains("Findings:"), "{shown}");
    }
    assert_eq!(snapshot(&sandbox.project()), before);
}

/// The root `slopvac.toml` is a symlink to a config that lists the plugin. Lint follows the
/// link and loads the plugin. Migrate refuses it, so its comparison stops as
/// incomplete instead of reading the project with the core plugins alone, and `--write`, with
/// a 2.x config to migrate, changes nothing.
#[cfg(unix)]
#[test]
fn heavy_migrate_stops_on_a_symlinked_root_config() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    fs::remove_file(project.join("slopvac.toml")).unwrap();
    write(&project.join("root.toml"), ROOT_CONFIG);
    std::os::unix::fs::symlink("root.toml", project.join("slopvac.toml")).unwrap();

    let lint = sandbox.run(&["lint", "--format", "json", "doc.md"]);
    assert_eq!(lint.status.code(), Some(2), "{}", text(&lint));
    assert!(
        text(&lint).contains("plugin-name-ambiguous"),
        "{}",
        text(&lint)
    );

    assert_stops_on_symlink(&sandbox, "slopvac.toml");
}

/// A file that the root config extends is a symlink. Migrate refuses to compare through a symlink, so the
/// comparison stops on that file as incomplete, whatever the file lists.
#[cfg(unix)]
#[test]
fn migrate_stops_on_a_symlinked_extends_file() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(
        &project.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"shared/base.toml\"]\n",
    );
    write(&project.join("shared/real.toml"), "schema_version = 3\n");
    std::os::unix::fs::symlink("real.toml", project.join("shared/base.toml")).unwrap();

    assert_stops_on_symlink(&sandbox, "shared/base.toml");
}

/// A directory on the way to an extended file is a symlink. Lint follows it, so the comparison
/// stops as incomplete and names the directory.
#[cfg(unix)]
#[test]
fn migrate_stops_on_an_extends_path_through_a_symlinked_directory() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(
        &project.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"shared/base.toml\"]\n",
    );
    write(&project.join("real/base.toml"), "schema_version = 3\n");
    std::os::unix::fs::symlink("real", project.join("shared")).unwrap();

    assert_stops_on_symlink(&sandbox, "shared");
}

/// An extended file is a dangling symlink. The comparison names the link, not a read error.
#[cfg(unix)]
#[test]
fn migrate_stops_on_a_dangling_extends_symlink() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    write(
        &project.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"base.toml\"]\n",
    );
    std::os::unix::fs::symlink("missing.toml", project.join("base.toml")).unwrap();

    assert_stops_on_symlink(&sandbox, "base.toml");
}

/// The root config is a dangling symlink. The comparison names the link, not a read error.
#[cfg(unix)]
#[test]
fn migrate_stops_on_a_dangling_root_config_symlink() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    fs::remove_file(project.join("slopvac.toml")).unwrap();
    std::os::unix::fs::symlink("missing.toml", project.join("slopvac.toml")).unwrap();

    assert_stops_on_symlink(&sandbox, "slopvac.toml");
}

/// An absolute `extends` path reaches the project through an accepted ancestor alias and then
/// meets a link inside the project. The message names the link under the project, not
/// `<external>/shared`.
#[cfg(unix)]
#[test]
fn migrate_names_an_in_project_link_reached_through_an_ancestor_alias() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    let alias = sandbox.dir.path().join("alias");
    std::os::unix::fs::symlink(sandbox.dir.path(), &alias).unwrap();
    let base = alias.join("project/config/shared/base.toml");
    write(
        &project.join("slopvac.toml"),
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    write(
        &project.join("config/real/base.toml"),
        "schema_version = 3\n",
    );
    std::os::unix::fs::symlink("real", project.join("config/shared")).unwrap();

    let out = sandbox
        .slopvac()
        .args(["migrate"])
        .arg(alias.join("project"))
        .output()
        .unwrap();
    let shown = text(&out);
    assert_eq!(out.status.code(), Some(2), "{shown}");
    assert!(
        shown.contains(
            "config/shared: this path is a symlink, and migrate refuses the comparison through one"
        ),
        "{shown}"
    );
}

/// The project root sits under a symlinked ancestor (as `/tmp` does on macOS), and the root
/// config extends a regular file through that ancestor. A link above the project root is not
/// a link in the project, so migrate does not stop on it.
#[cfg(unix)]
#[test]
fn heavy_migrate_ignores_a_symlink_above_the_project_root() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    let alias = sandbox.dir.path().join("alias");
    std::os::unix::fs::symlink(sandbox.dir.path(), &alias).unwrap();
    let base = alias.join("project/shared/base.toml");
    write(
        &project.join("slopvac.toml"),
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    write(&project.join("shared/base.toml"), "schema_version = 3\n");
    let through = alias.join("project");

    let out = sandbox
        .slopvac()
        .args(["migrate"])
        .arg(&through)
        .output()
        .unwrap();
    let shown = text(&out);
    assert_eq!(out.status.code(), Some(0), "{shown}");
    assert!(!shown.contains("is a symlink"), "{shown}");
}

/// An alias in a sibling directory that points to an ancestor of the project does not count,
/// even though the path reaches it through a regular directory outside the project's ancestry.
#[cfg(unix)]
#[test]
fn heavy_migrate_ignores_an_ancestor_alias_in_a_sibling_directory() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    let aliases = sandbox.dir.path().join("aliases");
    std::fs::create_dir(&aliases).unwrap();
    let alias = aliases.join("top");
    std::os::unix::fs::symlink(sandbox.dir.path(), &alias).unwrap();
    let base = alias.join("project/shared/base.toml");
    write(
        &project.join("slopvac.toml"),
        &format!(
            "schema_version = 3\nextends = [{:?}]\n",
            base.to_str().unwrap()
        ),
    );
    write(&project.join("shared/base.toml"), "schema_version = 3\n");

    let out = sandbox
        .slopvac()
        .args(["migrate"])
        .arg(&project)
        .output()
        .unwrap();
    let shown = text(&out);
    assert_eq!(out.status.code(), Some(0), "{shown}");
    assert!(!shown.contains("is a symlink"), "{shown}");
}
