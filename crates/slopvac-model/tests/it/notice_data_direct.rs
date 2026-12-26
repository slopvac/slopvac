//! The review payload types enforce their own invariants when they are read directly, not
//! only inside a `Notice`, and each has a constructor of its own.

use std::num::NonZeroUsize;

use rstest::rstest;
use serde_json::{Value, json};
use slopvac_model::{
    AuthorSource, ItemLocation, ItemRole, ModelMismatchNoticeData, ModelSameNoticeData,
    NoticeError, PathBudgetNoticeData, RequestedSource, ReviewerSource, UnknownRuleNoticeData,
};

/// The one-based `line`, for `line` of at least 1.
fn at(line: usize) -> NonZeroUsize {
    NonZeroUsize::MIN.saturating_add(line.saturating_sub(1))
}

fn same(reviewer_source: &str, items: Option<Value>) -> Value {
    let mut data = json!({
        "author": "a", "author_source": "flag",
        "reviewer": "a", "reviewer_source": reviewer_source,
    });
    if let Some(items) = items {
        data["items"] = items;
    }
    data
}

fn listed() -> Value {
    json!([{"role": "changed", "line": 3}])
}

#[rstest]
#[case::reported_without_items(same("reported", None))]
#[case::reported_with_empty_items(same("reported", Some(json!([]))))]
#[case::flag_with_items(same("flag", Some(listed())))]
#[case::provider_with_items(same("provider", Some(listed())))]
fn model_same_data_off_its_items_rule_is_refused_when_read_directly(#[case] data: Value) {
    assert!(serde_json::from_value::<ModelSameNoticeData>(data).is_err());
}

#[rstest]
#[case::flag_without_items(same("flag", None))]
#[case::reported_with_items(same("reported", Some(listed())))]
fn model_same_data_on_its_items_rule_is_read_directly(#[case] data: Value) {
    assert!(serde_json::from_value::<ModelSameNoticeData>(data).is_ok());
}

#[test]
fn mismatch_data_with_an_empty_list_is_refused_when_read_directly() {
    let data = json!({
        "requested": "a", "requested_source": "flag", "reported": "b", "items": [],
    });
    assert!(serde_json::from_value::<ModelMismatchNoticeData>(data).is_err());
}

#[test]
fn mismatch_data_with_items_is_read_directly() {
    let data = json!({
        "requested": "a", "requested_source": "flag", "reported": "b", "items": listed(),
    });
    assert!(serde_json::from_value::<ModelMismatchNoticeData>(data).is_ok());
}

#[test]
fn an_item_location_is_read_from_an_object_and_not_from_an_array() {
    let object = json!({"role": "changed", "line": 3});
    let read = serde_json::from_value::<ItemLocation>(object).unwrap();
    assert_eq!(read, ItemLocation::new(ItemRole::Changed, at(3)));
    assert!(serde_json::from_value::<ItemLocation>(json!(["changed", 3])).is_err());
}

#[test]
fn the_path_budget_constructor_keeps_each_value() {
    let data = PathBudgetNoticeData::new("tags", 7, "docs/a.md");
    assert_eq!(
        serde_json::to_value(&data).unwrap(),
        json!({"budget": "tags", "limit": 7, "path": "docs/a.md"})
    );
}

#[test]
fn the_unknown_rule_constructor_leaves_an_unknown_position_out() {
    let data = UnknownRuleNoticeData::new("a.b", Some(at(2)), None);
    assert_eq!(
        serde_json::to_value(&data).unwrap(),
        json!({"rule": "a.b", "line": 2})
    );
}

#[test]
fn the_renamed_rule_constructor_leaves_an_unknown_position_out() {
    let data = slopvac_model::RenamedRuleNoticeData::new("a.b", "core:c.d", Some(at(2)), None);
    assert_eq!(
        serde_json::to_value(&data).unwrap(),
        json!({"rule": "a.b", "renamed_to": "core:c.d", "line": 2})
    );
}

#[test]
fn the_model_same_constructor_refuses_items_that_disagree_with_the_source() {
    let refused = ModelSameNoticeData::new(
        "a",
        AuthorSource::Flag,
        "a",
        ReviewerSource::Reported,
        vec![],
    )
    .err();
    assert_eq!(
        refused,
        Some(NoticeError::DataShape("review-model-same".to_owned()))
    );
    let built = ModelSameNoticeData::new(
        "a",
        AuthorSource::Flag,
        "a",
        ReviewerSource::Reported,
        vec![ItemLocation::new(ItemRole::Added, at(1))],
    )
    .unwrap();
    assert_eq!(built.items.map(|i| i.len()), Some(1));
}

#[test]
fn the_mismatch_constructor_refuses_an_empty_list() {
    let refused = ModelMismatchNoticeData::new("a", RequestedSource::Config, "b", vec![]).err();
    assert_eq!(
        refused,
        Some(NoticeError::DataShape(
            "review-model-reported-mismatch".to_owned()
        ))
    );
}
