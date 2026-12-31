//! Inline directives for documents without front matter, through the public interface.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::NoPresets;
use rstest::rstest;
use serde_json::{Value, json};
use slopvac_config::directives::{find, read};
use slopvac_config::frontmatter::Policy;
use slopvac_config::{Code, ConfigLayer, Inputs, load};
use std::num::NonZeroUsize;
use std::path::Path;

fn default_policy() -> Policy {
    Policy {
        enabled: true,
        allow: vec!["genre".into(), "locale".into(), "terms".into()],
    }
}

fn allow_all() -> Policy {
    Policy {
        enabled: true,
        allow: [
            "genre",
            "profile",
            "locale",
            "thresholds",
            "categories",
            "rules",
            "rule_thresholds",
            "terms",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect(),
    }
}

#[test]
fn each_comment_style_sets_fields_with_document_positions() {
    let cases = [
        (
            "guide.md",
            "Title\n\n<!-- slopvac: genre=how-to locale=en-GB -->\n",
            3,
            15,
        ),
        (
            "guide.rst",
            "Title\n=====\n\n.. slopvac: genre=how-to locale=en-GB\n",
            4,
            13,
        ),
        (
            "notes.txt",
            "# slopvac: genre=how-to locale=en-GB\ntext\n",
            1,
            12,
        ),
        (
            "main.rs",
            "fn main() {}\n// slopvac: genre=how-to locale=en-GB\n",
            2,
            13,
        ),
        ("lib.c", "/* slopvac: genre=how-to locale=en-GB */\n", 1, 13),
        (
            "query.sql",
            "-- slopvac: genre=how-to locale=en-GB\n",
            1,
            13,
        ),
    ];
    for (file, doc, line, col) in cases {
        let out = read(doc, file, &default_policy());
        assert_eq!(out.diagnostics, [], "{file}");
        let paths: Vec<_> = out.settings.iter().map(|s| s.path.join(".")).collect();
        assert_eq!(paths, ["genre", "locale"], "{file}");
        assert_eq!(out.settings[0].value, json!("how-to"), "{file}");
        assert_eq!(out.settings[1].value, json!("en-GB"), "{file}");
        let s = &out.settings[0].source;
        assert_eq!(
            (s.layer, s.line, s.column),
            (
                ConfigLayer::Directive,
                NonZeroUsize::new(line),
                NonZeroUsize::new(col)
            ),
            "{file}"
        );
    }
}

#[test]
fn a_comment_style_only_counts_in_the_documents_that_use_it() {
    assert_eq!(find("# slopvac: locale=en-GB\n", "README.md"), []);
    assert_eq!(find("<!-- slopvac: locale=en-GB -->\n", "notes.txt"), []);
    assert_eq!(find(".. slopvac: locale=en-GB\n", "notes.md"), []);
    assert_eq!(find("<!-- slopvac: locale=en-GB\n", "a.md"), []);
    assert_eq!(find("<!-- note: slopvac: locale=en-GB -->\n", "a.md"), []);
}

#[test]
fn dotted_keys_quotes_and_lists_set_nested_fields() {
    let doc = "<!-- slopvac: thresholds.min_score=60 rules.core:no-dash=off terms.allow=colour,slopvac profile=\"relaxed\" -->\n";
    let out = read(doc, "a.md", &allow_all());
    assert_eq!(out.diagnostics, []);
    let got: Vec<_> = out
        .settings
        .iter()
        .map(|s| (s.path.join("."), s.value.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("thresholds.min_score".to_owned(), json!(60)),
            ("rules.core:no-dash".to_owned(), json!("off")),
            ("terms.allow".to_owned(), json!(["colour", "slopvac"])),
            ("profile.name".to_owned(), json!("relaxed")),
        ]
    );
    assert_eq!(out.settings[0].source.column, NonZeroUsize::new(26));
}

/// Under `rules` and `rule_thresholds` the rest of a dotted key is one rule id, dots and all
/// (`docs/contract/config.md`, section 4).
#[rstest]
#[case::rules(
    "rules.core:ai-tells-structure.blanket-universal-density=off",
    json!("off")
)]
#[case::rule_thresholds(
    "rule_thresholds.core:ai-tells-structure.blanket-universal-density=2",
    json!(2)
)]
fn a_rule_map_key_keeps_the_dots_of_its_rule_id(#[case] pair: &str, #[case] value: Value) {
    let out = read(&format!("<!-- slopvac: {pair} -->\n"), "a.md", &allow_all());
    assert_eq!(out.diagnostics, []);
    let got: Vec<_> = out
        .settings
        .iter()
        .map(|s| (s.path.clone(), s.value.clone()))
        .collect();
    let (key, _) = pair.split_once('=').unwrap();
    let (head, id) = key.split_once('.').unwrap();
    assert_eq!(got, [(vec![head.to_owned(), id.to_owned()], value)]);
}

