//! Behavior of the casing check, term files and blocklists through the public API.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_terms::{
    Blocklist, EntryProblem, MAX_TERM_PATTERNS, ParseProblem, Pos, TermEntry, TermPattern, TermSet,
    TermsError, TermsFile,
};

fn term(t: &str) -> TermEntry {
    TermEntry {
        term: t.to_owned(),
        variants: vec![],
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    }
}

fn set() -> TermSet {
    let mut k8s = term("Kubernetes");
    k8s.variants = vec!["K8s".to_owned()];
    TermSet::new([term("GitHub"), k8s, term("Node.js"), term("C++")])
}

fn found(text: &str) -> Vec<(String, String)> {
    set()
        .check_casing(text, &[])
        .into_iter()
        .map(|f| (f.found, f.expected))
        .collect()
}

#[test]
fn flags_a_wrong_case_with_the_canonical_spelling() {
    assert_eq!(
        found("We moved to Github last year."),
        [("Github".to_owned(), "GitHub".to_owned())]
    );
}

#[test]
fn reports_the_byte_span_of_the_term() {
    let f = set().check_casing("see github now", &[]);
    assert_eq!(f[0].span, 4..10);
}

#[test]
fn canonical_spelling_is_clean() {
    assert_eq!(found("GitHub and Node.js and C++ are fine."), []);
}

#[test]
fn declared_variant_is_clean_and_other_cases_are_flagged() {
    assert_eq!(found("Use K8s."), []);
    assert_eq!(
        found("Use k8s."),
        [("k8s".to_owned(), "Kubernetes".to_owned())]
    );
}

#[test]
fn plurals_and_possessives_need_no_declaration() {
    assert_eq!(found("GitHubs and GitHub's and GitHub\u{2019}s"), []);
    assert_eq!(
        found("github's repo"),
        [("github".to_owned(), "GitHub".to_owned())]
    );
}

#[test]
fn matches_inside_words_are_ignored() {
    assert_eq!(found("githubber and mygithub and github_token"), []);
}

#[test]
fn paths_domains_and_handles_are_ignored() {
    assert_eq!(
        found("see github.com/org and docs/github and @github and .github/workflows"),
        []
    );
}

#[test]
fn sentence_final_period_still_matches() {
    assert_eq!(found("We use github.").len(), 1);
}

#[test]
fn terms_with_punctuation_match_whole() {
    assert_eq!(
        found("node.js, c++ and ASP.NET"),
        [
            ("node.js".to_owned(), "Node.js".to_owned()),
            ("c++".to_owned(), "C++".to_owned())
        ]
    );
}

#[test]
fn ignore_case_terms_accept_any_case() {
    let mut t = term("OAuth");
    t.ignore_case = true;
    let s = TermSet::new([t]);
    assert_eq!(s.check_casing("oauth OAUTH OAuth", &[]), []);
}

#[test]
fn skip_ranges_hide_code_spans() {
    let text = "run `github` and github";
    let skip = std::iter::once(4..12).collect::<Vec<_>>();
    let f = set().check_casing(text, &skip);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].span, 17..23);
}

#[test]
fn finds_every_occurrence_in_order() {
    let f = set().check_casing("github, GITHUB, GitHub, Github", &[]);
    assert_eq!(
        f.iter().map(|x| x.span.start).collect::<Vec<_>>(),
        [0, 8, 24]
    );
}

#[test]
fn non_ascii_text_does_not_break_spans() {
    let f = set().check_casing("naïve — github", &[]);
    assert_eq!(f[0].span, 11..17);
    assert_eq!(&"naïve — github"[f[0].span.clone()], "github");
}

const FILE: &str = r#"
schema_version = 3
[[terms]]
term = "GitHub"
kind = "product"

[[terms]]
term = "Kubernetes"
variants = ["K8s"]
"#;

#[test]
fn terms_file_needs_only_term() {
    let f = TermsFile::parse("t.toml", FILE).unwrap();
    assert_eq!(f.terms.len(), 2);
    assert_eq!(f.terms[0].variants.len(), 0);
    assert_eq!(f.terms[1].variants, ["K8s"]);
    assert_eq!(TermSet::from_file(&f).len(), 2);
}

/// Whether a refusal is the one a case expects.
type Expect = fn(&TermsError) -> bool;

/// The position and the kind of problem of an entry refusal.
fn entry_problem(e: &TermsError) -> Option<(usize, EntryProblem)> {
    match e {
        TermsError::Entry {
            number: Some(n),
            problem,
            ..
        } => Some((*n, *problem)),
        _ => None,
    }
}

