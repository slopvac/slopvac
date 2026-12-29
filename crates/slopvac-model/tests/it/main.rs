//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

mod common;

mod columns;
mod conformance;
mod contract;
mod finding_builder;
mod genre_ref;
mod ids_serde;
mod invariants;
mod notice_data;
mod notice_data_decode;
mod notice_data_direct;
mod notice_data_shapes;
mod notices;
mod origin;
mod report_serde;
mod safety_net;
mod slug;
mod whole_numbers;