#[test]
fn a_field_outside_the_allow_list_is_an_error_at_its_key() {
    let doc = "intro\n<!-- slopvac: locale=en-GB rules.core:no-dash=off -->\n";
    let out = read(doc, "a.md", &default_policy());
    assert_eq!(out.settings, []);
    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    assert_eq!(d.code, Code::FrontmatterFieldDenied);
    assert_eq!(d.location(doc), (2, 28));
    assert_eq!(&doc[d.span.clone()], "rules");
    assert!(d.message.contains("inline directive"), "{}", d.message);
}

#[test]
fn an_unknown_key_a_bad_value_and_an_empty_directive_are_errors_with_positions() {
    let doc = "<!-- slopvac: contexts=code -->\n<!-- slopvac: locale=fr -->\n<!-- slopvac: -->\n";
    let out = read(doc, "a.md", &default_policy());
    let found: Vec<_> = out
        .diagnostics
        .iter()
        .map(|d| (d.code, d.location(doc)))
        .collect();
    assert_eq!(
        found,
        [
            (Code::UnknownKey, (1, 15)),
            (Code::InvalidValue, (2, 22)),
            (Code::MissingKey, (3, 14)),
        ]
    );
}

#[test]
fn a_later_directive_wins_and_both_stay_in_the_history() {
    let doc = "<!-- slopvac: locale=en-US -->\n<!-- slopvac: locale=en-GB -->\n";
    let out = read(doc, "a.md", &default_policy());
    assert_eq!(out.settings.len(), 2);
    assert_eq!(out.settings[1].value, json!("en-GB"));
    assert_eq!(out.settings[1].source.line, NonZeroUsize::new(2));
}

#[test]
fn disabled_front_matter_turns_directives_off_too() {
    let policy = Policy {
        enabled: false,
        allow: vec![],
    };
    let out = read("<!-- slopvac: locale=fr -->\n", "a.md", &policy);
    assert_eq!((out.settings.len(), out.diagnostics.len()), (0, 0));
}

#[test]
fn directives_sit_above_front_matter_and_below_flags() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\nlocale = \"en-US\"\n",
    )
    .unwrap();
    let cfg = load(&root.join("slopvac.toml"), &NoPresets).unwrap();
    let policy = Policy::from_config(&cfg);
    let front = slopvac_config::frontmatter::read(
        "---\nslopvac:\n  v: 3\n  locale: und\n---\n",
        "a.md",
        &policy,
    );
    let dirs = read("<!-- slopvac: locale=en-GB -->\n", "a.md", &policy);
    let cli = [slopvac_config::Setting::bare(
        ConfigLayer::Cli,
        &["locale"],
        json!("en-US"),
    )];
    let inputs = |cli: &'static [slopvac_config::Setting]| Inputs {
        presets: &NoPresets,
        front_matter: &front.settings,
        directives: &dirs.settings,
        cli,
        env: &[],
    };
    let r = cfg.resolve(Path::new("a.md"), &inputs(&[]));
    assert_eq!(r.get(&["locale"]), Some(&json!("en-GB")));
    assert_eq!(
        r.source(&["locale"]).map(|s| s.layer),
        Some(ConfigLayer::Directive)
    );
    drop(cli);
}

fn found(doc: &str, file: &str) -> usize {
    find(doc, file).len()
}

#[test]
fn markdown_code_blocks_are_examples_not_directives() {
    let directive = "<!-- slopvac: locale=en-GB -->\n";
    let cases = [
        ("backtick fence", format!("```\n{directive}```\n"), 0),
        ("tilde fence", format!("~~~\n{directive}~~~\n"), 0),
        ("info string", format!("```markdown\n{directive}```\n"), 0),
        (
            "longer closing fence",
            format!("```\n{directive}`````\n{directive}"),
            1,
        ),
        (
            "shorter fence does not close",
            format!("````\n```\n{directive}````\n{directive}"),
            1,
        ),
        ("indented code", format!("    {directive}"), 0),
        ("tab indented code", format!("\t{directive}"), 0),
        (
            "inline code",
            "`<!-- slopvac: locale=en-GB -->`\n".to_owned(),
            0,
        ),
        (
            "after a closed fence",
            format!("```\ncode\n```\n{directive}"),
            1,
        ),
        ("plain", directive.to_owned(), 1),
    ];
    for (name, doc, want) in cases {
        assert_eq!(found(&doc, "a.md"), want, "{name}");
    }
}

