//! `slopvac lint --verbose` in the human formats: the category table under each document.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

const SLOPPY: &str = "# Title\n\nWe leverage a robust, seamless solution to delve into the data. It is important to note that this is a game-changer.\n";
const CLEAN: &str = "# Title\n\nThe cat sat on the mat.\n";

/// Run `lint` with `args` over `bad.md` (findings in one category) and `ok.md` (none), and
/// return the exit code and stdout.
fn lint(args: &[&str]) -> (Option<i32>, String) {
    lint_files(args, &[("bad.md", SLOPPY), ("ok.md", CLEAN)])
}

/// Run `lint` with `args` over `files`, given as `(name, source)`, in that order.
fn lint_files(args: &[&str], files: &[(&str, &str)]) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, source) in files {
        std::fs::write(dir.path().join(name), source).expect("fixture");
    }
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir.path())
        .timeout(Duration::from_secs(60))
        .arg("lint")
        .args(args)
        .args(files.iter().map(|f| f.0))
        .assert();
    let out = out.get_output();
    (
        out.status.code(),
        String::from_utf8(out.stdout.clone()).expect("utf8 stdout"),
    )
}

/// Whether `text` is a category table row: counts, a density cell, then a score.
fn is_row(text: &str) -> bool {
    text.contains(" findings, ") && text.contains(" warnings, ") && text.contains(", score ")
}

/// The rows that a document's category table prints, as `(category, row text)` in print order.
fn rows<'a>(out: &'a str, path: &str) -> Vec<(&'a str, &'a str)> {
    out.lines()
        .filter_map(|l| {
            let rest = l
                .strip_prefix(path)?
                .strip_prefix(": ")
                .unwrap_or(l.strip_prefix(path)?.trim_start());
            let name = rest.split([':', ' ']).next()?;
            is_row(rest).then_some((name, l))
        })
        .collect()
}