#[test]
fn terms_file_rejects_bad_input() {
    let cases: [(&str, Expect); 9] = [
        (
            "schema_version = 2\n",
            |e| matches!(e, TermsError::SchemaVersion { found, .. } if found == "2"),
        ),
        (
            "schema_version = 3\nterms = []\nfoo = 1\n",
            |e| matches!(e, TermsError::UnknownKey { key, parent: None, .. } if key == "foo"),
        ),
        ("schema_version = 3\n", |e| {
            matches!(
                e,
                TermsError::Parse {
                    at: None,
                    problem: ParseProblem::MissingTermsArray,
                    ..
                }
            )
        }),
        (
            "schema_version = 3\n[[terms]]\nterm = \"A\"\ncase = \"exact\"\n",
            |e| {
                matches!(e, TermsError::UnknownKey { key, parent: Some(p), .. }
                    if key == "terms[1].case" && p == "terms[1]")
            },
        ),
        (
            "schema_version = 3\n[[terms]]\nterm = \"A\"\nkind = \"Proper Noun\"\n",
            |e| entry_problem(e) == Some((1, EntryProblem::BadKind)),
        ),
        (
            "schema_version = 3\n[[terms]]\nterm = \"A\"\nvariants = [\"a\", \"a\"]\n",
            |e| entry_problem(e) == Some((1, EntryProblem::BadVariant)),
        ),
        (
            "schema_version = 3\n[[terms]]\nterm = \"A\"\nvariants = [\"\"]\n",
            |e| entry_problem(e) == Some((1, EntryProblem::BadVariant)),
        ),
        (
            "schema_version = 3\n[[terms]]\nterm = \"A\"\n[[terms]]\nterm = \"A\"\n",
            |e| entry_problem(e) == Some((2, EntryProblem::Duplicate)),
        ),
        ("schema_version = 3\n[[terms]]\nterm = \" \"\n", |e| {
            entry_problem(e) == Some((1, EntryProblem::MissingTerm))
        }),
    ];
    for (text, expected) in cases {
        let e = TermsFile::parse("t.toml", text).unwrap_err();
        assert!(expected(&e), "{text:?}: {e:?}");
    }
}

#[test]
fn terms_file_ignores_x_keys() {
    let text = "schema_version = 3\nx-note = 1\n[[terms]]\nterm = \"A\"\nx-source = \"doc\"\n";
    assert_eq!(TermsFile::parse("t.toml", text).unwrap().terms.len(), 1);
}

const BLOCK: &str = r#"
schema_version = 3

[[entries]]
word = "Utilize"
pos = "v"
reason = "Use `use`."
replacement = "use"

[[entries]]
word = "deploy"
pos = "noun"
reason = "The noun is `deployment`."
"#;

#[test]
fn blocklist_loads_toml_and_looks_up_by_word_and_pos() {
    let b = Blocklist::parse("b.toml", "toml", BLOCK).unwrap();
    assert_eq!(b.len(), 2);
    let e = b.lookup("UTILIZE", Pos::Verb).unwrap();
    assert_eq!(e.reason, "Use `use`.");
    assert_eq!(e.replacement.as_deref(), Some("use"));
    assert!(b.lookup("utilize", Pos::Noun).is_none());
}

fn pos_blocklist(pos: &str) -> String {
    format!("schema_version = 3\n[[entries]]\nword = \"w\"\npos = \"{pos}\"\nreason = \"r\"\n")
}

#[rstest]
#[case::n("n", Pos::Noun)]
#[case::noun("noun", Pos::Noun)]
#[case::v("v", Pos::Verb)]
#[case::verb("verb", Pos::Verb)]
#[case::adj("adj", Pos::Adjective)]
#[case::adjective("adjective", Pos::Adjective)]
#[case::adv("adv", Pos::Adverb)]
#[case::adverb("adverb", Pos::Adverb)]
#[case::prep("prep", Pos::Preposition)]
#[case::preposition("preposition", Pos::Preposition)]
#[case::conj("conj", Pos::Conjunction)]
#[case::conjunction("conjunction", Pos::Conjunction)]
#[case::pron("pron", Pos::Pronoun)]
#[case::pronoun("pronoun", Pos::Pronoun)]
#[case::art("art", Pos::Article)]
#[case::article("article", Pos::Article)]
#[case::spacy_noun("NOUN", Pos::Noun)]
#[case::spacy_verb("VERB", Pos::Verb)]
#[case::spacy_adj("ADJ", Pos::Adjective)]
#[case::spacy_adv("ADV", Pos::Adverb)]
#[case::spacy_adp("ADP", Pos::Preposition)]
#[case::spacy_cconj("CCONJ", Pos::Conjunction)]
#[case::spacy_sconj("SCONJ", Pos::Conjunction)]
#[case::spacy_pron("PRON", Pos::Pronoun)]
#[case::spacy_det("DET", Pos::Article)]
fn blocklist_accepts_each_listed_pos_as_its_long_form(#[case] raw: &str, #[case] long: Pos) {
    let b = Blocklist::parse("b.toml", "toml", &pos_blocklist(raw)).unwrap();
    assert!(b.lookup("w", long).is_some());
    assert_eq!(b.len(), 1);
}

