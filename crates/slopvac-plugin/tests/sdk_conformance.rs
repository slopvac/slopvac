//! The cross-SDK conformance table, run through the Rust SDK.
//!
//! `tests/conformance/sdk-cases.json` holds hook cases and plugin manifests. The Python and
//! TypeScript SDKs run the same file, and all three must observe the same outcome for each
//! entry: the same verdict, level, numeric code and `slopvac_code` for an error, the same
//! value for a success, and for a refused manifest the driver's own message.
//!
//! A case names a hook kind, the request params and either the value the handler returns or
//! the error it raises. This SDK is the source: its handlers are typed, so the harness builds
//! each value strictly from the case's JSON and a value the typed API cannot hold (an unknown
//! member, a wrong type) makes the handler fail, the way a binding's handler fails when it
//! raises or throws. One session serves every case. The harness reads the observed outcome
//! from the wire, so it needs no access to the driver's internals.

#[cfg(test)]
mod table {
    use std::io::{BufReader, PipeReader, PipeWriter, Write};
    use std::sync::mpsc::{Receiver, channel};

    use serde_json::{Map, Number, Value, json};
    use slopvac_plugin::{
        BinaryBudget, BinaryDocument, BinaryError, BinaryOutcome, BinarySegment, BinaryUnsupported,
        Context, Document, Edit, Finding, HookError, Item, Plugin, RecipeAction, RecipeFile,
        Rendered, Segment, SegmentKind, SetupError, Span, Tag, Task, encode_frame, read_frame,
    };

