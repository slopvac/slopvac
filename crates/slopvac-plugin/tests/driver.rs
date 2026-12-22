//! The driver's lifecycle through `Plugin::serve` on in-process pipes: the early cancel answer,
//! a deferred cancel, end of input with a stuck handler, a panicking handler, a host over
//! `maxInFlight`, and a binary reply that does not fit.

use std::io::{BufReader, PipeReader, PipeWriter, Write};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{Value, json};
use slopvac_plugin::{
    BinaryDocument, BinaryOutcome, BinarySegment, Context, Document, HookError, Plugin, Span, Tag,
    encode_frame, read_frame,
};

#[cfg(test)]
mod host {
    use super::*;

    /// A gate that handlers wait on until the test opens it. It counts the handlers that
    /// reached it.
    #[derive(Clone, Default)]
    pub(super) struct Gate(Arc<(Mutex<(bool, usize)>, Condvar)>);

    impl Gate {
        pub(super) fn wait(&self) {
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            state.1 += 1;
            changed.notify_all();
            while !state.0 {
                state = changed.wait(state).unwrap();
            }
        }

        /// Wait until `n` handlers wait at the gate.
        pub(super) fn entered(&self, n: usize) {
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            while state.1 < n {
                state = changed.wait(state).unwrap();
            }
        }

        pub(super) fn open(&self) {
            let (state, changed) = &*self.0;
            state.lock().unwrap().0 = true;
            changed.notify_all();
        }
    }

    /// A tagger that waits on `gate` for a document whose text is `block`, panics for
    /// `panic`, and tags any other document at once. It ignores cancellation.
    pub(super) fn plugin(gate: &Gate, max_in_flight: usize) -> Plugin {
        let gate = gate.clone();
        let tag = move |doc: &Document, _ctx: &Context| -> Result<Vec<Tag>, HookError> {
            match doc.text.as_str() {
                "block" => gate.wait(),
                "panic" => panic!("the handler panicked"),
                _ => {}
            }
            Ok(vec![Tag::new("code", Span::new(0, 1), 1.0, "x")])
        };
        Plugin::new("test", "1")
            .unwrap()
            .max_in_flight(max_in_flight)
            .unwrap()
            .tagger("t", &["code"], tag)
            .unwrap()
    }

    /// The host side of a served plugin.
    pub(super) struct Host {
        to: Option<PipeWriter>,
        from: BufReader<PipeReader>,
        pub(super) status: Receiver<i32>,
    }

    impl Host {
        pub(super) fn start(plugin: Plugin) -> Self {
            let (input, to) = std::io::pipe().unwrap();
            let (from, output) = std::io::pipe().unwrap();
            let (done, status) = channel();
            std::thread::spawn(move || done.send(plugin.serve(BufReader::new(input), output)));
            Self {
                to: Some(to),
                from: BufReader::new(from),
                status,
            }
        }

        pub(super) fn send_body(&mut self, body: &[u8]) {
            let to = self.to.as_mut().unwrap();
            to.write_all(&encode_frame(body)).unwrap();
            to.flush().unwrap();
        }

        pub(super) fn send(&mut self, message: &Value) {
            self.send_body(&serde_json::to_vec(message).unwrap());
        }

        pub(super) fn recv(&mut self) -> Value {
            let body = read_frame(&mut self.from, 1 << 24).unwrap().unwrap();
            serde_json::from_slice(&body).unwrap()
        }

        pub(super) fn close_input(&mut self) {
            self.to = None;
        }

        pub(super) fn initialize(&mut self, max_message_bytes: u64) {
            self.send(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": 1, "hostInfo": {"name": "t", "version": "1"},
                "capabilities": {"hooks": ["tagger", "binary-extractor"], "features": []},
                "offline": false,
                "limits": {"maxMessageBytes": max_message_bytes, "maxBatchDocuments": 64}}}),
            );
            assert!(self.recv()["result"].is_object());
            self.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
        }

        pub(super) fn tag(&mut self, id: u64, text: &str) {
            self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tagger/tag",
                "params": {"tagger": "t", "documents": [{"id": "d", "text": text}]}}));
        }

        pub(super) fn cancel(&mut self, id: u64) {
            self.send(
                &json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": id}}),
            );
        }
    }

    /// The `(id, error code)` of a response, with `None` for a result.
    pub(super) fn answer(response: &Value) -> (u64, Option<i64>) {
        (
            response["id"].as_u64().unwrap(),
            response["error"]["code"].as_i64(),
        )
    }
}

