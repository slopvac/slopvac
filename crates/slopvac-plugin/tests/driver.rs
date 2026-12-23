//! The driver's lifecycle through `Plugin::serve` on in-process pipes: the early cancel answer,
//! a deferred cancel, end of input with a stuck handler, a panicking handler, a host over
//! `maxInFlight`, and a binary reply that does not fit.

use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{Value, json};
use slopvac_plugin::{
    BinaryDocument, BinaryError, BinaryOutcome, BinarySegment, Context, Document, HookError,
    Plugin, RecipeFile, Segment, Span, Tag, encode_frame, read_frame,
};

#[cfg(test)]
mod host {
    use super::*;

    /// A gate that handlers wait on until the test opens it. It counts the handlers that
    /// reached it and the handler threads that ended.
    #[derive(Clone, Default)]
    pub(super) struct Gate(Arc<(Mutex<GateState>, Condvar)>);

    #[derive(Default)]
    pub(super) struct GateState {
        open: bool,
        entered: usize,
        exited: usize,
    }

    /// Counts a handler thread as exited when the thread ends. A thread-local destructor runs
    /// after the driver's worker closure returns, so after it queued or dropped the result.
    struct OnExit(Gate);

    impl Drop for OnExit {
        fn drop(&mut self) {
            let (state, changed) = &*(self.0).0;
            state.lock().unwrap().exited += 1;
            changed.notify_all();
        }
    }

    thread_local! {
        static ON_EXIT: std::cell::RefCell<Option<OnExit>> = const { std::cell::RefCell::new(None) };
    }

    impl Gate {
        pub(super) fn wait(&self) {
            ON_EXIT.with(|on_exit| *on_exit.borrow_mut() = Some(OnExit(self.clone())));
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            state.entered += 1;
            changed.notify_all();
            while !state.open {
                state = changed.wait(state).unwrap();
            }
        }

        /// Wait until `n` handlers wait at the gate.
        pub(super) fn entered(&self, n: usize) {
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            while state.entered < n {
                state = changed.wait(state).unwrap();
            }
        }

        /// Wait until the threads of `n` handlers that reached the gate ended.
        pub(super) fn exited(&self, n: usize) {
            let (state, changed) = &*self.0;
            let mut state = state.lock().unwrap();
            while state.exited < n {
                state = changed.wait(state).unwrap();
            }
        }

        pub(super) fn open(&self) {
            let (state, changed) = &*self.0;
            state.lock().unwrap().open = true;
            changed.notify_all();
        }
    }

