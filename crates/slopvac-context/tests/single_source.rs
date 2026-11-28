//! One source for each shared value of a genre file. The reader (`genre.rs`) and the schema types
//! (`wire.rs`, `schema.rs`) take the string-length floor, the level names and the schema version
//! from the crates that own them, so no second copy can drift from the config and style schemas.
//! Each check reads the source text, because a second copy is a literal that no value-level test
//! can tell from the shared one.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use std::fs;
use std::path::Path;

/// The lines of a source file of this crate, with their 1-based numbers.
fn lines(file: &str) -> Vec<(usize, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.to_owned()))
        .collect()
}

/// Code lines only: comments may name what the code must not do.
fn code(file: &str) -> Vec<(usize, String)> {
    lines(file)
        .into_iter()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .collect()
}

const GENRE_FILES: [&str; 3] = ["genre.rs", "wire.rs", "schema.rs"];

#[test]
fn every_min_length_in_a_genre_type_comes_from_min_string() {
    let mut stray = Vec::new();
    for file in GENRE_FILES {
        for (n, line) in code(file) {
            if line.contains("minLength") && !line.contains("MIN_STRING") {
                stray.push(format!("{file}:{n}: {}", line.trim()));
            }
        }
    }
    assert!(
        stray.is_empty(),
        "minLength not from MIN_STRING:\n{stray:#?}"
    );
}

#[test]
fn the_genre_wire_types_use_no_type_that_states_its_own_length_floor() {
    let stray: Vec<_> = code("wire.rs")
        .into_iter()
        .filter(|(_, line)| line.contains("NonEmptyString"))
        .collect();
    assert!(
        stray.is_empty(),
        "NonEmptyString states a literal floor: {stray:#?}"
    );
}

#[test]
fn the_genre_reader_checks_a_string_floor_through_the_config_check() {
    let stray: Vec<_> = code("genre.rs")
        .into_iter()
        .filter(|(_, line)| line.contains("str::is_empty") || line.contains("String::is_empty"))
        .collect();
    assert!(
        stray.is_empty(),
        "a text length floor outside has_min_length: {stray:#?}"
    );
}

#[test]
fn the_genre_types_declare_no_level_enum_of_their_own() {
    let stray: Vec<_> = GENRE_FILES
        .into_iter()
        .flat_map(|file| code(file).into_iter().map(move |(n, l)| (file, n, l)))
        .filter(|(_, _, line)| line.contains("enum RuleLevel") || line.contains("enum Level"))
        .collect();
    assert!(stray.is_empty(), "a second level declaration: {stray:#?}");
}

#[test]
fn every_schema_version_constant_reads_the_model_value() {
    let stray: Vec<_> = code("schema.rs")
        .into_iter()
        .filter(|(_, line)| line.contains("SCHEMA_VERSION: u32 ="))
        .filter(|(_, line)| !line.contains("SchemaVersion::VALUE"))
        .collect();
    assert!(
        stray.is_empty(),
        "a version not read from SchemaVersion::VALUE: {stray:#?}"
    );
}