#[rstest]
#[case::capitalised("Noun")]
#[case::leading_space(" noun")]
#[case::trailing_space("noun ")]
#[case::trailing_newline("noun\\n")]
#[case::lowercase_spacy_tag("adp")]
#[case::mixed_case_spacy_tag("Det")]
#[case::empty("")]
fn blocklist_rejects_a_pos_outside_the_listed_set(#[case] raw: &str) {
    let error = Blocklist::parse("b.toml", "toml", &pos_blocklist(raw)).unwrap_err();
    assert_eq!(
        entry_problem(&error),
        Some((1, EntryProblem::UnknownPos)),
        "{raw:?}: {error:?}"
    );
}

#[test]
fn blocklist_loads_json() {
    let json =
        r#"{"schema_version":3,"entries":[{"word":"leverage","pos":"verb","reason":"Say use."}]}"#;
    let b = Blocklist::parse("b.json", "json", json).unwrap();
    assert!(b.lookup("leverage", Pos::Verb).is_some());
}

#[test]
fn blocklist_rejects_bad_files() {
    let cases: [(&str, Expect); 6] = [
        ("schema_version = 3\n[[words]]\nword = \"a\"\n", |e| {
            matches!(
                e,
                TermsError::Parse {
                    at: None,
                    problem: ParseProblem::MissingEntriesArray,
                    ..
                }
            )
        }),
        (
            "schema_version = 3\n[[entries]]\nword = \"a\"\npos = \"verb\"\n",
            |e| entry_problem(e) == Some((1, EntryProblem::MissingReason)),
        ),
        (
            "schema_version = 3\n[[entries]]\nword = \"a\"\npos = \"zzz\"\nreason = \"r\"\n",
            |e| entry_problem(e) == Some((1, EntryProblem::UnknownPos)),
        ),
        (
            "schema_version = 3\n[[entries]]\npos = \"verb\"\nreason = \"r\"\n",
            |e| entry_problem(e) == Some((1, EntryProblem::MissingWord)),
        ),
        (
            "schema_version = 3\n[[entries]]\nword = \"a\"\npos = \"verb\"\nreason = \"r\"\n[[entries]]\nword = \"A\"\npos = \"v\"\nreason = \"r\"\n",
            |e| entry_problem(e) == Some((2, EntryProblem::Duplicate)),
        ),
        (
            "schema_version = 3\n[[entries]]\nword = \"a\"\npos = \"verb\"\nreason = \"r\"\nextra = 1\n",
            |e| {
                matches!(e, TermsError::UnknownKey { key, parent: Some(p), .. }
                    if key == "entries[1].extra" && p == "entries[1]")
            },
        ),
    ];
    for (text, expected) in cases {
        let e = Blocklist::parse("b.toml", "toml", text).unwrap_err();
        assert!(expected(&e), "{text:?}: {e:?}");
    }
}

#[test]
fn blocklist_rejects_unknown_formats() {
    let e = Blocklist::parse("b.txt", "txt", "").unwrap_err();
    assert!(matches!(e, TermsError::Parse { .. }));
}

fn go_set() -> TermSet {
    let mut go = term("Go");
    go.case_sensitive = true;
    TermSet::new([go, term("GitHub")])
}

#[test]
fn case_sensitive_terms_never_flag_ordinary_words() {
    let text = "We go to the store, then go home. GO team. Go is a language.";
    assert_eq!(go_set().check_casing(text, &[]), []);
}

#[test]
fn wrong_case_plurals_report_the_term_without_the_suffix() {
    let cases = [
        ("Githubs", 0..6, "Github"),
        ("GITHUBS", 0..6, "GITHUB"),
        ("github's", 0..6, "github"),
        ("GITHUB'S", 0..6, "GITHUB"),
    ];
    for (text, span, found) in cases {
        let f = set().check_casing(text, &[]);
        assert_eq!(f.len(), 1, "{text}");
        assert_eq!(f[0].span, span, "{text}");
        assert_eq!(f[0].found, found, "{text}");
    }
}

#[test]
fn whole_token_decides_path_and_handle_exclusion() {
    for text in [
        "docs/my-github-repo",
        "@my-github",
        "https://example.com/github-actions",
        "see github.io for more",
        "org/github",
        "me@github.com",
    ] {
        assert_eq!(found(text), [], "{text}");
    }
}

#[test]
fn a_term_inside_a_hyphenated_compound_is_not_a_whole_word() {
    for text in [
        "a github-hosted repo",
        "run the upload-github step",
        "a-github-b",
    ] {
        assert_eq!(found(text), [], "{text}");
    }
    // A hyphen that joins no word leaves the term a whole word.
    let f = set().check_casing("see github - and github-", &[]);
    assert_eq!(f.len(), 2);
    assert_eq!(
        found("Use github output."),
        [("github".into(), "GitHub".into())]
    );
}