    const TABLE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/conformance/sdk-cases.json"
    );

    fn table() -> Value {
        let text = std::fs::read_to_string(TABLE).expect("the conformance table is readable");
        serde_json::from_str(&text).expect("the conformance table is JSON")
    }

    // --- the case's JSON, expanded and read strictly --------------------------------------------

    /// The value with each `{"$repeat": n, "of": x}` array element repeated and each
    /// `{"$str": s, "$repeat": n}` string built.
    fn expand(v: &Value) -> Value {
        match v {
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    match item.get("$repeat").zip(item.get("of")) {
                        Some((n, of)) => {
                            out.extend(std::iter::repeat_n(
                                expand(of),
                                usize::try_from(n.as_u64().unwrap()).unwrap(),
                            ));
                        }
                        None => out.push(expand(item)),
                    }
                }
                Value::Array(out)
            }
            Value::Object(map) => match map.get("$str").zip(map.get("$repeat")) {
                Some((s, n)) => Value::String(
                    s.as_str()
                        .unwrap()
                        .repeat(usize::try_from(n.as_u64().unwrap()).unwrap()),
                ),
                None => Value::Object(map.iter().map(|(k, v)| (k.clone(), expand(v))).collect()),
            },
            other => other.clone(),
        }
    }

    /// The object's members, which must all be among `allowed`.
    fn obj<'a>(v: &'a Value, allowed: &[&str]) -> &'a Map<String, Value> {
        let map = v.as_object().expect("an object");
        for key in map.keys() {
            assert!(allowed.contains(&key.as_str()), "unknown member {key}");
        }
        map
    }

    fn req<'a>(m: &'a Map<String, Value>, key: &str) -> &'a Value {
        m.get(key).unwrap_or_else(|| panic!("missing member {key}"))
    }

    fn string(v: &Value) -> String {
        v.as_str().expect("a string").to_owned()
    }

    fn uint(v: &Value) -> u64 {
        v.as_u64().expect("a non-negative integer")
    }

    /// A JSON number, or the `{"$float": "nan" | "inf"}` stand-in for a value JSON cannot hold.
    fn num(v: &Value) -> f64 {
        if let Some(Value::String(kind)) = v.get("$float") {
            return match kind.as_str() {
                "nan" => f64::NAN,
                "inf" => f64::INFINITY,
                other => panic!("unknown $float {other}"),
            };
        }
        v.as_f64().expect("a number")
    }

    fn list(v: &Value) -> &Vec<Value> {
        v.as_array().expect("an array")
    }

    fn span(v: &Value) -> Span {
        let m = obj(v, &["start", "end"]);
        Span::new(uint(req(m, "start")), uint(req(m, "end")))
    }

    fn tag(v: &Value) -> Tag {
        let m = obj(v, &["kind", "span", "confidence", "evidence"]);
        Tag::new(
            string(req(m, "kind")),
            span(req(m, "span")),
            num(req(m, "confidence")),
            string(req(m, "evidence")),
        )
    }

    fn segment(v: &Value) -> Segment {
        let m = obj(v, &["span", "context", "text"]);
        let mut s = Segment::new(span(req(m, "span")), string(req(m, "context")));
        if let Some(text) = m.get("text") {
            s = s.with_text(string(text));
        }
        s
    }

    fn edit(v: &Value) -> Edit {
        let m = obj(v, &["finding", "span", "text"]);
        Edit::new(
            usize::try_from(uint(req(m, "finding"))).unwrap(),
            span(req(m, "span")),
            string(req(m, "text")),
        )
    }

    fn recipe_file(v: &Value) -> RecipeFile {
        let m = obj(v, &["path", "action", "content"]);
        let mut file = RecipeFile::remove(string(req(m, "path")));
        file.action = match req(m, "action").as_str() {
            Some("write") => RecipeAction::Write,
            Some("merge") => RecipeAction::Merge,
            Some("remove") => RecipeAction::Remove,
            other => panic!("unknown action {other:?}"),
        };
        file.content = m.get("content").map(string);
        file
    }

    fn binary_segment(v: &Value) -> BinarySegment {
        let m = obj(
            v,
            &["part", "locator", "span", "text", "context", "role", "kind"],
        );
        let s = BinarySegment::new(
            string(req(m, "part")),
            string(req(m, "locator")),
            span(req(m, "span")),
            string(req(m, "text")),
            string(req(m, "context")),
            string(req(m, "role")),
        );
        match m.get("kind").map(|k| k.as_str()) {
            None => s,
            Some(Some("resource")) => s.with_kind(SegmentKind::Resource),
            Some(Some("element")) => s.with_kind(SegmentKind::Element),
            other => panic!("unknown segment kind {other:?}"),
        }
    }

    fn binary_unsupported(v: &Value) -> BinaryUnsupported {
        let m = obj(v, &["part", "locator", "media_type"]);
        let mut u = BinaryUnsupported::new(string(req(m, "part")));
        if let Some(locator) = m.get("locator") {
            u = u.with_locator(string(locator));
        }
        if let Some(media_type) = m.get("media_type") {
            u = u.with_media_type(string(media_type));
        }
        u
    }

    fn binary_outcome(v: &Value) -> BinaryOutcome {
        let m = obj(v, &["outcome", "segments", "unsupported"]);
        let segments = m
            .get("segments")
            .map_or_else(Vec::new, |s| list(s).iter().map(binary_segment).collect());
        let unsupported = m.get("unsupported").map_or_else(Vec::new, |s| {
            list(s).iter().map(binary_unsupported).collect()
        });
        match req(m, "outcome").as_str() {
            Some("extracted") => BinaryOutcome::Extracted {
                segments,
                unsupported,
            },
            Some("empty") => BinaryOutcome::Empty { unsupported },
            Some("no-source") => BinaryOutcome::NoSource,
            other => panic!("unknown outcome {other:?}"),
        }
    }

    // --- the handlers ---------------------------------------------------------------------------

    /// The error a binding's handler gives when it raises or throws: the document gets
    /// `internal-error`, and the other documents of the batch stand.
    fn failed() -> HookError {
        HookError::plugin(-32603, "internal-error", "the hook failed")
    }

    /// Build a value from the case's JSON. The strict readers panic on a value the typed API
    /// cannot hold, and that failure is the handler's, as an exception is a binding's.
    fn attempt<T>(build: impl FnOnce() -> T) -> Result<T, HookError> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(build)).map_err(|_| failed())
    }

    /// What a case's handler does: return `Reply`'s value or raise `Raise`'s error.
    #[derive(Clone)]
    enum Act {
        Reply(Value),
        Raise(Value),
    }

    impl Act {
        fn of(case: &Value) -> Self {
            match (case.get("reply"), case.get("raise")) {
                (Some(reply), None) => Self::Reply(expand(reply)),
                (None, Some(raise)) => Self::Raise(raise.clone()),
                // A case with no reply is a request the driver refuses before any handler runs.
                (None, None) => Self::Raise(json!({"kind": "fail"})),
                (Some(_), Some(_)) => panic!("a case has a reply or a raise, not both"),
            }
        }

        /// The reply, or the error to return. A `fail` raise panics, which the driver answers
        /// with `internal-error` as it does a binding's exception.
        fn reply(&self) -> Result<&Value, HookError> {
            match self {
                Self::Reply(v) => Ok(v),
                Self::Raise(r) => match r["kind"].as_str() {
                    Some("document-invalid") => {
                        Err(HookError::document_invalid(string(&r["message"])))
                    }
                    Some("plugin") => Err(HookError::plugin(
                        r["code"].as_i64().unwrap(),
                        string(&r["slopvac_code"]),
                        string(&r["message"]),
                    )),
                    Some("fail") => Err(failed()),
                    other => panic!("unknown raise {other:?}"),
                },
            }
        }

        fn binary_reply(&self) -> Result<&Value, BinaryError> {
            match self {
                Self::Reply(v) => Ok(v),
                Self::Raise(r) => match r["kind"].as_str() {
                    Some("declined") => Err(BinaryError::VariantUnsupported),
                    Some("encrypted") => Err(BinaryError::Encrypted),
                    Some("malformed") => Err(BinaryError::Malformed),
                    Some("budget") => Err(BinaryError::Budget {
                        budget: match r["budget"].as_str() {
                            Some("segments") => BinaryBudget::Segments,
                            Some("part") => BinaryBudget::Part,
                            Some("locator") => BinaryBudget::Locator,
                            Some("text") => BinaryBudget::Text,
                            Some("in-flight") => BinaryBudget::InFlight,
                            other => panic!("unknown budget {other:?}"),
                        },
                        limit: uint(&r["limit"]),
                    }),
                    Some("fail") => Err(BinaryError::Failed),
                    other => panic!("unknown raise {other:?}"),
                },
            }
        }
    }

    /// The plugin of every case: one hook per case, named by the case id.
    fn plugin_of(cases: &[Value]) -> Plugin {
        let mut plugin = Plugin::new("conformance", "1").unwrap();
        for case in cases {
            let id = case["id"].as_str().unwrap();
            let hook = case["hook"].as_str().unwrap();
            let act = Act::of(case);
            plugin = match hook {
                "tagger" => plugin.tagger(id, &[], move |_: &Document, _: &Context| {
                    act.reply()
                        .and_then(|v| attempt(|| list(v).iter().map(tag).collect()))
                }),
                "extractor" => plugin.extractor(id, &[], move |_: &Document, _: &Context| {
                    act.reply()
                        .and_then(|v| attempt(|| list(v).iter().map(segment).collect()))
                }),
                "fixer" => plugin.fixer(id, move |_: &Document, _: &[Finding], _: &Context| {
                    act.reply()
                        .and_then(|v| attempt(|| list(v).iter().map(edit).collect()))
                }),
                "scorer" => plugin.scorer(id, move |_: &Document, _: &[Finding], _: &Context| {
                    act.reply().and_then(|v| attempt(|| num(v)))
                }),
                "reporter" => {
                    plugin.reporter(id, move |_: &Value, _: &Map<String, Value>, _: &Context| {
                        act.reply().and_then(|v| {
                            attempt(|| {
                                let m = obj(v, &["output", "media_type"]);
                                let rendered = Rendered::new(string(req(m, "output")));
                                match m.get("media_type") {
                                    Some(media_type) => {
                                        rendered.with_media_type(string(media_type))
                                    }
                                    None => rendered,
                                }
                            })
                        })
                    })
                }
                "provider" => {
                    plugin.provider(id, move |_: &Item, _: Task, _: &str, _: &Context| {
                        act.reply().and_then(|v| {
                            attempt(|| {
                                let m = obj(v, &["text", "model"]);
                                slopvac_plugin::Completion::new(
                                    string(req(m, "text")),
                                    string(req(m, "model")),
                                )
                            })
                        })
                    })
                }
                "recipe" => plugin.recipe(
                    id,
                    &[],
                    move |_: &str, _: &Map<String, Value>, _: &Context| {
                        act.reply()
                            .and_then(|v| attempt(|| list(v).iter().map(recipe_file).collect()))
                    },
                ),
                "binary-extractor" => plugin.binary_extractor(
                    id,
                    &["docx"],
                    move |_: &BinaryDocument, _: &Context| {
                        act.binary_reply().and_then(|v| {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                binary_outcome(v)
                            }))
                            .map_err(|_| BinaryError::Failed)
                        })
                    },
                ),
                other => panic!("unknown hook kind {other}"),
            }
            .unwrap();
        }
        plugin
    }

    // --- the host side --------------------------------------------------------------------------

    struct Host {
        to: Option<PipeWriter>,
        from: BufReader<PipeReader>,
        status: Receiver<i32>,
    }

    impl Host {
        fn start(plugin: Plugin) -> Self {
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

        fn send(&mut self, message: &Value) {
            let to = self.to.as_mut().unwrap();
            to.write_all(&encode_frame(&serde_json::to_vec(message).unwrap()))
                .unwrap();
            to.flush().unwrap();
        }

        fn next(&mut self) -> Option<Value> {
            let body = read_frame(&mut self.from, 1 << 24).unwrap()?;
            Some(serde_json::from_slice(&body).unwrap())
        }

        /// `initialize` with the table's limits; the reply, then `initialized`.
        fn initialize(&mut self, limits: &Value) -> Value {
            self.send(
                &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": 1, "hostInfo": {"name": "t", "version": "1"},
                "capabilities": {
                    "hooks": ["tagger", "extractor", "fixer", "scorer", "reporter", "provider",
                               "recipe", "binary-extractor"],
                    "features": ["document-path", "x-extra"]},
                "offline": false,
                "limits": limits}}),
            );
            let reply = self.next().expect("an initialize reply");
            self.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
            reply
        }

        fn finish(mut self) {
            self.send(&json!({"jsonrpc": "2.0", "id": 9_999_999, "method": "shutdown"}));
            self.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
            while self.next().is_some() {}
            assert_eq!(self.status.recv().unwrap(), 0);
        }
    }

    fn method_of(kind: &str) -> (&'static str, &'static str) {
        match kind {
            "tagger" => ("tagger/tag", "tagger"),
            "extractor" => ("extractor/extract", "extractor"),
            "fixer" => ("fixer/fix", "fixer"),
            "scorer" => ("scorer/score", "scorer"),
            "reporter" => ("reporter/render", "reporter"),
            "provider" => ("provider/complete", "provider"),
            "recipe" => ("recipe/plan", "recipe"),
            "binary-extractor" => ("binary-extractor/extract", "extractor"),
            other => panic!("unknown hook kind {other}"),
        }
    }

    // --- the observed outcome -------------------------------------------------------------------

    /// Every number as an f64, so 1 and 1.0 compare equal.
    fn normal(v: &Value) -> Value {
        match v {
            Value::Number(n) => Value::Number(Number::from_f64(n.as_f64().unwrap()).unwrap()),
            Value::Array(items) => Value::Array(items.iter().map(normal).collect()),
            Value::Object(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), normal(v))).collect())
            }
            other => other.clone(),
        }
    }

    fn error_outcome(level: &str, error: &Value) -> Value {
        json!({"verdict": "error", "level": level, "code": error["code"],
               "slopvac_code": error["data"]["slopvac_code"]})
    }

    /// What one response says, as the table spells an expectation.
    fn observe(kind: &str, response: &Value) -> Value {
        if let Some(error) = response.get("error") {
            return error_outcome("request", error);
        }
        let result = &response["result"];
        if matches!(kind, "reporter" | "recipe") {
            return json!({"verdict": "ok", "value": normal(result)});
        }
        let mut entry = result["results"][0].clone();
        if let Some(error) = entry.get("error") {
            return error_outcome("document", error);
        }
        let members = entry.as_object_mut().unwrap();
        members.remove("document");
        members.remove("item");
        json!({"verdict": "ok", "value": normal(&entry)})
    }

    #[test]
    fn the_rust_sdk_gives_every_table_case_its_outcome() {
        let table = table();
        let cases = table["cases"].as_array().unwrap();
        let mut host = Host::start(plugin_of(cases));
        host.initialize(&table["limits"]);
        let mut wrong = Vec::new();
        for (n, case) in (2_u64..).zip(cases) {
            let id = case["id"].as_str().unwrap();
            let kind = case["hook"].as_str().unwrap();
            let (method, key) = method_of(kind);
            let mut params = case.get("params").cloned().unwrap_or_else(|| json!({}));
            let hook_id = case.get("hook_id").and_then(Value::as_str).unwrap_or(id);
            params[key] = json!(hook_id);
            host.send(&json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params}));
            let response = host.next().expect("a response");
            assert_eq!(response["id"], json!(n), "{id}");
            let observed = observe(kind, &response);
            if normal(&observed) != normal(&expand(&case["expect"])) {
                wrong.push(format!(
                    "{id}: expected {} observed {observed}",
                    expand(&case["expect"])
                ));
            }
        }
        host.finish();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    // --- manifests ------------------------------------------------------------------------------

    fn strings<'a>(v: &'a Value, key: &str) -> Vec<&'a str> {
        v.get(key)
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |a| {
                a.iter().map(|s| s.as_str().unwrap()).collect()
            })
    }

    fn manifest_plugin(config: &Value) -> Result<Plugin, SetupError> {
        let mut plugin = Plugin::new(
            config["name"].as_str().unwrap(),
            config["version"].as_str().unwrap(),
        )?;
        plugin = plugin.network(config["network"].as_bool().unwrap_or(false));
        for feature in strings(config, "requiredFeatures") {
            plugin = plugin.require_feature(feature)?;
        }
        for feature in strings(config, "optionalFeatures") {
            plugin = plugin.optional_feature(feature)?;
        }
        if let Some(n) = config.get("maxInFlight") {
            plugin = plugin.max_in_flight(usize::try_from(uint(n)).unwrap())?;
        }
        if let Some(n) = config.get("maxMessageBytes") {
            plugin = plugin.max_message_bytes(uint(n))?;
        }
        if let Some(n) = config.get("maxBatchDocuments") {
            plugin = plugin.max_batch_documents(usize::try_from(uint(n)).unwrap())?;
        }
        for hook in config["hooks"].as_array().unwrap() {
            let (id, values) = (hook["id"].as_str().unwrap(), strings(hook, "values"));
            plugin = match hook["kind"].as_str().unwrap() {
                "tagger" => plugin.tagger(id, &values, |_: &Document, _: &Context| Ok(vec![])),
                "extractor" => {
                    plugin.extractor(id, &values, |_: &Document, _: &Context| Ok(vec![]))
                }
                "fixer" => plugin.fixer(id, |_: &Document, _: &[Finding], _: &Context| Ok(vec![])),
                "scorer" => plugin.scorer(id, |_: &Document, _: &[Finding], _: &Context| Ok(0.0)),
                "reporter" => plugin
                    .reporter(id, |_: &Value, _: &Map<String, Value>, _: &Context| {
                        Ok(Rendered::new(""))
                    }),
                "provider" => plugin.provider(id, |_: &Item, _: Task, _: &str, _: &Context| {
                    Ok(slopvac_plugin::Completion::new("", "m"))
                }),
                "recipe" => plugin.recipe(
                    id,
                    &values,
                    |_: &str, _: &Map<String, Value>, _: &Context| Ok(vec![]),
                ),
                "binary-extractor" => {
                    plugin.binary_extractor(id, &values, |_: &BinaryDocument, _: &Context| {
                        Ok(BinaryOutcome::NoSource)
                    })
                }
                other => panic!("unknown hook kind {other}"),
            }?;
        }
        Ok(plugin)
    }

    #[test]
    fn the_rust_sdk_gives_every_table_manifest_its_outcome() {
        let table = table();
        let mut wrong = Vec::new();
        for manifest in table["manifests"].as_array().unwrap() {
            let id = manifest["id"].as_str().unwrap();
            let observed = match manifest_plugin(&manifest["plugin"]) {
                Err(e) => json!({"verdict": "refused", "message": e.to_string()}),
                Ok(plugin) => {
                    let mut host = Host::start(plugin);
                    let reply = host.initialize(&table["limits"]);
                    host.finish();
                    json!({"verdict": "ok", "initialize": normal(&reply["result"])})
                }
            };
            if normal(&observed) != normal(&manifest["expect"]) {
                wrong.push(format!(
                    "{id}: expected {} observed {observed}",
                    manifest["expect"]
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
