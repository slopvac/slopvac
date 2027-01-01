//! `slopvac migrate --format json`: the document validates against `migrate-output` and
//! carries the blockers, the changes and the rule counts as structured fields.

use std::error::Error as StdError;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slopvac_migrate::{Error, Finding, Linter, NullLinter, Phase, command, run};

type Outcome<T = ()> = Result<T, Box<dyn StdError>>;

const STEERING: &str = "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n";

/// A value that must never reach the output: it stands for a secret on the line of a config
/// that does not parse.
const SENTINEL: &str = "sk-live-SENTINEL-7f3a9c";

/// A directory and a document whose names hold a tab, which a terminal escape would rewrite.
const TAB_DIR: &str = "sub\tdir";
const TAB_DOC: &str = "n\tote.md";

/// Counts one finding of a 2.x rule before the migration and none after.
struct OneBefore;

impl Linter for OneBefore {
    fn lint(&self, _: &Path, phase: Phase, _: &[(PathBuf, String)]) -> Result<Vec<Finding>, Error> {
        Ok(match phase {
            Phase::Before => vec![Finding {
                rule: "orwell.not-un".into(),
                count: 1,
            }],
            Phase::After => Vec::new(),
        })
    }

    fn lint_selected(
        &self,
        root: &Path,
        phase: Phase,
        overlay: &[(PathBuf, String)],
        _: &[PathBuf],
    ) -> Result<Vec<Finding>, Error> {
        self.lint(root, phase, overlay)
    }
}

fn validator() -> Outcome<jsonschema::Validator> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let read = |name: &str| -> Outcome<Value> {
        Ok(serde_json::from_str(&fs::read_to_string(dir.join(name))?)?)
    };
    let registry = jsonschema::Registry::new()
        .add(
            "https://slopvac.dev/schemas/v3/common.schema.json",
            read("common.schema.json")?,
        )?
        .prepare()?;
    Ok(jsonschema::options()
        .with_registry(&registry)
        .build(&read("migrate-output.schema.json")?)?)
}

/// The schema errors of `doc`, empty when it is a valid `migrate-output` document.
fn schema_errors(doc: &Value) -> Outcome<Vec<String>> {
    Ok(validator()?
        .iter_errors(doc)
        .map(|e| e.to_string())
        .collect())
}

/// What one run printed.
struct Ran {
    code: i32,
    stdout: String,
    doc: Value,
    stderr: String,
}

/// Run `migrate --format json <args>` in `root` with the backup record in `cache`, and check
/// that standard output is one schema-valid document.
fn migrate_in(root: &Path, cache: &Path, args: &[&str], linter: &dyn Linter) -> Outcome<Ran> {
    let root = root.to_str().ok_or("the temporary root is not UTF-8")?;
    let m = command().try_get_matches_from(
        ["migrate", "--format", "json", root]
            .into_iter()
            .chain(args.iter().copied()),
    )?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(&m, linter, STEERING, cache, &mut out, &mut err);
    let stdout = String::from_utf8(out)?;
    let doc: Value = serde_json::from_str(&stdout)?;
    let errors = schema_errors(&doc)?;
    if !errors.is_empty() {
        return Err(format!("{errors:?}\n{doc}").into());
    }
    Ok(Ran {
        code,
        stdout,
        doc,
        stderr: String::from_utf8(err)?,
    })
}

fn migrate(root: &Path, args: &[&str], linter: &dyn Linter) -> Outcome<Ran> {
    let cache = tempfile::tempdir()?;
    migrate_in(root, cache.path(), args, linter)
}

fn project(config: &str) -> Outcome<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join(".slopvac.toml"), config)?;
    Ok(dir)
}

#[test]
fn a_blocker_has_path_line_and_code() -> Outcome {
    let dir = project("profile = \"normal\"\nbogus = 1\n")?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2);
    assert_eq!(ran.doc["exit"], 2);
    assert_eq!(
        ran.doc["blockers"],
        json!([{
            "code": "config-legacy-dropped",
            "path": ".slopvac.toml",
            "line": 2,
            "key": "bogus",
            "reason": "no 3.0 equivalent; remove the key or rewrite it by hand",
        }])
    );
    assert_eq!(ran.doc["changes"], json!([]));
    assert!(
        ran.stderr.starts_with("error[config-legacy-dropped]"),
        "{}",
        ran.stderr
    );
    Ok(())
}