    /// A tagger that waits on `gate` for a document whose text is `block`, panics for
    /// `panic`, gives a reply of about 400 kB for `big`, and tags any other document at once.
    /// It ignores cancellation.
    pub(super) fn plugin(gate: &Gate, max_in_flight: usize) -> Plugin {
        let gate = gate.clone();
        let tag = move |doc: &Document, _ctx: &Context| -> Result<Vec<Tag>, HookError> {
            match doc.text.as_str() {
                "block" => gate.wait(),
                "panic" => panic!("the handler panicked"),
                "big" => return Ok(vec![Tag::new("code", Span::new(0, 1), 1.0, "x"); 8000]),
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
            self.next().expect("the plugin closed its output")
        }

        /// Wait until the plugin's next frame starts to arrive, without reading it.
        pub(super) fn output_started(&mut self) {
            assert_ne!(self.from.fill_buf().unwrap().len(), 0);
        }

        /// The next frame, or `None` once the plugin closed its output.
        pub(super) fn next(&mut self) -> Option<Value> {
            let body = read_frame(&mut self.from, 1 << 24).unwrap()?;
            Some(serde_json::from_slice(&body).unwrap())
        }

        /// `shutdown` and `exit`, then every frame up to the end of the plugin's output.
        pub(super) fn terminate(&mut self, id: u64) -> Vec<Value> {
            self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"}));
            self.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
            std::iter::from_fn(|| self.next()).collect()
        }

        pub(super) fn close_input(&mut self) {
            self.to = None;
        }

        pub(super) fn initialize(&mut self, max_message_bytes: u64) {
            self.send(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": 1, "hostInfo": {"name": "t", "version": "1"},
                "capabilities": {"hooks": ["tagger", "extractor", "binary-extractor", "recipe"], "features": []},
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

    /// The entry of `document` in a batch result.
    pub(super) fn entry<'a>(reply: &'a Value, document: &str) -> &'a Value {
        reply["result"]["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["document"] == document)
            .unwrap()
    }

    /// A writer that blocks in its first write for good, the host that stopped reading the
    /// plugin's output. It reports once it holds that write.
    pub(super) struct Blocked(pub(super) Sender<()>);

    impl Write for Blocked {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            let _ = self.0.send(());
            loop {
                std::thread::park();
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Input the test hands over in chunks, with the input held open between them. Each
    /// time the reader asks for more after it took every byte so far, the input reports it,
    /// so the test knows the reader handled every message it was sent. A dropped sender is
    /// end of input.
    pub(super) struct Chunked {
        pub(super) chunks: Receiver<Vec<u8>>,
        pub(super) current: std::io::Cursor<Vec<u8>>,
        pub(super) drained: Sender<()>,
    }

    impl Read for Chunked {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            loop {
                let n = self.current.read(buf)?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                let _ = self.drained.send(());
                match self.chunks.recv() {
                    Ok(chunk) => self.current = std::io::Cursor::new(chunk),
                    Err(_) => return Ok(0),
                }
            }
        }
    }
}

use host::{Blocked, Chunked, Gate, Host, answer, entry, plugin};

const CANCELLED: Option<i64> = Some(-32005);

#[test]
fn a_cancel_is_answered_at_once_and_the_late_result_is_dropped() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 1));
    host.initialize(1 << 24);
    host.tag(2, "block");
    gate.entered(1);
    host.cancel(2);
    assert_eq!(answer(&host.recv()), (2, CANCELLED));
    // The answered request no longer counts toward maxInFlight 1.
    host.tag(3, "fast");
    assert_eq!(answer(&host.recv()), (3, None));
    gate.open();
    // The worker's thread ended, so it queued or dropped the late result before shutdown.
    gate.exited(1);
    let rest: Vec<_> = host.terminate(4).iter().map(answer).collect();
    assert_eq!(rest, [(4, None)], "request 2 got no second answer");
    assert_eq!(host.status.recv().unwrap(), 0);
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
    gate.entered(1);
    host.close_input();
    assert_eq!(host.status.recv().unwrap(), 1, "no shutdown came first");
    gate.open();
}

#[test]
fn shutdown_then_exit_writes_the_reply_and_gives_status_0() {
    let gate = Gate::default();
    let mut host = Host::start(plugin(&gate, 2));
    host.initialize(1 << 24);
    host.tag(2, "block");
    gate.entered(1);
    // The writer is inside a reply larger than the pipe holds, and the host reads nothing
    // more until `exit`, so the `shutdown` reply is still queued when `exit` arrives.
    host.tag(3, "big");
    host.output_started();
    let frames = host.terminate(4);
    let replies: Vec<_> = frames
        .iter()
        .map(|r| {
            (
                r["id"].as_u64(),
                r.get("result").is_some_and(Value::is_null),
            )
        })
        .collect();
    assert_eq!(replies, [(Some(3), false), (Some(4), true)]);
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
fn a_non_finite_number_in_an_unknown_params_field_is_ignored() {
    let mut host = Host::start(plugin(&Gate::default(), 1));
    host.initialize(1 << 24);
    host.send_body(
        br#"{"jsonrpc":"2.0","id":2,"method":"tagger/tag","params":{"tagger":"t","x-future":1e999,"documents":[{"id":"d","text":"fast","ext":[1e999]}]}}"#,
    );
    let reply = host.recv();
    assert_eq!(answer(&reply), (2, None), "{reply}");
    assert_eq!(
        entry(&reply, "d")["tags"].as_array().map(Vec::len),
        Some(1),
        "{reply}"
    );
}

#[test]
fn a_non_finite_number_in_a_field_the_hook_reads_gets_invalid_params() {
    let mut host = Host::start(plugin(&Gate::default(), 1));
    host.initialize(1 << 24);
    host.send_body(
        br#"{"jsonrpc":"2.0","id":2,"method":"tagger/tag","params":{"tagger":"t","documents":[{"id":"d","text":"fast","path":1e999}]}}"#,
    );
    assert_eq!(answer(&host.recv()), (2, Some(-32602)));
    host.tag(3, "fast");
    assert_eq!(answer(&host.recv()), (3, None), "the session goes on");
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

#[test]
fn an_extractor_document_with_overlapping_segments_fails_alone() {
    let extract = |doc: &Document, _ctx: &Context| {
        let spans: &[(u64, u64)] = if doc.id == "bad" {
            &[(0, 2), (1, 3)]
        } else {
            &[(0, 1), (1, 3)]
        };
        Ok(spans
            .iter()
            .map(|&(start, end)| Segment::new(Span::new(start, end), "prose"))
            .collect())
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .extractor("e", &[".txt"], extract)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    host.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "extractor/extract",
        "params": {"extractor": "e", "documents": [
            {"id": "good", "text": "abc"}, {"id": "bad", "text": "abc"}]}}),
    );
    let reply = host.recv();
    assert_eq!(entry(&reply, "bad")["error"]["code"], -32603);
    assert_eq!(
        entry(&reply, "good")["segments"][1]["span"],
        json!({"start": 1, "end": 3})
    );
}

#[test]
fn a_binary_document_with_invalid_output_fails_alone() {
    let extract = |doc: &BinaryDocument, _ctx: &Context| {
        let segments = if doc.id == "bad" {
            Vec::new()
        } else {
            vec![BinarySegment::new(
                "p",
                "l",
                Span::new(0, 0),
                "text",
                "prose",
                "body",
            )]
        };
        Ok(BinaryOutcome::Extracted {
            segments,
            unsupported: Vec::new(),
        })
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .binary_extractor("b", &["docx"], extract)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    let doc = |id: &str| json!({"id": id, "format": "docx", "byte_length": 0, "bytes": ""});
    host.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "binary-extractor/extract",
        "params": {"extractor": "b", "documents": [doc("good"), doc("bad")]}}),
    );
    let reply = host.recv();
    assert_eq!(entry(&reply, "bad")["error"]["code"], -32603);
    assert_eq!(entry(&reply, "good")["outcome"], "extracted");
}