#[test]
fn html_raw_elements_hold_text_not_directives() {
    let d = "<!-- slopvac: locale=en-GB -->\n";
    assert_eq!(found(&format!("<pre>\n{d}</pre>\n"), "a.html"), 0);
    assert_eq!(found(&format!("<script>\n{d}</script>\n{d}"), "a.html"), 1);
}

#[test]
fn restructuredtext_literal_blocks_hold_text_not_directives() {
    let d = ".. slopvac: locale=en-GB\n";
    let cases = [
        ("literal block", format!("Example::\n\n    {d}\n"), 0),
        ("code-block", format!(".. code-block:: rst\n\n   {d}\n"), 0),
        (
            "after the block",
            format!("Example::\n\n    code\n\n{d}"),
            1,
        ),
        ("plain", d.to_owned(), 1),
    ];
    for (name, doc, want) in cases {
        assert_eq!(found(&doc, "a.rst"), want, "{name}");
    }
}

#[test]
fn multi_line_strings_in_code_hold_data_not_directives() {
    let cases = [
        (
            "python docstring",
            "\"\"\"\n# slopvac: locale=fr\n\"\"\"\n",
            "a.py",
            0,
        ),
        (
            "single line docstring",
            "\"\"\"doc\"\"\"\n# slopvac: locale=en-GB\n",
            "a.py",
            1,
        ),
        (
            "after a docstring",
            "\"\"\"\ntext\n\"\"\"\n# slopvac: locale=en-GB\n",
            "a.py",
            1,
        ),
        (
            "template literal",
            "const s = `\n// slopvac: locale=fr\n`;\n",
            "a.js",
            0,
        ),
        (
            "comment with one backtick",
            "// it`s fine\n// slopvac: locale=en-GB\n",
            "a.js",
            1,
        ),
    ];
    for (name, doc, file, want) in cases {
        assert_eq!(found(doc, file), want, "{name}");
    }
}

#[test]
fn a_directive_in_an_example_does_not_change_the_settings() {
    let doc = "```\n<!-- slopvac: locale=fr -->\n```\n<!-- slopvac: locale=en-GB -->\n";
    let out = read(doc, "a.md", &default_policy());
    assert_eq!(out.diagnostics, []);
    assert_eq!(out.settings.len(), 1);
    assert_eq!(out.settings[0].source.line, NonZeroUsize::new(4));
}

#[test]
fn a_directive_can_pick_the_genre_that_supplies_the_chain() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let cfg = load(&root.join("slopvac.toml"), &Genres).unwrap();
    let policy = Policy::from_config(&cfg);
    let dirs = read("<!-- slopvac: genre=reference -->\n", "a.md", &policy);
    let r = cfg.resolve(
        Path::new("a.md"),
        &Inputs {
            presets: &Genres,
            front_matter: &[],
            directives: &dirs.settings,
            cli: &[],
            env: &[],
        },
    );
    assert_eq!(r.get(&["locale"]), Some(&json!("en-GB")));
}

struct Genres;

impl slopvac_config::Presets for Genres {
    fn style(&self, _name: &str) -> Option<Vec<slopvac_config::Setting>> {
        None
    }

    fn genre_chain(&self, name: &str) -> Vec<Vec<slopvac_config::Setting>> {
        if name == "reference" {
            vec![vec![slopvac_config::Setting::bare(
                ConfigLayer::Genre,
                &["locale"],
                json!("en-GB"),
            )]]
        } else {
            Vec::new()
        }
    }

    fn plugin_config(&self, _name: &str) -> Option<slopvac_config::PluginFile> {
        None
    }
}
#[test]
fn rust_raw_strings_character_literals_and_lifetimes_do_not_confuse_the_scan() {
    let cases = [
        (
            "raw string",
            "let s = r#\"\n// slopvac: locale=fr\n\"#;\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "raw string with hashes inside",
            "let s = r##\"a\"#b\n// slopvac: locale=fr\n\"##;\n",
            0,
        ),
        (
            "byte raw string",
            "let s = br#\"\n// slopvac: locale=fr\n\"#;\n",
            0,
        ),
        (
            "string spanning lines",
            "let s = \"a\n// slopvac: locale=fr\nb\";\n",
            0,
        ),
        (
            "quote character literal",
            "let q = '\"';\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "escaped character literal",
            "let q = '\\'';\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "lifetime",
            "fn f<'a>(x: &'a str) {}\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "nested block comment",
            "/* a /* b */ // slopvac: locale=fr */\n",
            0,
        ),
        (
            "identifier ending in r",
            "let bar = 1;\n// slopvac: locale=en-GB\n",
            1,
        ),
    ];
    for (name, doc, want) in cases {
        assert_eq!(found(doc, "lib.rs"), want, "{name}");
    }
}

