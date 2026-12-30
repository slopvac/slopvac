//! Hook wiring S4, the fixer: protected and extracted files, standalone HTML, binary hosts and
//! source files. Written from `hook-wiring-design-r3.md` section 4 ("Protected targets") and
//! section 6.3 (the deny list) alone.
//!
//! Assumption: the `rules` of a `[[hooks.fixers]]` entry take rule ids in the qualified form
//! that every report shows (`core:<category>.<rule>`).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::hooks_s4;

use hooks_s4::{MARKETING, Plugin, STE_ON, World, acme, fixer_entry, replace_effortless};
use rstest::rstest;
use std::io::Write;

const DOC: &str = "# T\n\nIt is effortless.\n";

/// A positive control: the fixer works on an ordinary Markdown file of this world. Without it, a
/// test that expects "no fix" would pass on a build that has no plugin fixer at all.
fn control(world: &World) {
    world.write("ctl.md", DOC);
    world.fix("ctl.md", &[]);
    assert_eq!(world.text("ctl.md"), "# T\n\nIt is acmefixed.\n", "control");
}

/// > When that file is a refused or `--allow-path` target of section 6 ... plugin edits are
/// > withheld, with the notice `fix-plugin-protected`.
///
/// One row of the deny list through the trusted process. The whole table is checked in process
/// by `plugin_fixers.rs`.
#[rstest]
#[case::env_star(".env.md")]
#[case::github_workflows(".github/workflows/notes.md")]
fn heavy_plugin_edits_are_withheld_for_a_protected_path(#[case] path: &str) {
    let world = acme(&[MARKETING], "");
    world.write(path, DOC);
    world.script("acme", &replace_effortless());
    let run = world.fix(path, &[]);
    assert_eq!(world.text(path), DOC, "{}", run.stderr());
    let notices = run.notices("fix-plugin-protected");
    assert_eq!(notices.len(), 1, "{}", run.report());
    assert_eq!(notices[0]["level"], "info");
}

/// The deny table matches the path under the project root, wherever the run starts: the same
/// protected file, linted from the project root and from its own directory, is withheld, and
/// the fixer receives no request.
#[rstest]
#[case::from_the_project_root("", ".github/workflows/notes.md")]
#[case::from_the_file_directory(".github/workflows", "notes.md")]
fn heavy_a_protected_path_is_withheld_from_any_working_directory(
    #[case] cwd: &str,
    #[case] target: &str,
) {
    let world = acme(&[MARKETING], "");
    let path = ".github/workflows/notes.md";
    world.write(path, DOC);
    world.script("acme", &replace_effortless());
    let out = world
        .slopvac()
        .current_dir(world.project().join(cwd))
        .args(["lint", "--fix", "--format", "json", target])
        .output()
        .expect("run");
    let json = serde_json::from_slice(&out.stdout).ok();
    let run = hooks_s4::Run { out, json };
    assert_eq!(world.text(path), DOC, "{}", run.stderr());
    assert_eq!(world.fix_requests("acme"), Vec::<serde_json::Value>::new());
    assert_eq!(
        run.notices("fix-plugin-protected").len(),
        1,
        "{}",
        run.report()
    );
}

/// The protected set is the nearest config of the fixed file and its `extends` graph
/// (config.md, section 1.3.4). `sub/` is a project of its own that routes the same fixer and
/// extends `base.md`, a file that reads as TOML and as Markdown. `lint --fix sub/base.md`
/// withholds the plugin edit: the file is in the graph of its nearest config, though not in the
/// root config's.
#[test]
fn nightly_the_nearest_config_of_the_fixed_file_is_protected() {
    let world = acme(&[MARKETING], "");
    world.nested("sub");
    let config = world.text("sub/slopvac.toml").replacen(
        "schema_version = 3\n",
        "schema_version = 3\nextends = [\"base.md\"]\n",
        1,
    );
    world.write("sub/slopvac.toml", &config);
    let base = "schema_version = 3\n\n# It is effortless.\n";
    world.write("sub/base.md", base);
    world.script("acme", &replace_effortless());
    control(&world);

    let run = world.fix("sub/base.md", &[]);

    assert_eq!(world.text("sub/base.md"), base, "{}", run.stderr());
    assert_eq!(
        run.notices("fix-plugin-protected").len(),
        1,
        "{}",
        run.report()
    );
}

/// > Built-in fixes keep their current rules.
///
/// In a protected file the built-in substitution still applies, and the plugin edit does not.
#[test]
fn heavy_a_built_in_fix_still_applies_in_a_protected_file() {
    let world = acme(&[MARKETING], STE_ON);
    world.write(".env.md", "# T\n\nWe leverage it.\n\nIt is effortless.\n");
    world.script("acme", &replace_effortless());
    world.fix(".env.md", &[]);
    assert_eq!(
        world.text(".env.md"),
        "# T\n\nWe use it.\n\nIt is effortless.\n"
    );
}

