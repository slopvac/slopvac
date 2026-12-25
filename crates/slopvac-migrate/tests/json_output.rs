//! `slopvac migrate --format json`: the document validates against `migrate-output` and
//! carries the blockers, the changes and the rule counts as structured fields.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slopvac_migrate::{Error, Finding, Linter, NullLinter, Phase, command, run};

const STEERING: &str = "<!-- slopvac:begin -->\nnew\n<!-- slopvac:end -->\n";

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

fn validator() -> jsonschema::Validator {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let read = |name: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(dir.join(name)).unwrap()).unwrap()
    };
    let registry = jsonschema::Registry::new()
        .add(
            "https://slopvac.dev/schemas/v3/common.schema.json",
            read("common.schema.json"),
        )
        .unwrap()
        .prepare()
        .unwrap();
    jsonschema::options()
        .with_registry(&registry)
        .build(&read("migrate-output.schema.json"))
        .unwrap()
}

/// Run `migrate --format json <args>` in `root`; returns the exit code, the parsed document
/// and what went to standard error.
fn migrate(root: &Path, args: &[&str], linter: &dyn Linter) -> (i32, Value, String) {
    let root = root.to_str().unwrap();
    let m = command().get_matches_from(
        ["migrate", "--format", "json", root]
            .into_iter()
            .chain(args.iter().copied()),
    );
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let cache = tempfile::tempdir().unwrap();
    let code = run(&m, linter, STEERING, cache.path(), &mut out, &mut err);
    let doc: Value = serde_json::from_slice(&out).unwrap();
    let errors: Vec<String> = validator()
        .iter_errors(&doc)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{doc}");
    (code, doc, String::from_utf8(err).unwrap())
}

fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".slopvac.toml"), config).unwrap();
    dir
}

#[test]
fn a_blocker_has_path_line_and_code() {
    let dir = project("profile = \"normal\"\nbogus = 1\n");
    let (code, doc, err) = migrate(dir.path(), &[], &NullLinter);
    assert_eq!(code, 2);
    assert_eq!(doc["exit"], 2);
    assert_eq!(
        doc["blockers"][0],
        json!({
            "code": "config-legacy-dropped",
            "path": ".slopvac.toml",
            "line": 2,
            "key": "bogus",
            "reason": doc["blockers"][0]["reason"],
        })
    );
    assert_eq!(doc["changes"], json!([]));
    assert!(err.starts_with("error[config-legacy-dropped]"), "{err}");
}

#[test]
fn a_preview_lists_the_changes_and_the_rules_that_moved() {
    let dir = project("profile = \"strict\"\n");
    let (code, doc, _) = migrate(dir.path(), &[], &OneBefore);
    assert_eq!(code, 0);
    assert_eq!(doc["mode"], "preview");
    assert_eq!(doc["blockers"], json!([]));
    assert!(
        doc["changes"]
            .as_array()
            .unwrap()
            .contains(&json!({"path": "slopvac.toml", "action": "write"})),
        "{doc}"
    );
    assert_eq!(
        doc["by_rule"],
        json!([{"rule": "core:orwell.not-un", "before": 1, "after": 0}])
    );
    assert!(dir.path().join(".slopvac.toml").exists());
}

#[test]
fn write_then_restore_report_their_mode_and_counts() {
    let dir = project("profile = \"strict\"\n");
    let cache = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let go = |args: &[&str]| -> Value {
        let m = command().get_matches_from(
            ["migrate", "--format", "json", root]
                .into_iter()
                .chain(args.iter().copied()),
        );
        let mut out = Vec::new();
        assert_eq!(
            run(
                &m,
                &NullLinter,
                STEERING,
                cache.path(),
                &mut out,
                &mut Vec::new()
            ),
            0
        );
        let doc: Value = serde_json::from_slice(&out).unwrap();
        assert!(validator().is_valid(&doc), "{doc}");
        doc
    };
    assert_eq!(go(&["--write"])["mode"], "write");
    assert!(dir.path().join("slopvac.toml").exists());
    let restored = go(&["--restore"]);
    assert_eq!(restored["mode"], "restore");
    assert!(restored["restored"].as_u64().unwrap() >= 1, "{restored}");
    assert!(dir.path().join(".slopvac.toml").exists());
}

#[test]
fn nothing_to_migrate_is_an_empty_document() {
    let dir = tempfile::tempdir().unwrap();
    let (code, doc, _) = migrate(dir.path(), &[], &NullLinter);
    assert_eq!(code, 0);
    assert_eq!(doc["changes"], json!([]));
    assert_eq!(doc["blockers"], json!([]));
}
