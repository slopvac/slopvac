//! The genre and tagger structs agree with the published schemas, judged by the conformance
//! corpus (`schemas/v3/conformance/{genre,tagger}`):
//!
//! * the published schema accepts every valid file and rejects every invalid one at the
//!   pointer that `cases.toml` names;
//! * the structs load every valid file and reject every invalid one;
//! * the built-in genre and tagger files satisfy the same schemas.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[allow(
    clippy::module_inception,
    reason = "the module keeps the name of the former test file"
)]
mod conformance {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::Value;
    use slopvac_context::{GenreSpec, TaggerSpec};

    const BASE: &str = "https://slopvac.dev/schemas/v3";

    fn schemas() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3")
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A validator for one published schema. Its `$ref`s reach the other schemas by URL, so
    /// every schema file is registered.
    fn validator(file: &str) -> jsonschema::Validator {
        validator_with(file, &[])
    }

    /// Like [`validator`], but a schema in `replace` stands in for the published file of the
    /// same name.
    fn validator_with(file: &str, replace: &[(&str, Value)]) -> jsonschema::Validator {
        let mut registry = jsonschema::Registry::new();
        for entry in fs::read_dir(schemas()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                let schema = replace
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map_or_else(|| read_json(&path), |(_, v)| v.clone());
                registry = registry.add(format!("{BASE}/{name}"), schema).unwrap();
            }
        }
        let registry = registry.prepare().unwrap();
        jsonschema::options()
            .with_registry(&registry)
            .build(&serde_json::json!({ "$ref": format!("{BASE}/{file}") }))
            .unwrap()
    }

    fn load(path: &Path) -> Value {
        let text = fs::read_to_string(path).unwrap();
        match path.extension().and_then(|e| e.to_str()) {
            Some("toml") => serde_json::to_value(text.parse::<toml::Table>().unwrap()).unwrap(),
            Some("json") => serde_json::from_str(&text).unwrap(),
            other => panic!("unknown corpus extension {other:?} in {}", path.display()),
        }
    }

    fn files(artifact: &str, sub: &str) -> Vec<PathBuf> {
        let dir = schemas().join("conformance").join(artifact).join(sub);
        let mut out: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap() != "cases.toml")
            .collect();
        out.sort();
        assert!(!out.is_empty(), "{artifact}/{sub} has no files");
        out
    }

    fn name(path: &Path) -> String {
        path.file_name().unwrap().to_string_lossy().into_owned()
    }

    /// File name to the JSON pointer of the defect, from `invalid/cases.toml`.
    fn cases(artifact: &str) -> toml::Table {
        let path = schemas()
            .join("conformance")
            .join(artifact)
            .join("invalid/cases.toml");
        fs::read_to_string(path).unwrap().parse().unwrap()
    }

    /// Everything the crate checks when it loads a genre file.
    fn load_genre(v: &Value) -> Result<(), String> {
        let spec: GenreSpec = serde_json::from_str(&v.to_string()).map_err(|e| e.to_string())?;
        spec.validate().map_err(|e| e.to_string())
    }

    /// Everything the crate checks when it loads a tagger file.
    fn load_tagger(v: &Value) -> Result<(), String> {
        let spec: TaggerSpec = serde_json::from_str(&v.to_string()).map_err(|e| e.to_string())?;
        spec.compile().map(|_| ()).map_err(|e| e.to_string())
    }

    fn check_corpus(artifact: &str, schema: &str, load_one: fn(&Value) -> Result<(), String>) {
        let v = validator(schema);
        for path in files(artifact, "valid") {
            let value = load(&path);
            assert!(v.is_valid(&value), "schema rejects {}", path.display());
            let loaded = load_one(&value);
            assert!(loaded.is_ok(), "{}: {loaded:?}", name(&path));
        }
        let want = cases(artifact);
        let invalid = files(artifact, "invalid");
        assert_eq!(invalid.len(), want.len(), "cases.toml lists every file");
        for path in invalid {
            let value = load(&path);
            let pointer = want[&name(&path)].as_str().unwrap();
            let at: Vec<String> = v
                .iter_errors(&value)
                .map(|e| e.instance_path().to_string())
                .collect();
            assert!(
                at.iter().any(|p| p == pointer),
                "{}: schema errors at {at:?}, expected {pointer}",
                name(&path)
            );
            assert!(load_one(&value).is_err(), "{} loads", name(&path));
        }
    }

    /// Conformance: V1
    #[test]
    fn genre_corpus_agrees_with_the_schema_and_the_struct() {
        check_corpus("genre", "genre.schema.json", load_genre);
    }

    /// Conformance: V1
    #[test]
    fn tagger_corpus_agrees_with_the_schema_and_the_struct() {
        check_corpus("tagger", "tagger.schema.json", load_tagger);
    }

    /// The built-in genre files, each parsed as one artifact.
    fn builtin_files(dir: &str) -> Vec<Value> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/builtin")
            .join(dir);
        let mut paths: Vec<PathBuf> = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        paths
            .iter()
            .map(|p| serde_saphyr::from_str(&fs::read_to_string(p).unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn every_built_in_genre_satisfies_the_genre_schema() {
        let v = validator("genre.schema.json");
        let genres = builtin_files("genres");
        assert!(genres.len() >= 12, "{} genres", genres.len());
        for g in &genres {
            let errors: Vec<String> = v.iter_errors(g).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{}: {errors:?}", g["id"]);
        }
    }

    #[test]
    fn every_built_in_tagger_satisfies_the_tagger_schema() {
        let v = validator("tagger.schema.json");
        let taggers = builtin_files("taggers");
        assert!(taggers.len() >= 15, "{} taggers", taggers.len());
        for t in &taggers {
            let errors: Vec<String> = v.iter_errors(t).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{}: {errors:?}", t["id"]);
        }
    }

    #[test]
    fn every_built_in_file_is_named_for_its_artifact_and_registered() {
        for (dir, table) in [
            ("genres", slopvac_context::GENRE_FILES),
            ("taggers", slopvac_context::TAGGER_FILES),
        ] {
            let mut on_disk: Vec<String> = builtin_files(dir)
                .iter()
                .map(|v| format!("{dir}/{}.yaml", v["id"].as_str().unwrap()))
                .collect();
            let mut registered: Vec<String> = table.iter().map(|(p, _)| (*p).to_owned()).collect();
            on_disk.sort();
            registered.sort();
            assert_eq!(on_disk, registered, "{dir}");
        }
    }

    /// Files from the merge-base of the change that added `contexts`, `when` and `scope`.
    fn before(file: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/pre-8l4.5.14")
            .join(file)
    }

    /// Schema evolution within one `schema_version` is additive (`docs/contract/policies.md`,
    /// section 3.2): an input that the previous schemas accepted stays valid. The previous
    /// genre and tagger schemas and the inputs they accepted are snapshots from the merge-base:
    /// the valid conformance files and the built-in genre and tagger files of that time.
    #[test]
    fn schema_evolution_is_additive() {
        // The snapshots keep the `$id` of their time. The prefix moved to slopvac.dev later
        // (owner decision D1), so each takes the current `$id` and the shapes are compared.
        let before_schema = |file: &str| {
            let mut schema = read_json(&before(file));
            schema["$id"] = Value::String(format!("{BASE}/{file}"));
            schema
        };
        let old_schemas = [
            ("genre.schema.json", before_schema("genre.schema.json")),
            ("tagger.schema.json", before_schema("tagger.schema.json")),
        ];
        let yaml_list = |file: &str| -> Vec<Value> {
            let v: Value =
                serde_saphyr::from_str(&fs::read_to_string(before(file)).unwrap()).unwrap();
            v.as_array().unwrap().clone()
        };
        let inputs: [(&str, Vec<Value>); 2] = [
            (
                "genre.schema.json",
                vec![
                    load(&before("genre-minimal.toml")),
                    load(&before("genre-how-to.toml")),
                ]
                .into_iter()
                .chain(yaml_list("genres.yaml"))
                .collect(),
            ),
            (
                "tagger.schema.json",
                vec![
                    load(&before("tagger-minimal.toml")),
                    load(&before("tagger-requirement.toml")),
                ]
                .into_iter()
                .chain(yaml_list("taggers.yaml"))
                .collect(),
            ),
        ];
        let mut checked = 0;
        for (schema, values) in inputs {
            let old = validator_with(schema, &old_schemas);
            let new = validator(schema);
            for value in values {
                assert!(
                    old.is_valid(&value),
                    "snapshot is not valid: {}",
                    value["id"]
                );
                let errors: Vec<String> = new.iter_errors(&value).map(|e| e.to_string()).collect();
                assert!(errors.is_empty(), "{}: {errors:?}", value["id"]);
                checked += 1;
            }
        }
        assert!(checked >= 12, "{checked} inputs");
    }
}
