//! `slopvac reference`: the Markdown reference of the rules that ship with slopvac
//! (compat rows `cmd:reference`, `opt:reference:--write`, `opt:reference:--check`,
//! `behavior:reference-write`, `behavior:reference-check`).

use crate::rule_catalog::Catalog;

/// The reference document for `catalog`.
// STUB(slopvac-8l4.12.10): the renderer lands with the green commit of this bead.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the command is wired in the next commit")
)]
pub(crate) fn render(_catalog: &Catalog) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use slopvac_model::PackId;
    use slopvac_rules::{CompileOptions, RuleSet};

    use super::*;

    const ABC: &str = r#"{"schema_version":3,"id":"abc","title":"Abc title",
        "description":"Abc description.","weight":0.8,"rules":[
        {"id":"solo","name":"Solo name","message":"m","severity":"warning","scope":"prose",
         "match":{"kind":"tokens","tokens":["zzz"]},
         "ai_signal":"none","ai_signal_source":"unmeasured","citation":{"source":"s"}}]}"#;

    const CAT: &str = r#"{"schema_version":3,"id":"cat","title":"Cat's | title",
        "description":"Cat description.","weight":1.5,
        "recommended_for":["consumer","reference"],"rules":[
        {"id":"zeta","name":"Zeta name","message":"m","severity":"suggestion",
         "scope":"document","match":{"kind":"judgement","question":"Is it so?"},
         "examples":[{"bad":"Bad one.","good":"","note":"A note."},
                     {"bad":"Bad `two`.","good":"Good two."},
                     {"bad":"Bad three.","good":"Good three."}],
         "ai_signal":"weak","ai_signal_source":"catalog",
         "citation":{"source":"s","url":"https://example.com/z"}},
        {"id":"beta","name":"Beta name","message":"m","severity":"warning","scope":"prose",
         "text_type":"procedural","applies_to":{"genres":["reference"]},
         "match":{"kind":"tokens","tokens":["yyy"]},"fix":"Fix beta.",
         "exceptions":[{"name":"quoted"}],
         "ai_signal":"none","ai_signal_source":"unmeasured",
         "citation":{"source":"s","orwell_ref":"2"}},
        {"id":"alpha","name":"Alpha name","message":"m","severity":"error",
         "scope":"sentence","match":{"kind":"tokens","tokens":["xxx"]},
         "ai_signal":"strong","ai_signal_source":"measured",
         "citation":{"source":"s","ste_ref":"9:4.2","url":"https://example.com/ste"}}]}"#;

    fn fixture() -> Catalog {
        let set = RuleSet::from_sources(
            &PackId::new("t").expect("a plugin id"),
            [
                (PathBuf::from("cat.json"), CAT.to_owned()),
                (PathBuf::from("abc.json"), ABC.to_owned()),
            ],
            &CompileOptions::default(),
        )
        .expect("the fixture loads");
        Catalog::from_sets(vec![set])
    }

    #[test]
    fn the_fixture_catalog_renders_as_the_hand_written_reference() {
        let want = include_str!("../tests/fixtures/reference/fixture.md");
        assert_eq!(render(&fixture()), want);
    }
}