/// > Absence case: an ordinary path is not protected.
#[test]
fn nightly_an_ordinary_path_gets_the_plugin_fix_and_no_protected_notice() {
    let world = acme(&[MARKETING], "");
    world.write("docs/notes.md", DOC);
    world.script("acme", &replace_effortless());
    let run = world.fix("docs/notes.md", &[]);
    assert_eq!(world.text("docs/notes.md"), "# T\n\nIt is acmefixed.\n");
    assert_eq!(
        run.notices("fix-plugin-protected"),
        Vec::<serde_json::Value>::new()
    );
}

/// > When that file is ... in the `extends` graph, plugin edits are withheld.
#[test]
fn nightly_a_file_in_the_extends_graph_gets_no_plugin_edit() {
    let world = acme(&[MARKETING], "");
    world.write("shared.md", "schema_version = 3\n# It is effortless.\n");
    let config = format!("extends = [\"shared.md\"]\n{}", world.text("slopvac.toml"));
    world.write_config(&config.replace(
        "extends = [\"shared.md\"]\n",
        "extends = [\"./shared.md\"]\n",
    ));
    world.script("acme", &replace_effortless());
    control(&world);
    let before = world.text("shared.md");
    let run = world.fix("shared.md", &[]);
    assert_eq!(world.text("shared.md"), before, "{}", run.stderr());
    assert_eq!(
        run.notices("fix-plugin-protected").len(),
        1,
        "{}",
        run.report()
    );
}

/// > Binary hosts, source files and extracted files get no plugin fix.
///
/// A Word document: no fixer request, and the bytes stay.
#[test]
fn nightly_a_binary_host_gets_no_plugin_fix() {
    let world = acme(&[MARKETING], "");
    let mut bytes = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(b"<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>").unwrap();
        zip.start_file("_rels/.rels", opts).unwrap();
        zip.write_all(b"<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>").unwrap();
        zip.start_file("word/document.xml", opts).unwrap();
        zip.write_all(b"<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>It is effortless.</w:t></w:r></w:p></w:body></w:document>").unwrap();
        zip.finish().unwrap();
    }
    std::fs::write(world.project().join("a.docx"), &bytes).unwrap();
    world.script("acme", &replace_effortless());
    control(&world);
    let sent = world.fix_requests("acme").len();
    world.fix("a.docx", &[]);
    assert_eq!(world.fix_requests("acme").len(), sent);
    assert_eq!(world.read("a.docx"), bytes);
}

/// > Binary hosts, source files and extracted files get no plugin fix.
///
/// A source file read in `code-comments` mode.
#[test]
fn nightly_a_source_file_gets_no_plugin_fix() {
    let world = acme(&[MARKETING], "");
    let src = "// It is effortless.\nfn main() {}\n";
    world.write("main.rs", src);
    world.script("acme", &replace_effortless());
    control(&world);
    let sent = world.fix_requests("acme").len();
    world.fix("main.rs", &["--mode", "code-comments"]);
    assert_eq!(world.fix_requests("acme").len(), sent);
    assert_eq!(world.text("main.rs"), src);
}

/// > A file read through an extractor gets no fixer request.
#[test]
fn heavy_an_extracted_file_gets_no_fixer_request() {
    let plugin = Plugin {
        id: "acme",
        hooks: vec![("fixer", "fix"), ("extractor", "adoc")],
    };
    let config = format!(
        "{}[hooks.extractors]\n\".adoc\" = \"acme:adoc\"\n",
        fixer_entry("acme:fix", &[MARKETING])
    );
    let world = World::new(&[plugin], &config);
    world.trust();
    world.write("n.adoc", "It is effortless.\n");
    world.script("acme", &replace_effortless());
    let run = world.fix("n.adoc", &[]);
    assert_eq!(world.extract_requests("acme").len(), 1, "{}", run.stderr());
    assert_eq!(world.fix_requests("acme"), Vec::<serde_json::Value>::new());
    assert_eq!(world.text("n.adoc"), "It is effortless.\n");
}

/// > A dry run, an unchanged text and a standalone HTML file still reach no write step.
///
/// A standalone HTML file keeps its bytes, and its mtime shows no write.
#[test]
fn nightly_a_standalone_html_file_is_not_written_by_a_plugin_fix() {
    let world = acme(&[MARKETING], "");
    let html = "<html><body><p>It is effortless.</p></body></html>";
    world.write("p.html", html);
    world.script("acme", &replace_effortless());
    control(&world);
    let before = world.mtime("p.html");
    world.fix("p.html", &[]);
    assert_eq!(world.text("p.html"), html);
    assert_eq!(world.mtime("p.html"), before);
}
