//! The characterization gate of the per-file config work, slice 1 (bead slopvac-kjzt.2).
//!
//! Slice 1 splits the lint pipeline's functions and must change no observable byte. Each case
//! builds a tree, runs the installed binary on it, and compares standard output, standard
//! error and the exit code, and for `--fix` the bytes of the fixed files, with a golden under
//! `tests/fixtures/characterize/`. The goldens came from `main`'s binary, in the commit that
//! added this file, and slice 1 changes none of them. `SLOPVAC_BLESS=1` rewrites them.
//!
//! The deterministic cases run at `RAYON_NUM_THREADS=1` and `8`, and both runs must equal the
//! golden. The plugin case whose scorer fails on its second call runs at one thread only.
//! What each case pins, and the mutation of `main` that turns it red, is in the PR of slice 1.
#![allow(
    clippy::expect_used,
    clippy::format_push_string,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod hooks_s2_support;

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use hooks_s2_support::{World, config, scorer};
use rstest::rstest;
use serde_json::json;

/// The thread counts of a deterministic case.
const THREADS: [u8; 2] = [1, 8];

/// The directory of the goldens.
fn goldens() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/characterize")
}

/// One run of the binary: where, with what, and what it gave.
struct Invocation<'a> {
    cwd: &'a Path,
    home: &'a Path,
    args: &'a [&'a str],
    stdin: Option<&'a [u8]>,
    /// `PATH`, or the runner's when `None`.
    path: Option<OsString>,
}

impl Invocation<'_> {
    /// Run at `threads` with a cleared environment, and render what the run gave. `root`, the
    /// directory of the tree, is shown as `[ROOT]`, and the crate version as `[VERSION]`.
    fn render(&self, threads: u8, root: &Path) -> String {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.current_dir(self.cwd)
            .args(self.args)
            .env_clear()
            .env(
                "PATH",
                self.path
                    .clone()
                    .or_else(|| std::env::var_os("PATH"))
                    .unwrap_or_default(),
            )
            .env("HOME", self.home)
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("RAYON_NUM_THREADS", threads.to_string())
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("spawn slopvac");
        if let Some(bytes) = self.stdin {
            // A run refused before it reads standard input can exit first, which closes it.
            let written = child.stdin.take().unwrap().write_all(bytes);
            if let Err(err) = written {
                assert_eq!(
                    err.kind(),
                    std::io::ErrorKind::BrokenPipe,
                    "write stdin: {err}"
                );
            }
        }
        let out = child.wait_with_output().expect("wait for slopvac");
        let text = format!(
            "args: {}\nexit: {:?}\n--- stdout\n{}--- stderr\n{}",
            self.args.join(" "),
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        redact(&text, root)
    }
}

/// `text` with every spelling of `root` shown as `[ROOT]` and the crate version as
/// `[VERSION]`, so a golden holds neither a temporary path nor the release.
fn redact(text: &str, root: &Path) -> String {
    let mut out = text.to_owned();
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    for spelling in [canonical, root.to_path_buf()] {
        out = out.replace(&*spelling.to_string_lossy(), "[ROOT]");
    }
    out.replace(env!("CARGO_PKG_VERSION"), "[VERSION]")
}

