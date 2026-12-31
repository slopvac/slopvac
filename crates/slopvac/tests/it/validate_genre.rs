//! `slopvac validate` refuses a front-matter or directive genre that no layer registers, as
//! `lint` does (docs/contract/config.md, section 3; bead slopvac-8l4.23.36). The message names
//! the place and never the genre. The refusal is a problem in the document, so the exit code
//! is 1; a catalogue that cannot load makes the check incomplete, so it is 2.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

const SECRET: &str = "zz-secret-genre";
const EMPTY_CONFIG: &str = "schema_version = 3\n";

/// A project directory in a fresh temporary directory, with its own per-user directories.
struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn new(config: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = Self { dir };
        project.write("slopvac.toml", config);
        project
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        fs::write(path, text).expect("write");
    }

    /// A symbolic link `name` to `target`, in the project.
    #[cfg(unix)]
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn link(&self, target: &str, name: &str) {
        std::os::unix::fs::symlink(target, self.root().join(name)).expect("symlink");
    }

    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "SLOPVAC_TRUST", "CI"] {
            cmd = cmd.env_remove(var);
        }
        cmd.env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .current_dir(self.root())
            .timeout(Duration::from_secs(60))
    }

    /// `slopvac validate <files>`: the exit code and stdout.
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn validate(&self, files: &[&str]) -> (i32, String) {
        let out = self
            .slopvac()
            .arg("validate")
            .args(files)
            .assert()
            .get_output()
            .clone();
        (
            out.status.code().expect("exit code"),
            String::from_utf8(out.stdout).expect("utf-8"),
        )
    }

    /// `slopvac lint <file>`: the exit code.
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn lint(&self, file: &str) -> i32 {
        let out = self
            .slopvac()
            .arg("lint")
            .arg(file)
            .assert()
            .get_output()
            .clone();
        out.status.code().expect("exit code")
    }

    /// A data plugin `acme` with the genre `g`, in the project as a directory that `plugins
    /// sync` uses in place, listed in the config and the lock.
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn with_genre_plugin() -> Self {
        let project = Self::new(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
        );
        project.write(
            "plugins/acme/slopvac-plugin.toml",
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ngenres = [\"genres/g.yaml\"]\n",
        );
        project.write("plugins/acme/genres/g.yaml", "schema_version: 3\nid: g\n");
        let digest = slopvac_plugins::extract::tree_hash(&project.root().join("plugins/acme"))
            .expect("tree hash");
        project.write(
            ".slopvac/plugins.lock",
            &format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        );
        project
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        // A data plugin's content changes lint results, so the user trusts it, as for code.
        project
            .slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success();
        project
    }
}

/// A Markdown document whose front matter names `genre`.
fn front_matter(genre: &str) -> String {
    format!("---\nslopvac:\n  v: 3\n  genre: {genre}\n---\n# Title\n")
}

