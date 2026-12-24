//! Conformance row R3 (policies.md section 4): a path inside the project root appears in log
//! records relative to it, and a path outside it as `<external>/<file name>`.
//!
//! The run is in process, with a subscriber that keeps each event's level and fields as values. The
//! test reads the field `document` of the `lint input` records and never parses text from
//! the CLI. It changes the working directory, which is the project root of a lint run, so
//! this file holds one test.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::sync::{Arc, Mutex};

use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

/// One event: its message and its fields, each as the `Debug` form of its value.
type Fields = BTreeMap<String, String>;

#[derive(Default)]
struct Capture(Mutex<Vec<Fields>>);

struct Collect<'a>(&'a mut Fields);

impl Visit for Collect<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }
}

impl Subscriber for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::new();
        event.record(&mut Collect(&mut fields));
        self.0.lock().unwrap().push(fields);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

/// The `document` fields of the `lint input` events of one lint run on `operands`, and every
/// field value of every event.
fn trace_of(operands: &[&str]) -> (Vec<String>, Vec<String>) {
    let capture = Arc::new(Capture::default());
    let dispatch = tracing::Dispatch::new(Arc::clone(&capture));
    let args = ["slopvac", "lint", "--format", "json"]
        .into_iter()
        .chain(operands.iter().copied());
    let _code = tracing::dispatcher::with_default(&dispatch, || {
        main_with_io(args, &MapEnv::default(), &mut Vec::new(), &mut Vec::new())
    });
    let events = capture.0.lock().unwrap();
    let documents = events
        .iter()
        .filter(|f| f.get("message").map(String::as_str) == Some("lint input"))
        .filter_map(|f| f.get("document").cloned())
        .collect();
    let values = events.iter().flat_map(|f| f.values().cloned()).collect();
    (documents, values)
}

mod conformance {
    use super::*;

    /// Conformance: R3
    #[test]
    fn log_records_label_a_path_relative_to_the_root_or_as_external() {
        // It changes the working directory, so it runs alone in a child process.
        let name =
            crate::test_name!("log_records_label_a_path_relative_to_the_root_or_as_external");
        crate::own_process::in_own_process(name, || {
            let root = tempfile::tempdir().expect("project");
            let outside = tempfile::tempdir().expect("outside");
            let root_path = root.path().canonicalize().expect("canonical root");
            let outside_path = outside.path().canonicalize().expect("canonical outside");
            fs::write(root_path.join("slopvac.toml"), "schema_version = 3\n").unwrap();
            fs::create_dir(root_path.join("docs")).unwrap();
            fs::write(root_path.join("docs/in.md"), "# In\n").unwrap();
            fs::write(outside_path.join("out.md"), "# Out\n").unwrap();
            std::env::set_current_dir(&root_path).expect("enter the project");

            let absolute_in = root_path.join("docs/in.md").display().to_string();
            let absolute_out = outside_path.join("out.md").display().to_string();
            let operands = ["docs/in.md", &absolute_in, "docs", &absolute_out];
            let (documents, values) = trace_of(&operands);

            // Each operand gets one record, in order, with the label the policy requires.
            assert_eq!(
                documents,
                [
                    "\"docs/in.md\"",
                    "\"docs/in.md\"",
                    "\"docs\"",
                    "\"<external>/out.md\"",
                ]
            );
            // No field of any record holds the absolute path of either directory.
            for forbidden in [
                root_path.display().to_string(),
                outside_path.display().to_string(),
            ] {
                assert!(
                    values.iter().all(|v| !v.contains(&forbidden)),
                    "`{forbidden}` is in a record: {values:#?}"
                );
            }
        });
    }
}
