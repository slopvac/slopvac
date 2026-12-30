//! The manifest reader (`slopvac-plugin-loader`) and the JSON Schema for a plugin manifest give the same
//! verdict on every case of the conformance corpus and on the native `command` spellings below.
//! The reader refuses a native command with a `.` or an empty segment, and the schema states the
//! same rule as a pattern. This test holds the two together, for the generated file and for the
//! committed one.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_plugin_loader::Manifest;
use slopvac_schemas::generate;

const BASE: &str = "https://slopvac.dev/schemas/v3/";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Which copy of the schemas a test reads.
#[derive(Debug, Clone, Copy)]
enum Source {
    Generated,
    Committed,
}

fn files(source: Source) -> Vec<(String, Value)> {
    match source {
        Source::Generated => generate()
            .unwrap()
            .into_iter()
            .filter(|g| g.file.ends_with(".schema.json"))
            .map(|g| (g.file.to_owned(), serde_json::from_str(&g.text).unwrap()))
            .collect(),
        Source::Committed => {
            let mut out = Vec::new();
            for entry in fs::read_dir(root().join("schemas/v3")).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                if name.ends_with(".schema.json") {
                    out.push((
                        name,
                        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap(),
                    ));
                }
            }
            out
        }
    }
}

/// A validator for `plugin-manifest.schema.json`, with every other schema reachable by its
/// `$id`.
fn validator(source: Source) -> jsonschema::Validator {
    let files = files(source);
    let mut refs = jsonschema::Registry::new();
    for (name, schema) in &files {
        refs = refs.add(format!("{BASE}{name}"), schema).unwrap();
    }
    let manifest = files
        .iter()
        .find(|(name, _)| name == "plugin-manifest.schema.json")
        .unwrap_or_else(|| panic!("no plugin-manifest.schema.json"));
    jsonschema::options()
        .with_registry(&refs.prepare().unwrap())
        .build(&manifest.1)
        .unwrap()
}

fn schema_accepts(schema: &jsonschema::Validator, text: &str) -> bool {
    schema.is_valid(&toml::from_str::<Value>(text).unwrap())
}

fn reader_accepts(text: &str) -> bool {
    Manifest::parse(text).is_ok()
}

/// A code plugin manifest with this `command` and, when given, this `runtime`. A Python runtime
/// gets the version request it needs.
fn manifest(command: &str, runtime: Option<&str>) -> String {
    let runtime = match runtime {
        None => String::new(),
        Some("python") => "runtime = \"python\"\npython = \"3.12\"\n".to_owned(),
        Some(other) => format!("runtime = \"{other}\"\n"),
    };
    format!(
        "schema_version = 3\nid = \"acme-tagger\"\nversion = \"0.3.1\"\nslopvac_api = 1\n\
         kind = \"code\"\n\n[plugin]\ncommand = \"{command}\"\n{runtime}network = false\n\
         hooks = []\nfeatures = {{ required = [], optional = [] }}\n"
    )
}

#[rstest]
fn the_reader_and_the_schema_agree_on_the_corpus(
    #[values(Source::Generated, Source::Committed)] source: Source,
) {
    let schema = validator(source);
    let mut wrong = Vec::new();
    for (outcome, accepted) in [("valid", true), ("invalid", false)] {
        let dir = root()
            .join("schemas/v3/conformance/plugin-manifest")
            .join(outcome);
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| !p.ends_with("cases.toml"))
            .collect();
        paths.sort();
        assert!(
            !paths.is_empty(),
            "no plugin-manifest/{outcome} corpus file"
        );
        for path in paths {
            let text = fs::read_to_string(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let (reader, by_schema) = (reader_accepts(&text), schema_accepts(&schema, &text));
            if reader != accepted || by_schema != accepted {
                wrong.push(format!(
                    "{outcome}/{name}: reader {reader}, schema {by_schema}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{source:?}:\n{}", wrong.join("\n"));
}

/// The `loader-only` cases: the schema cannot state IDNA, so it accepts a host that the reader
/// refuses (plugins.md, section 2).
#[rstest]
fn the_reader_alone_refuses_a_loader_only_case(
    #[files("../../schemas/v3/conformance/plugin-manifest/loader-only/*.toml")] path: PathBuf,
    #[values(Source::Generated, Source::Committed)] source: Source,
) {
    let text = fs::read_to_string(&path).unwrap();
    assert!(!reader_accepts(&text), "reader on {}", path.display());
    assert!(
        schema_accepts(&validator(source), &text),
        "{source:?} schema on {}",
        path.display()
    );
}

/// Native command spellings (plugins.md, section 2): a `.` or an empty segment is refused, and
/// `bin/run` is accepted, with `runtime = "native"` and with no `runtime`.
#[rstest]
#[case::dot_slash("./bin/run", false)]
#[case::inner_dot("bin/./run", false)]
#[case::lone_dot(".", false)]
#[case::double_slash("bin//run", false)]
#[case::trailing_slash("bin/run/", false)]
#[case::absolute("/bin/run", false)]
#[case::nested("bin/run", true)]
fn a_native_command_gets_one_verdict_from_the_reader_and_the_schema(
    #[case] command: &str,
    #[case] accepted: bool,
    #[values(Some("native"), None)] runtime: Option<&str>,
    #[values(Source::Generated, Source::Committed)] source: Source,
) {
    let text = manifest(command, runtime);
    assert_eq!(
        reader_accepts(&text),
        accepted,
        "reader on {command:?}, runtime {runtime:?}"
    );
    assert_eq!(
        schema_accepts(&validator(source), &text),
        accepted,
        "{source:?} schema on {command:?}, runtime {runtime:?}"
    );
}

/// A bare program name with no `runtime`, and a Python script, which keeps the rules of a plugin
/// path.
#[rstest]
#[case::bare_without_runtime("run", None)]
#[case::python_dot_slash("./plugin.py", Some("python"))]
fn another_command_is_accepted_by_the_reader_and_the_schema(
    #[case] command: &str,
    #[case] runtime: Option<&str>,
    #[values(Source::Generated, Source::Committed)] source: Source,
) {
    let text = manifest(command, runtime);
    assert!(reader_accepts(&text), "reader on {command:?}");
    assert!(
        schema_accepts(&validator(source), &text),
        "{source:?} schema on {command:?}"
    );
}

/// Every native command of up to four characters from `a`, `.` and `/`: each place a dot or a
/// slash can stand next to a segment.
#[rstest]
fn every_short_native_command_gets_one_verdict(
    #[values(Source::Generated, Source::Committed)] source: Source,
) {
    let schema = validator(source);
    let mut commands = vec![String::new()];
    let mut all = Vec::new();
    for _ in 0..4 {
        commands = commands
            .iter()
            .flat_map(|c| ['a', '.', '/'].map(|ch| format!("{c}{ch}")))
            .collect();
        all.extend(commands.iter().cloned());
    }
    let wrong: Vec<String> = all
        .iter()
        .filter_map(|command| {
            let text = manifest(command, None);
            let (reader, by_schema) = (reader_accepts(&text), schema_accepts(&schema, &text));
            (reader != by_schema)
                .then(|| format!("{command:?}: reader {reader}, schema {by_schema}"))
        })
        .collect();
    assert_eq!(all.len(), 3 + 9 + 27 + 81);
    assert!(wrong.is_empty(), "{source:?}:\n{}", wrong.join("\n"));
}