#[test]
fn an_unregistered_front_matter_genre_is_refused() {
    let project = Project::new(EMPTY_CONFIG);
    project.write("a.md", &front_matter(SECRET));

    let (code, out) = project.validate(&["a.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: a.md:4:3: `genre` names no registered genre\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
}

#[test]
fn an_unregistered_directive_genre_is_refused() {
    let project = Project::new(EMPTY_CONFIG);
    project.write(
        "c.md",
        &format!("# Title\n\n<!-- slopvac: genre={SECRET} -->\n"),
    );

    let (code, out) = project.validate(&["c.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: c.md:3:15: `genre` names no registered genre\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
}

#[test]
fn a_registered_genre_passes() {
    let project = Project::new(EMPTY_CONFIG);
    project.write("b.md", &front_matter("reference"));

    let (code, out) = project.validate(&["b.md"]);

    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

/// An explicit file is read in the format of the name it was given, as `lint` reads it, so an
/// alias `alias.md` for `target.html` has front matter that `lint` refuses.
#[cfg(unix)]
#[test]
fn an_alias_is_read_in_the_format_of_its_own_name() {
    let project = Project::new(EMPTY_CONFIG);
    project.write("target.html", &front_matter(SECRET));
    project.link("target.html", "alias.md");

    let (code, out) = project.validate(&["alias.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: alias.md:4:3: `genre` names no registered genre\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
}

/// A `[formats]` mapping routes a binary format, which the genre check has no part in.
#[test]
fn a_formats_mapping_does_not_fail_the_genre_check() {
    let project = Project::new("schema_version = 3\n\n[formats]\ndocx = \"core:diagrams\"\n");
    project.write("b.md", &front_matter("reference"));

    let (code, out) = project.validate(&["b.md"]);

    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

/// A catalogue that cannot load is one refusal of the run, however many documents name a
/// genre, and the run is incomplete.
#[test]
fn a_catalogue_that_cannot_load_is_reported_once() {
    let project = Project::new(
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    );
    project.write("a.md", &front_matter("reference"));
    project.write("b.md", &front_matter("reference"));

    let (code, out) = project.validate(&["a.md", "b.md"]);

    assert_eq!(code, 2, "{out}");
    assert_eq!(out.matches("error[").count(), 1, "{out}");
    assert!(out.ends_with("1 problem(s)\n"), "{out}");
}

#[test]
fn a_qualified_and_a_bare_plugin_genre_pass() {
    let project = Project::with_genre_plugin();
    project.write("q.md", &front_matter("acme:g"));
    project.write("b.md", &front_matter("g"));

    let (code, out) = project.validate(&["q.md", "b.md"]);

    assert_eq!(
        (code, out.as_str()),
        (0, "checked 3 file(s): 0 problem(s)\n")
    );
}

#[test]
fn an_unregistered_plugin_genre_is_refused() {
    let project = Project::with_genre_plugin();
    project.write("q.md", &front_matter("acme:zz"));

    let (code, out) = project.validate(&["q.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: q.md:4:3: `genre` names no registered genre\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
}

/// A genre error names the document as `<external>/<file>` when it sits outside the project,
/// even when the path is written with `..` under the working directory (policies.md, 1.7). The
/// document is under no config, so the run checks the document alone (config.md, section 1.3.5).
#[test]
fn an_external_document_is_named_external_in_the_genre_error() {
    let project = Project::new(EMPTY_CONFIG);
    project.write("../private-dir/a.md", &front_matter(SECRET));

    let (code, out) = project.validate(&["../private-dir/a.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: <external>/a.md:4:3: `genre` names no registered genre\n\n\
             checked 1 file(s): 1 problem(s)\n"
        )
    );
}

/// A file named `.html` is HTML to `lint`, which reads no front matter there, so `validate`
/// ignores its unknown front-matter genre too.
#[test]
fn a_bare_html_name_has_no_front_matter() {
    let project = Project::new(EMPTY_CONFIG);
    project.write(".html", &front_matter(SECRET));

    let (code, out) = project.validate(&[".html"]);
    let lint = project.lint(".html");

    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
    assert_eq!(lint, 0, "lint reads no front matter in an HTML document");
}

/// An alias `alias.md` for `target.rst` is Markdown to `lint` and to `validate` alike: both
/// refuse the unknown front-matter genre.
#[cfg(unix)]
#[test]
fn an_alias_for_rst_is_read_as_markdown_as_lint_reads_it() {
    let project = Project::new(EMPTY_CONFIG);
    project.write("target.rst", &front_matter(SECRET));
    project.link("target.rst", "alias.md");

    let (code, out) = project.validate(&["alias.md"]);
    let lint = project.lint("alias.md");

    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "error[config-invalid-value]: alias.md:4:3: `genre` names no registered genre\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
    assert_eq!(lint, 2, "lint refuses the same genre");
}

/// A synced path plugin whose directory became a symlink is one refusal of the run, from the
/// config check, and the catalogue does not repeat it.
#[cfg(unix)]
#[test]
fn a_linked_plugin_directory_is_refused_once() {
    let project = Project::with_genre_plugin();
    project.write("a.md", &front_matter("reference"));
    let plugin = project.root().join("plugins/acme");
    let outside = project.dir.path().join("outside");
    fs::rename(&plugin, &outside).expect("rename");
    project.link(outside.to_str().expect("utf-8"), "plugins/acme");

    let (code, out) = project.validate(&["a.md"]);

    assert_eq!(
        (code, out.as_str()),
        (
            2,
            "error[plugin-store-unreadable]: cannot read the cached files of plugin `acme`\n\n\
             checked 2 file(s): 1 problem(s)\n"
        )
    );
}

/// `lint` reads the config of the target's canonical parent, so an alias into a nested project
/// takes that project's settings. `validate` takes the same: the nested `[frontmatter]
/// enabled = false` makes the document's genre unread, and neither command refuses it.
#[cfg(unix)]
#[test]
fn an_alias_into_a_nested_project_takes_the_nested_config_as_lint_does() {
    let project = Project::new(EMPTY_CONFIG);
    project.write(
        "b/slopvac.toml",
        "schema_version = 3\n\n[frontmatter]\nenabled = false\n",
    );
    project.write("b/target.md", &front_matter(SECRET));
    project.link("b/target.md", "alias.md");

    let (code, out) = project.validate(&["alias.md"]);
    let lint = project.lint("alias.md");

    assert_eq!(
        lint, 0,
        "lint ignores the front matter of the nested config"
    );
    // The nested config and the document: the working directory's config governs neither.
    assert_eq!(
        (code, out.as_str()),
        (0, "checked 2 file(s): 0 problem(s)\n")
    );
}

/// The same plugin id failing from two different sources is two refusals: the nested config's
/// linked `plugins/acme` and the root config's unreadable `acme`, each loaded for a document
/// of its own config, are not one failure, though their text names only the id. The run is
/// incomplete.
#[cfg(unix)]
#[test]
fn the_same_plugin_id_failing_from_two_sources_is_refused_twice() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::with_genre_plugin();
    let genre_file = project.root().join("plugins/acme/genres/g.yaml");
    fs::set_permissions(&genre_file, fs::Permissions::from_mode(0o000)).expect("chmod");
    project.write(
        "sub/slopvac.toml",
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    );
    let outside = project.dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside");
    fs::create_dir_all(project.root().join("sub/plugins")).expect("plugins dir");
    std::os::unix::fs::symlink(&outside, project.root().join("sub/plugins/acme")).expect("symlink");
    project.write("sub/a.md", &front_matter("reference"));
    project.write("a.md", &front_matter("reference"));

    let (code, out) = project.validate(&["a.md", "sub/a.md"]);
    fs::set_permissions(&genre_file, fs::Permissions::from_mode(0o644)).expect("chmod back");

    assert_eq!(code, 2, "{out}");
    assert_eq!(
        out.matches("error[plugin-store-unreadable]").count(),
        2,
        "{out}"
    );
}

/// `validate` with no document checks the config as `lint` checks it against the catalogue:
/// a `[[genres]]` block that names no registered genre and a style that does not ship are each
/// a problem of the config (bead slopvac-8l4.23.177.124). `lint_engine.rs` pins that `lint`
/// refuses the style.
#[test]
fn validate_refuses_the_catalogue_checks_that_lint_refuses() {
    let cases = [
        (
            "schema_version = 3\n\n[[genres]]\ngenre = \"adr\"\nfiles = [\"rec/**\"]\n",
            "error[config-invalid-value]",
        ),
        (
            "schema_version = 3\nstyles = [\"nope\"]\n",
            "error[unknown-style]: project slopvac.toml:2:1: unknown style \"nope\";",
        ),
    ];
    for (config, id) in cases {
        let project = Project::new(config);
        project.write("rec/a.md", "# Title\n");

        let (code, out) = project.validate(&[]);

        assert_eq!(code, 1, "{config}: {out}");
        assert!(out.starts_with(id), "{config}: {out}");
        assert!(out.ends_with("1 problem(s)\n"), "{config}: {out}");
    }
}

/// Review r4, P2: an unknown style names the setting that won, as a path from the directory
/// `validate` runs in, so a run over several projects tells the user which file to fix: a
/// fragment that `a/slopvac.toml` extends, `b` and `c` whose files share a name, and a project
/// outside that directory, whose path stays redacted.
#[test]
fn an_unknown_style_names_the_file_of_the_styles_setting() {
    let bad = "schema_version = 3\nstyles = [\"nope\"]\n";
    let project = Project::new(EMPTY_CONFIG);
    project.write("a/base.toml", bad);
    project.write(
        "a/slopvac.toml",
        "schema_version = 3\nextends = [\"base.toml\"]\n",
    );
    project.write("b/slopvac.toml", bad);
    project.write("c/slopvac.toml", bad);
    project.write("../outside/slopvac.toml", bad);
    let documents = ["a/x.md", "b/x.md", "c/x.md", "../outside/x.md"];
    for document in documents {
        project.write(document, "# Title\n");
    }

    let (code, out) = project.validate(&documents);

    assert_eq!(code, 1, "{out}");
    let places: Vec<&str> = out
        .lines()
        .filter_map(|line| line.strip_prefix("error[unknown-style]: "))
        .filter_map(|rest| rest.split_once(": unknown style \"nope\";"))
        .map(|(place, _)| place)
        .collect();
    assert_eq!(
        places,
        [
            "extends a/base.toml:2:1",
            "project b/slopvac.toml:2:1",
            "project c/slopvac.toml:2:1",
            "project <external>/slopvac.toml:2:1",
        ],
        "{out}"
    );
}

/// A `[[genres]]` block that names a built-in genre passes.
#[test]
fn a_genres_block_with_a_registered_genre_passes() {
    let project = Project::new(
        "schema_version = 3\n\n[[genres]]\ngenre = \"reference\"\nfiles = [\"rec/**\"]\n",
    );

    let (code, out) = project.validate(&[]);

    assert_eq!(
        (code, out.as_str()),
        (0, "checked 1 file(s): 0 problem(s)\n")
    );
}
