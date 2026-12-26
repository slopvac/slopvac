//! Every unit-enum field of the genre and tagger readers, read through `from_yaml` with one table
//! of inputs. A field takes a name as a plain, quoted or `!!str` string, however the parser
//! delivers it; every other scalar, tag, mapping or sequence is refused with
//! `context-yaml-invalid` at the line of the value. A rule level takes the name `off`, and a
//! YAML 1.1 boolean such as `false` or `no` is no name. A budget takes a number too.
//!
//! Front matter and the `[[genres]]` config block hold no unit-enum field: the front matter
//! `genre` key and the block's `genre` are strings, so this table is the whole surface.

use slopvac_context::{CategorySettings, Error, GenreSpec, TaggerSpec};

/// Where a field sits: the document with `{v}` for the value, the 1-based line of the value, the
/// valid name and the value it reads as, whether `off` is a name there and whether a plain
/// `off` reads as it, whether a number is a value there, and how to read the field back.
struct Surface {
    id: &'static str,
    doc: &'static str,
    line: u64,
    name: &'static str,
    /// The value the valid name reads as, written here rather than read back from the reader.
    reads_as: &'static str,
    takes_off: bool,
    bare_off: bool,
    takes_number: bool,
    read: fn(&str) -> Result<String, Error>,
}

const GENRE: &str = "schema_version: 3\nid: t\n";
const TAGGER: &str = "schema_version: 3\nid: t\ntag: procedure\n";

fn genre(doc: &str) -> Result<GenreSpec, Error> {
    GenreSpec::from_yaml(&format!("{GENRE}{doc}"))
}

fn tagger(doc: &str) -> Result<TaggerSpec, Error> {
    TaggerSpec::from_yaml(&format!("{TAGGER}{doc}"))
}

fn category(spec: &GenreSpec) -> &CategorySettings {
    &spec.categories["c"]
}

#[expect(
    clippy::panic,
    reason = "test helper: a bare level here is a failed test"
)]
fn table_of(spec: &GenreSpec) -> &slopvac_context::CategoryTable {
    match category(spec) {
        CategorySettings::Table(t) => t,
        CategorySettings::Level(l) => panic!("a bare level {l:?}, not a table"),
    }
}

#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test table: a reader that reads no field back is a failed test"
)]
const SURFACES: &[Surface] = &[
    Surface {
        id: "profile",
        doc: "profile: {v}\n",
        line: 3,
        name: "strict",
        reads_as: "Strict",
        takes_off: false,
        bare_off: false,
        takes_number: false,
        read: |d| genre(d).map(|s| format!("{:?}", s.profile.unwrap())),
    },
    Surface {
        id: "rule-level",
        doc: "rules:\n  r.a: {v}\n",
        line: 4,
        name: "error",
        reads_as: "Error",
        takes_off: true,
        bare_off: true,
        takes_number: false,
        read: |d| genre(d).map(|s| format!("{:?}", s.rules["r.a"])),
    },
    Surface {
        id: "signal-kind",
        doc: "detect:\n  signals:\n    - kind: {v}\n      pattern: x\n",
        line: 5,
        name: "heading",
        reads_as: "Heading",
        takes_off: false,
        bare_off: false,
        takes_number: false,
        read: |d| genre(d).map(|s| format!("{:?}", s.detect.unwrap().signals[0].kind)),
    },
    Surface {
        id: "category-severity",
        doc: "categories:\n  c:\n    severity: {v}\n",
        line: 5,
        name: "warning",
        reads_as: "Warning",
        takes_off: true,
        bare_off: true,
        takes_number: false,
        read: |d| genre(d).map(|s| format!("{:?}", table_of(&s).severity.unwrap())),
    },
    Surface {
        id: "category-minimum",
        doc: "categories:\n  c:\n    minimum_severity: {v}\n",
        line: 5,
        name: "warning",
        reads_as: "Warning",
        takes_off: true,
        bare_off: true,
        takes_number: false,
        read: |d| genre(d).map(|s| format!("{:?}", table_of(&s).minimum_severity.unwrap())),
    },
    Surface {
        id: "category-bare-level",
        doc: "categories:\n  c: {v}\n",
        line: 4,
        name: "warning",
        reads_as: "Warning",
        takes_off: true,
        bare_off: false,
        takes_number: false,
        read: |d| {
            genre(d).map(|s| match category(&s) {
                CategorySettings::Level(l) => format!("{l:?}"),
                CategorySettings::Table(t) => panic!("a table {t:?}, not a bare level"),
            })
        },
    },
    Surface {
        id: "budget",
        doc: "categories:\n  c:\n    max_per_100_words: {v}\n",
        line: 5,
        name: "none",
        reads_as: "None(None)",
        takes_off: false,
        bare_off: false,
        takes_number: true,
        read: |d| genre(d).map(|s| format!("{:?}", table_of(&s).max_per_100_words.unwrap())),
    },
    Surface {
        id: "tagger-scope",
        doc: "when:\n  sentence: x\nscope: {v}\n",
        line: 6,
        name: "section",
        reads_as: "Section",
        takes_off: false,
        bare_off: false,
        takes_number: false,
        read: |d| tagger(d).map(|s| format!("{:?}", s.scope.unwrap())),
    },
    Surface {
        id: "tagger-unit",
        doc: "when:\n  sentence: x\nunit: {v}\n",
        line: 6,
        name: "paragraph",
        reads_as: "Paragraph",
        takes_off: false,
        bare_off: false,
        takes_number: false,
        read: |d| tagger(d).map(|s| format!("{:?}", s.unit.unwrap())),
    },
    Surface {
        id: "block-kind",
        doc: "when:\n  block_kind: {v}\n",
        line: 5,
        name: "heading",
        reads_as: "Heading",
        takes_off: false,
        bare_off: false,
        takes_number: false,
        read: |d| tagger(d).map(|s| format!("{:?}", s.when.unwrap().block_kind.unwrap())),
    },
];