#[test]
fn javascript_strings_and_templates_do_not_hide_or_fake_comments() {
    let cases = [
        (
            "backtick in a string",
            "const s = \"`\";\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "backtick in a comment",
            "// don`t\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "template literal",
            "const s = `\n// slopvac: locale=fr\n`;\n// slopvac: locale=en-GB\n",
            1,
        ),
        (
            "template with an expression",
            "const s = `a ${ \"`\" } b\n// slopvac: locale=fr\n`;\n",
            0,
        ),
        (
            "nested template",
            "const s = `a ${ `b` } c\n// slopvac: locale=fr\n`;\n",
            0,
        ),
        (
            "escaped backtick",
            "const s = `a \\` b\n// slopvac: locale=fr\n`;\n",
            0,
        ),
        (
            "single quote in a string",
            "const s = \"it's\";\n// slopvac: locale=en-GB\n",
            1,
        ),
    ];
    for (name, doc, want) in cases {
        assert_eq!(found(doc, "a.ts"), want, "{name}");
    }
    assert_eq!(
        found("const s = `\n// slopvac: locale=fr\n`;\n", "main.go"),
        0
    );
}

#[test]
fn python_strings_and_apostrophes_do_not_hide_or_fake_comments() {
    let cases = [
        ("docstring", "\"\"\"\n# slopvac: locale=fr\n\"\"\"\n", 0),
        (
            "single quoted triple",
            "'''\n# slopvac: locale=fr\n'''\n",
            0,
        ),
        (
            "apostrophe in a comment",
            "# don't\n# slopvac: locale=en-GB\n",
            1,
        ),
        ("hash in a string", "x = '#'\n# slopvac: locale=en-GB\n", 1),
        (
            "after a docstring",
            "\"\"\"doc\n\"\"\"\n# slopvac: locale=en-GB\n",
            1,
        ),
    ];
    for (name, doc, want) in cases {
        assert_eq!(found(doc, "a.py"), want, "{name}");
    }
}

#[test]
fn a_directive_must_be_the_first_thing_on_its_line() {
    assert_eq!(found("x = 1 // slopvac: locale=en-GB\n", "a.rs"), 0);
    assert_eq!(found("    // slopvac: locale=en-GB\n", "a.rs"), 1);
    assert_eq!(found("x = 1  # slopvac: locale=en-GB\n", "a.py"), 0);
}

#[test]
fn block_comment_directives_stop_before_the_closing_marker() {
    let out = read(
        "/* slopvac: locale=en-GB */\nint x;\n",
        "a.c",
        &default_policy(),
    );
    assert_eq!(out.diagnostics, []);
    assert_eq!(out.settings[0].value, json!("en-GB"));
    assert_eq!(found("/* slopvac: locale=en-GB\n */\n", "a.c"), 1);
}