#[test]
fn a_config_that_does_not_parse_reports_config_parse_without_its_text() -> Outcome {
    let dir = project(&format!("profile = \"normal\"\ntoken = {SENTINEL}\n"))?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!((ran.code, &ran.doc["exit"]), (2, &json!(2)));
    assert_eq!(ran.doc["error"]["code"], "config-parse");
    assert_eq!(ran.doc["blockers"], json!([]));
    assert!(!ran.stdout.contains(SENTINEL), "{}", ran.stdout);
    assert!(
        ran.stderr.starts_with("error[config-parse]"),
        "{}",
        ran.stderr
    );
    assert!(!ran.stderr.contains(SENTINEL), "{}", ran.stderr);
    Ok(())
}

#[test]
fn a_duplicate_key_reports_config_parse_without_the_key() -> Outcome {
    let dir = project(&format!("{SENTINEL} = 1\n{SENTINEL} = 2\n"))?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!((ran.code, &ran.doc["exit"]), (2, &json!(2)));
    assert_eq!(ran.doc["error"]["code"], "config-parse");
    assert!(!ran.stdout.contains(SENTINEL), "{}", ran.stdout);
    assert!(!ran.stderr.contains(SENTINEL), "{}", ran.stderr);
    Ok(())
}

#[test]
fn a_preview_lists_the_changes_and_the_rules_that_moved() -> Outcome {
    let dir = project("profile = \"strict\"\n")?;
    let ran = migrate(dir.path(), &[], &OneBefore)?;
    assert_eq!(ran.code, 0);
    assert_eq!(ran.doc["mode"], "preview");
    assert_eq!(ran.doc["blockers"], json!([]));
    let changes = ran.doc["changes"].as_array().ok_or("changes is a list")?;
    assert!(
        changes.contains(&json!({"path": "slopvac.toml", "action": "write"})),
        "{}",
        ran.doc
    );
    assert_eq!(
        ran.doc["by_rule"],
        json!([{"rule": "core:orwell.not-un", "before": 1, "after": 0}])
    );
    assert!(dir.path().join(".slopvac.toml").exists());
    Ok(())
}

#[test]
fn write_then_restore_report_their_mode_and_counts() -> Outcome {
    let dir = project("profile = \"strict\"\n")?;
    let cache = tempfile::tempdir()?;
    let wrote = migrate_in(dir.path(), cache.path(), &["--write"], &NullLinter)?;
    assert_eq!((wrote.code, &wrote.doc["mode"]), (0, &json!("write")));
    let written = wrote.doc["changes"]
        .as_array()
        .ok_or("changes is a list")?
        .len();
    assert!(dir.path().join("slopvac.toml").exists());
    let restored = migrate_in(dir.path(), cache.path(), &["--restore"], &NullLinter)?;
    assert_eq!(restored.code, 0);
    assert_eq!(restored.doc["mode"], "restore");
    assert_eq!(restored.doc["restored"], json!(written), "{}", restored.doc);
    assert_eq!(restored.doc["kept"], json!([]));
    assert!(dir.path().join(".slopvac.toml").exists());
    assert!(!dir.path().join("slopvac.toml").exists());
    Ok(())
}

#[test]
fn nothing_to_migrate_is_an_empty_document() -> Outcome {
    let dir = tempfile::tempdir()?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 0);
    assert_eq!(ran.doc["changes"], json!([]));
    assert_eq!(ran.doc["blockers"], json!([]));
    Ok(())
}

/// The paths of the `changes` entries of `doc`.
fn change_paths(doc: &Value) -> Outcome<Vec<String>> {
    doc["changes"]
        .as_array()
        .ok_or("changes is a list")?
        .iter()
        .map(|c| {
            c["path"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "a change has no path".into())
        })
        .collect()
}