/// The names in `path`'s `categories` array of the JSON report over `bad.md` and `ok.md`,
/// sorted by name: the rows that its category table must print, in order.
fn json_categories(path: &str) -> Vec<String> {
    let (_, out) = lint(&["--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&out).expect("a JSON report");
    let document = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .find(|d| d["path"] == path)
        .expect("the document is in the report");
    let mut names: Vec<String> = document["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|c| c["category"].as_str().expect("a category name").to_owned())
        .collect();
    names.sort_unstable();
    names
}

/// The table has a row for every category in the document's JSON `categories` array, sorted
/// by name, zero rows included.
fn assert_table(out: &str, path: &str) {
    let names: Vec<&str> = rows(out, path).iter().map(|r| r.0).collect();
    assert_eq!(names, json_categories(path), "{out}");
}

fn line_of(out: &str, needle: &str) -> usize {
    out.lines()
        .position(|l| l.contains(needle))
        .expect("the needle is in the output")
}

/// A zero row of a document under 60 words: it has no density to show.
const ZERO: &str = "0 findings, 0 errors, 0 warnings, -, score 100.0";

/// Every line the default `text` run prints for `bad.md` and `ok.md`.
const DEFAULT_TEXT: &str = include_str!("lint_verbose/default.txt");

#[test]
fn heavy_text_verbose_prints_each_documents_table_between_its_findings_and_its_gate_reasons() {
    let (code, out) = lint(&["--format", "text", "--verbose"]);
    assert_eq!(code, Some(1));
    assert_table(&out, "bad.md");
    assert_table(&out, "ok.md");
    // A category with findings in one document only: its row differs per document.
    assert!(
        out.contains("bad.md: prose-inflation: 5 findings, 5 errors, 0 warnings, -, score 0.0\n"),
        "{out}"
    );
    assert!(
        out.contains("bad.md: prose-craft: 2 findings, 0 errors, 2 warnings, -, score 80.0\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!("ok.md: prose-inflation: {ZERO}\n")),
        "{out}"
    );
    assert!(
        out.contains(&format!("bad.md: ai-residue: {ZERO}\n")),
        "{out}"
    );
    // Placement: the document's lead, its findings, then the table, then the next document.
    let bad_lead = line_of(&out, "bad.md: FAIL, ");
    let last_finding = line_of(&out, "bad.md:3:65 ");
    let first_row = line_of(&out, "bad.md: ai-residue: ");
    let last_row = line_of(&out, "bad.md: terms: ");
    let ok_lead = line_of(&out, "ok.md: PASS, ");
    let next = line_of(&out, "ok.md: ai-residue: ");
    assert!(
        bad_lead < last_finding && last_finding < first_row && last_row < ok_lead,
        "{out}"
    );
    let rows = &out.lines().collect::<Vec<_>>()[first_row..=last_row];
    assert!(rows.iter().all(|l| l.starts_with("bad.md: ")), "{out}");
    assert_eq!(next - ok_lead, 2, "{out}");
}

#[test]
fn text_default_output_has_no_table() {
    let (code, out) = lint(&["--format", "text"]);
    assert_eq!(code, Some(1));
    assert_eq!(out, DEFAULT_TEXT);
}

#[rstest::rstest]
#[case::pretty("pretty")]
#[case::full("full")]
fn heavy_pretty_and_full_verbose_print_each_documents_table_under_its_findings(
    #[case] format: &str,
) {
    let (code, out) = lint(&["--format", format, "--verbose"]);
    assert_eq!(code, Some(1));
    let bad = out.find("FAIL  bad.md: ").expect("bad header");
    let ok = out.find("PASS  ok.md: ").expect("ok header");
    assert!(bad < ok, "{out}");
    let (first, second) = out.split_at(ok);
    let names = |part: &str| -> Vec<String> {
        part.lines()
            .filter(|l| is_row(l))
            .map(|l| l.split(' ').next().expect("a category name").to_owned())
            .collect()
    };
    assert_eq!(names(first), json_categories("bad.md"), "{out}");
    assert_eq!(names(second), json_categories("ok.md"), "{out}");
    assert!(
        first.contains("\nprose-inflation 5 findings, 5 errors, 0 warnings, -, score 0.0\n"),
        "{out}"
    );
    assert!(
        second.contains("\nprose-inflation 0 findings, 0 errors, 0 warnings, -, score 100.0\n"),
        "{out}"
    );
    assert!(
        line_of(first, "3:104") < line_of(first, "ai-residue "),
        "{out}"
    );
    assert!(
        line_of(first, "terms ") < line_of(first, "5 error(s)"),
        "{out}"
    );
    assert!(
        !lint(&["--format", format]).1.contains("ai-residue "),
        "the default run prints no table"
    );
}

const SENTENCE: &str = "The cat sat on the mat.";

/// A clean document of `words` words, one sentence of six words per line.
fn clean_words(words: usize) -> String {
    let mut out = String::new();
    let mut left = words;
    while left > 0 {
        let n = left.min(6);
        out.push_str(&SENTENCE.split(' ').take(n).collect::<Vec<_>>().join(" "));
        out.push('\n');
        left -= n;
    }
    out
}

/// Below 60 words a category row shows `-`; from 60 words it shows the measured density.
#[rstest::rstest]
#[case::fifty_nine_words_show_a_dash(59, "0 warnings, -, score ")]
#[case::sixty_words_show_the_measured_zero(60, "0 warnings, 0.00 per 100 words, score ")]
fn density_cell_follows_the_sixty_word_floor(#[case] words: usize, #[case] cell: &str) {
    let source = clean_words(words);
    for format in ["text", "pretty"] {
        let (code, out) = lint_files(&["--format", format, "--verbose"], &[("a.md", &source)]);
        assert_eq!(code, Some(0), "{out}");
        let row = out
            .lines()
            .find(|l| l.contains("prose-inflation") && is_row(l))
            .expect("the prose-inflation row");
        assert!(row.contains(cell), "{format}: {row}");
    }
}

/// The notice that `m.md` carries, as its document prints it.
const NOTICE: &str = "m.md: UNCHECKED [diagram-unchecked] no diagram rule ran on this `mermaid` diagram, so its labels were not checked";

/// Every finding and every unchecked notice of a document precedes that document's first table
/// row, in each human format.
#[rstest::rstest]
#[case::text("text")]
#[case::pretty("pretty")]
#[case::full("full")]
fn findings_and_unchecked_notices_precede_their_documents_first_table_row(#[case] format: &str) {
    let mermaid = "# T\n\nThe cat sat.\n\n```mermaid\nflowchart TD\n  A[Start] --> B[End]\n```\n";
    let (_, out) = lint_files(
        // The diagram rules ship on: with them disabled, the fence is `diagram-unchecked`.
        &["--format", format, "--verbose", "--disable", "diagram"],
        &[("bad.md", SLOPPY), ("m.md", mermaid)],
    );
    let lines: Vec<&str> = out.lines().collect();
    // Where a document starts, and which lines are its table rows.
    let start = |path: &str| {
        if format == "text" {
            0
        } else {
            let header = format!("  {path}: ");
            lines
                .iter()
                .position(|l| {
                    (l.starts_with("FAIL") || l.starts_with("PASS")) && l.contains(&header)
                })
                .expect("the document header")
        }
    };
    let first_row = |path: &str| {
        let prefix = format!("{path}: ");
        let from = start(path);
        from + lines[from..]
            .iter()
            .position(|l| is_row(l) && (format != "text" || l.starts_with(&prefix)))
            .expect("a table row")
    };
    let last_finding = lines
        .iter()
        .rposition(|l| match format {
            "text" => finding_count(&[l], "bad.md:") == 1,
            "pretty" => l.split_once(':').is_some_and(|(n, rest)| {
                n.parse::<u32>().is_ok() && rest.starts_with(|c: char| c.is_ascii_digit())
            }),
            _ => l.starts_with(" --> bad.md:"),
        })
        .expect("a finding line");
    assert!(last_finding < first_row("bad.md"), "{out}");
    let notices: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == NOTICE)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(notices.len(), 1, "{out}");
    assert!(notices[0] > start("m.md"), "{out}");
    assert!(notices[0] < first_row("m.md"), "{out}");
    assert_eq!(
        finding_count(&lines, "bad.md:"),
        if format == "text" { 7 } else { 0 },
        "{out}"
    );
}

fn finding_count(lines: &[&str], prefix: &str) -> usize {
    lines
        .iter()
        .filter(|l| {
            l.strip_prefix(prefix)
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count()
}