#[test]
fn comments_inside_template_interpolations_and_escaped_triple_quotes_are_handled() {
    let cases = [
        (
            "comment with a backtick in an interpolation",
            "const s = `a ${ x /* ` */ } b\n// slopvac: locale=fr\n`;\n",
            "a.js",
            0,
        ),
        (
            "line comment with a brace in an interpolation",
            "const s = `${ a // }\n}\n// slopvac: locale=fr\n`;\n",
            "a.js",
            0,
        ),
        (
            "escaped triple double quote",
            "\"\"\"a \\\"\"\" b\n# slopvac: locale=fr\n\"\"\"\n",
            "a.py",
            0,
        ),
        (
            "escaped triple single quote",
            "'''a \\''' b\n# slopvac: locale=fr\n'''\n",
            "a.py",
            0,
        ),
        (
            "code after a real close",
            "\"\"\"a\"\"\"\n# slopvac: locale=en-GB\n",
            "a.py",
            1,
        ),
        (
            "rust escaped quote then string",
            "let q = '\\''; let s = \"x\";\n// slopvac: locale=en-GB\n",
            "a.rs",
            1,
        ),
        (
            "rust unicode escape",
            "let c = '\\u{1F600}';\n// slopvac: locale=en-GB\n",
            "a.rs",
            1,
        ),
        (
            "go raw string has no escapes",
            "const s = `a \\`\n// slopvac: locale=en-GB\n",
            "a.go",
            1,
        ),
        (
            "go raw string",
            "const s = `\n// slopvac: locale=fr\n`\n",
            "a.go",
            0,
        ),
        ("shell", "echo '#'\n# slopvac: locale=en-GB\n", "a.sh", 1),
        ("lua", "x = 1\n-- slopvac: locale=en-GB\n", "a.lua", 1),
        (
            "build file by name",
            "# slopvac: locale=en-GB\n",
            "Rakefile",
            1,
        ),
    ];
    for (name, doc, file, want) in cases {
        assert_eq!(found(doc, file), want, "{name}");
    }
}
#[test]
fn regressions_that_the_first_scanner_failed() {
    let cases = [
        // A comment inside `${ … }` holds both a brace and a backtick; neither ends anything.
        (
            "brace and backtick in an interpolation comment",
            "const s = `a ${ x /* } ` */ y } b\n// slopvac: locale=fr\n`;\n",
            "a.js",
            0,
        ),
        // The template ends after the interpolation, so the next comment is real.
        (
            "real comment after a template with a commented backtick",
            "const s = `${ a /* ` */ }`;\n// slopvac: locale=en-GB\n",
            "a.js",
            1,
        ),
        // Two `'\''` literals and a string that holds an apostrophe, with no separator.
        (
            "adjacent character literals",
            "m!('\\'''\\''\"'\");\n// slopvac: locale=en-GB\n",
            "a.rs",
            1,
        ),
        // A line comment inside `${ … }` holds a backtick; the template still ends at its own.
        (
            "backtick in an interpolation line comment",
            "const s = `${ x // `\n }`;\n// slopvac: locale=en-GB\n",
            "a.js",
            1,
        ),
        // SConstruct is Python; its docstring is data.
        (
            "build file docstring",
            "\"\"\"\n# slopvac: locale=fr\n\"\"\"\n",
            "SConstruct",
            0,
        ),
        (
            "build file comment",
            "# slopvac: locale=en-GB\n",
            "SConstruct",
            1,
        ),
    ];
    for (name, doc, file, want) in cases {
        assert_eq!(found(doc, file), want, "{name}");
    }
}

/// One directive line of 31 bytes that sets one setting.
const LOCALE_LINE: &str = "<!-- slopvac: locale=en-GB -->\n";

/// The refusal of a document: no settings and one `InvalidValue` that states the limit.
fn assert_refused(doc: &str, cap: usize) {
    let read = read(doc, "doc.md", &default_policy());
    assert_eq!(read.settings, Vec::new());
    let codes: Vec<Code> = read.diagnostics.iter().map(|d| d.code).collect();
    assert_eq!(codes, [Code::InvalidValue]);
    assert_eq!(
        read.diagnostics[0].message,
        format!("the list holds more than {cap} entries")
    );
}

#[test]
fn directives_past_the_cap_that_grows_with_the_document_are_refused() {
    // 1 100 lines of 31 bytes make 34 100 bytes, so the cap is 1024 + 34 100 / 32 = 2 089. The
    // lines hold 1 100 directives and 1 100 settings, which is 2 200 units.
    assert_refused(&LOCALE_LINE.repeat(1_100), 2_089);
}

#[test]
fn the_same_directives_in_a_longer_document_stay_under_the_cap() {
    // The 1 100 lines of the test above, then 20 000 bytes of text: the cap is
    // 1024 + 54 100 / 32 = 2 714, above the 2 200 units.
    let doc = format!("{}{}", LOCALE_LINE.repeat(1_100), "x".repeat(20_000));
    let read = read(&doc, "doc.md", &default_policy());
    assert_eq!(read.diagnostics, Vec::new());
    assert_eq!(read.settings.len(), 1_100);
}

#[test]
fn a_repeated_key_counts_each_time_it_is_written() {
    // One directive of 3 000 pairs of the same key sets one setting, but it allocates 3 000
    // pairs. The text is 14 + 3 000 * 13 + 5 = 39 019 bytes, so the cap is
    // 1024 + 39 019 / 32 = 2 243.
    let doc = format!("<!-- slopvac: {} -->\n", "locale=en-GB ".repeat(3_000));
    assert_refused(&doc, 2_243);
}

/// The markers of a steering block, `slopvac:begin` and `slopvac:end`, are no directive: a
/// comment whose body is exactly one of them is exempt (docs/contract/config.md, inline
/// directives).
#[rstest]
#[case::html_begin("<!-- slopvac:begin -->\n", "AGENTS.md")]
#[case::html_end("<!-- slopvac:end -->\n", "AGENTS.md")]
#[case::rst_comment(".. slopvac:begin\n", "notes.rst")]
#[case::source_comment("# slopvac:begin\n", "a.py")]
#[case::text_file("# slopvac:begin\n", "notes.txt")]
fn a_steering_block_marker_is_no_directive(#[case] doc: &str, #[case] file: &str) {
    assert_eq!(find(doc, file), []);
}