#[test]
fn the_257th_reader_answer_the_host_does_not_read_ends_serve_before_end_of_input() {
    // Each request before `initialize` gets an error from the reader. The writer holds the
    // first in a write that never ends, so the next answers wait in the control lane.
    let frames = |ids: std::ops::RangeInclusive<u64>| -> Vec<u8> {
        ids.flat_map(|id| {
            let body = json!({"jsonrpc": "2.0", "id": id, "method": "x"});
            encode_frame(&serde_json::to_vec(&body).unwrap())
        })
        .collect()
    };
    let wait = std::time::Duration::from_secs(10);
    let (chunks, from_test) = channel();
    let (drained_tx, drained) = channel();
    let (writing_tx, writing) = channel();
    let input = Chunked {
        chunks: from_test,
        current: std::io::Cursor::new(Vec::new()),
        drained: drained_tx,
    };
    let plugin = plugin(&Gate::default(), 1);
    let (done, status) = channel();
    std::thread::spawn(move || done.send(plugin.serve(BufReader::new(input), Blocked(writing_tx))));
    drained.recv_timeout(wait).unwrap();
    chunks.send(frames(1..=1)).unwrap();
    writing
        .recv_timeout(wait)
        .expect("the writer holds the first answer");
    drained.recv_timeout(wait).unwrap();
    chunks.send(frames(2..=257)).unwrap();
    // The reader asks for more input: it took all 256 and queued every answer.
    drained
        .recv_timeout(wait)
        .expect("256 queued answers keep the session going");
    assert!(
        status.try_recv().is_err(),
        "serve ended at 256 queued answers"
    );
    chunks.send(frames(258..=258)).unwrap();
    assert_eq!(
        status.recv_timeout(wait),
        Ok(1),
        "the 257th queued answer ends serve with the host-fault status, input still open"
    );
    drop(chunks);
}