/// A hyphen joins a compound only between two word characters. A term that ends or starts
/// with punctuation, such as `C++` or `.NET`, stays a whole word next to a hyphen.
#[test]
fn a_hyphen_next_to_a_punctuation_edge_of_a_term_is_no_compound() {
    let set = TermSet::new([term("C++"), term(".NET"), term("GitHub")]);
    let found = |text: &str| -> Vec<(String, String)> {
        set.check_casing(text, &[])
            .into_iter()
            .map(|f| (f.found, f.expected))
            .collect()
    };
    assert_eq!(found("a c++-based tool"), [("c++".into(), "C++".into())]);
    assert_eq!(found("an asp-.net app"), [(".net".into(), ".NET".into())]);
    assert_eq!(found("a github-hosted repo"), []);
    assert_eq!(
        found("see github output"),
        [("github".into(), "GitHub".into())]
    );
}

/// A declared term that holds a hyphen is still one whole word: its wrong case with the same
/// hyphen is flagged, and a compound that holds it is not. Lookup folds case only, so another
/// separator, such as `Wi Fi`, is not the term.
#[test]
fn a_declared_hyphenated_term_is_a_whole_word() {
    let set = TermSet::new([term("Wi-Fi")]);
    let found = |text: &str| -> Vec<(String, String)> {
        set.check_casing(text, &[])
            .into_iter()
            .map(|f| (f.found, f.expected))
            .collect()
    };
    assert_eq!(
        found("Turn on wi-fi now."),
        [("wi-fi".into(), "Wi-Fi".into())]
    );
    assert_eq!(found("Turn on Wi-Fi now."), []);
    assert_eq!(found("a wi-fi-only mode"), []);
    assert_eq!(found("Turn on Wi Fi now."), []);
}

#[test]
fn closing_unicode_punctuation_does_not_hide_a_term() {
    let cases = [
        "\u{201c}github.\u{201d}",
        "\u{2018}github.\u{2019}",
        "\u{00ab}github.\u{00bb}",
        "(github.)",
        "github\u{2026}",
        "\u{201c}github\u{201d}",
    ];
    for text in cases {
        let f = set().check_casing(text, &[]);
        assert_eq!(f.len(), 1, "{text}");
        assert_eq!(&text[f[0].span.clone()], "github", "{text}");
    }
}

#[test]
fn quoted_and_bracketed_terms_still_match() {
    assert_eq!(found("(github), \"github\" and github!").len(), 3);
}