/// Compare `actual` with the golden `name`, or write it with `SLOPVAC_BLESS=1`.
fn golden(name: &str, actual: &str) {
    let path = goldens().join(format!("{name}.txt"));
    if std::env::var_os("SLOPVAC_BLESS").is_some_and(|v| v == "1") {
        fs::create_dir_all(goldens()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected =
        fs::read_to_string(&path).unwrap_or_else(|err| panic!("golden {}: {err}", path.display()));
    assert!(
        expected == actual,
        "{name} differs from its golden {}\n--- golden\n{expected}\n--- actual\n{actual}",
        path.display()
    );
}

/// A temporary tree with a private home beside it.
struct Tree {
    dir: tempfile::TempDir,
}

impl Tree {
    fn new() -> Self {
        let tree = Self {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        fs::create_dir_all(tree.home()).unwrap();
        fs::create_dir_all(tree.work()).unwrap();
        tree
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    /// The working directory of the runs.
    fn work(&self) -> PathBuf {
        self.root().join("work")
    }

    fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let path = self.work().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Write `rel` and take every permission away, so that opening it fails.
    fn write_unreadable(&self, rel: &str, bytes: &[u8]) {
        self.write(rel, bytes);
        let path = self.work().join(rel);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            fs::read(&path).is_err(),
            "{rel} stays readable without permissions: run the gate as a user other than root"
        );
    }

    /// Run `args` in the working directory and render the run at `threads`.
    fn run(&self, args: &[&str], threads: u8) -> String {
        Invocation {
            cwd: &self.work(),
            home: &self.home(),
            args,
            stdin: None,
            path: None,
        }
        .render(threads, self.root())
    }
}

/// The front matter of a `slopvac:` block with `body` under it.
fn front_matter(body: &str) -> String {
    format!("---\nslopvac:\n  v: 3\n{body}---\n\nSome text here.\n")
}

/// A Word document whose one paragraph says `text`.
fn docx(text: &str) -> Vec<u8> {
    let types = "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>";
    let rels = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>";
    let document = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in [
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", document.as_bytes()),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(body).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// C1: notices of every phase, interleaved. The root config is valid; `zz/` and `aa/` have
/// configs with distinct unknown-rule warnings and are named in reverse lexical order; the
/// other operands are an unsupported file, a file whose genre no registry holds, two files
/// and a container that cannot be opened, a missing directory, a directory and a link to a
/// file in it, and a directory whose excluded file cannot be opened.
fn interleaved() -> Tree {
    let tree = Tree::new();
    tree.write(
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"walk/skip/**\"]\n",
    );
    tree.write("u.md", front_matter("  genre: nosuchgenre\n"));
    tree.write("n.xyz", "x");
    tree.write("ok.md", "Hello there, this is fine.\n");
    tree.write("dir/a.md", "Alpha text here.\n");
    tree.write("dir/b.md", "Beta text here.\n");
    std::os::unix::fs::symlink("dir/a.md", tree.work().join("alias.md")).unwrap();
    tree.write("good.docx", docx("Hello from the container."));
    tree.write_unreadable("locked.md", b"Locked text.\n");
    tree.write_unreadable("locked.docx", &docx("Locked container."));
    tree.write("walk/w.md", "Walked text.\n");
    tree.write_unreadable("walk/skip/hidden.md", b"Hidden text.\n");
    for side in ["zz", "aa"] {
        tree.write(
            &format!("{side}/slopvac.toml"),
            format!("schema_version = 3\n[rules]\nno-such-rule-{side} = \"off\"\n"),
        );
        tree.write(&format!("{side}/{side}.md"), "Side text here.\n");
    }
    tree
}

/// The operands of C1, in the order of the run.
const INTERLEAVED: [&str; 13] = [
    "zz/",
    "n.xyz",
    "u.md",
    "locked.docx",
    "ok.md",
    "missing/",
    "good.docx",
    "dir/",
    "alias.md",
    "locked.md",
    "walk/",
    "missing.md",
    "aa/",
];

#[rstest]
fn interleaved_notices_keep_their_phase_order(
    #[values(
        "text",
        "pretty",
        "full",
        "json",
        "github",
        "sarif",
        "rdjsonl",
        "codeclimate",
        "junit",
        "checkstyle",
        "markdown",
        "html"
    )]
    format: &str,
) {
    let tree = interleaved();
    let args = [&["lint", "--format", format][..], &INTERLEAVED].concat();
    for threads in THREADS {
        golden(&format!("interleaved.{format}"), &tree.run(&args, threads));
    }
}

/// C1 with the unsupported operand after the refused one.
#[rstest]
fn interleaved_notices_keep_their_order_when_the_operands_swap(
    #[values("text", "json")] format: &str,
) {
    let tree = interleaved();
    let args = ["lint", "--format", format, "u.md", "n.xyz", "ok.md"];
    for threads in THREADS {
        golden(&format!("swapped.{format}"), &tree.run(&args, threads));
    }
}

/// C2: config failures and front matter errors. The root config makes `g2/` a second
/// settings group; front matter errors are in g1, g2, g1 input order. `s1/` has a config that
/// does not parse and a file under it; `empty/` has such a config and no file.
fn config_errors() -> Tree {
    let tree = Tree::new();
    tree.write(
        "slopvac.toml",
        "schema_version = 3\nlocale = \"en-GB\"\n\n[[overrides]]\nfiles = [\"g2/**\"]\nlocale = \"en-US\"\n",
    );
    for rel in ["g1a.md", "g2/b.md", "g1c.md"] {
        tree.write(rel, front_matter("  bogus: 1\n"));
    }
    for dir in ["s1", "empty"] {
        tree.write(
            &format!("{dir}/slopvac.toml"),
            "schema_version = 3\n[rules\n",
        );
    }
    tree.write("s1/x.md", "Text under a broken config.\n");
    tree
}

#[rstest]
fn config_failures_and_block_errors_keep_their_order(
    #[values(
        "text",
        "pretty",
        "full",
        "json",
        "github",
        "sarif",
        "rdjsonl",
        "codeclimate",
        "junit",
        "checkstyle",
        "markdown",
        "html"
    )]
    format: &str,
) {
    let tree = config_errors();
    let args = [
        "lint", "--format", format, "g1a.md", "s1/", "g2/b.md", "empty/", "g1c.md",
    ];
    for threads in THREADS {
        golden(
            &format!("config_errors.{format}"),
            &tree.run(&args, threads),
        );
    }
}

/// C3: a fixable sentence in three files over two settings groups.
fn fixable() -> Tree {
    let tree = Tree::new();
    tree.write(
        "slopvac.toml",
        "schema_version = 3\nlocale = \"en-GB\"\n\n[[overrides]]\nfiles = [\"g2/**\"]\nlocale = \"en-US\"\n",
    );
    for rel in ["a.md", "g2/b.md", "c.md"] {
        tree.write(
            rel,
            "We will utilize the colour tool in order to leverage it.\n",
        );
    }
    tree
}

#[test]
fn a_dry_run_shows_each_diff_in_settings_group_order() {
    let args = ["lint", "--fix", "--dry-run", "a.md", "g2/b.md", "c.md"];
    for threads in THREADS {
        let tree = fixable();
        golden("fix_dry_run.text", &tree.run(&args, threads));
    }
}

#[test]
fn a_fix_writes_the_same_bytes() {
    let args = ["lint", "--fix", "a.md", "g2/b.md", "c.md"];
    for threads in THREADS {
        let tree = fixable();
        let mut shown = tree.run(&args, threads);
        for rel in ["a.md", "g2/b.md", "c.md"] {
            let bytes = fs::read(tree.work().join(rel)).unwrap();
            shown.push_str(&format!(
                "--- file {rel}\n{}",
                String::from_utf8_lossy(&bytes)
            ));
        }
        golden("fix_write.text", &shown);
    }
}

/// C4: standard input with a language the mode refuses, without the language that
/// code-comments mode needs, and with a valid language.
#[rstest]
#[case::refused_language("refused_language", &["--language", "python"])]
#[case::no_language("no_language", &["--mode", "code-comments"])]
#[case::markdown("markdown", &["--language", "markdown"])]
fn standard_input_keeps_its_report(
    #[case] name: &str,
    #[case] extra: &[&str],
    #[values("text", "json")] format: &str,
) {
    let tree = Tree::new();
    let args = [&["lint", "--format", format, "--stdin"][..], extra].concat();
    for threads in THREADS {
        let shown = Invocation {
            cwd: &tree.work(),
            home: &tree.home(),
            args: &args,
            stdin: Some(b"Hello there, from standard input.\n"),
            path: None,
        }
        .render(threads, tree.root());
        golden(&format!("stdin_{name}.{format}"), &shown);
    }
}

/// C5: `--explain-config` over the operands of C1.
#[rstest]
fn explain_config_keeps_its_records(#[values("text", "json")] format: &str) {
    let tree = interleaved();
    let args = [
        &["lint", "--explain-config", "--format", format][..],
        &INTERLEAVED,
    ]
    .concat();
    for threads in THREADS {
        golden(&format!("explain.{format}"), &tree.run(&args, threads));
    }
}

/// C7: an RST file in a repository beside the working directory, whose `bin/python3` is the
/// only interpreter on `PATH`. The run never starts it.
#[rstest]
fn an_interpreter_in_the_repository_of_an_input_is_never_started(
    #[values("text", "json")] format: &str,
) {
    let tree = Tree::new();
    let repo = tree.root().join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("bin")).unwrap();
    fs::create_dir_all(repo.join("docs")).unwrap();
    let marker = tree.root().join("marker");
    let stub = repo.join("bin/python3");
    fs::write(
        &stub,
        format!("#!/bin/sh\necho ran > '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        repo.join("docs/doc.rst"),
        "Title\n=====\n\nSome text here.\n",
    )
    .unwrap();
    let args = ["lint", "--format", format, "../repo/docs/doc.rst"];
    for threads in THREADS {
        let shown = Invocation {
            cwd: &tree.work(),
            home: &tree.home(),
            args: &args,
            stdin: None,
            path: Some(repo.join("bin").into_os_string()),
        }
        .render(threads, tree.root());
        assert!(!marker.exists(), "the run started the repository's python3");
        golden(&format!("rst.{format}"), &shown);
    }
}

/// A world whose scorer `s` scores each document by a word in it, with documents in two
/// settings groups.
fn scored() -> World {
    let tail = "[[hooks.scorers]]\nhook = \"acme:s\"\n\n[[overrides]]\nfiles = [\"g2/**\"]\nlocale = \"en-US\"\n";
    let world = World::new(&[scorer("s")], &config("locale = \"en-GB\"", tail));
    world.trust();
    for (rel, word) in [
        ("a.md", "alpha"),
        ("g2/b.md", "beta"),
        ("c.md", "gamma"),
        ("g2/d.md", "delta"),
    ] {
        world.write(rel, format!("Plain words about {word}.\n"));
    }
    world.script(&json!({"hooks": {"s": {"results": [
        {"when": "alpha", "result": {"score": 1}},
        {"when": "beta", "result": {"score": 2}},
        {"when": "gamma", "result": {"score": 3}},
        {"when": "delta", "result": {"score": 4}},
    ]}}}));
    world
}

/// Render a run of `args` in the project of `world` at `threads`.
fn world_run(world: &World, args: &[&str], threads: u8) -> String {
    let project = world.project();
    let root = project.parent().unwrap();
    Invocation {
        cwd: &project,
        home: &root.join("home"),
        args,
        stdin: None,
        path: None,
    }
    .render(threads, root)
}

/// A deterministic scorer, at both thread counts.
#[rstest]
fn a_plugin_scorer_keeps_its_scores(#[values("text", "json")] format: &str) {
    let world = scored();
    let args = [
        "lint", "--format", format, "a.md", "g2/b.md", "c.md", "g2/d.md",
    ];
    for threads in THREADS {
        golden(
            &format!("scorer.{format}"),
            &world_run(&world, &args, threads),
        );
    }
}

/// C6: the scorer's process exits on its second request, at one thread.
#[rstest]
fn a_scorer_that_fails_on_its_second_call_keeps_its_notices(
    #[values("text", "json")] format: &str,
) {
    let world = scored();
    world.script(&json!({
        "die_on_call": {"method": "scorer/score", "n": 2},
        "hooks": {"s": {"default": {"score": 1}}},
    }));
    let args = [
        "lint", "--format", format, "a.md", "g2/b.md", "c.md", "g2/d.md",
    ];
    golden(
        &format!("scorer_fails.{format}"),
        &world_run(&world, &args, 1),
    );
}
