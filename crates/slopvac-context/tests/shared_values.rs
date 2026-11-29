//! Values that a genre file shares with the config schema. The budget sentinel is the
//! `BUDGET_NONE` of `slopvac-config`, and the generated genre schema takes it from the config
//! schema, so a reader variant that drifts from it fails here and not in a user's file. The level
//! names are `slopvac_config::Level` itself, which `single_source.rs` holds to one declaration.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
#![allow(missing_docs, reason = "an integration test crate has no public API")]

use serde_json::json;
use slopvac_context::{Budget, NoBudget};

#[test]
fn the_budget_sentinel_that_config_publishes_reads_as_no_budget() {
    let budget: Budget = serde_json::from_value(json!(slopvac_config::BUDGET_NONE)).unwrap();
    assert_eq!(budget, Budget::None(NoBudget::None));
}
