//! Config refuses the reserved plugin names. Expected values are written out, not read from the
//! constants, so a change to the reserved set fails here.

use rstest::rstest;
use slopvac_config::tree::parse_toml;
use slopvac_config::{Code, validate_config};

fn diagnostics(body: &str) -> Result<Vec<slopvac_config::Diagnostic>, Box<dyn std::error::Error>> {
    let text = format!("schema_version = 3\n\n{body}");
    Ok(validate_config(&parse_toml(&text)?, &text))
}

#[test]
fn a_plugin_entry_with_the_id_core_is_an_invalid_value_at_its_id()
-> Result<(), Box<dyn std::error::Error>> {
    let diags = diagnostics("[[plugins]]\nid = \"core\"\nsource = \"../plugins/x\"\n")?;
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].code, Code::InvalidValue);
    assert_eq!(diags[0].pointer(), "/plugins/0/id");
    Ok(())
}

#[rstest]
#[case::built_in("core")]
#[case::first_party("slopvac")]
fn an_extra_index_may_not_take_a_reserved_name(
    #[case] name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let body = format!(
        "[index]\n\n[[index.extra]]\nname = \"{name}\"\nsource = \"https://example.com/index\"\n"
    );
    let diags = diagnostics(&body)?;
    assert_eq!(diags.len(), 1, "{diags:#?}");
    assert_eq!(diags[0].code, Code::InvalidValue);
    assert_eq!(diags[0].pointer(), "/index/extra/0/name");
    Ok(())
}