#[rstest]
#[case::begin("<!-- slopvac:begin -->\n")]
#[case::end("<!-- slopvac:end -->\n")]
#[case::padded("<!--  slopvac:begin  -->\n")]
#[case::managed_by_setup("<!-- slopvac:managed; slopvac setup rewrites this file -->\n")]
#[case::managed_by_init(
    "<!-- slopvac:managed; slopvac init or slopvac setup rewrites this file -->\n"
)]
fn a_steering_marker_gives_no_directive_and_no_diagnostic(#[case] doc: &str) {
    let read = read(doc, "AGENTS.md", &default_policy());
    assert_eq!(read.diagnostics, Vec::new());
    assert_eq!(read.settings, Vec::new());
}

/// Every other `slopvac:` comment is read as it is on main: one with no space after the colon
/// is a directive, and a key that is no setting is reported.
#[rstest]
#[case::marker_with_a_suffix("<!-- slopvac:beginx -->\n")]
#[case::unknown_key("<!-- slopvac:disable=true -->\n")]
fn a_mistyped_directive_with_no_space_is_still_reported(#[case] doc: &str) {
    assert_eq!(find(doc, "doc.md").len(), 1);
    let read = read(doc, "doc.md", &default_policy());
    let codes: Vec<Code> = read.diagnostics.iter().map(|d| d.code).collect();
    assert_eq!(codes, [Code::UnknownKey]);
    assert_eq!(read.settings, Vec::new());
}

/// Only the two `slopvac:managed` lines that `init` and `setup` write are markers
/// (`crates/slopvac-agents/src/managed.rs`). Any other `managed` comment is read as a directive,
/// so a setting hidden after the marker word is reported, not dropped.
#[rstest]
#[case::bare("<!-- slopvac:managed -->\n")]
#[case::no_separator("<!-- slopvac:managed disable=no-hedging -->\n")]
#[case::setting_after_the_note("<!-- slopvac:managed; disable=no-hedging -->\n")]
#[case::marker_with_a_tail(
    "<!-- slopvac:managed; slopvac setup rewrites this file locale=en-GB -->\n"
)]
fn a_managed_comment_that_no_command_writes_is_read_as_a_directive(#[case] doc: &str) {
    assert_eq!(find(doc, "SKILL.md").len(), 1);
    let read = read(doc, "SKILL.md", &default_policy());
    assert_ne!(read.diagnostics, Vec::new());
    assert_eq!(read.settings, Vec::new());
}

/// White space after `slopvac:` is optional (docs/contract/config.md, inline directives).
#[test]
fn a_directive_with_no_space_after_the_colon_sets_its_field() {
    let read = read(
        "<!-- slopvac:locale=en-GB -->\n",
        "doc.md",
        &default_policy(),
    );
    assert_eq!(read.diagnostics, Vec::new());
    let settings: Vec<(Vec<String>, serde_json::Value)> = read
        .settings
        .into_iter()
        .map(|s| (s.path, s.value))
        .collect();
    assert_eq!(settings, [(vec!["locale".to_owned()], json!("en-GB"))]);
}

#[test]
fn a_steering_marker_with_extra_text_is_not_exempt() {
    let doc = "<!-- slopvac:begin foo -->\n";
    assert_eq!(find(doc, "doc.md").len(), 1);
    let read = read(doc, "doc.md", &default_policy());
    assert_ne!(read.diagnostics, Vec::new());
}

/// The message of a refusal at `cap`.
fn limit(cap: usize) -> String {
    format!("the list holds more than {cap} entries")
}

/// The one diagnostic of `doc`, when the directives are refused.
fn refusal(doc: &str) -> Option<String> {
    let read = read(doc, "doc.md", &default_policy());
    match read.diagnostics.as_slice() {
        [d] if d.code == Code::InvalidValue => Some(d.message.clone()),
        _ => None,
    }
}

#[test]
fn a_document_of_markers_only_past_the_cap_is_refused() {
    // 3 000 lines of 18 bytes make 54 000 bytes, so the cap is 1024 + 1 687 = 2 711 units, and
    // the lines are 3 000 directives.
    let doc = "<!-- slopvac: -->\n".repeat(3_000);
    assert_eq!(refusal(&doc), Some(limit(2_711)));
}

#[test]
fn one_pair_with_very_many_list_items_is_refused() {
    // 3 000 items `a` make a value of 5 999 bytes. The line is 14 + 12 + 5 999 + 5 = 6 030 bytes,
    // so the cap is 1024 + 188 = 1 212 units, and the items past the first cost one each.
    let items = vec!["a"; 3_000].join(",");
    let doc = format!("<!-- slopvac: terms.allow={items} -->\n");
    assert_eq!(refusal(&doc), Some(limit(1_212)));
}

