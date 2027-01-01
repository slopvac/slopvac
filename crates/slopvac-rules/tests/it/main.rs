//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

mod common;

mod conformance;
mod core_rules;
mod jit_scope;
mod load_errors;
mod omitted_that;
mod pattern_cap;
mod pos_condition;
mod token_spans;
mod typed_categories;
mod unbounded_scan;
mod unique_scale;
mod whitespace_work;
