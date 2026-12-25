//! Output invariants of the claims report and the review plan, written as schema conditions.
//!
//! The producers in `claims` and `review` keep these rules by construction. The schemas state
//! them too, so a consumer or a validator sees a combination that the binary never writes as a
//! contract breach. The conditions only constrain the schema: the wire bytes do not change.

use schemars::Schema;
use schemars::json_schema;
use serde_json::{Map, Value};
use slopvac_model::{ItemRole, if_then};

/// `{"properties": {key: {"const": value}}, "required": [key]}`.
fn is(key: &str, value: &Value) -> Value {
    Value::from(json_schema!({"properties": {key: {"const": value}}, "required": [key]}))
}

/// One `not required` condition per member that must be absent. A `false` property schema says the
/// same, but validators disagree on how they report it.
fn absent(keys: &[&str]) -> Value {
    Value::Array(
        keys.iter()
            .map(|key| Value::from(json_schema!({"not": {"required": [key]}})))
            .collect(),
    )
}

/// Append conditions to the schema's `allOf` list.
fn all_of(schema: &mut Schema, conditions: Vec<Value>) {
    let object: &mut Map<String, Value> = schema.ensure_object();
    let list = object
        .entry("allOf")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(list) = list {
        list.extend(conditions);
    }
}

/// A changed claim carries its original and a similarity above the alignment floor. An added
/// claim has no original, no removed literal and no negation in an original.
pub(crate) fn claim(schema: &mut Schema) {
    all_of(
        schema,
        vec![
            if_then(
                &is("change", &Value::from("changed")),
                &Value::from(json_schema!({
                    "required": ["original", "original_line"],
                    "properties": {"similarity": {"minimum": 0.35}},
                })),
            ),
            if_then(
                &is("change", &Value::from("added")),
                &Value::from(json_schema!({
                    "allOf": absent(&["original", "original_line"]),
                    "properties": {
                    "similarity": {"const": 0},
                    "literals_removed": {"maxItems": 0},
                    "negations_original": {"const": 0},
                    "negation_changed": {"const": false},
                }})),
            ),
        ],
    );
}

/// A dropped sentence that loses a literal, or that the revision covers below 0.6, is a fact
/// candidate. The other direction depends on rounding at the edge, so the schema leaves it open.
pub(crate) fn dropped(schema: &mut Schema) {
    let candidate = Value::from(json_schema!({"properties": {"fact_candidate": {"const": true}}}));
    all_of(
        schema,
        vec![
            if_then(
                &Value::from(
                    json_schema!({"properties": {"lost_literals": {"minItems": 1}}, "required": ["lost_literals"]}),
                ),
                &candidate,
            ),
            if_then(
                &Value::from(
                    json_schema!({"properties": {"token_coverage": {"exclusiveMaximum": 0.6}}, "required": ["token_coverage"]}),
                ),
                &candidate,
            ),
        ],
    );
}

/// Only a changed item carries the sentence before the change.
pub(crate) fn payload_item(schema: &mut Schema) {
    let others: Vec<&str> = ItemRole::ALL
        .iter()
        .copied()
        .filter(|role| *role != ItemRole::Changed)
        .map(ItemRole::as_str)
        .collect();
    all_of(
        schema,
        vec![
            if_then(
                &is("role", &Value::from(ItemRole::Changed.as_str())),
                &Value::from(json_schema!({"required": ["original"]})),
            ),
            if_then(
                &Value::from(json_schema!({
                    "properties": {"role": {"enum": others}},
                    "required": ["role"],
                })),
                &Value::from(json_schema!({"not": {"required": ["original"]}})),
            ),
        ],
    );
}

/// The payload kind decides which items it holds.
pub(crate) fn payload(schema: &mut Schema) {
    let passages = [ItemRole::Changed, ItemRole::Added, ItemRole::Dropped].map(ItemRole::as_str);
    all_of(
        schema,
        vec![
            if_then(
                &is("kind", &Value::from("none")),
                &Value::from(json_schema!({"properties": {"items": {"maxItems": 0}}})),
            ),
            if_then(
                &is("kind", &Value::from("passages")),
                &Value::from(json_schema!({"properties": {"items": {"items": {
                    "properties": {"role": {"enum": passages}},
                }}}})),
            ),
            if_then(
                &is("kind", &Value::from("document")),
                &Value::from(json_schema!({"properties": {"items": {
                    "minItems": 2,
                    "maxItems": 2,
                    "prefixItems": [
                        {"properties": {"role": {"const": ItemRole::OriginalDocument.as_str()}}},
                        {"properties": {"role": {"const": ItemRole::RevisedDocument.as_str()}}},
                    ],
                }}})),
            ),
        ],
    );
}

/// The review type decides the payload kind and whether a provider runs. A `mechanical` review
/// calls no provider, so it names no model, carries no notice and has no report. A plan that
/// compared the two models names both.
pub(crate) fn plan(schema: &mut Schema) {
    all_of(
        schema,
        vec![
            if_then(
                &is("review_type", &Value::from("mechanical")),
                &Value::from(json_schema!({"properties": {
                    "payload": {"properties": {"kind": {"const": "none"}}, "required": ["kind"]},
                    "uses_provider": {"const": false},
                    "notices": {"maxItems": 0},
                }, "allOf": absent(&["author_model", "reviewer_model", "report"])})),
            ),
            if_then(
                &is("review_type", &Value::from("update")),
                &Value::from(json_schema!({"properties": {
                    "payload": {"properties": {"kind": {"const": "passages"}}, "required": ["kind"]},
                    "uses_provider": {"const": true},
                }})),
            ),
            if_then(
                &is("review_type", &Value::from("rewrite")),
                &Value::from(json_schema!({"properties": {
                    "payload": {"properties": {"kind": {"const": "document"}}, "required": ["kind"]},
                    "uses_provider": {"const": true},
                }})),
            ),
            if_then(
                &is("reviewer_model_checked", &Value::from(true)),
                &Value::from(json_schema!({"required": ["author_model", "reviewer_model"]})),
            ),
            if_then(
                &is("uses_provider", &Value::from(false)),
                &Value::from(json_schema!({"allOf": absent(&["request"])})),
            ),
        ],
    );
}
