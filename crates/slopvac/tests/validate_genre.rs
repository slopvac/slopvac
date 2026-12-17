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
