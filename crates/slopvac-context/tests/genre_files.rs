//! `[[genres]]` file matching and the `genre` command path.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]
#![allow(clippy::assert_is_empty)]

use slopvac_context::{
    GenreAssignment, PlainDocument, ResolveOptions, assignments, builtin_genres, command,
    read_document,
};

/// Whether a `[[genres]]` block with `patterns` assigns its genre to `path`.
fn files_match(patterns: &[String], path: &str) -> Result<bool, slopvac_context::Error> {
    let reg = slopvac_context::GenreRegistry::new(
        slopvac_context::parse_genres(
            "- {schema_version: 3, id: base}\n- {schema_version: 3, id: hit}\n",
        )
        .unwrap(),
        "base",
    )
    .unwrap();
    let assignments = [slopvac_context::GenreAssignment {
        files: patterns.to_vec(),
        genre: "hit".into(),
    }];
    let doc = slopvac_context::PlainDocument::from_markdown(path, "t\n");
    let opts = slopvac_context::ResolveOptions {
        assignments: &assignments,
        relative_path: None,
        ..Default::default()
    };
    Ok(reg.resolve(&doc, &opts)?.id == "hit")
}

fn pats(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn negation_excludes_and_a_later_pattern_re_includes() {
    let cases = [
        (&["docs/**"][..], "docs/a.md", true),
        (&["docs/**", "!docs/internal/**"][..], "docs/a.md", true),
        (
            &["docs/**", "!docs/internal/**"][..],
            "docs/internal/x.md",
            false,
        ),
        (
            &["docs/**", "!docs/internal/**", "docs/internal/keep.md"][..],
            "docs/internal/keep.md",
            true,
        ),
        (&["docs/**", "!docs/internal/**"][..], "src/a.md", false),
        (&["*.md"][..], "a/b/c.md", true),
        (&["/*.md"][..], "a/b.md", false),
        (&[][..], "a.md", false),
    ];
    for (p, path, want) in cases {
        assert_eq!(
            files_match(&pats(p), path).unwrap(),
            want,
            "{p:?} on {path}"
        );
    }
}

#[test]
fn an_excluded_file_falls_through_to_the_earlier_block() {
    let reg = builtin_genres().unwrap();
    let a = [
        GenreAssignment {
            files: pats(&["docs/**"]),
            genre: "consumer".into(),
        },
        GenreAssignment {
            files: pats(&["docs/**", "!docs/api/**"]),
            genre: "internal".into(),
        },
    ];
    let genre_of = |path: &str| {
        reg.resolve(
            &PlainDocument::from_markdown(path, "# T\n\nBody.\n"),
            &ResolveOptions {
                assignments: &a,
                relative_path: None,
                ..Default::default()
            },
        )
        .unwrap()
        .id
    };
    assert_eq!(genre_of("docs/a.md"), "internal");
    assert_eq!(genre_of("docs/api/a.md"), "consumer");
}

#[test]
fn a_missing_file_and_a_bad_assignment_are_errors() {
    let missing = read_document("no/such/file.md").unwrap_err().to_string();
    assert!(missing.contains("no/such/file.md"), "{missing}");
    let m = command()
        .try_get_matches_from(["genre", "a.md", "--assign", "no-equals-sign"])
        .unwrap();
    let bad = assignments(&m).unwrap_err().to_string();
    assert!(bad.contains("needs GLOB=GENRE"), "{bad}");
}

#[test]
fn assignments_keep_the_order_given() {
    let m = command()
        .try_get_matches_from([
            "genre",
            "a.md",
            "--assign",
            "*.md=internal",
            "--assign",
            "a.md=reference",
        ])
        .unwrap();
    let genres: Vec<String> = assignments(&m)
        .unwrap()
        .into_iter()
        .map(|a| a.genre)
        .collect();
    assert_eq!(genres, ["internal", "reference"]);
}

#[test]
fn assignments_match_the_path_as_given_and_never_a_path_outside_the_root() {
    let cases = [
        (&["docs/**"][..], r"docs\a.md", false),
        (&["**/a.md"][..], "/proj/docs/a.md", false),
        (&["**/a.md"][..], "../docs/a.md", false),
        (&["**/a.md"][..], "docs/a.md", true),
        // A directory literally named `guide\branch` is one component, not two.
        (&["guide\\\\branch/**"][..], "guide\\branch/a.md", true),
        (&["guide/branch/**"][..], "guide\\branch/a.md", false),
    ];
    for (p, path, want) in cases {
        assert_eq!(
            files_match(&pats(p), path).unwrap(),
            want,
            "{p:?} on {path}"
        );
    }
}

#[test]
fn path_signals_see_windows_separators() {
    let reg = builtin_genres().unwrap();
    let doc = PlainDocument::from_markdown(r"C:\proj\docs\CHANGELOG.md", "# Log\n\nText.\n");
    let r = reg.resolve(&doc, &ResolveOptions::default()).unwrap();
    assert_eq!(r.id, "change-comms");
}
