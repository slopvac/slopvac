//! The guide: one source for the prime topic and the doc, and coverage of every
//! removed surface in the compatibility dispositions.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::PathBuf;

use slopvac_migrate::{guide_doc, prime_migrate};
use toml_edit::DocumentMut;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn doc_matches_the_guide_source() {
    let path = repo().join("docs/migrate-2-to-3.md");
    if std::env::var_os("UPDATE_DOCS").is_some() {
        fs::write(&path, guide_doc()).unwrap();
    }
    let on_disk = fs::read(&path).unwrap();
    assert!(
        on_disk == guide_doc().as_bytes(),
        "docs/migrate-2-to-3.md is stale; run UPDATE_DOCS=1 cargo test -p slopvac-migrate --test guide"
    );
}

const DOC_URL: &str = "https://github.com/slopvac/slopvac/blob/main/docs/migrate-2-to-3.md";

/// The `## ` sections of the generated doc, each with its heading and body.
fn doc_sections() -> Vec<(String, String)> {
    let doc = guide_doc();
    let mut sections: Vec<(String, String)> = Vec::new();
    for line in doc.split_inclusive('\n') {
        if let Some(heading) = line.strip_prefix("## ") {
            sections.push((heading.trim_end().to_owned(), String::new()));
        }
        if let Some((_, text)) = sections.last_mut() {
            text.push_str(line);
        }
    }
    sections
}

#[test]
fn prime_prints_the_decision_sections_in_full_and_in_order() {
    let prime = prime_migrate();
    let sections = doc_sections();
    let mut from = 0;
    for heading in [
        "1. Find the 2.x surfaces",
        "2. Preview",
        "3. Resolve blockers",
        "5. Verify and undo",
    ] {
        let (_, text) = sections
            .iter()
            .find(|(h, _)| h == heading)
            .unwrap_or_else(|| panic!("doc lacks {heading}"));
        assert!(text.lines().count() > 3, "{heading} has a body");
        let at = prime[from..]
            .find(text.as_str())
            .unwrap_or_else(|| panic!("prime lacks the full {heading} section, in order"));
        from += at + text.len();
    }
}

#[test]
fn prime_links_the_reference_sections_instead_of_printing_them() {
    let prime = prime_migrate();
    for (heading, anchor) in [
        ("4. Apply", "4-apply"),
        ("6. Removed in 3.0", "6-removed-in-30"),
    ] {
        let link = format!("Read \"{heading}\" at {DOC_URL}#{anchor}.");
        assert_eq!(prime.matches(&link).count(), 1, "{heading}");
        assert!(!prime.contains(&format!("## {heading}")), "{heading}");
        // The linked anchor is a heading of the generated doc.
        assert!(
            guide_doc().contains(&format!("\n## {heading}\n")),
            "{heading}"
        );
    }
    assert!(
        !prime.contains("| Surface |"),
        "the removed-surface table is linked"
    );
    assert!(!prime.contains("--write"), "the apply steps are linked");
}

#[test]
fn markers_stay_out_of_the_doc_and_prime() {
    assert!(!guide_doc().contains("<!-- prime:"));
    assert!(!prime_migrate().contains("<!-- prime:"));
}

#[test]
fn the_preview_section_labels_the_counts_as_the_3_0_engine_on_both_sides() {
    let sections = doc_sections();
    let (_, preview) = sections
        .iter()
        .find(|(h, _)| h == "2. Preview")
        .expect("doc has a Preview section");
    let text = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        text.contains("from the 3.0 engine on your files before and after migration"),
        "{text}"
    );
    // Each of these words would present the before side as a 2.x run.
    for claim in ["baseline", "preserve", "same as 2.x"] {
        assert!(!text.contains(claim), "{claim}: {text}");
    }
}

/// The token a removed surface is named by in the guide.
fn token(row: &str) -> Option<String> {
    let mut parts = row.split(':');
    match (parts.next()?, parts.next(), parts.next()) {
        ("opt", Some(_), Some(opt)) if opt.starts_with("--") => Some(opt.to_owned()),
        ("cmd", Some(cmd), None) => Some(format!("`{cmd}`")),
        ("action", Some("input"), Some(input)) => Some(format!("`{input}`")),
        ("hook", Some(id), None) => Some(id.to_owned()),
        _ => None,
    }
}

#[test]
fn guide_names_every_removed_surface() {
    let text = fs::read_to_string(repo().join("docs/contract/compat/dispositions.toml")).unwrap();
    let doc: DocumentMut = text.parse().unwrap();
    let mut checked = 0;
    for (row, item) in doc.iter() {
        let removed = item
            .as_inline_table()
            .and_then(|t| t.get("disposition"))
            .and_then(|v| v.as_str())
            == Some("remove");
        if !removed {
            continue;
        }
        let Some(tok) = token(row) else { continue };
        assert!(
            guide_doc().contains(&tok),
            "guide does not mention {tok} ({row})"
        );
        checked += 1;
    }
    assert!(checked >= 20, "only {checked} removed surfaces checked");
}

/// The lines of the 2.x Action notice: the lead-in and its three points.
fn action_notice() -> Vec<String> {
    let doc = guide_doc();
    let lines: Vec<&str> = doc.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("Old Action tags are immutable"))
        .expect("the guide must have the 2.x Action notice");
    lines[start + 1..]
        .iter()
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with("- "))
        .map(|l| (*l).to_owned())
        .collect()
}