/// What a field does with an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Reads as the surface's valid name.
    Name,
    /// Reads as `off`, where `off` is a name.
    Off,
    /// Reads as a number, where a number is a value.
    Number,
    /// Refused.
    Refused,
}

/// One input: an id, the value text with `NAME` for the surface's valid name, and its verdict.
struct Input {
    id: &'static str,
    text: &'static str,
    verdict: fn(&Surface) -> Verdict,
}

const fn name(_: &Surface) -> Verdict {
    Verdict::Name
}
const fn refused(_: &Surface) -> Verdict {
    Verdict::Refused
}
const fn off(s: &Surface) -> Verdict {
    if s.takes_off {
        Verdict::Off
    } else {
        Verdict::Refused
    }
}
/// A plain `off` is the boolean `false` to a reader that asks for any value, as the bare level
/// of a category does, so there it is refused as a boolean like `false`; `"off"` reads.
const fn bare_off(s: &Surface) -> Verdict {
    if s.bare_off {
        Verdict::Off
    } else {
        Verdict::Refused
    }
}
const fn number(s: &Surface) -> Verdict {
    if s.takes_number {
        Verdict::Number
    } else {
        Verdict::Refused
    }
}

#[rustfmt::skip]
const INPUTS: &[Input] = &[
    Input { id: "bare", text: "NAME", verdict: name },
    Input { id: "double-quoted", text: "\"NAME\"", verdict: name },
    Input { id: "single-quoted", text: "'NAME'", verdict: name },
    Input { id: "str-tag", text: "!!str NAME", verdict: name },
    // The parser hands an escaped string over as an owned one.
    Input { id: "escaped-owned", text: "ESCAPED", verdict: name },
    Input { id: "trailing-comment", text: "NAME # note", verdict: name },
    Input { id: "tilde", text: "~", verdict: refused },
    Input { id: "null", text: "null", verdict: refused },
    Input { id: "empty", text: "", verdict: refused },
    Input { id: "false", text: "false", verdict: refused },
    Input { id: "true", text: "true", verdict: refused },
    Input { id: "yes", text: "yes", verdict: refused },
    Input { id: "no", text: "no", verdict: refused },
    Input { id: "on", text: "on", verdict: refused },
    Input { id: "off", text: "off", verdict: bare_off },
    Input { id: "quoted-off", text: "\"off\"", verdict: off },
    Input { id: "int-zero", text: "0", verdict: number },
    Input { id: "int-one", text: "1", verdict: number },
    Input { id: "float", text: "1.5", verdict: number },
    Input { id: "unknown", text: "NAME-x", verdict: refused },
    Input { id: "capitalised", text: "CAPITAL", verdict: refused },
    Input { id: "map-null", text: "{NAME: ~}", verdict: refused },
    Input { id: "map-empty", text: "{NAME: }", verdict: refused },
    Input { id: "map-index", text: "{0: ~}", verdict: refused },
    Input { id: "list", text: "[NAME]", verdict: refused },
    Input { id: "binary-base64", text: "!!binary BASE64", verdict: refused },
    Input { id: "binary-literal", text: "!!binary NAME", verdict: refused },
    Input { id: "local-tag", text: "!foo NAME", verdict: refused },
    Input { id: "name-tag", text: "!NAME NAME", verdict: refused },
    Input { id: "int-tag", text: "!!int 1", verdict: number },
    Input { id: "bool-tag", text: "!!bool false", verdict: refused },
    Input { id: "null-tag", text: "!!null ~", verdict: refused },
];

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn value(input: &Input, surface: &Surface) -> String {
    let escaped = format!(
        "\"\\x{:02x}{}\"",
        surface.name.as_bytes()[0],
        &surface.name[1..]
    );
    let mut capital = surface.name.to_owned();
    capital[..1].make_ascii_uppercase();
    input
        .text
        .replace("ESCAPED", &escaped)
        .replace("BASE64", &base64(surface.name.as_bytes()))
        .replace("CAPITAL", &capital)
        .replace("NAME", surface.name)
}