#[test]
fn a_key_nested_past_the_depth_limit_is_refused_in_a_small_document() {
    // The line is 38 bytes, so the cap is 1 025 units, far above the cost of the key; the
    // nine segments are one past the limit.
    let doc = "<!-- slopvac: a.b.c.d.e.f.g.h.i=1 -->\n";
    assert_eq!(refusal(doc), Some(limit(1_025)));
}

#[test]
fn a_key_of_thousands_of_segments_is_refused() {
    // 20 000 segments `a` make a key of 39 999 bytes. The line is 14 + 39 999 + 2 + 5 = 40 020
    // bytes, so the cap is 1024 + 1 250 = 2 274 units.
    let key = vec!["a"; 20_000].join(".");
    let doc = format!("<!-- slopvac: {key}=1 -->\n");
    assert_eq!(refusal(&doc), Some(limit(2_274)));
}

#[test]
fn constructs_the_first_scanner_misread_follow_the_shared_extractor() {
    let cases = [
        (
            "js regex literal holding a quote",
            "const r = /'/;\n// slopvac: locale=en-GB\n",
            "a.js",
            1,
        ),
        (
            // Known limitation: the backtick opens a template that hides the directive; the
            // right count is 1.
            "js regex literal holding a backtick (known limitation)",
            "const r = /`/;\n// slopvac: locale=en-GB\n",
            "a.ts",
            0,
        ),
        (
            "python f-string with nested quotes",
            "s = f\"{d[\"k\"]}\"\n# slopvac: locale=en-GB\n",
            "a.py",
            1,
        ),
        (
            "python triple-quoted string",
            "s = \"\"\"\n# slopvac: locale=fr\n\"\"\"\n",
            "a.py",
            0,
        ),
        (
            "shell heredoc",
            "cat <<EOF\n# slopvac: locale=fr\nEOF\n# slopvac: locale=en-GB\n",
            "a.sh",
            1,
        ),
        (
            "ruby heredoc",
            "x = <<~TXT\n# slopvac: locale=fr\nTXT\n",
            "a.rb",
            0,
        ),
        (
            "ruby percent-q string",
            "x = %q(\n# slopvac: locale=fr\n)\n",
            "a.rb",
            0,
        ),
        (
            "c++ raw string",
            "auto s = R\"(\n// slopvac: locale=fr\n)\";\n",
            "a.cpp",
            0,
        ),
        (
            "c++ raw string with a backslash before the quote",
            "auto s = R\"(a\\)\";\n// slopvac: locale=en-GB\n",
            "a.cpp",
            1,
        ),
        (
            "swift raw string",
            "let s = #\"\n// slopvac: locale=fr\n\"#\n",
            "a.swift",
            0,
        ),
        (
            "lua long string",
            "x = [[\n-- slopvac: locale=fr\n]]\n",
            "a.lua",
            0,
        ),
        (
            "kotlin raw string",
            "val s = \"\"\"\n// slopvac: locale=fr\n\"\"\"\n",
            "a.kt",
            0,
        ),
        (
            "css has no line comments",
            "a { background: url(\n//x.test/a.png\n) }\n// slopvac: locale=fr\n",
            "a.css",
            0,
        ),
        (
            "css block comment",
            "/* slopvac: locale=en-GB */\n",
            "a.css",
            1,
        ),
    ];
    for (name, doc, file, want) in cases {
        assert_eq!(found(doc, file), want, "{name}");
    }
}

#[test]
fn kotlin_raw_strings_and_php_heredocs_end_where_the_language_ends_them() {
    // The raw string ends at the first `"""`, so the directive after it counts.
    assert_eq!(
        found(
            "val s = \"\"\"a\\\"\"\"\n// slopvac: locale=en-GB\n",
            "a.kt"
        ),
        1
    );
    // The heredoc body is a string, so it holds no directive.
    assert_eq!(
        found("$s = <<<EOT\n// slopvac: locale=fr\nEOT;\n", "a.php"),
        0
    );
}

#[test]
fn a_docstring_is_a_string_not_a_directive() {
    assert_eq!(
        found(
            "def f():\n    \"\"\"\n    slopvac: locale=fr\n    \"\"\"\n",
            "a.py"
        ),
        0
    );
}

#[rstest]
#[case::yaml("a.yaml", "# slopvac: locale=en-GB\nk: v\n")]
#[case::sql("a.sql", "-- slopvac: locale=en-GB\n")]
#[case::lisp("a.lisp", "; slopvac: locale=en-GB\n")]
#[case::ini("a.ini", "; slopvac: locale=en-GB\n")]
#[case::objective_c("a.m", "// slopvac: locale=en-GB\n")]
#[case::toml("a.toml", "# slopvac: locale=en-GB\n")]
#[case::tsx("a.tsx", "// slopvac: locale=en-GB\n")]
fn formats_without_a_comment_language_still_read_line_markers(
    #[case] file: &str,
    #[case] doc: &str,
) {
    assert_eq!(found(doc, file), 1);
}