fn action_point(start: &str) -> String {
    action_notice()
        .into_iter()
        .find(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("the 2.x Action notice lacks a point starting {start:?}"))
}

// v2.18.1 scripts/action_entry.py:164-175: a nonempty `source` wins over `version`.
#[test]
fn action_notice_states_the_empty_source_trigger() {
    assert_eq!(
        action_notice().len(),
        3,
        "the notice has exactly three points"
    );
    let point = action_point("- A 2.x root Action with an empty `version` and an empty `source`");
    assert!(
        point.contains("can resolve to 3.0.0 once it is published to PyPI"),
        "trigger point: {point}"
    );
}

// v2.1.0 and later pass `--no-vale` for `vale: false`; v2.0.0 does not.
#[test]
fn action_notice_maps_vale_false_to_no_vale() {
    let point = action_point("- 3.0 removes");
    assert!(
        point.contains("A 2.x Action passes `--no-vale` when `vale` is false (v2.1.0 and later)"),
        "vale mapping: {point}"
    );
}

#[test]
fn action_notice_maps_profile_to_profile_flag() {
    let point = action_point("- 3.0 removes");
    assert!(
        point.contains("`--profile` when `profile` is nonempty"),
        "profile mapping: {point}"
    );
}

#[test]
fn action_notice_maps_rules_dir_to_rules_dir_flag() {
    let point = action_point("- 3.0 removes");
    assert!(
        point.contains("`--rules-dir` when `rules-dir` is nonempty"),
        "rules-dir mapping: {point}"
    );
    assert!(
        point.contains(
            "3.0 removes `--no-vale`, `--profile` and `--rules-dir`, and refuses each with exit 2"
        ),
        "removal claim: {point}"
    );
}

#[test]
fn action_notice_gives_the_pin_advice() {
    let point = action_point("- To stay on 2.x");
    assert!(
        point.contains("set `version: 2.18.1` and leave `source` empty"),
        "pin advice: {point}"
    );
    assert!(
        point.contains("To move to 3.0, follow the rest of this guide"),
        "{point}"
    );
}

/// The paragraph that starts with `lead` in a repository file.
fn paragraph_in(path: &str, lead: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    // A Windows checkout may convert the committed file to CRLF.
    let text = fs::read_to_string(root.join(path))
        .unwrap_or_else(|e| panic!("read {path}: {e}"))
        .replace("\r\n", "\n");
    let para = text
        .split("\n\n")
        .find(|p| p.trim_start_matches("> ").starts_with(lead))
        .unwrap_or_else(|| panic!("{path} has no paragraph starting {lead:?}"));
    para.replace("\n> ", " ").replace('\n', " ")
}

/// The warning that the README must repeat. The
/// guide's bullets carry the same claims in the same words.
const ACTION_WARNING_CLAIMS: [&str; 6] = [
    "A 2.x root Action with an empty `version` and an empty `source` can resolve to 3.0.0 once it is published to PyPI.",
    "3.0 removes `--no-vale`, `--profile` and `--rules-dir`, and refuses each with exit 2.",
    "`--no-vale` when `vale` is false (v2.1.0 and later)",
    "`--profile` when `profile` is nonempty",
    "`--rules-dir` when `rules-dir` is nonempty",
    "To stay on 2.x, set `version: 2.18.1` and leave `source` empty.",
];

#[test]
fn package_readme_warns_unpinned_2x_action_users() {
    let para = paragraph_in(
        "packages/slopvac-lint/README.md",
        "Old Action tags are immutable",
    );
    for claim in ACTION_WARNING_CLAIMS {
        assert!(
            para.contains(claim),
            "README warning lacks {claim:?}: {para}"
        );
    }
}

/// Codes in the migrate error catalog that the command cannot print, each with its reason.
const NOT_PRINTED: [(&str, &str); 1] = [(
    "migrate-rename-table",
    "the rename table is embedded and a build-time test checks it, so a released build cannot reach this",
)];

/// Every code the migrate command can print as an error: its own catalog's errors, plus the
/// codes it takes from the config and terms catalogs.
fn printable_error_codes() -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = slopvac_migrate::error_entries()
        .iter()
        .filter(|e| e.kind == slopvac_messages::Kind::Error)
        .map(|e| e.code)
        .collect();
    let config = slopvac_config::error_entries();
    for code in [
        slopvac_config::Code::Parse,
        slopvac_config::Code::InvalidType,
        slopvac_config::Code::DocumentTooLarge,
        slopvac_config::Code::TooLarge,
    ] {
        let code = code.as_str();
        assert!(
            config.iter().any(|e| e.code == code),
            "`{code}` is not in the config catalog"
        );
        codes.push(code);
    }
    codes.push(slopvac_terms::file_too_large_code());
    codes.retain(|c| !NOT_PRINTED.iter().any(|(skip, _)| skip == c));
    codes
}

#[test]
fn the_guide_documents_each_error_code_the_command_can_print() {
    let guide = guide_doc();
    let missing: Vec<_> = printable_error_codes()
        .into_iter()
        .filter(|code| !guide.contains(&format!("`{code}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "the guide does not document {missing:?}"
    );
}