#[test]
fn a_path_with_a_tab_decodes_to_the_file_it_names() -> Outcome {
    let dir = tempfile::tempdir()?;
    let sub = dir.path().join(TAB_DIR);
    fs::create_dir(&sub)?;
    fs::write(sub.join(".slopvac.toml"), "profile = \"strict\"\n")?;
    fs::write(
        sub.join(TAB_DOC),
        "Intro\n\n<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->\nText\n",
    )?;
    let cache = tempfile::tempdir()?;
    let config = format!("{TAB_DIR}/slopvac.toml");
    let doc = format!("{TAB_DIR}/{TAB_DOC}");

    let wrote = migrate_in(dir.path(), cache.path(), &["--write"], &NullLinter)?;
    assert_eq!(wrote.code, 0, "{}", wrote.doc);
    let paths = change_paths(&wrote.doc)?;
    for want in [&config, &doc] {
        assert!(paths.contains(want), "{want:?} not in {paths:?}");
        assert!(dir.path().join(want).exists(), "{want:?}");
    }

    // A changed file that the migration created stays under `--force`, and `kept` names it.
    fs::write(dir.path().join(&config), "schema_version = 3\n# edited\n")?;
    let restored = migrate_in(
        dir.path(),
        cache.path(),
        &["--restore", "--force"],
        &NullLinter,
    )?;
    assert_eq!(restored.doc["kept"], json!([config]), "{}", restored.doc);
    Ok(())
}

#[test]
fn a_blocker_path_with_a_tab_decodes_to_the_file_it_names() -> Outcome {
    let dir = tempfile::tempdir()?;
    let sub = dir.path().join(TAB_DIR);
    fs::create_dir(&sub)?;
    fs::write(
        sub.join(".slopvac.toml"),
        "profile = \"normal\"\nbogus = 1\n",
    )?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2);
    assert_eq!(
        ran.doc["blockers"][0]["path"],
        json!(format!("{TAB_DIR}/.slopvac.toml")),
        "{}",
        ran.doc
    );
    Ok(())
}

/// A directory whose name is not UTF-8 holds a config.
/// A project with a directory whose name is not UTF-8, or `None` on a file system that refuses
/// such a name, as APFS does with `EILSEQ`: no such project can exist there, so the caller skips
/// and says so.
#[cfg(unix)]
#[expect(
    clippy::print_stderr,
    reason = "a skipped case says why on stderr, which nextest shows"
)]
fn non_utf8_project(config: &str) -> Outcome<Option<tempfile::TempDir>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir()?;
    let sub = dir.path().join(OsStr::from_bytes(b"d\xff"));
    match fs::create_dir(&sub) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) => {
            eprintln!("skipped: this file system refuses a name that is not UTF-8 ({e})");
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    }
    fs::write(sub.join(".slopvac.toml"), config)?;
    Ok(Some(dir))
}

/// A report names a file by a string a consumer resolves, so a path that is not UTF-8 is
/// refused, not rewritten to `U+FFFD`.
#[cfg(unix)]
#[test]
fn a_change_under_a_non_utf8_directory_is_refused() -> Outcome {
    let Some(dir) = non_utf8_project("profile = \"strict\"\n")? else {
        return Ok(());
    };
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2, "{}", ran.doc);
    assert_eq!(ran.doc["error"]["code"], "migrate-not-utf8", "{}", ran.doc);
    assert_eq!(ran.doc["changes"], json!([]), "{}", ran.doc);
    assert_eq!(ran.doc["exit"], 2);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_blocker_under_a_non_utf8_directory_is_refused() -> Outcome {
    let Some(dir) = non_utf8_project("profile = \"normal\"\nbogus = 1\n")? else {
        return Ok(());
    };
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2, "{}", ran.doc);
    assert_eq!(ran.doc["error"]["code"], "migrate-not-utf8", "{}", ran.doc);
    assert_eq!(ran.doc["blockers"], json!([]), "{}", ran.doc);
    Ok(())
}

