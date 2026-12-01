//! `slopvac lint` reads plain text and HTML: a `.txt` file and `--language text` as Markdown,
//! as 2.x does, and a `.html` file and `--language html` as a standalone HTML page whose
//! visible text is the prose.
use std::path::Path;
use std::time::Duration;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The finding every case below expects: "leverage" is an error-level slop word.
const SLOP: &str = "error core:prose-inflation.slop-lexicon";

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Run `cmd`, expect `code`, and return (stdout, stderr).
fn run(cmd: Command, code: i32) -> (String, String) {
    let assert = cmd.assert().code(code);
    let out = assert.get_output();
    // The checks below read text, so invalid bytes must fail here and not turn into U+FFFD.
    assert!(
        std::str::from_utf8(&out.stdout).is_ok(),
        "stdout is not UTF-8: {:?}",
        out.stdout
    );
    assert!(
        std::str::from_utf8(&out.stderr).is_ok(),
        "stderr is not UTF-8: {:?}",
        out.stderr
    );
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[rstest]
// Read as Markdown: the heading is line 1, and `We ` puts the word at column 4 of line 3.
#[case::text("notes.txt", "# Notes\n\nWe leverage the data.\n", "3:4")]
// `<p>We ` is 6 bytes, so the word starts at column 7 of line 2.
#[case::html(
    "page.html",
    "<html><body>\n<p>We leverage the data.</p>\n</body></html>\n",
    "2:7"
)]
fn a_file_is_linted_with_its_finding_in_place(
    #[case] name: &str,
    #[case] text: &str,
    #[case] place: &str,
) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join(name), text).expect("write");
    // The error fails the gate of the default profile, which allows none.
    let (out, err) = run(slopvac(dir.path()).args(["lint", name]), 1);
    assert!(out.contains(&format!("{place} {SLOP}")), "{out}");
    assert!(!err.contains("input-unsupported"), "{err}");
}

#[rstest]
// Read as HTML, the word inside the code span or the fence would be prose and a slop error.
#[case::inline_code_in_a_file(&["notes.txt"], "We use `leverage` here.\n")]
#[case::fence_in_a_file(&["notes.txt"], "```\nWe leverage it.\n```\n")]
#[case::inline_code_on_stdin(&["--stdin", "--language", "text"], "We use `leverage` here.\n")]
#[case::fence_on_stdin(&["--stdin", "--language", "text"], "```\nWe leverage it.\n```\n")]
fn plain_text_code_is_not_prose_as_in_markdown(#[case] target: &[&str], #[case] text: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("notes.txt"), text).expect("write");
    let mut cmd = slopvac(dir.path()).arg("lint").args(target);
    if target.contains(&"--stdin") {
        cmd = cmd.stdin(text);
    }
    let (out, _) = run(cmd, 0);
    assert!(!out.contains("slop-lexicon"), "{out}");
}

/// A project whose `[[genres]]` block gives every file under `notes/` the genre `internal`.
const ASSIGNED: &str =
    "schema_version = 3\n\n[[genres]]\nfiles = [\"notes/**\"]\ngenre = \"internal\"\n";

#[rstest]
// Read as front matter, the first block would set the genre to `reference`, and the second,
// which lacks `v`, would make the run incomplete.
#[case::valid_block("---\nslopvac:\n  v: 3\n  genre: reference\n---\n")]
#[case::invalid_block("---\nslopvac:\n  genre: reference\n---\n")]
fn a_front_matter_block_in_an_html_file_is_prose(#[case] block: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("slopvac.toml"), ASSIGNED).expect("write config");
    std::fs::create_dir(dir.path().join("notes")).expect("mkdir");
    std::fs::write(
        dir.path().join("notes/n.html"),
        format!("{block}<p>We leverage the data.</p>\n"),
    )
    .expect("write");
    let (out, err) = run(
        slopvac(dir.path()).args(["lint", "--format", "json", "notes/n.html"]),
        1,
    );
    let report: Value = serde_json::from_str(&out).expect("a JSON report");
    let doc = &report["documents"][0];
    assert_eq!(doc["genre"]["id"], "internal", "{doc}");
    assert!(!err.contains("config-"), "{err}");
    assert!(
        doc["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|f| f["rule_id"] == "core:prose-inflation.slop-lexicon"),
        "{doc}"
    );
}

/// `--explain-config` reads an HTML file as lint does: no front matter block, so the first
/// block sets no genre and the second does not make the explanation incomplete. A file with
/// no genre signal gets the default genre.
#[rstest]
#[case::valid_block("---\nslopvac:\n  v: 3\n  genre: reference\n---\n")]
#[case::invalid_block("---\nslopvac:\n  genre: reference\n---\n")]
fn explain_config_reads_no_front_matter_block_in_an_html_file(
    #[case] block: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("page.html"),
        format!("{block}<p>We leverage the data.</p>\n"),
    )?;
    let cmd =
        slopvac(dir.path()).args(["lint", "--explain-config", "--format", "json", "page.html"]);
    let (out, err) = run(cmd, 0);
    let doc: Value = serde_json::from_str(&out)?;
    assert_eq!(
        doc["inputs"][0]["genre"],
        serde_json::json!({"id": "consumer", "source": "default"}),
        "{doc}"
    );
    assert_eq!(err, "");
    Ok(())
}