use host::{Gate, Host, answer, plugin};

const CANCELLED: Option<i64> = Some(-32005);

#[test]
fn a_cancel_is_answered_at_once_and_the_late_result_is_dropped() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    host.tag(2, "block");
    host.cancel(2);
    assert_eq!(answer(&host.recv()), (2, CANCELLED));
    // The answered request no longer counts toward maxInFlight 1.
    host.tag(3, "fast");
    assert_eq!(answer(&host.recv()), (3, None));
    gate.open();
    host.tag(4, "fast");
    assert_eq!(
        answer(&host.recv()),
        (4, None),
        "request 2 got no second answer"
    );
}

#[test]
fn a_cancel_past_64_running_cancelled_handlers_is_deferred_and_the_result_answers_it() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    for (id, running) in (2..=65).zip(1..) {
        host.tag(id, "block");
        // Each handler runs before its cancel, so it holds its thread until the gate opens.
        gate.entered(running);
        host.cancel(id);
        assert_eq!(answer(&host.recv()), (id, CANCELLED));
    }
    host.tag(66, "block");
    // The handler runs before the cancel arrives, so only its result can answer.
    gate.entered(65);
    host.cancel(66);
    // The reader takes messages in order: once it answers this, it has taken the cancel.
    host.send(&json!({"jsonrpc": "2.0", "id": 67, "method": "x/sync"}));
    assert_eq!(answer(&host.recv()), (67, Some(-32601)));
    gate.open();
    assert_eq!(
        answer(&host.recv()),
        (66, None),
        "the deferred request is answered by its handler's result"
    );
    host.tag(68, "fast");
    assert_eq!(answer(&host.recv()), (68, None));
}

#[test]
fn end_of_input_ends_serve_with_a_handler_still_running() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    host.tag(2, "block");
    host.close_input();
    assert_eq!(host.status.recv().unwrap(), 1, "no shutdown came first");
    gate.open();
}

#[test]
fn shutdown_then_exit_writes_the_reply_and_gives_status_0() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    host.tag(2, "block");
    host.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}));
    let reply = host.recv();
    assert_eq!(
        (reply["id"].as_u64(), reply.get("result")),
        (Some(3), Some(&Value::Null))
    );
    host.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
    assert_eq!(host.status.recv().unwrap(), 0);
    gate.open();
}

#[test]
fn a_panicking_handler_gets_internal_error_and_the_plugin_keeps_running() {
    let mut host = Host::start(plugin(&Gate::default(), 1));
    host.initialize(1 << 24);
    host.tag(2, "panic");
    assert_eq!(answer(&host.recv()), (2, Some(-32603)));
    host.tag(3, "fast");
    assert_eq!(answer(&host.recv()), (3, None));
}

#[test]
fn a_request_over_max_in_flight_is_a_host_fault_and_ends_with_status_1() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    host.tag(2, "block");
    host.tag(3, "fast");
    assert_eq!(host.status.recv().unwrap(), 1);
    gate.open();
}

#[test]
fn a_duplicate_key_is_a_framing_error_and_ends_with_status_1() {
    let mut host = Host::start(plugin(&Gate::default(), 1));
    host.send_body(br#"{"jsonrpc":"2.0","jsonrpc":"2.0","method":"x"}"#);
    assert_eq!(host.status.recv().unwrap(), 1);
}

#[test]
fn a_binary_reply_that_does_not_fit_fails_only_its_largest_document() {
    let extract = |doc: &BinaryDocument, _ctx: &Context| {
        let text = if doc.id == "big" {
            "\\".repeat(40_000)
        } else {
            "small".to_owned()
        };
        Ok(BinaryOutcome::Extracted {
            segments: vec![BinarySegment::new(
                "p",
                "l",
                Span::new(0, 0),
                text,
                "prose",
                "body",
            )],
            unsupported: Vec::new(),
        })
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .binary_extractor("b", &["docx"], extract)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(65_536);
    let doc = |id: &str| json!({"id": id, "format": "docx", "byte_length": 0, "bytes": ""});
    host.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "binary-extractor/extract",
        "params": {"extractor": "b", "documents": [doc("big"), doc("small")]}}),
    );
    let reply = host.recv();
    let results = reply["result"]["results"].as_array().unwrap();
    let by_id = |id: &str| results.iter().find(|e| e["document"] == id).unwrap();
    assert_eq!(by_id("big")["error"]["code"], -32004);
    assert_eq!(by_id("small")["segments"][0]["text"], "small");
}