/// A name that spells `U+FFFD` itself is UTF-8, so its blocker is reported.
#[test]
fn a_blocker_under_a_directory_named_with_u_fffd_round_trips() -> Outcome {
    let dir = tempfile::tempdir()?;
    let sub = dir.path().join("d\u{fffd}");
    fs::create_dir(&sub)?;
    fs::write(
        sub.join(".slopvac.toml"),
        "profile = \"normal\"\nbogus = 1\n",
    )?;
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2, "{}", ran.doc);
    assert_eq!(
        ran.doc["blockers"][0]["path"],
        json!("d\u{fffd}/.slopvac.toml"),
        "{}",
        ran.doc
    );
    Ok(())
}

/// The JSON `path` names the file in full; only the text report cuts a long path.
#[test]
fn a_long_blocker_path_is_whole_in_json_and_cut_in_text() -> Outcome {
    let dir = tempfile::tempdir()?;
    let sub = ["a".repeat(180), "b".repeat(180), "c".repeat(181)].join("/");
    fs::create_dir_all(dir.path().join(&sub))?;
    fs::write(
        dir.path().join(&sub).join(".slopvac.toml"),
        "profile = \"normal\"\nbogus = 1\n",
    )?;
    let path = format!("{sub}/.slopvac.toml");
    let ran = migrate(dir.path(), &[], &NullLinter)?;
    assert_eq!(ran.code, 2, "{}", ran.doc);
    assert_eq!(ran.doc["blockers"][0]["path"], json!(path), "{}", ran.doc);
    let cut = format!("{}…:2: `bogus`", &path[..512]);
    assert!(ran.stderr.contains(&cut), "{}", ran.stderr);
    Ok(())
}

/// The comparison counts findings and carries no level, so `notes` states the one level that
/// 3.x lowers on purpose: 2.x gave the rule `error` under `strict` and `normal`.
#[test]
fn notes_name_the_lowered_superficial_ing_level() -> Outcome {
    const NOTE: &str = ".slopvac.toml: `ai-tells-content-shape.superficial-ing-analysis` was \
        `error` in 2.x and is `warning` in 3.x. The finding counts do not show levels.";
    const RULE: &str = "ai-tells-content-shape.superficial-ing-analysis";
    let cases = [
        ("profile = \"strict\"\n".to_owned(), true),
        ("profile = \"normal\"\n".to_owned(), true),
        // No `profile` is `normal` in 2.x.
        ("exclude = [\"x\"]\n".to_owned(), true),
        (
            "profile = \"relaxed\"\n[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"strict\"\n"
                .to_owned(),
            true,
        ),
        ("profile = \"relaxed\"\n".to_owned(), false),
        (format!("[rules]\n\"{RULE}\" = \"error\"\n"), false),
        (
            "[categories.ai-tells-content-shape]\nseverity = \"warning\"\n".to_owned(),
            false,
        ),
        (
            "profile = \"relaxed\"\n[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
             [overrides.categories.ai-tells-content-shape]\nseverity = \"error\"\n"
                .to_owned(),
            false,
        ),
    ];
    for (config, noted) in cases {
        let dir = project(&config)?;
        let ran = migrate(dir.path(), &[], &NullLinter)?;
        assert_eq!(ran.code, 0, "{config}: {}", ran.stdout);
        let notes = ran.doc["notes"].as_array().ok_or("notes is not a list")?;
        let found = notes.iter().filter(|n| **n == json!(NOTE)).count();
        assert_eq!(found, usize::from(noted), "{config}: {notes:?}");
    }
    // A category entry with no `severity` sets no level. The plain rewrite leaves the rule at
    // `warning`, and `--preserve-behavior` writes the `error` that 2.x gave.
    let unlevelled = "[categories.ai-tells-content-shape]\nweight = 2.0\n";
    for (args, noted) in [(&[][..], true), (&["--preserve-behavior"][..], false)] {
        let dir = project(unlevelled)?;
        let ran = migrate(dir.path(), args, &NullLinter)?;
        assert_eq!(ran.code, 0, "{args:?}: {}", ran.stdout);
        let notes = ran.doc["notes"].as_array().ok_or("notes is not a list")?;
        let found = notes.iter().filter(|n| **n == json!(NOTE)).count();
        assert_eq!(found, usize::from(noted), "{args:?}: {notes:?}");
    }
    Ok(())
}