#[test]
fn ignore_case_and_case_sensitive_together_is_an_error() {
    let text =
        "schema_version = 3\n[[terms]]\nterm = \"Go\"\nignore_case = true\ncase_sensitive = true\n";
    let e = TermsFile::parse("t.toml", text).unwrap_err();
    assert_eq!(
        entry_problem(&e),
        Some((1, EntryProblem::ConflictingCasing)),
        "{e:?}"
    );
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("slopvac-terms-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn terms_file_loads_from_disk_and_reports_read_failures() {
    let dir = scratch("terms");
    let ok = dir.join("terms.toml");
    std::fs::write(&ok, FILE).unwrap();
    assert_eq!(TermsFile::load(&ok).unwrap().terms.len(), 2);

    let missing = TermsFile::load(&dir.join("missing.toml")).unwrap_err();
    assert!(matches!(missing, TermsError::Io { .. }));
    let directory = TermsFile::load(&dir).unwrap_err();
    assert!(matches!(directory, TermsError::Io { .. }));
    let bad = dir.join("bad.toml");
    std::fs::write(&bad, [0xff, 0xfe, 0x00]).unwrap();
    let invalid = TermsFile::load(&bad).unwrap_err();
    assert!(matches!(invalid, TermsError::Io { .. }));
    std::fs::remove_dir_all(&dir).unwrap();
}

const YAML_BLOCK: &str = "schema_version: 3
entries:
  - word: Utilize
    pos: v
    reason: Use `use`.
    replacement: use
  - word: deploy
    pos: noun
    reason: The noun is `deployment`.
";

#[test]
fn blocklist_loads_yml_and_yaml_files() {
    let dir = scratch("blocklist-yaml");
    for name in ["b.yml", "b.YAML"] {
        let path = dir.join(name);
        std::fs::write(&path, YAML_BLOCK).unwrap();
        let b = Blocklist::load(&path).unwrap();
        assert_eq!(b.len(), 2, "{name}");
        let e = b.lookup("utilize", Pos::Verb).unwrap();
        assert_eq!(e.reason, "Use `use`.");
        assert_eq!(e.replacement.as_deref(), Some("use"));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn yaml_blocklist_entries_get_the_same_validation() {
    let text = "schema_version: 3\nentries:\n  - word: leverage\n    pos: verb\n";
    let e = Blocklist::parse("b.yml", "yml", text).unwrap_err();
    assert_eq!(
        entry_problem(&e),
        Some((1, EntryProblem::MissingReason)),
        "{e:?}"
    );
    let e = Blocklist::parse("b.yml", "yaml", "schema_version: 3\nother: 1\n").unwrap_err();
    assert!(
        matches!(
            e,
            TermsError::Parse {
                at: None,
                problem: ParseProblem::MissingEntriesArray,
                ..
            }
        ),
        "{e:?}"
    );
}

#[test]
fn invalid_yaml_blocklist_names_the_file() {
    let dir = scratch("blocklist-bad-yaml");
    let path = dir.join("broken.yaml");
    std::fs::write(&path, "entries: [unclosed\n").unwrap();
    let e = Blocklist::load(&path).unwrap_err();
    assert!(matches!(e, TermsError::Parse { .. }), "{e}");
    assert!(e.to_string().contains("broken.yaml"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn blocklist_field_types_are_strict_in_every_format() {
    let cases = [
        (
            "toml",
            "schema_version = 3\n[[entries]]\nword = 5\npos = \"n\"\nreason = \"r\"\n",
        ),
        (
            "toml",
            "schema_version = 3\n[[entries]]\nword = \"x\"\npos = \"n\"\nreason = true\n",
        ),
        (
            "json",
            r#"{"schema_version":3,"entries":[{"word":5,"pos":"n","reason":"r"}]}"#,
        ),
        (
            "json",
            r#"{"schema_version":3,"entries":[{"word":"x","pos":"n","reason":true}]}"#,
        ),
        (
            "yaml",
            "schema_version: 3\nentries:\n  - {word: 5, pos: n, reason: r}\n",
        ),
        (
            "yaml",
            "schema_version: 3\nentries:\n  - {word: x, pos: n, reason: true}\n",
        ),
        (
            "yaml",
            "schema_version: 3\nentries:\n  - {word: x, pos: n, reason: r, replacement: 1.5}\n",
        ),
    ];
    for (format, text) in cases {
        let e = Blocklist::parse("b", format, text).unwrap_err();
        assert!(
            matches!(e, TermsError::Parse { .. }),
            "{format}: {text}: {e}"
        );
    }
}

#[test]
fn quoted_scalars_load_from_yaml() {
    let text = "schema_version: 3\nentries:\n  - {word: \"5\", pos: n, reason: \"true\"}\n";
    assert_eq!(Blocklist::parse("b", "yaml", text).unwrap().len(), 1);
}

#[test]
fn blocklist_load_dispatches_on_suffix() {
    let dir = scratch("blocklist");
    let toml = dir.join("b.TOML");
    let json = dir.join("b.json");
    let yaml = dir.join("b.yaml");
    let none = dir.join("blocklist");
    std::fs::write(&toml, BLOCK).unwrap();
    std::fs::write(
        &json,
        r#"{"schema_version":3,"entries":[{"word":"leverage","pos":"verb","reason":"r"}]}"#,
    )
    .unwrap();
    std::fs::write(
        &yaml,
        "schema_version: 3\nentries:\n  - {word: x, pos: n, reason: r}\n",
    )
    .unwrap();
    std::fs::write(&none, BLOCK).unwrap();

    assert_eq!(Blocklist::load(&toml).unwrap().len(), 2);
    assert_eq!(Blocklist::load(&json).unwrap().len(), 1);
    assert_eq!(Blocklist::load(&yaml).unwrap().len(), 1);
    assert!(matches!(
        Blocklist::load(&none).unwrap_err(),
        TermsError::Parse { .. }
    ));
    let gone = Blocklist::load(&dir.join("gone.toml")).unwrap_err();
    assert!(matches!(gone, TermsError::Io { .. }));
    let bad = dir.join("bad.toml");
    std::fs::write(&bad, [0xff, 0xfe]).unwrap();
    let invalid = Blocklist::load(&bad).unwrap_err();
    assert!(matches!(invalid, TermsError::Io { .. }));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn blocklist_without_schema_version_points_to_migrate_in_every_format() {
    let cases = [
        (
            "toml",
            "[[entries]]\nword = \"a\"\npos = \"verb\"\nreason = \"r\"\n",
        ),
        (
            "json",
            r#"{"entries":[{"word":"a","pos":"verb","reason":"r"}]}"#,
        ),
        ("yaml", "entries:\n  - {word: a, pos: verb, reason: r}\n"),
    ];
    for (format, text) in cases {
        let e = Blocklist::parse("b", format, text).unwrap_err();
        assert!(
            matches!(e, TermsError::MissingSchemaVersion { .. }),
            "{format}: {e}"
        );
        let shown = e.to_string();
        assert!(shown.contains("schema_version = 3"), "{shown}");
        assert!(shown.contains("slopvac migrate"), "{shown}");
    }
}

#[test]
fn blocklist_with_another_schema_version_is_rejected_with_a_pointer_to_migrate() {
    let e = Blocklist::parse("b.toml", "toml", "schema_version = 2\nentries = []\n").unwrap_err();
    assert!(
        matches!(e, TermsError::SchemaVersion { ref found, .. } if found == "2"),
        "{e}"
    );
    assert!(e.to_string().contains("slopvac migrate"), "{e}");
}

#[test]
fn blocklist_ignores_x_keys_and_rejects_other_unknown_keys() {
    let ok = "schema_version = 3\nx-note = 1\n[[entries]]\nword = \"a\"\npos = \"verb\"\nreason = \"r\"\nx-source = \"s\"\n";
    assert_eq!(Blocklist::parse("b.toml", "toml", ok).unwrap().len(), 1);
    let top = "schema_version = 3\nextra = 1\nentries = []\n";
    let e = Blocklist::parse("b.toml", "toml", top).unwrap_err();
    assert!(
        matches!(e, TermsError::UnknownKey { ref key, .. } if key == "extra"),
        "{e}"
    );
}

#[test]
fn blocklist_schema_version_must_be_an_integer_in_every_format() {
    let cases = [
        ("toml", "schema_version = \"3\"\nentries = []\n"),
        ("json", r#"{"schema_version":"3","entries":[]}"#),
        ("yaml", "schema_version: \"3\"\nentries: []\n"),
        ("yaml", "schema_version: 3.5\nentries: []\n"),
        ("toml", "schema_version = true\nentries = []\n"),
    ];
    for (format, text) in cases {
        let e = Blocklist::parse("b", format, text).unwrap_err();
        assert!(
            matches!(e, TermsError::SchemaVersion { .. }),
            "{format}: {text}: {e}"
        );
        assert!(e.to_string().contains("slopvac migrate"), "{e}");
    }
}

#[test]
fn a_terms_file_one_byte_over_the_cap_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("terms.toml");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(slopvac_terms::MAX_TERMS_FILE_BYTES + 1)
        .unwrap();
    for err in [
        slopvac_terms::TermsFile::load(&path).unwrap_err(),
        slopvac_terms::Blocklist::load(&path).unwrap_err(),
        slopvac_terms::TermsDoc::open(&path)
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert!(
            matches!(
                err,
                TermsError::TooLarge {
                    code: "terms-file-too-large",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(!err.to_string().contains("terms-file-too-large"), "{err}");
        assert!(err.to_string().contains(" is larger than "), "{err}");
    }
}

#[test]
fn a_document_one_byte_over_the_cap_is_refused_by_the_casing_check() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::File::create(dir.path().join("big.md"))
        .unwrap()
        .set_len(slopvac_fs::MAX_DOCUMENT_BYTES + 1)
        .unwrap();
    let m = slopvac_terms::cli::command()
        .try_get_matches_from(["terms", "check", "big.md"])
        .unwrap();
    let err = slopvac_terms::cli::run(&m, dir.path(), &mut Vec::new()).unwrap_err();
    assert!(
        err.to_string().starts_with("[document-too-large] "),
        "{err}"
    );
}

fn guid_found(text: &str) -> Vec<String> {
    TermSet::new([term("GUID"), term("Redis")])
        .check_casing(text, &[])
        .into_iter()
        .map(|f| f.found)
        .collect()
}

#[rstest]
#[case::guides("Read the guides before you start.")]
#[case::guidance("Follow the guidance.")]
#[case::guideline("Follow the guideline.")]
#[case::canonical("A GUID, two GUIDs and the GUID's owner.")]
#[case::es_plural_in_canonical_case("Two Redises run.")]
fn whole_words_only_gives_no_finding(#[case] text: &str) {
    assert!(guid_found(text).is_empty(), "{text}");
}

#[rstest]
#[case::lower("Pass the guid.", "guid")]
#[case::title("Pass the Guid.", "Guid")]
#[case::plural("Pass the guids.", "guid")]
#[case::es_plural("Two redises run.", "redis")]
fn a_wrong_case_whole_word_is_a_finding(#[case] text: &str, #[case] want: &str) {
    assert_eq!(guid_found(text), [want]);
}

#[test]
fn a_too_large_error_with_the_catalog_code_reads_as_the_terms_file_error() {
    let error = TermsError::TooLarge {
        code: slopvac_terms::file_too_large_code(),
        path: "t.toml".to_owned(),
        cap: 7,
    };
    assert_eq!(error.to_string(), "t.toml is larger than 7 bytes");
}

/// A refusal carries where the problem is as data, and its text quotes nothing the file holds
/// (policies section 1.7).
mod refusal_location {
    use super::*;

    const SENTINEL: &str = "Sentinelco";

    fn terms(text: &str) -> TermsError {
        TermsFile::parse("terms.toml", text).unwrap_err()
    }

    fn assert_unquoted(e: &TermsError) {
        assert!(!e.to_string().contains(SENTINEL), "{e:?}");
    }

    #[rstest]
    #[case::syntax("schema_version = 3\nterms = [{ term = \"Sentinelco\" \n", (2, 31))]
    #[case::value(
        "schema_version = 3\nterms = [{ term = \"a\", variants = \"Sentinelco\" }]\n",
        (2, 35)
    )]
    fn a_parse_error_keeps_the_parser_position(#[case] text: &str, #[case] want: (usize, usize)) {
        let e = terms(text);
        assert!(
            matches!(e, TermsError::Parse { at: Some(at), .. } if at == want),
            "{e:?}"
        );
        assert_unquoted(&e);
    }

    #[rstest]
    #[case::json(
        "json",
        "{\"schema_version\": 3,\n \"entries\": [\"Sentinelco\"]}",
        Some(2)
    )]
    #[case::yaml("yaml", "schema_version: 3\nentries: Sentinelco\n", Some(2))]
    #[case::toml("toml", "schema_version = 3\nentries = \"Sentinelco\"\n", Some(2))]
    fn a_blocklist_parse_error_keeps_the_line(
        #[case] format: &str,
        #[case] text: &str,
        #[case] line: Option<usize>,
    ) {
        let e = Blocklist::parse("b", format, text).unwrap_err();
        let TermsError::Parse { at, .. } = &e else {
            panic!("a parse error: {e:?}");
        };
        assert_eq!(at.map(|(l, _)| l), line);
        assert_unquoted(&e);
    }

    #[test]
    fn a_duplicate_term_keeps_its_number() {
        let e = terms(
            "schema_version = 3\nterms = [{ term = \"Sentinelco\" }, { term = \"Sentinelco\" }]\n",
        );
        assert!(
            matches!(
                e,
                TermsError::Entry {
                    number: Some(2),
                    problem: EntryProblem::Duplicate,
                    ..
                }
            ),
            "{e:?}"
        );
        assert_unquoted(&e);
    }

    #[rstest]
    #[case::top_level("schema_version = 3\nSentinelco = 1\nterms = []\n", None)]
    #[case::in_an_entry(
        "schema_version = 3\nterms = [{ term = \"a\" }, { term = \"b\", Sentinelco = 1 }]\n",
        Some("terms[2]")
    )]
    fn an_unknown_key_keeps_its_entry(#[case] text: &str, #[case] parent: Option<&str>) {
        let e = terms(text);
        let TermsError::UnknownKey { parent: got, .. } = &e else {
            panic!("an unknown key: {e:?}");
        };
        assert_eq!(got.as_deref(), parent);
        assert_unquoted(&e);
    }

    #[test]
    fn a_blank_term_names_the_term_field_and_quotes_no_value() {
        let e = TermsFile::parse("t.toml", "schema_version = 3\n[[terms]]\nterm = \" \"\n")
            .unwrap_err();
        assert_eq!(e.to_string(), "t.toml: entry 1 has an empty `term`");
    }

    #[test]
    fn a_blocklist_without_entries_names_none_of_its_keys() {
        let e =
            Blocklist::parse("b.toml", "toml", "schema_version = 3\nSentinelco = 1\n").unwrap_err();
        assert!(
            matches!(
                e,
                TermsError::Parse {
                    at: None,
                    problem: ParseProblem::MissingEntriesArray,
                    ..
                }
            ),
            "{e:?}"
        );
        assert_unquoted(&e);
    }
}

/// A sentinel that stands for document text: no rendering of an error may hold it.
const SENTINEL: &str = "SENTINEL-DOC-TEXT";

#[test]
fn a_blocklist_schema_version_value_is_never_shown() {
    for (format, text) in [
        (
            "toml",
            format!("schema_version = \"{SENTINEL}\"\nentries = []\n"),
        ),
        (
            "json",
            format!(r#"{{"schema_version":"{SENTINEL}","entries":[]}}"#),
        ),
    ] {
        let e = Blocklist::parse("b", format, &text).unwrap_err();
        assert!(
            matches!(e, TermsError::SchemaVersion { .. }),
            "{format}: {e}"
        );
        let shown = e.to_string();
        assert!(shown.contains("`schema_version`"), "{shown}");
        assert!(shown.contains("expected the integer 3"), "{shown}");
        assert!(!shown.contains(SENTINEL), "{shown}");
        assert!(!format!("{e:?}").contains(SENTINEL), "{e:?}");
    }
    // A number above the supported one is also reported by field and range only.
    let newer =
        Blocklist::parse("b.toml", "toml", "schema_version = 987654\nentries = []\n").unwrap_err();
    assert!(!newer.to_string().contains("987654"), "{newer}");
    assert!(!format!("{newer:?}").contains("987654"), "{newer:?}");
}

#[test]
fn debug_redacts_the_same_text_as_display() {
    let raw = format!("{SENTINEL}-raw");
    let errors = [
        TermsError::SchemaVersion {
            path: "p".into(),
            found: raw.clone(),
        },
        TermsError::UnknownKey {
            path: "p".into(),
            key: raw.clone(),
            parent: Some("terms[3]".into()),
        },
        TermsError::Entry {
            path: "p".into(),
            message: raw,
            number: Some(2),
            problem: EntryProblem::Other,
        },
    ];
    for e in errors {
        for shown in [format!("{e}"), format!("{e:?}"), format!("{e:#?}")] {
            assert!(!shown.contains(SENTINEL), "{shown}");
        }
    }
}

/// `serde_json` reports column 0 at the end of input right after a newline. Both public
/// parsers show the one-based position instead.
#[test]
fn a_json_error_at_the_end_of_input_is_never_column_zero() {
    let blocklist = Blocklist::parse("b", "json", "{\n").unwrap_err();
    let cspell =
        slopvac_terms::import::parse("c.json", slopvac_terms::import::Source::Cspell, "{\n")
            .unwrap_err();
    for e in [blocklist, cspell] {
        assert!(
            matches!(
                e,
                TermsError::Parse {
                    at: Some((2, 1)),
                    ..
                }
            ),
            "{e:?}"
        );
        assert!(!e.to_string().contains("column 0"), "{e}");
    }
}

#[test]
fn a_terms_file_reads_its_patterns_in_file_order() {
    let text = "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = 'ACME-\\d+'\ndescription = \"Acme standards\"\n\n[[patterns]]\npattern = 'OPS-\\d+'\n";
    let file = TermsFile::parse("t.toml", text).unwrap();
    assert_eq!(
        file.patterns,
        [
            TermPattern {
                pattern: r"ACME-\d+".into(),
                description: Some("Acme standards".into()),
            },
            TermPattern {
                pattern: r"OPS-\d+".into(),
                description: None,
            },
        ]
    );
}

#[rstest]
#[case::blank("[[patterns]]\npattern = ' '\n", 1, EntryProblem::PatternEmpty)]
#[case::repeated(
    "[[patterns]]\npattern = 'A-1'\n[[patterns]]\npattern = 'A-1'\n",
    2,
    EntryProblem::PatternDuplicate
)]
fn a_bad_pattern_entry_is_refused_by_its_place(
    #[case] patterns: &str,
    #[case] number: usize,
    #[case] problem: EntryProblem,
) {
    let text = format!("schema_version = 3\nterms = []\n{patterns}");
    let e = TermsFile::parse("t.toml", &text).unwrap_err();
    assert_eq!(entry_problem(&e), Some((number, problem)));
}

#[test]
fn a_file_holds_the_cap_of_patterns_and_is_refused_at_the_first_past_it() {
    let file = |n: usize| -> String {
        std::iter::once("schema_version = 3\nterms = []\n".to_owned())
            .chain((1..=n).map(|i| format!("[[patterns]]\npattern = 'A-{i}'\n")))
            .collect()
    };
    let at_the_cap = TermsFile::parse("t.toml", &file(MAX_TERM_PATTERNS)).unwrap();
    assert_eq!(at_the_cap.patterns.len(), MAX_TERM_PATTERNS);
    let e = TermsFile::parse("t.toml", &file(MAX_TERM_PATTERNS + 1)).unwrap_err();
    assert_eq!(
        entry_problem(&e),
        Some((MAX_TERM_PATTERNS + 1, EntryProblem::PatternLimit))
    );
}

#[test]
fn an_unknown_key_of_a_pattern_names_its_entry() {
    let text = "schema_version = 3\nterms = []\n[[patterns]]\npattern = 'A-1'\nflags = 'i'\n";
    let e = TermsFile::parse("t.toml", text).unwrap_err();
    assert!(
        matches!(e, TermsError::UnknownKey { key, parent: Some(p), .. }
        if key == "patterns[1].flags" && p == "patterns[1]")
    );
}

/// A term of more than one word takes no plural ending in the casing check: `Cloud runs` is a
/// noun and a verb, not the plural of `Cloud Run` (bead slopvac-8l4.23.177.128). The bare and
/// the possessive forms still match.
#[test]
fn a_multi_word_term_takes_no_plural_ending() {
    let terms = TermSet::new([term("Cloud Run"), term("Zephyr")]);
    let found = |text: &str| -> Vec<String> {
        terms
            .check_casing(text, &[])
            .into_iter()
            .map(|f| f.found)
            .collect()
    };
    assert_eq!(found("zephyr Cloud runs on Zephyr."), ["zephyr"]);
    assert_eq!(found("The Cloud run failed."), ["Cloud run"]);
    assert_eq!(found("The Cloud run's logs."), ["Cloud run"]);
}