/// The `initialize` reply of `plugin`.
fn capabilities(plugin: Plugin) -> Value {
    let mut host = Host::start(plugin);
    host.send(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1, "hostInfo": {"name": "t", "version": "1"},
        "capabilities": {"hooks": ["tagger"], "features": ["x-a"]},
        "offline": false,
        "limits": {"maxMessageBytes": 1 << 20, "maxBatchDocuments": 64}}}),
    );
    host.recv()["result"]["capabilities"].clone()
}

/// The manifest lists a hook's tags, suffixes and harnesses (section 4), so a hook may leave
/// them out of the reply, as the Python SDK's decorators do.
#[test]
fn a_hook_registered_without_tags_suffixes_or_harnesses_leaves_them_out_of_the_reply() {
    let tag = |_: &Document, _: &Context| -> Result<Vec<Tag>, HookError> { Ok(Vec::new()) };
    let extract = |_: &Document, _: &Context| -> Result<Vec<Segment>, HookError> { Ok(Vec::new()) };
    let plan = |_: &str,
                _: &serde_json::Map<String, Value>,
                _: &Context|
     -> Result<Vec<slopvac_plugin::RecipeFile>, HookError> { Ok(Vec::new()) };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .tagger("t", &[], tag)
        .unwrap()
        .extractor("e", &[], extract)
        .unwrap()
        .recipe("r", &[], plan)
        .unwrap();
    assert_eq!(
        capabilities(plugin)["hooks"],
        json!([
            {"kind": "tagger", "id": "t"},
            {"kind": "extractor", "id": "e"},
            {"kind": "recipe", "id": "r"}
        ])
    );
}

/// The host checks the required and the optional list each on its own (`FeatureSet`).
#[test]
fn a_feature_may_be_both_required_and_optional() {
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .require_feature("x-a")
        .unwrap()
        .optional_feature("x-a")
        .unwrap();
    assert_eq!(
        capabilities(plugin)["features"],
        json!({"required": ["x-a"], "optional": ["x-a"]})
    );
}

#[test]
fn a_failed_binary_document_gets_internal_error_and_the_others_stand() {
    let extract = |doc: &BinaryDocument, _ctx: &Context| {
        if doc.id == "bad" {
            return Err(BinaryError::Failed);
        }
        Ok(BinaryOutcome::NoSource)
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .binary_extractor("b", &["docx"], extract)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    let doc = |id: &str| json!({"id": id, "format": "docx", "byte_length": 0, "bytes": ""});
    host.send(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "binary-extractor/extract",
        "params": {"extractor": "b", "documents": [doc("good"), doc("bad")]}}),
    );
    let reply = host.recv();
    assert_eq!(entry(&reply, "bad")["error"]["code"], -32603);
    assert_eq!(
        entry(&reply, "bad")["error"]["data"]["slopvac_code"],
        "internal-error"
    );
    assert_eq!(entry(&reply, "good")["outcome"], "no-source");
}