/// The one-based columns of the line that holds the value `text` in `surface`, from its
/// document: a refusal is reported on that line, at a column the parser picks.
fn columns(surface: &Surface, text: &str) -> std::ops::RangeInclusive<u64> {
    let width = surface
        .doc
        .lines()
        .find(|l| l.contains("{v}"))
        .map_or(0, |l| l.replace("{v}", text).len());
    1..=u64::try_from(width + 1).unwrap_or(u64::MAX)
}

#[test]
fn every_enum_field_takes_exactly_the_accepted_inputs_and_refuses_the_rest_at_the_value() {
    let mut wrong = Vec::new();
    for surface in SURFACES {
        for input in INPUTS {
            let text = value(input, surface);
            let doc = surface.doc.replace("{v}", &text);
            let got = (surface.read)(&doc);
            let verdict = (input.verdict)(surface);
            let ok = match (verdict, &got) {
                (Verdict::Name, Ok(read)) => read == surface.reads_as,
                (Verdict::Off, Ok(read)) => read == "Off",
                (Verdict::Number, Ok(read)) => read.starts_with("Limit("),
                (Verdict::Refused, Err(error)) => {
                    error.code() == "context-yaml-invalid"
                        && error.yaml_position().is_some_and(|(line, column)| {
                            line == surface.line && columns(surface, &text).contains(&column)
                        })
                }
                _ => false,
            };
            if !ok {
                let got = got.map_err(|e| (e.code(), e.yaml_position(), e.to_string()));
                wrong.push(format!(
                    "{}/{} `{text}`: want {verdict:?}, got {got:?}",
                    surface.id, input.id
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A deserializer that owns every string, such as `serde_json::from_value`, reads each name.
#[test]
fn an_owned_string_reads_as_the_name_at_every_field() {
    let genre: GenreSpec = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "id": "t",
        "profile": "strict",
        "rules": {"r.a": "off"},
        "detect": {"signals": [{"kind": "heading", "pattern": "x"}]},
        "categories": {
            "c": {"severity": "warning", "minimum_severity": "off", "max_per_100_words": "none"},
            "d": "error",
        },
    }))
    .unwrap();
    assert_eq!(format!("{:?}", genre.profile.unwrap()), "Strict");
    assert_eq!(format!("{:?}", genre.rules["r.a"]), "Off");
    assert!(matches!(genre.categories["d"], CategorySettings::Level(_)));
    let tagger: TaggerSpec = serde_json::from_value(serde_json::json!({
        "schema_version": 3,
        "id": "t",
        "tag": "procedure",
        "when": {"block_kind": "code-block"},
        "scope": "section",
        "unit": "list-item",
    }))
    .unwrap();
    assert_eq!(format!("{:?}", tagger.scope.unwrap()), "Section");
    assert_eq!(format!("{:?}", tagger.unit.unwrap()), "ListItem");
}