/// A page whose `leverage` gets a fix in Markdown: `use`, from the core word list. `<p>We `
/// is 6 bytes, so the word starts at column 7 of line 2.
const FIXABLE: &str = "<html><body>\n<p>We leverage the data.</p>\n</body></html>\n";

#[test]
fn a_fix_run_fixes_an_html_file_in_its_text() {
    let dir = tempfile::tempdir().expect("temp dir");
    let page = dir.path().join("page.html");
    std::fs::write(&page, FIXABLE).expect("write");
    // The error finding on "leverage" is gone with the word, so the gate now passes.
    let (out, err) = run(slopvac(dir.path()).args(["lint", "--fix", "page.html"]), 0);
    assert!(!out.contains(SLOP), "{out}");
    assert!(!err.contains("input-unsupported"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&page).expect("read"),
        FIXABLE.replace("leverage", "use")
    );
}

/// An edit of a report: start and end byte offsets, and the new text.
type ReportEdit = (u64, u64, String);

/// The edits of the JSON report, as `(start, end, text)` byte offsets.
fn json_edits(json: &str) -> Result<Vec<ReportEdit>, Box<dyn std::error::Error>> {
    let report: Value = serde_json::from_str(json)?;
    let mut edits = Vec::new();
    for finding in report["documents"][0]["findings"]
        .as_array()
        .ok_or("the report has no findings list")?
    {
        for edit in finding["fix"]["edits"].as_array().into_iter().flatten() {
            edits.push((
                edit["span"]["start"].as_u64().ok_or("no start")?,
                edit["span"]["end"].as_u64().ok_or("no end")?,
                edit["text"].as_str().ok_or("no text")?.to_owned(),
            ));
        }
    }
    Ok(edits)
}

/// The JSON report offers the edit that `--fix` applies: "leverage" is bytes 19 to 27.
#[test]
fn json_offers_the_edit_that_the_fix_run_applies() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("page.html"), FIXABLE)?;
    let cmd = slopvac(dir.path()).args(["lint", "--format", "json", "page.html"]);
    let (out, _) = run(cmd, 1);
    assert_eq!(json_edits(&out)?, [(19, 27, "use".to_owned())], "{out}");
    Ok(())
}

/// A hard link stops a fix run of an HTML file as it does for any other file, because the
/// run now writes HTML.
#[test]
fn a_fix_run_refuses_a_hard_linked_html_file() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let page = dir.path().join("page.html");
    std::fs::write(&page, FIXABLE)?;
    std::fs::hard_link(&page, dir.path().join("alias.html"))?;
    let cmd = slopvac(dir.path()).args(["lint", "--fix", "page.html"]);
    let output = cmd.output()?;
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("fix-hardlinked"), "{err}");
    assert_eq!(std::fs::read(&page)?, FIXABLE.as_bytes());
    Ok(())
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: behavior:stdin-language, opt:lint:--language
        #[rstest]
        #[case::text("text", "We leverage the data.\n", "1:4")]
        #[case::html("html", "<p>We leverage the data.</p>\n", "1:7")]
        fn stdin_is_linted_with_its_finding_in_place(
            #[case] language: &str,
            #[case] text: &str,
            #[case] place: &str,
        ) {
            let dir = tempfile::tempdir().expect("temp dir");
            let cmd = slopvac(dir.path())
                .args(["lint", "--stdin", "--language", language])
                .stdin(text);
            let (out, err) = run(cmd, 1);
            assert!(out.contains(&format!("{place} {SLOP}")), "{out}");
            assert!(!err.contains("input-unsupported"), "{err}");
        }
    }
}