/// A plugin error goes out whole: its code, its message and every member of its data, under
/// its own `slopvac_code`, which a `slopvac_code` member of the data does not replace.
#[test]
fn a_plugin_error_keeps_its_data_and_the_others_stand() {
    let tag = |doc: &Document, _: &Context| -> Result<Vec<Tag>, HookError> {
        if doc.id == "good" {
            return Ok(Vec::new());
        }
        let data = json!({"retry_after": 3, "detail": {"at": [1, 2]}, "slopvac_code": "x"});
        let data = data.as_object().unwrap().clone();
        Err(HookError::plugin_with_data(
            -32050,
            "quota-exceeded",
            "quota exceeded",
            data,
        ))
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .tagger("t", &[], tag)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    host.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tagger/tag",
        "params": {"tagger": "t", "documents": [
            {"id": "bad", "text": "abc"}, {"id": "good", "text": "abc"}]}}));
    let reply = host.recv();
    assert_eq!(
        entry(&reply, "bad")["error"],
        json!({"code": -32050, "message": "quota exceeded", "data": {
            "retry_after": 3, "detail": {"at": [1, 2]}, "slopvac_code": "quota-exceeded"}})
    );
    assert_eq!(entry(&reply, "good")["tags"], json!([]));
}

/// The plan of a recipe that writes one file at the path the `path` option names.
#[cfg(test)]
fn plan_at(path: &str) -> Value {
    let plan = |_: &str, options: &serde_json::Map<String, Value>, _: &Context| {
        Ok(vec![RecipeFile::write(
            options["path"].as_str().unwrap(),
            "x",
        )])
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .recipe("r", &["h"], plan)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    host.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "recipe/plan",
        "params": {"harness": "h", "recipe": "r", "options": {"path": path}}}));
    host.recv()
}

/// `RecipeFile.path` matches with ECMAScript `.`, which no line terminator matches, so a path
/// with any of the four is output the schema refuses.
#[rstest::rstest]
#[case::line_feed("a\nb")]
#[case::carriage_return("a\rb")]
#[case::line_separator("a\u{2028}b")]
#[case::paragraph_separator("a\u{2029}b")]
fn a_recipe_path_with_a_line_terminator_is_invalid_output(#[case] path: &str) {
    let reply = plan_at(path);
    assert_eq!(reply["error"]["code"], -32603, "{reply}");
    assert_eq!(reply["error"]["data"]["slopvac_code"], "internal-error");
}

#[test]
fn a_recipe_path_with_other_whitespace_is_planned() {
    let reply = plan_at("a b\u{a0}c\u{3000}d");
    assert_eq!(
        reply["result"]["files"],
        json!([{"path": "a b\u{a0}c\u{3000}d", "action": "write", "content": "x"}])
    );
}

/// The driver checks a plan with the host's rules (section 8.2), so a path the host refuses
/// fails the request here instead of at the host.
#[rstest::rstest]
#[case::control("a\tb")]
#[case::device_name("docs/con.md")]
#[case::reserved_char("a?b")]
#[case::dot_segment("a/./b")]
fn a_recipe_path_the_host_refuses_is_invalid_output(#[case] path: &str) {
    let reply = plan_at(path);
    assert_eq!(reply["error"]["code"], -32603, "{reply}");
    assert_eq!(reply["error"]["data"]["slopvac_code"], "internal-error");
}

/// Two paths that fold to one collision key are one file on a case-insensitive file system.
#[test]
fn a_recipe_plan_with_two_paths_that_fold_together_is_invalid_output() {
    let plan = |_: &str, _: &serde_json::Map<String, Value>, _: &Context| {
        Ok(vec![
            RecipeFile::write("Agents.md", "x"),
            RecipeFile::write("AGENTS.md", "y"),
        ])
    };
    let plugin = Plugin::new("test", "1")
        .unwrap()
        .recipe("r", &["h"], plan)
        .unwrap();
    let mut host = Host::start(plugin);
    host.initialize(1 << 24);
    host.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "recipe/plan",
        "params": {"harness": "h", "recipe": "r"}}));
    let reply = host.recv();
    assert_eq!(
        reply["error"]["data"]["slopvac_code"], "internal-error",
        "{reply}"
    );
}