#[test]
fn nightly_a_source_the_extractor_refuses_still_yields_its_directives() {
    // One byte past the extractor's 64 MiB cap.
    let mut doc = String::from("# slopvac: locale=en-GB\n");
    doc.push_str(&" ".repeat(64 * 1024 * 1024));
    assert_eq!(found(&doc, "big.py"), 1);
}

#[test]
fn a_multi_line_block_comment_reads_as_one_directive() {
    assert_eq!(
        found("/* slopvac: locale=en-GB\n   genre=how-to */\n", "a.c"),
        1
    );
}

/// One byte past the extractor's 64 MiB cap, so a C source with it appended reads line by
/// line.
fn past_the_extractor_cap(doc: &str) -> String {
    format!("{doc}{}", " ".repeat(64 * 1024 * 1024))
}

const SAME_LINE_BLOCK: &str = "/* slopvac: locale=en-GB\n   rules.core:no-dash=off */\n";
const NEXT_LINE_BLOCK: &str = "/*\n   slopvac: locale=en-GB\n   rules.core:no-dash=off\n */\n";
const UNCLOSED_NEXT_LINE_BLOCK: &str = "/*\n slopvac: locale=en-GB\n rules.core:no-dash=off\n";

#[rstest]
#[case::same_line_c("a.c", SAME_LINE_BLOCK.to_owned())]
#[case::same_line_objective_c("a.m", SAME_LINE_BLOCK.to_owned())]
#[case::next_line_c("a.c", NEXT_LINE_BLOCK.to_owned())]
#[case::next_line_objective_c("a.m", NEXT_LINE_BLOCK.to_owned())]
#[case::unclosed_next_line_objective_c("a.m", UNCLOSED_NEXT_LINE_BLOCK.to_owned())]
fn a_multi_line_block_directive_read_line_by_line_keeps_every_field(
    #[case] file: &str,
    #[case] doc: String,
) {
    let out = read(&doc, file, &allow_all());
    assert_eq!(out.diagnostics, []);
    let got: Vec<_> = out
        .settings
        .iter()
        .map(|s| (s.path.join("."), s.value.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("locale".to_owned(), json!("en-GB")),
            ("rules.core:no-dash".to_owned(), json!("off")),
        ]
    );
}

// The cases of `a_multi_line_block_directive_read_line_by_line_keeps_every_field` that run in the nightly tier.
#[rstest]
#[case::same_line_refused_c("big.c", past_the_extractor_cap(SAME_LINE_BLOCK))]
#[case::next_line_refused_c("big.c", past_the_extractor_cap(NEXT_LINE_BLOCK))]
fn nightly_a_multi_line_block_directive_read_line_by_line_keeps_every_field(
    #[case] file: &str,
    #[case] doc: String,
) {
    a_multi_line_block_directive_read_line_by_line_keeps_every_field(file, doc);
}

/// A block comment read line by line is one comment: a line marker inside it opens no
/// directive, as in a source the extractor reads.
#[rstest]
#[case::c("a.c", "/*\n// slopvac: locale=fr\n*/\n".to_owned())]
#[case::objective_c("a.m", "/*\n// slopvac: locale=fr\n*/\n".to_owned())]
fn a_line_marker_inside_a_block_comment_is_no_directive(#[case] file: &str, #[case] doc: String) {
    assert_eq!(found(&doc, file), 0);
}

// The cases of `a_line_marker_inside_a_block_comment_is_no_directive` that run in the nightly tier.
#[rstest]
#[case::refused_c("big.c", past_the_extractor_cap("/*\n// slopvac: locale=fr\n*/\n"))]
fn nightly_a_line_marker_inside_a_block_comment_is_no_directive(
    #[case] file: &str,
    #[case] doc: String,
) {
    a_line_marker_inside_a_block_comment_is_no_directive(file, doc);
}

#[test]
fn many_block_comments_on_one_line_cost_linear_work() {
    // 200,000 Julia block comments on one line. Scanning back to the line start for each
    // one is about 10^11 byte steps; one forward pass finishes in well under a second.
    let doc = format!("#= slopvac: locale=en-GB =#{}\n", " #=a=#".repeat(200_000));
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(found(&doc, "a.jl")));
    let got = wait
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the directive scan finishes within the watchdog");
    assert_eq!(got, 1);
}
