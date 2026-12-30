//! Drives the server over an in-memory connection, as an editor would.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use serde_json::{Value, json};
use slopvac_config::frontmatter::Policy;
use slopvac_engine::{CORE_PLUGIN, Settings, diagram_rule_set, terms_rule_set};
use slopvac_lsp::{
    Check, ConfigFailure, Drained, EngineLinter, Exit, FrontMatterCheck, LintError, Linted, Linter,
    Problem, Reloaded, Server, ServerError,
};
use slopvac_model::{
    GenreRef, GenreResult, GenreSource, KebabName, NonEmptyString, Notice, NoticeLevel,
    NoticeMessage, PluginId, RuleId, Severity, Span,
};
use slopvac_rules::{CompileOptions, RuleSet};

const URI: &str = "file:///work/doc.md";
const WAIT: Duration = Duration::from_secs(20);

/// A notice with a raw `code` and `message`, and no path or data.
fn notice(code: &str, level: NoticeLevel, message: &str) -> Notice {
    Notice::from_catalog(
        level,
        NoticeMessage::new(
            KebabName::new(code).unwrap(),
            NonEmptyString::new(message).unwrap(),
        ),
    )
}

/// `utilize` becomes `use`; the rule lists one exception.
fn engine_linter() -> EngineLinter {
    engine_linter_with(Vec::new())
}

/// [`engine_linter`] plus `extra` rules in the same category.
fn engine_linter_with(extra: Vec<Value>) -> EngineLinter {
    EngineLinter::new(vec![core_rule_set(extra)], engine_settings()).unwrap()
}

fn engine_settings() -> Settings {
    Settings::new(
        NonEmptyString::new("normal").unwrap(),
        GenreResult {
            id: GenreRef::new("reference").unwrap(),
            source: GenreSource::Default,
            reasons: Vec::new(),
        },
    )
}

/// The `swap` rule plus `extra` rules, in one category.
fn core_rule_set(extra: Vec<Value>) -> RuleSet {
    let rule = json!({
        "id": "swap", "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": {"kind": "substitution", "substitutions": {"utilize": "use"}},
        "exceptions": [{"name": "dead-metaphor"}],
        "citation": {"source": "s"}
    });
    let rules = [vec![rule], extra].concat();
    let category = json!({
        "schema_version": 3, "id": "cat", "title": "t", "description": "d", "rules": rules
    });
    RuleSet::from_sources(
        &PluginId::new("core").unwrap(),
        vec![("cat.json".into(), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

struct Client {
    conn: Connection,
    server: Option<JoinHandle<Result<Exit, ServerError>>>,
    queued: VecDeque<Notification>,
    next_id: i32,
    initialize: Value,
}

impl Client {
    fn start(server: Server, offered: Option<&[&str]>) -> Self {
        let (server_side, conn) = Connection::memory();
        let handle = std::thread::spawn(move || server.serve(&server_side));
        let mut client = Self {
            conn,
            server: Some(handle),
            queued: VecDeque::new(),
            next_id: 0,
            initialize: Value::Null,
        };
        let general = offered.map_or(json!({}), |o| json!({"positionEncodings": o}));
        client.initialize = client.request(
            "initialize",
            &json!({"processId": null, "rootUri": null, "capabilities": {"general": general}}),
        );
        client.notify("initialized", &json!({}));
        client
    }

    fn engine(offered: Option<&[&str]>) -> Self {
        Self::start(Server::new(Arc::new(engine_linter())), offered)
    }

    fn send(&self, message: Message) {
        self.conn.sender.send(message).expect("server is running");
    }

    fn notify(&self, method: &str, params: &Value) {
        self.send(Message::Notification(Notification::new(
            method.to_owned(),
            params,
        )));
    }

    /// Send a request and return its `result`, queueing notifications that arrive first.
    fn request(&mut self, method: &str, params: &Value) -> Value {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.send(Message::Request(Request::new(
            id.clone(),
            method.to_owned(),
            params,
        )));
        loop {
            match self.conn.receiver.recv_timeout(WAIT).expect("a response") {
                Message::Response(r) if r.id == id => {
                    return r.response_result.unwrap_or_else(|e| panic!("{e:?}"));
                }
                Message::Notification(n) => self.queued.push_back(n),
                other => panic!("unexpected message {other:?}"),
            }
        }
    }

    /// The next notification of any kind.
    fn next_notification(&mut self) -> Notification {
        if let Some(n) = self.queued.pop_front() {
            return n;
        }
        match self
            .conn
            .receiver
            .recv_timeout(WAIT)
            .expect("a notification")
        {
            Message::Notification(n) => n,
            other => panic!("unexpected message {other:?}"),
        }
    }

    /// The params of the next `publishDiagnostics`.
    fn diagnostics(&mut self) -> Value {
        if let Some(n) = self.queued.pop_front() {
            assert_eq!(n.method, "textDocument/publishDiagnostics");
            return n.params;
        }
        match self.conn.receiver.recv_timeout(WAIT).expect("diagnostics") {
            Message::Notification(n) if n.method == "textDocument/publishDiagnostics" => n.params,
            other => panic!("unexpected message {other:?}"),
        }
    }

    fn open(&mut self, text: &str) -> Value {
        self.open_at(URI, text);
        self.diagnostics()
    }

    /// Send `didOpen` at version 1 without waiting for diagnostics.
    fn open_at(&self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}),
        );
    }

    fn close(&self, uri: &str) {
        self.notify(
            "textDocument/didClose",
            &json!({"textDocument": {"uri": uri}}),
        );
    }

    /// A request the server answers from the main loop, so its reply proves every earlier
    /// notification was handled.
    fn barrier(&mut self) {
        self.request(
            "textDocument/hover",
            &json!({"textDocument": {"uri": "file:///none.md"}, "position": {"line": 0, "character": 0}}),
        );
    }

    fn finish(mut self) -> Result<Exit, ServerError> {
        self.request("shutdown", &Value::Null);
        self.notify("exit", &Value::Null);
        self.server.take().unwrap().join().unwrap()
    }

    fn exit_without_shutdown(mut self) -> Result<Exit, ServerError> {
        self.notify("exit", &Value::Null);
        self.server.take().unwrap().join().unwrap()
    }
}

/// `(line, character)` pairs of the first diagnostic's range.
fn range_of(diagnostic: &Value) -> [u64; 4] {
    let r = &diagnostic["range"];
    [
        r["start"]["line"].as_u64().unwrap(),
        r["start"]["character"].as_u64().unwrap(),
        r["end"]["line"].as_u64().unwrap(),
        r["end"]["character"].as_u64().unwrap(),
    ]
}

#[test]
fn a_startup_notice_reaches_the_client_as_one_warning_message_and_linting_goes_on() {
    let notice = notice(
        "config-unknown-rule",
        NoticeLevel::Warning,
        "project slopvac.toml:4:1: unknown rule \"a.b\"",
    )
    .with_path("slopvac.toml");
    let server = Server::new(Arc::new(engine_linter())).with_startup_notices(vec![notice]);
    let mut client = Client::start(server, None);
    let shown = client.next_notification();
    assert_eq!(shown.method, "window/showMessage");
    // LSP message type 2 is Warning.
    assert_eq!(
        shown.params,
        json!({"type": 2, "message": "project slopvac.toml:4:1: unknown rule \"a.b\""})
    );
    let published = client.open("We utilize it.\n");
    assert_eq!(published["diagnostics"].as_array().map(Vec::len), Some(1));
    client.barrier();
    assert!(client.queued.is_empty(), "{:?}", client.queued);
    client.finish().unwrap();
}

#[test]
fn initialize_answers_the_negotiated_position_encoding() {
    let cases: [(Option<&[&str]>, &str); 4] = [
        (None, "utf-16"),
        (Some(&["utf-16"]), "utf-16"),
        (Some(&["utf-32", "utf-16"]), "utf-32"),
        (Some(&["utf-16", "utf-8", "utf-32"]), "utf-8"),
    ];
    for (offered, expected) in cases {
        let client = Client::engine(offered);
        assert_eq!(
            client.initialize["capabilities"]["positionEncoding"], expected,
            "offered {offered:?}"
        );
        client.finish().unwrap();
    }
}

#[rstest::rstest]
#[case::default_encoding(None, "utf-16")]
#[case::offered_utf8(Some(&["utf-8", "utf-16"][..]), "utf-8")]
fn initialize_answers_the_whole_result_the_protocol_defines(
    #[case] offered: Option<&[&str]>,
    #[case] encoding: &str,
) {
    // Worked out from the protocol: full sync is kind 1, and hover and code actions are
    // plain booleans. `serverInfo` has no `version`, so the key is absent, not null.
    let expected = json!({
        "capabilities": {
            "positionEncoding": encoding,
            "textDocumentSync": {
                "openClose": true,
                "change": 1,
                "save": {"includeText": false},
            },
            "hoverProvider": true,
            "codeActionProvider": true,
        },
        "serverInfo": {"name": "slopvac"},
    });
    let client = Client::engine(offered);
    assert_eq!(client.initialize, expected);
    client.finish().unwrap();
}

#[test]
fn diagnostic_columns_use_the_negotiated_unit_after_an_astral_character() {
    // U+1F600 is 4 UTF-8 bytes, 2 UTF-16 code units and 1 code point. `utilize` follows
    // the emoji and one space and is 7 characters long in every unit.
    let cases: [(&[&str], u64); 3] = [
        (&["utf-8"], 5),
        (&["utf-16"], 3),
        (&["utf-32", "utf-16"], 2),
    ];
    for (offered, start) in cases {
        let mut client = Client::engine(Some(offered));
        let published = client.open("😀 utilize it\n");
        let diagnostics = published["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1, "offered {offered:?}");
        assert_eq!(
            range_of(&diagnostics[0]),
            [0, start, 0, start + 7],
            "offered {offered:?}"
        );
        client.finish().unwrap();
    }
}

#[test]
fn a_byte_order_mark_in_the_buffer_counts_as_a_character_of_line_one() {
    // positions.md: the BOM is one column in utf-16 and utf-32 and three in utf-8.
    let cases: [(&[&str], u64); 3] = [
        (&["utf-16"], 1),
        (&["utf-8"], 3),
        (&["utf-32", "utf-16"], 1),
    ];
    for (offered, start) in cases {
        let mut client = Client::engine(Some(offered));
        let published = client.open("\u{feff}utilize it\n");
        let d = &published["diagnostics"][0];
        assert_eq!(range_of(d), [0, start, 0, start + 7], "offered {offered:?}");
        client.finish().unwrap();
    }
}

#[test]
fn opening_a_document_publishes_its_findings() {
    let mut client = Client::engine(None);
    let published = client.open("We utilize it.\n");
    assert_eq!(published["uri"], URI);
    assert_eq!(published["version"], 1);
    let d = &published["diagnostics"][0];
    assert_eq!(d["code"], "core:cat.swap");
    assert_eq!(d["source"], "slopvac");
    assert_eq!(d["severity"], 2);
    client.finish().unwrap();
}

#[test]
fn changing_a_document_replaces_its_diagnostics() {
    let mut client = Client::engine(None);
    assert_eq!(
        client.open("We utilize it.\n")["diagnostics"][0]["code"],
        "core:cat.swap"
    );
    client.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": URI, "version": 2},
                "contentChanges": [{"text": "We use it.\n"}]}),
    );
    let published = client.diagnostics();
    assert_eq!(published["version"], 2);
    assert_eq!(published["diagnostics"], json!([]));
    client.finish().unwrap();
}

/// Fails every lint with a message that names the current "rules" revision.
struct Revised(Arc<AtomicUsize>);

impl Linter for Revised {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Err(LintError(format!(
            "rules r{}",
            self.0.load(Ordering::SeqCst)
        )))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

fn message(published: &Value) -> String {
    published["diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn saving_a_document_lints_it_again_with_the_current_rules() {
    let revision = Arc::new(AtomicUsize::new(0));
    let mut client = Client::start(Server::new(Arc::new(Revised(Arc::clone(&revision)))), None);
    assert!(message(&client.open("Same text.\n")).ends_with("rules r0"));
    revision.store(1, Ordering::SeqCst);
    client.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": URI}}),
    );
    assert!(message(&client.diagnostics()).ends_with("rules r1"));
    client.finish().unwrap();
}

/// The fast case of the stdio test `lsp_document_cap`: a document over the cap gets the
/// `document-too-large` diagnostic and no finding, and the session lints the next one.
#[test]
fn a_document_over_the_cap_gets_the_notice_and_the_session_goes_on() {
    let mut client = Client::engine(None);
    let cap = usize::try_from(slopvac_fs::MAX_DOCUMENT_BYTES).unwrap();
    let refused = client.open(&"a".repeat(cap + 1));
    let codes: Vec<&Value> = refused["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["code"])
        .collect();
    assert_eq!(codes, [&json!("document-too-large")], "{refused}");
    assert_eq!(message_of(&client.open("We utilize it.\n")).len(), 1);
    client.finish().unwrap();
}

fn message_of(published: &Value) -> Vec<Value> {
    published["diagnostics"].as_array().unwrap().clone()
}

/// The `code` of each diagnostic in `published`.
fn codes_of(published: &Value) -> Vec<String> {
    message_of(published)
        .iter()
        .map(|d| d["code"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Send a `didChange` of `changes` at `version` and return its diagnostics.
fn change(client: &mut Client, version: i32, changes: &Value) -> Value {
    client.notify(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": URI, "version": version}, "contentChanges": changes}),
    );
    client.diagnostics()
}

/// A full-text `didChange` over the cap is refused with `document-too-large` at its version,
/// in place of the earlier findings, and the next full-text change under the cap lints again.
#[test]
fn a_full_change_over_the_cap_is_refused_and_the_next_full_change_lints_again() {
    let mut client = Client::engine(None);
    assert_eq!(
        codes_of(&client.open("We utilize it.\n")),
        ["core:cat.swap"]
    );
    let cap = usize::try_from(slopvac_fs::MAX_DOCUMENT_BYTES).unwrap();
    let refused = change(&mut client, 2, &json!([{"text": "a".repeat(cap + 1)}]));
    assert_eq!(refused["version"], 2);
    assert_eq!(codes_of(&refused), ["document-too-large"]);
    let linted = change(&mut client, 3, &json!([{"text": "We utilize it.\n"}]));
    assert_eq!(linted["version"], 3);
    assert_eq!(codes_of(&linted), ["core:cat.swap"]);
    client.finish().unwrap();
}

/// The server advertises full sync only. A change event with a `range` is refused with
/// `lsp-change-ranged`, never applied as the whole text; a later full change recovers.
#[test]
fn a_ranged_change_is_refused_and_a_full_change_recovers() {
    let mut client = Client::engine(None);
    assert_eq!(codes_of(&client.open("We use it.\n")), Vec::<String>::new());
    // Applied as the whole text, "utilize" alone would report `core:cat.swap`.
    let ranged = json!([{
        "range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}},
        "text": "utilize"
    }]);
    let refused = change(&mut client, 2, &ranged);
    assert_eq!(refused["version"], 2);
    assert_eq!(codes_of(&refused), ["lsp-change-ranged"], "{refused}");
    let linted = change(&mut client, 3, &json!([{"text": "We utilize it.\n"}]));
    assert_eq!(codes_of(&linted), ["core:cat.swap"]);
    client.finish().unwrap();
}

#[test]
fn closing_a_document_clears_its_diagnostics() {
    let mut client = Client::engine(None);
    client.open("We utilize it.\n");
    client.notify(
        "textDocument/didClose",
        &json!({"textDocument": {"uri": URI}}),
    );
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    client.finish().unwrap();
}

fn actions(client: &mut Client, range: &Value) -> Vec<Value> {
    client
        .request(
            "textDocument/codeAction",
            &json!({"textDocument": {"uri": URI}, "range": range, "context": {"diagnostics": []}}),
        )
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn the_fix_action_replaces_the_finding_in_negotiated_units() {
    let mut client = Client::engine(Some(&["utf-16"]));
    client.open("😀 utilize it\n");
    let at = json!({"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 4}});
    let found = actions(&mut client, &at);
    let fix = found
        .iter()
        .find(|a| {
            a["title"]
                .as_str()
                .unwrap()
                .starts_with("Apply slopvac fix")
        })
        .expect("a fix action");
    assert_eq!(fix["kind"], "quickfix");
    assert_eq!(
        fix["edit"]["changes"][URI],
        json!([{"range": {"start": {"line": 0, "character": 3},
                          "end": {"line": 0, "character": 10}}, "newText": "use"}])
    );
    client.finish().unwrap();
}

#[test]
fn the_allow_action_inserts_a_directive_with_the_rule_reason_above_the_line() {
    let mut client = Client::engine(None);
    client.open("First line.\n\nWe utilize it.\n");
    let at = json!({"start": {"line": 2, "character": 3}, "end": {"line": 2, "character": 3}});
    let found = actions(&mut client, &at);
    let allow = found
        .iter()
        .find(|a| {
            a["title"]
                .as_str()
                .unwrap()
                .starts_with("Allow core:cat.swap")
        })
        .expect("an allow action");
    assert_eq!(
        allow["edit"]["changes"][URI],
        json!([{"range": {"start": {"line": 2, "character": 0},
                          "end": {"line": 2, "character": 0}},
                "newText": "<!-- slopvac-allow: rule=core:cat.swap reason=dead-metaphor -->\n"}])
    );
    client.finish().unwrap();
}

#[test]
fn no_action_is_offered_away_from_a_finding() {
    let mut client = Client::engine(None);
    client.open("First line.\n\nWe utilize it.\n");
    let at = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}});
    assert_eq!(actions(&mut client, &at).len(), 0);
    client.finish().unwrap();
}

#[test]
fn hover_explains_the_finding_under_the_cursor() {
    let mut client = Client::engine(None);
    client.open("We utilize it.\n");
    let hover = |client: &mut Client, character: u32| {
        client.request(
            "textDocument/hover",
            &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": character}}),
        )
    };
    let over = hover(&mut client, 5);
    let value = over["contents"]["value"].as_str().unwrap();
    assert!(value.contains("core:cat.swap"), "{value}");
    assert!(value.contains("Found utilize\\."), "{value}");
    assert!(value.contains(r#"Fix: replace with "use""#), "{value}");
    assert_eq!(hover(&mut client, 0), Value::Null);
    client.finish().unwrap();
}

/// A term whose canonical spelling holds `*`, `_`, a link and a backtick, as a plugin's terms
/// file can supply.
const MARKUP_TERM: &str = "*Giz*_[x](y)`";

/// A client over an engine with the term-casing rule and one term, [`MARKUP_TERM`], whose
/// variant `gizmo` matches `GIZMO` in any casing.
fn client_with_markup_term() -> Client {
    client_with_term(MARKUP_TERM)
}

/// A client over an engine with the term-casing rule and one term, `term`, whose variant
/// `gizmo` matches `GIZMO` in any casing.
fn client_with_term(term: &str) -> Client {
    client_with_variant(term, "gizmo")
}

/// A client over an engine with the term-casing rule and one term, `term`, with one `variant`.
fn client_with_variant(term: &str, variant: &str) -> Client {
    let terms = terms_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
    let engine = slopvac_engine::Engine::new(vec![terms], engine_settings())
        .unwrap()
        .with_term_entries(vec![slopvac_terms::TermEntry {
            term: term.to_owned(),
            variants: vec![variant.to_owned()],
            kind: None,
            ignore_case: false,
            case_sensitive: false,
        }]);
    let linter = EngineLinter::from_engine(engine, std::collections::HashMap::new());
    Client::start(Server::new(Arc::new(linter)), None)
}

/// The hover escapes the finding message, so a term's Markdown shows as the literal spelling
/// and forms no emphasis, link or code span. The diagnostic message and the fix's edit keep
/// the term as it is.
#[test]
fn the_hover_escapes_markdown_in_a_term_and_the_fix_keeps_it() {
    let mut client = client_with_markup_term();
    let published = client.open("We use GIZMO here.\n");
    let message = format!(
        "\"GIZMO\" is not the canonical spelling -- a variant breaks search and suggests a \
         second thing. Write \"{MARKUP_TERM}\"."
    );
    assert_eq!(
        published["diagnostics"][0]["message"], message,
        "{published}"
    );

    let over = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": 8}}),
    );
    let value = over["contents"]["value"].as_str().unwrap();
    assert!(
        value.contains(
            r#"\"GIZMO\" is not the canonical spelling \-\- a variant breaks search and suggests a second thing\. Write \"\*Giz\*\_\[x\]\(y\)\`\"\."#
        ),
        "{value}"
    );
    assert!(!value.contains(&message), "{value}");

    let at = json!({"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 8}});
    let found = actions(&mut client, &at);
    let fix = found
        .iter()
        .find(|a| {
            a["title"]
                .as_str()
                .unwrap()
                .starts_with("Apply slopvac fix")
        })
        .expect("a fix action");
    assert_eq!(
        fix["edit"]["changes"][URI],
        json!([{"range": {"start": {"line": 0, "character": 7},
                          "end": {"line": 0, "character": 12}}, "newText": MARKUP_TERM}])
    );
    client.finish().unwrap();
}

/// The hover shows matched text and the message through the sanitizer: a bidi override and an
/// escape character show as `\u{..}` forms, and no raw character or lone backtick reaches the
/// client.
#[test]
fn the_hover_escapes_controls_and_bidi_in_matched_text_and_message() {
    let hover_value = |client: &mut Client, character: u32| {
        let over = client.request(
            "textDocument/hover",
            &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": character}}),
        );
        over["contents"]["value"].as_str().unwrap().to_owned()
    };

    let mut client = client_with_variant("Giz\u{202e}\u{1b}mo", "giz\u{202e}\u{1b}mo");
    client.open("We use GIZ\u{202e}\u{1b}MO here.\n");
    let value = hover_value(&mut client, 9);
    assert!(
        value.contains("Matched: `GIZ\\u{202e}\\u{1b}MO`"),
        "{value}"
    );
    assert!(!value.contains(['\u{202e}', '\u{1b}']), "{value}");
    client.finish().unwrap();

    let mut client = client_with_variant("Gi\u{202e}z`mo", "gizmo");
    client.open("We use GIZMO here.\n");
    let value = hover_value(&mut client, 8);
    assert!(!value.contains('\u{202e}'), "{value}");
    assert!(value.contains(r"Gi\\u\{202e\}z\`mo"), "{value}");
    assert!(value.contains("Matched: `GIZMO`"), "{value}");
    client.finish().unwrap();
}

/// A hover separates a literal `\u{202e}` in the matched text from a real U+202E: the literal
/// backslash shows as `\u{5c}`, so the two outputs cannot read the same.
#[rstest::rstest]
#[case::a_literal_escape_text(r"\u{202e}", r"Matched: `GIZ\u{5c}u{202e}MO`")]
#[case::a_real_bidi_override("\u{202e}", r"Matched: `GIZ\u{202e}MO`")]
fn the_hover_tells_a_literal_escape_from_a_real_bidi_override(
    #[case] middle: &str,
    #[case] expected: &str,
) {
    let mut client = client_with_variant(&format!("Giz{middle}mo"), &format!("giz{middle}mo"));
    client.open(&format!("We use GIZ{middle}MO here.\n"));
    let over = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": 9}}),
    );
    let value = over["contents"]["value"].as_str().unwrap();
    let matched = value
        .lines()
        .find(|l| l.starts_with("Matched:"))
        .unwrap_or_default();
    assert_eq!(matched, expected, "{value}");
    client.finish().unwrap();
}

/// A term with blank lines and Markdown in it, as a plugin's terms file can supply.
const MULTILINE_TERM: &str = "*Giz*\n\n# [x](y)\n`z`";

/// The hover previews a multiline replacement as one escaped line: each line break shows as
/// `\u{a}`, so no blank line ends the paragraph and no heading, emphasis, link or code span
/// forms. The fix's edit keeps the term byte for byte.
#[test]
fn the_hover_previews_a_multiline_fix_on_one_escaped_line() {
    let mut client = client_with_term(MULTILINE_TERM);
    client.open("We use GIZMO here.\n");

    let over = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": 8}}),
    );
    let value = over["contents"]["value"].as_str().unwrap();
    assert!(
        value.ends_with(
            r#"

Fix: replace with "\*Giz\*\\u\{a\}\\u\{a\}\# \[x\]\(y\)\\u\{a\}\`z\`""#
        ),
        "{value}"
    );

    let at = json!({"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 8}});
    let found = actions(&mut client, &at);
    let fix = found
        .iter()
        .find(|a| {
            a["title"]
                .as_str()
                .unwrap()
                .starts_with("Apply slopvac fix")
        })
        .expect("a fix action");
    assert_eq!(
        fix["edit"]["changes"][URI][0]["newText"].as_str(),
        Some(MULTILINE_TERM)
    );
    client.finish().unwrap();
}

/// The hover of `client` at the start of the first line, split into lines.
fn hover_lines(client: &mut Client, character: u32) -> Vec<String> {
    let over = client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": URI}, "position": {"line": 0, "character": character}}),
    );
    over["contents"]["value"]
        .as_str()
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A term with a line feed and a tab: each shows as an escape on its own hover line, so none
/// reaches the client raw. The message sits on line 2 of the hover, the fix on the last line.
#[test]
fn the_hover_shows_lf_and_tab_in_a_finding_message_and_a_fix_as_escapes() {
    let mut client = client_with_term("Gi\nz\tmo");
    client.open("We use GIZMO here.\n");
    let lines = hover_lines(&mut client, 8);
    assert_eq!(lines.len(), 7, "{lines:?}");
    assert_eq!(
        lines[2],
        r#"\"GIZMO\" is not the canonical spelling \-\- a variant breaks search and suggests a second thing\. Write \"Gi\\u\{a\}z\\u\{9\}mo\"\."#
    );
    assert_eq!(lines[6], r#"Fix: replace with "Gi\\u\{a\}z\\u\{9\}mo""#);
    client.finish().unwrap();
}

struct Multiline;

impl Check for Multiline {
    fn check(&self, _path: &str, text: &str) -> Vec<Problem> {
        text.find("NOPE")
            .map(|at| Problem {
                span: Span::new(at, at + 4).unwrap(),
                severity: Severity::Error,
                code: "front-matter-invalid".to_owned(),
                message: "one\ntwo\tthree".to_owned(),
            })
            .into_iter()
            .collect()
    }
}

/// A problem message with a line feed and a tab shows both as escapes on one hover line.
#[test]
fn the_hover_shows_lf_and_tab_in_a_problem_message_as_escapes() {
    let server = Server::new(Arc::new(engine_linter())).with_check(Arc::new(Multiline));
    let mut client = Client::start(server, None);
    client.open("We use NOPE.\n");
    let lines = hover_lines(&mut client, 8);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[2], r"one\\u\{a\}two\\u\{9\}three");
    client.finish().unwrap();
}

/// Matched text keeps a backslash as one and cannot end its code span with a backtick.
#[test]
fn the_hover_shows_a_backslash_once_and_a_backtick_safely_in_matched_text() {
    let mut client = client_with_variant("Gizmo", "gi\\z`mo");
    client.open("We use GI\\Z`MO here.\n");
    let lines = hover_lines(&mut client, 8);
    assert!(
        lines.contains(&"Matched: `GI\\Z\\u{60}MO`".to_owned()),
        "{lines:?}"
    );
    client.finish().unwrap();
}

struct Shouting;

impl Check for Shouting {
    fn check(&self, _path: &str, text: &str) -> Vec<Problem> {
        text.find("NOPE")
            .map(|at| Problem {
                span: Span::new(at, at + 4).unwrap(),
                severity: Severity::Error,
                code: "front-matter-invalid".to_owned(),
                message: "NOPE is not allowed.".to_owned(),
            })
            .into_iter()
            .collect()
    }
}

#[test]
fn a_registered_check_adds_diagnostics_next_to_the_findings() {
    let server = Server::new(Arc::new(engine_linter())).with_check(Arc::new(Shouting));
    let mut client = Client::start(server, None);
    let published = client.open("We utilize NOPE.\n");
    let codes: Vec<&str> = published["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["core:cat.swap", "front-matter-invalid"]);
    client.finish().unwrap();
}

/// A client with front-matter validation, over an engine with the built-in term casing rules.
fn client_with_real_checks() -> Client {
    let terms = terms_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
    let linter =
        EngineLinter::new(vec![core_rule_set(Vec::new()), terms], engine_settings()).unwrap();
    let server =
        Server::new(Arc::new(linter)).with_check(Arc::new(FrontMatterCheck::new(Policy::core())));
    Client::start(server, None)
}

fn codes_and_ranges(published: &Value) -> Vec<(String, [u64; 4])> {
    published["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap().to_owned(), range_of(d)))
        .collect()
}

#[test]
fn a_bad_front_matter_key_shows_with_its_validate_code_at_the_key() {
    let mut client = client_with_real_checks();
    // Line 3 is `  bogus: 1`: the key spans characters 2 to 7.
    let published = client.open("---\nslopvac:\n  v: 3\n  bogus: 1\n---\nBody.\n");
    assert_eq!(
        codes_and_ranges(&published),
        [("config-unknown-key".to_owned(), [3, 2, 3, 7])]
    );
    client.finish().unwrap();
}

/// A diagnostic of the `slopvac:` block carries fixed text, never a value of the document
/// (policies.md, section 1.7), as a directive diagnostic does.
#[test]
fn a_bad_front_matter_value_is_not_quoted_in_its_diagnostic() {
    let mut client = client_with_real_checks();
    let published = client.open("---\nslopvac:\n  v: 3\n  locale: SECRET-VALUE-42\n---\nBody.\n");
    let diagnostics = published["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{published}");
    let message = diagnostics[0]["message"].as_str().unwrap();
    assert!(!message.contains("SECRET-VALUE-42"), "{message}");
    client.finish().unwrap();
}

#[test]
fn the_engine_reports_a_misspelled_term_once_with_its_terms_code_at_the_term() {
    let mut client = client_with_real_checks();
    // `github` starts at character 7 of line 0.
    let published = client.open("We use github daily.\n");
    assert_eq!(
        codes_and_ranges(&published),
        [("core:terms.casing".to_owned(), [0, 7, 0, 13])]
    );
    client.finish().unwrap();
}

/// An HTML buffer has no front matter, as the engine reads it, so a `slopvac:` block at its top
/// is prose: the block check publishes nothing for it, though the block lacks `v`. The engine's
/// findings still publish. `<p>We use ` is 10 characters, so `github` runs from 10 to 16.
#[test]
fn an_html_buffer_publishes_no_front_matter_diagnostic_and_keeps_its_findings() {
    let mut client = client_with_real_checks();
    client.open_at(
        "file:///work/page.html",
        "---\nslopvac:\n  genre: reference\n---\n<p>We use github daily.</p>\n",
    );
    let published = codes_and_ranges(&client.diagnostics());
    let checks: Vec<&str> = published
        .iter()
        .map(|(code, _)| code.as_str())
        .filter(|code| !code.starts_with("core:"))
        .collect();
    assert_eq!(checks, Vec::<&str>::new(), "{published:?}");
    assert!(
        published.contains(&("core:terms.casing".to_owned(), [4, 10, 4, 16])),
        "{published:?}"
    );
    client.finish().unwrap();
}

#[test]
fn a_clean_document_publishes_neither_check() {
    let mut client = client_with_real_checks();
    let published =
        client.open("---\nslopvac:\n  v: 3\n  genre: reference\n---\nWe use GitHub daily.\n");
    assert_eq!(codes_and_ranges(&published), []);
    client.finish().unwrap();
}

struct Failing;

impl Linter for Failing {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Err(LintError("the engine broke".to_owned()))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn a_document_that_cannot_be_linted_is_not_reported_clean() {
    let mut client = Client::start(Server::new(Arc::new(Failing)), None);
    let published = client.open("Anything.\n");
    let d = &published["diagnostics"][0];
    assert_eq!(d["code"], "lsp-lint-incomplete");
    assert!(d["message"].as_str().unwrap().contains("the engine broke"));
    client.finish().unwrap();
}

/// Fails as the engine does when a front-matter parser panicked and the panic was contained.
struct ParserFailed;

impl Linter for ParserFailed {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        let error = slopvac_engine::EngineError::Parse(slopvac_parse::ParseError::Parser);
        Err(LintError(error.to_string()))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn a_contained_parser_failure_is_not_reported_clean() {
    let mut client = Client::start(Server::new(Arc::new(ParserFailed)), None);
    let published = client.open("---\ntitle: x\n---\nAnything.\n");
    let codes: Vec<_> = published["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].clone())
        .collect();
    assert_eq!(codes, ["lsp-lint-incomplete"]);
    client.finish().unwrap();
}

#[test]
fn malformed_front_matter_is_linted_and_not_incomplete() {
    let mut client = Client::engine(None);
    let published = client.open("+++\nkey = \n+++\nWe utilize it.\n");
    let codes: Vec<_> = published["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].clone())
        .collect();
    assert_eq!(codes, ["core:cat.swap"]);
    client.finish().unwrap();
}

#[test]
fn shutdown_and_exit_end_the_server_cleanly() {
    let client = Client::engine(None);
    assert_eq!(client.finish().unwrap(), Exit::AfterShutdown);
}

#[test]
fn exit_without_shutdown_ends_the_server_and_says_so() {
    let client = Client::engine(None);
    assert_eq!(
        client.exit_without_shutdown().unwrap(),
        Exit::WithoutShutdown
    );
}

/// Lints text that contains "gate" only after the test lets it: it reports the start on
/// `started` and waits on `release`. Every lint fails with a message naming its text, so a
/// result is traceable to the text it linted.
struct Gated {
    started: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
}

impl Linter for Gated {
    fn lint(&self, _path: &str, text: &str) -> Result<Linted, LintError> {
        if text.contains("gate") {
            self.started.send(()).unwrap();
            self.release.recv_timeout(WAIT).unwrap();
        }
        Err(LintError(format!("linted {}", text.trim_end())))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

struct GateControls {
    started: crossbeam_channel::Receiver<()>,
    release: crossbeam_channel::Sender<()>,
}

fn gated_client() -> (Client, GateControls) {
    let (started_tx, started) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded();
    let linter = Gated {
        started: started_tx,
        release: release_rx,
    };
    let client = Client::start(Server::new(Arc::new(linter)), None);
    (client, GateControls { started, release })
}

#[test]
fn a_lint_that_finishes_after_the_document_closed_publishes_nothing() {
    let (mut client, gate) = gated_client();
    client.open_at(URI, "gate-a");
    gate.started.recv_timeout(WAIT).unwrap();
    client.close(URI);
    client.barrier();
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    gate.release.send(()).unwrap();
    // The worker is idle once it lints and publishes this second document. The stale
    // result for the first would have come before it.
    let other = "file:///work/other.md";
    client.open_at(other, "plain");
    let published = client.diagnostics();
    assert_eq!(published["uri"], other);
    assert!(message(&published).ends_with("linted plain"));
    client.finish().unwrap();
}

#[test]
fn a_lint_of_a_closed_document_does_not_leak_into_its_reopened_version() {
    let (mut client, gate) = gated_client();
    client.open_at(URI, "gate-a");
    gate.started.recv_timeout(WAIT).unwrap();
    client.close(URI);
    // Reopened at the same client version 1 with different text.
    client.open_at(URI, "plain-b");
    client.barrier();
    gate.release.send(()).unwrap();
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    let published = client.diagnostics();
    assert_eq!(published["version"], 1);
    assert!(
        message(&published).ends_with("linted plain-b"),
        "{published}"
    );
    client.finish().unwrap();
}

/// Reports the start of every lint on `started`, then waits on `release`, which the test
/// never sends. Its sender lives as long as the test, so every lint stays held.
struct HeldForever {
    started: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
}

impl Linter for HeldForever {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        self.started.send(()).unwrap();
        // It fails only when the test ends and drops the sender, so the lint just returns.
        let _ = self.release.recv();
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

/// A lint that never ends does not keep the server alive after `shutdown` and `exit`.
#[test]
fn nightly_serve_returns_after_exit_while_a_lint_never_ends() {
    // The server waits up to 5 s for the worker and then up to 5 s for the writer, so it
    // returns within 10 s. The bound is three times that, for a loaded machine.
    const BOUND: Duration = Duration::from_secs(30);
    let (started_tx, started) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded::<()>();
    let linter = HeldForever {
        started: started_tx,
        release: release_rx,
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    client.open_at(URI, "held");
    started.recv_timeout(WAIT).unwrap();
    client.request("shutdown", &Value::Null);
    client.notify("exit", &Value::Null);
    let server = client.server.take().unwrap();
    let (done_tx, done) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        // It fails only when the test stopped waiting, and the test then fails on its own.
        let _ = done_tx.send(server.join().unwrap());
    });
    let exit = done
        .recv_timeout(BOUND)
        .expect("serve returns within the bound");
    assert_eq!(exit.unwrap(), Exit::AfterShutdown);
    drop(release);
}

struct Unchecked;

impl Linter for Unchecked {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted {
            findings: Vec::new(),
            unchecked: vec![notice(
                "rst-unchecked",
                NoticeLevel::Warning,
                "no RST converter found",
            )],
            notices: Vec::new(),
        })
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn what_the_engine_did_not_check_shows_as_a_diagnostic() {
    let mut client = Client::start(Server::new(Arc::new(Unchecked)), None);
    let published = client.open("Clean prose.\n");
    let d = &published["diagnostics"][0];
    assert_eq!(d["code"], "rst-unchecked");
    assert_eq!(d["severity"], 2);
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("no RST converter found")
    );
    client.finish().unwrap();
}

/// The engine with the built-in diagram checkers next to the `swap` rule.
fn diagram_engine_linter() -> EngineLinter {
    let plugin = diagram_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
    EngineLinter::new(vec![core_rule_set(Vec::new()), plugin], engine_settings()).unwrap()
}

const UNSUPPORTED_DIAGRAM: &str = "Intro.\n\n```mermaid\ngitGraph\n  commit\n```\n";

#[test]
fn an_unsupported_diagram_shows_as_an_information_diagnostic_without_actions() {
    let mut client = Client::start(Server::new(Arc::new(diagram_engine_linter())), None);
    let published = client.open(UNSUPPORTED_DIAGRAM);
    let d = only_diagnostic(&published);
    assert_eq!(d["code"], "extract-unsupported");
    assert_eq!(d["severity"], 3);
    assert_eq!(
        d["message"],
        "unsupported Mermaid diagram type; the diagram was not checked"
    );
    assert_eq!(d["range"]["start"], json!({"line": 0, "character": 0}));
    assert_eq!(d["range"]["end"], json!({"line": 0, "character": 0}));
    assert_eq!(actions(&mut client, &d["range"]), Vec::<Value>::new());
    client.finish().unwrap();
}

#[test]
fn a_document_without_unsupported_content_has_no_information_diagnostic() {
    let mut client = Client::start(Server::new(Arc::new(diagram_engine_linter())), None);
    let published = client.open("Intro.\n\n```mermaid\nflowchart TD\n  A --> B\n```\n");
    assert_eq!(published["diagnostics"], json!([]));
    client.finish().unwrap();
}

struct OtherRootNotice;

impl Linter for OtherRootNotice {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted {
            findings: Vec::new(),
            unchecked: Vec::new(),
            notices: vec![notice(
                "some-other-notice",
                NoticeLevel::Info,
                "something else",
            )],
        })
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn a_root_notice_with_another_code_is_not_published() {
    let mut client = Client::start(Server::new(Arc::new(OtherRootNotice)), None);
    let published = client.open("Clean prose.\n");
    assert_eq!(published["diagnostics"], json!([]));
    client.finish().unwrap();
}

/// A custom linter: the engine's findings, with allow reasons of its own choosing.
struct CustomReasons(EngineLinter, Vec<String>);

impl Linter for CustomReasons {
    fn lint(&self, path: &str, text: &str) -> Result<Linted, LintError> {
        self.0.lint(path, text)
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        self.1.clone()
    }
}

#[test]
fn a_reason_that_breaks_the_directive_limits_gets_no_allow_action() {
    let reasons = ["two words", "a-->b", "", "ok_reason-1", "line\nbreak"];
    let linter = CustomReasons(engine_linter(), reasons.map(str::to_owned).to_vec());
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    client.open("We utilize it.\n");
    let at = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 3}});
    let edits: Vec<String> = actions(&mut client, &at)
        .iter()
        .filter(|a| a["title"].as_str().unwrap().starts_with("Allow"))
        .map(|a| {
            a["edit"]["changes"][URI][0]["newText"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        edits,
        ["<!-- slopvac-allow: rule=core:cat.swap reason=ok_reason-1 -->\n"]
    );
    client.finish().unwrap();
}

/// Insert `new_text` at `(line, 0)` of `text`.
fn insert_at_line(text: &str, line: usize, new_text: &str) -> String {
    let at: usize = text.split_inclusive('\n').take(line).map(str::len).sum();
    format!("{}{new_text}{}", &text[..at], &text[at..])
}

#[test]
fn the_allow_action_makes_the_real_directive_scanner_suppress_the_finding() {
    // The first case puts the finding on a line of its own; the second inside a paragraph.
    let cases = [
        ("First line.\n\nWe utilize it.\n", 2),
        ("Intro line.\nWe utilize it.\n", 1),
    ];
    for (text, line) in cases {
        let mut client = Client::engine(None);
        assert_eq!(
            client.open(text)["diagnostics"].as_array().unwrap().len(),
            1
        );
        let at =
            json!({"start": {"line": line, "character": 3}, "end": {"line": line, "character": 3}});
        let found = actions(&mut client, &at);
        let allow = found
            .iter()
            .find(|a| a["title"].as_str().unwrap().starts_with("Allow"))
            .expect("an allow action");
        let edit = &allow["edit"]["changes"][URI][0];
        let edited = insert_at_line(text, line, edit["newText"].as_str().unwrap());
        client.notify(
            "textDocument/didChange",
            &json!({"textDocument": {"uri": URI, "version": 2},
                    "contentChanges": [{"text": edited}]}),
        );
        assert_eq!(client.diagnostics()["diagnostics"], json!([]), "{edited:?}");
        client.finish().unwrap();
    }
}

#[test]
fn no_allow_action_is_offered_for_mdx_which_rejects_html_comments() {
    let mdx = "file:///work/doc.mdx";
    let mut client = Client::engine(None);
    client.open_at(mdx, "We utilize it.\n");
    assert_eq!(
        client.diagnostics()["diagnostics"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let found = client.request(
        "textDocument/codeAction",
        &json!({"textDocument": {"uri": mdx},
                "range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 4}},
                "context": {"diagnostics": []}}),
    );
    let titles: Vec<&str> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Apply slopvac fix: core:cat.swap"]);
    client.finish().unwrap();
}

#[test]
fn an_html_finding_is_shown_and_offers_no_fix_action() {
    let html = "file:///work/page.html";
    let mut client = Client::engine(None);
    client.open_at(html, "<p>We utilize it.</p>\n");
    let diagnostics = client.diagnostics()["diagnostics"].clone();
    // `<p>We ` is 6 characters, so `utilize` runs from 6 to 13.
    assert_eq!(
        diagnostics
            .as_array()
            .unwrap()
            .iter()
            .map(range_of)
            .collect::<Vec<_>>(),
        [[0, 6, 0, 13]],
        "{diagnostics}"
    );
    let found = client.request(
        "textDocument/codeAction",
        &json!({"textDocument": {"uri": html},
                "range": {"start": {"line": 0, "character": 7}, "end": {"line": 0, "character": 7}},
                "context": {"diagnostics": []}}),
    );
    let titles: Vec<&str> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert!(
        !titles.iter().any(|t| t.starts_with("Apply slopvac fix")),
        "{titles:?}"
    );
    client.finish().unwrap();
}

/// A plugin rule, loaded as the plugin loader loads one, whose replacement holds a character
/// that `slopvac-sanitize` treats as unsafe. The finding shows, and no action
/// writes that text into the document.
#[rstest::rstest]
#[case::a_bidi_override("u\u{202e}se")]
#[case::an_escape("u\u{1b}[2Jse")]
fn a_finding_whose_replacement_is_unsafe_offers_no_fix_action(#[case] to: &str) {
    let rule = json!({
        "id": "swap", "name": "n", "message": "Found {match}.", "severity": "warning",
        "match": {"kind": "substitution", "substitutions": {"utilize": to}},
        "citation": {"source": "s"}
    });
    let category = json!({
        "schema_version": 3, "id": "style", "title": "t", "description": "d", "rules": [rule]
    });
    let set = RuleSet::from_sources(
        &PluginId::new("acme").unwrap(),
        vec![("style.json".into(), category.to_string())],
        &CompileOptions::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let linter = EngineLinter::new(vec![set], engine_settings()).unwrap();
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    let published = client.open(FLAGGED);
    assert_eq!(only_diagnostic(&published)["code"], "acme:style.swap");
    let found = actions_at(&mut client, URI);
    // Each string the reply holds, decoded: serialized JSON writes an escape as `\u001b`.
    let texts = strings(&found);
    assert!(!texts.iter().any(|t| t.contains(to)), "{texts:?}");
    let titles: Vec<&str> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert!(
        !titles.iter().any(|t| t.starts_with("Apply slopvac fix")),
        "{titles:?}"
    );
    client.finish().unwrap();
}

/// Every string in `value`, keys and nested values included.
fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(s) => vec![s.as_str()],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(map) => map
            .iter()
            .flat_map(|(k, v)| std::iter::once(k.as_str()).chain(strings(v)))
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn only_markdown_files_get_allow_reasons() {
    let linter = engine_linter();
    let rule = RuleId::new("core:cat.swap").unwrap();
    let text = "We utilize it.\n";
    assert_eq!(
        linter.allow_reasons("/w/a.md", text, 0, &rule),
        ["dead-metaphor"]
    );
    assert_eq!(
        linter.allow_reasons("/w/a.mdx", text, 0, &rule),
        Vec::<String>::new()
    );
    assert_eq!(
        linter.allow_reasons("/w/a.rst", text, 0, &rule),
        Vec::<String>::new()
    );
}

#[test]
fn no_allow_reasons_where_the_scanner_ignores_directives() {
    let linter = engine_linter();
    let rule = RuleId::new("core:cat.swap").unwrap();
    let reasons = |text: &str, line: &str| {
        let site = text.find(line).unwrap();
        linter.allow_reasons("/w/a.md", text, site, &rule)
    };
    let front = "---\ntitle: x\n---\nWe utilize it.\n";
    assert!(reasons(front, "title").is_empty(), "front matter");
    assert_eq!(reasons(front, "We utilize"), ["dead-metaphor"]);
    let fence = "```\ncode here\n```\n\nWe utilize it.\n";
    assert!(reasons(fence, "code here").is_empty(), "fenced code");
    assert_eq!(reasons(fence, "We utilize"), ["dead-metaphor"]);
}

fn metric_rule() -> Value {
    json!({
        "id": "long", "name": "n", "message": "Too long.", "severity": "warning",
        "match": {"kind": "metric", "metric": "syllables_per_word", "threshold": 2,
                  "comparison": "gt"},
        "scope": "sentence",
        "citation": {"source": "s"}
    })
}

#[test]
fn a_skipped_rule_kind_of_the_real_engine_shows_as_a_diagnostic() {
    // The engine does not run metric rules yet and says so in a warning in `Document.unchecked`.
    let linter = engine_linter_with(vec![metric_rule()]);
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    let published = client.open("Clean prose.\n");
    let d = &published["diagnostics"][0];
    assert_eq!(d["code"], "rule-kind-not-implemented");
    assert_eq!(d["severity"], 2);
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("1 active metric rule(s) did not run")
    );
    client.finish().unwrap();
}

/// Publishes in the order the document lock decided: a message found fresh stays ahead of
/// the clear that a close queues while it waits.
#[test]
fn a_close_during_publication_is_never_followed_by_stale_diagnostics() {
    let (reached_tx, reached) = crossbeam_channel::unbounded::<()>();
    let (release, release_rx) = crossbeam_channel::unbounded::<()>();
    let first = std::sync::atomic::AtomicBool::new(true);
    let server = Server::new(Arc::new(Revised(Arc::new(AtomicUsize::new(7)))))
        .with_pre_publish_hook(Arc::new(move |_uri| {
            if first.swap(false, Ordering::SeqCst) {
                reached_tx.send(()).unwrap();
                release_rx.recv_timeout(WAIT).unwrap();
            }
        }));
    let mut client = Client::start(server, None);
    client.open_at(URI, "text");
    // The worker has found the diagnostics fresh and is about to queue them.
    reached.recv_timeout(WAIT).unwrap();
    client.close(URI);
    release.send(()).unwrap();
    let first_message = client.diagnostics();
    assert_eq!(first_message["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    // Nothing stale follows: the next message is for the next document.
    let other = "file:///work/other.md";
    client.open_at(other, "more");
    assert_eq!(client.diagnostics()["uri"], other);
    client.finish().unwrap();
}

/// A running server over zero-capacity channels, like the stdio transport: a send completes
/// only when the other side receives.
struct Stalled {
    to_server: crossbeam_channel::Sender<Message>,
    from_server: crossbeam_channel::Receiver<Message>,
    reached: crossbeam_channel::Receiver<()>,
    /// Releases the publication held in the pre-publish hook (see `start_gated`).
    release: crossbeam_channel::Sender<()>,
    done: crossbeam_channel::Receiver<Result<Exit, ServerError>>,
}

impl Stalled {
    /// With `gate_second`, the second publication waits in the pre-publish hook, with the
    /// document lock held, until `release` is signalled.
    fn start(gate_second: bool) -> Self {
        let (to_client, from_server) = crossbeam_channel::bounded::<Message>(0);
        let (to_server, from_client) = crossbeam_channel::bounded::<Message>(0);
        let (reached_tx, reached) = crossbeam_channel::unbounded::<()>();
        let (done_tx, done) = crossbeam_channel::unbounded();
        let (release, release_rx) = crossbeam_channel::unbounded::<()>();
        let calls = AtomicUsize::new(0);
        let server = Server::new(Arc::new(Revised(Arc::new(AtomicUsize::new(0)))))
            .with_pre_publish_hook(Arc::new(move |_uri| {
                let _ = reached_tx.send(());
                if gate_second && calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    let _ = release_rx.recv_timeout(WAIT);
                }
            }));
        let connection = Connection {
            sender: to_client,
            receiver: from_client,
        };
        std::thread::spawn(move || {
            let _ = done_tx.send(server.serve(&connection));
        });
        Self {
            to_server,
            from_server,
            reached,
            release,
            done,
        }
    }

    fn send(&self, message: Message) {
        self.to_server
            .send_timeout(message, Duration::from_secs(5))
            .expect("the server keeps reading");
    }

    fn note(&self, method: &str, params: &Value) {
        self.send(Message::Notification(Notification::new(
            method.to_owned(),
            params,
        )));
    }

    fn change(&self, version: i32) {
        self.note(
            "textDocument/didChange",
            &json!({"textDocument": {"uri": URI, "version": version},
                    "contentChanges": [{"text": format!("v{version}")}]}),
        );
    }

    fn handshake(&self) {
        self.send(Message::Request(Request::new(
            RequestId::from(1),
            "initialize".to_owned(),
            json!({"processId": null, "rootUri": null, "capabilities": {}}),
        )));
        self.from_server
            .recv_timeout(WAIT)
            .expect("initialize response");
        self.note("initialized", &json!({}));
    }

    fn open_document(&self) {
        self.note(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": URI, "languageId": "markdown", "version": 1, "text": "a"}}),
        );
    }

    /// Handshake, open a document and change it three times, waiting for the server to
    /// queue each message. Then stop reading: the writer blocks on the transport with more
    /// messages queued behind the one it holds.
    fn start_and_stop_reading() -> Self {
        let session = Self::start(false);
        session.handshake();
        session.open_document();
        session.reached.recv_timeout(WAIT).unwrap();
        for version in 2..=4 {
            session.change(version);
            session.reached.recv_timeout(WAIT).unwrap();
        }
        session
    }

    /// Handshake and open a document, then change it. The worker finds the change's
    /// diagnostics fresh and waits in the hook, so nothing is queued yet. Nothing is read
    /// from the server after the handshake.
    fn start_gated() -> Self {
        let session = Self::start(true);
        session.handshake();
        session.open_document();
        session.reached.recv_timeout(WAIT).unwrap();
        session.change(2);
        session.reached.recv_timeout(WAIT).unwrap();
        session
    }

    /// Let the held publication go. The client reads nothing, so the writer blocks on the
    /// transport with that message in hand.
    fn release_the_held_publication(&self) {
        self.release.send(()).unwrap();
    }

    /// Send `shutdown` and read until its response.
    fn shutdown_and_read_the_response(&self) {
        self.send(Message::Request(Request::new(
            RequestId::from(2),
            "shutdown".to_owned(),
            Value::Null,
        )));
        loop {
            if let Message::Response(r) = self
                .from_server
                .recv_timeout(WAIT)
                .expect("shutdown response")
            {
                assert_eq!(r.id, RequestId::from(2));
                break;
            }
        }
    }
}

#[test]
fn a_client_that_stops_reading_does_not_stall_document_updates() {
    let session = Stalled::start_and_stop_reading();
    // The transport is blocked. Document updates must still be accepted.
    session.change(5);
    session.change(6);
    // The client reads again and gets the latest diagnostics.
    loop {
        match session
            .from_server
            .recv_timeout(WAIT)
            .expect("latest diagnostics")
        {
            Message::Notification(n) if n.params["version"] == 6 => break,
            _ => {}
        }
    }
    session.shutdown_and_read_the_response();
    session.note("exit", &Value::Null);
    // Keep reading while the server finishes, so queued messages cannot block it.
    let deadline = std::time::Instant::now() + WAIT;
    let result = loop {
        if let Ok(result) = session.done.try_recv() {
            break result;
        }
        assert!(std::time::Instant::now() < deadline, "serve did not finish");
        let _ = session.from_server.recv_timeout(Duration::from_millis(20));
    };
    assert_eq!(result.unwrap(), Exit::AfterShutdown);
}

#[test]
fn nightly_a_clean_exit_does_not_wait_for_a_client_that_stopped_reading() {
    let session = Stalled::start_gated();
    session.shutdown_and_read_the_response();
    // A publication is queued only now, after the last message the client reads, so the
    // writer is blocked on the transport with it.
    session.release_the_held_publication();
    session.note("exit", &Value::Null);
    let result = session
        .done
        .recv_timeout(Duration::from_secs(20))
        .expect("serve returns although the transport is blocked");
    assert_eq!(result.unwrap(), Exit::AfterShutdown);
}

#[test]
fn a_fatal_error_returns_at_once_although_the_transport_is_blocked() {
    let session = Stalled::start_gated();
    session.shutdown_and_read_the_response();
    session.release_the_held_publication();
    // Anything but `exit` after `shutdown` is a protocol error, which ends serve.
    session.send(Message::Request(Request::new(
        RequestId::from(3),
        "textDocument/hover".to_owned(),
        Value::Null,
    )));
    // Shorter than the bounded wait of a clean exit, so waiting for the writer fails it.
    let result = session
        .done
        .recv_timeout(Duration::from_secs(4))
        .expect("serve returns although the transport is blocked");
    let Err(error @ ServerError::Protocol) = result else {
        panic!("expected a protocol error, got {result:?}");
    };
    // The message is fixed: the protocol error's text can quote a client message.
    assert_eq!(error.to_string(), "language server protocol error");
}

/// Prose the swap rule would flag, so a document that is linted anyway shows a finding.
const FLAGGED: &str = "We utilize it.\n";

/// The `codeAction` result over the whole first line of `uri`.
fn actions_at(client: &mut Client, uri: &str) -> Value {
    client.request(
        "textDocument/codeAction",
        &json!({
            "textDocument": {"uri": uri},
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 14}},
            "context": {"diagnostics": []}
        }),
    )
}

/// The single diagnostic of `published`, asserting there is exactly one.
fn only_diagnostic(published: &Value) -> &Value {
    let all = published["diagnostics"].as_array().unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    &all[0]
}

fn assert_binary_host_diagnostic(published: &Value) {
    let d = only_diagnostic(published);
    assert_eq!(d["code"], "lsp-binary-unchecked");
    assert_eq!(d["severity"], 2);
    assert_eq!(d["source"], "slopvac");
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("binary host not linted in the editor; run the CLI")
    );
}

#[rstest::rstest]
#[case::docx("file:///work/a.docx")]
#[case::docm("file:///work/a.docm")]
#[case::dotx("file:///work/a.dotx")]
#[case::dotm("file:///work/a.dotm")]
#[case::pptx("file:///work/a.pptx")]
#[case::pptm("file:///work/a.pptm")]
#[case::potx("file:///work/a.potx")]
#[case::potm("file:///work/a.potm")]
#[case::ppsx("file:///work/a.ppsx")]
#[case::ppsm("file:///work/a.ppsm")]
#[case::xlsx("file:///work/a.xlsx")]
#[case::xlsm("file:///work/a.xlsm")]
#[case::xltx("file:///work/a.xltx")]
#[case::xltm("file:///work/a.xltm")]
#[case::odt("file:///work/a.odt")]
#[case::ott("file:///work/a.ott")]
#[case::odp("file:///work/a.odp")]
#[case::otp("file:///work/a.otp")]
#[case::ods("file:///work/a.ods")]
#[case::ots("file:///work/a.ots")]
#[case::drawio_png("file:///work/a.drawio.png")]
#[case::excalidraw_png("file:///work/a.excalidraw.png")]
#[case::upper_case("file:///work/A.DOCX")]
fn opening_a_binary_container_publishes_one_diagnostic_and_offers_no_action(#[case] uri: &str) {
    let mut client = Client::engine(None);
    client.open_at(uri, FLAGGED);
    assert_binary_host_diagnostic(&client.diagnostics());
    assert_eq!(actions_at(&mut client, uri), json!([]));
    client.finish().unwrap();
}

#[rstest::rstest]
#[case::docx("file:///work/a.docx")]
#[case::drawio_png("file:///work/a.drawio.png")]
fn changing_or_saving_a_binary_container_keeps_the_one_diagnostic(#[case] uri: &str) {
    let mut client = Client::engine(None);
    client.open_at(uri, "text\n");
    assert_binary_host_diagnostic(&client.diagnostics());
    client.notify(
        "textDocument/didChange",
        &json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"text": FLAGGED}]
        }),
    );
    assert_binary_host_diagnostic(&client.diagnostics());
    client.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri}}),
    );
    assert_binary_host_diagnostic(&client.diagnostics());
    assert_eq!(actions_at(&mut client, uri), json!([]));
    client.finish().unwrap();
}

#[test]
fn a_markdown_file_is_still_linted_next_to_binary_containers() {
    let mut client = Client::engine(None);
    let published = client.open(FLAGGED);
    assert_eq!(only_diagnostic(&published)["code"], "core:cat.swap");
    client.finish().unwrap();
}

#[test]
fn a_registered_check_adds_nothing_to_a_binary_container() {
    let server = Server::new(Arc::new(engine_linter())).with_check(Arc::new(Shouting));
    let mut client = Client::start(server, None);
    let uri = "file:///work/a.docx";
    client.open_at(uri, "We utilize NOPE.\n");
    assert_binary_host_diagnostic(&client.diagnostics());
    client.notify(
        "textDocument/didChange",
        &json!({
            "textDocument": {"uri": uri, "version": 2},
            "contentChanges": [{"text": "NOPE again.\n"}]
        }),
    );
    assert_binary_host_diagnostic(&client.diagnostics());
    client.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri}}),
    );
    assert_binary_host_diagnostic(&client.diagnostics());
    client.finish().unwrap();
}

const CONFIG_URI: &str = "file:///work/slopvac.toml";

/// Which settings a [`Reloadable`] lints with after its next reload.
#[derive(Clone)]
enum Config {
    /// The `swap` rule is on.
    Strict,
    /// No rule is on.
    Lax,
    Broken(ConfigFailure),
}

/// A linter whose settings change when the server asks it to reload.
struct Reloadable {
    /// What "the file on disk" says. A reload copies it to `active`.
    on_disk: Arc<Mutex<Config>>,
    active: Mutex<Config>,
    strict: EngineLinter,
    lax: EngineLinter,
    notices: Vec<Notice>,
}

impl Reloadable {
    fn new(notices: Vec<Notice>) -> (Self, Arc<Mutex<Config>>) {
        let on_disk = Arc::new(Mutex::new(Config::Strict));
        let linter = Self {
            on_disk: Arc::clone(&on_disk),
            active: Mutex::new(Config::Strict),
            strict: engine_linter(),
            lax: EngineLinter::new(Vec::new(), engine_settings()).unwrap(),
            notices,
        };
        (linter, on_disk)
    }
}

impl Linter for Reloadable {
    fn lint(&self, path: &str, text: &str) -> Result<Linted, LintError> {
        match &*self.active.lock().unwrap() {
            Config::Strict => self.strict.lint(path, text),
            Config::Lax => self.lax.lint(path, text),
            Config::Broken(failure) => Err(LintError(failure.message.clone())),
        }
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        let config = self.on_disk.lock().unwrap().clone();
        *self.active.lock().unwrap() = config.clone();
        Reloaded::new(
            self.notices.clone(),
            match config {
                Config::Broken(failure) => vec![failure],
                _ => Vec::new(),
            },
        )
    }

    fn watched(&self) -> Vec<PathBuf> {
        vec![
            PathBuf::from("/work/slopvac.toml"),
            PathBuf::from("/shared/base.toml"),
        ]
    }
}

fn reloadable_client() -> (Client, Arc<Mutex<Config>>) {
    let (linter, on_disk) = Reloadable::new(Vec::new());
    (Client::start(Server::new(Arc::new(linter)), None), on_disk)
}

fn count(published: &Value) -> usize {
    published["diagnostics"].as_array().map_or(0, Vec::len)
}

fn save(client: &Client, uri: &str) {
    client.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri}}),
    );
}

#[test]
fn saving_the_config_lints_an_open_document_under_the_new_settings() {
    let (mut client, on_disk) = reloadable_client();
    assert_eq!(count(&client.open("We utilize it.\n")), 1);
    *on_disk.lock().unwrap() = Config::Lax;
    save(&client, CONFIG_URI);
    let republished = client.diagnostics();
    assert_eq!(republished["uri"], URI);
    assert_eq!(count(&republished), 0);
    client.finish().unwrap();
}

#[test]
fn a_change_of_a_watched_config_file_lints_an_open_document_under_the_new_settings() {
    let (mut client, on_disk) = reloadable_client();
    assert_eq!(count(&client.open("We utilize it.\n")), 1);
    *on_disk.lock().unwrap() = Config::Lax;
    // An extended file is not named slopvac.toml, so only the watch list tells it apart.
    client.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": "file:///shared/base.toml", "type": 2}]}),
    );
    let republished = client.diagnostics();
    assert_eq!(republished["uri"], URI);
    assert_eq!(count(&republished), 0);
    client.finish().unwrap();
}

#[test]
fn a_change_to_an_unrelated_file_does_not_reload() {
    let (mut client, on_disk) = reloadable_client();
    assert_eq!(count(&client.open("We utilize it.\n")), 1);
    *on_disk.lock().unwrap() = Config::Lax;
    client.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": "file:///work/notes.txt", "type": 2}]}),
    );
    client.barrier();
    assert!(client.queued.is_empty(), "{:?}", client.queued);
    client.finish().unwrap();
}

#[test]
fn a_reload_shows_the_config_notices_again() {
    let notice = notice(
        "config-unknown-rule",
        NoticeLevel::Warning,
        "slopvac.toml:4:1: unknown rule \"a.b\"",
    )
    .with_path("slopvac.toml");
    let (linter, _) = Reloadable::new(vec![notice]);
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    save(&client, CONFIG_URI);
    let shown = client.next_notification();
    assert_eq!(shown.method, "window/showMessage");
    assert_eq!(
        shown.params,
        json!({"type": 2, "message": "slopvac.toml:4:1: unknown rule \"a.b\""})
    );
    client.finish().unwrap();
}

fn broken() -> Config {
    Config::Broken(
        ConfigFailure::new(
            "config-invalid",
            "bad value for `profile`",
            "/work/slopvac.toml",
        )
        .at_offset("a\nb\nxxxxy", 8),
    )
}

#[test]
fn a_config_that_fails_to_load_is_shown_and_leaves_no_document_clean() {
    let (mut client, on_disk) = reloadable_client();
    let second = "file:///work/two.md";
    assert_eq!(count(&client.open("We utilize it.\n")), 1);
    client.open_at(second, "Plain.\n");
    assert_eq!(count(&client.diagnostics()), 0);
    *on_disk.lock().unwrap() = broken();
    save(&client, CONFIG_URI);
    // The config error, and one incomplete item for each open document, in any order.
    let mut seen = std::collections::HashMap::new();
    for _ in 0..3 {
        let published = client.diagnostics();
        seen.insert(published["uri"].as_str().unwrap().to_owned(), published);
    }
    let config = &seen[CONFIG_URI]["diagnostics"];
    assert_eq!(config.as_array().unwrap().len(), 1, "{config}");
    assert_eq!(config[0]["code"], "config-invalid");
    assert_eq!(config[0]["severity"], 1);
    assert_eq!(config[0]["message"], "bad value for `profile`");
    assert_eq!(range_of(&config[0]), [2, 4, 2, 4]);
    for uri in [URI, second] {
        let items = seen[uri]["diagnostics"].as_array().unwrap();
        assert_eq!(items.len(), 1, "no rule finding survives: {items:?}");
        assert_eq!(items[0]["code"], "lsp-lint-incomplete");
        assert_eq!(items[0]["severity"], 2);
        assert!(
            items[0]["message"]
                .as_str()
                .unwrap()
                .contains("bad value for `profile`")
        );
    }
    client.finish().unwrap();
}

#[test]
fn a_later_good_reload_restores_the_findings_and_clears_the_config_error() {
    let (mut client, on_disk) = reloadable_client();
    client.open("We utilize it.\n");
    *on_disk.lock().unwrap() = broken();
    save(&client, CONFIG_URI);
    client.diagnostics();
    client.diagnostics();
    *on_disk.lock().unwrap() = Config::Strict;
    save(&client, CONFIG_URI);
    let mut seen = std::collections::HashMap::new();
    for _ in 0..2 {
        let published = client.diagnostics();
        seen.insert(published["uri"].as_str().unwrap().to_owned(), published);
    }
    assert_eq!(count(&seen[CONFIG_URI]), 0);
    let doc = &seen[URI]["diagnostics"];
    assert_eq!(doc.as_array().unwrap().len(), 1);
    assert_eq!(doc[0]["code"], "core:cat.swap");
    client.finish().unwrap();
}

/// A client that can register file watchers, past the handshake. The first message the
/// server sends is the watcher registration, which the caller reads.
fn watching_session(
    linter: impl Linter + 'static,
) -> (Connection, JoinHandle<Result<Exit, ServerError>>) {
    let (server_side, conn) = Connection::memory();
    let handle = std::thread::spawn(move || Server::new(Arc::new(linter)).serve(&server_side));
    let init = Request::new(
        RequestId::from(1),
        "initialize".to_owned(),
        json!({"processId": null, "rootUri": null, "capabilities": {
            "workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}}),
    );
    conn.sender.send(Message::Request(init)).unwrap();
    assert!(matches!(
        conn.receiver.recv_timeout(WAIT).unwrap(),
        Message::Response(_)
    ));
    conn.sender
        .send(Message::Notification(Notification::new(
            "initialized".to_owned(),
            json!({}),
        )))
        .unwrap();
    (conn, handle)
}

/// The next request from the server, past any notification.
fn next_request(conn: &Connection) -> Request {
    loop {
        match conn.receiver.recv_timeout(WAIT).unwrap() {
            Message::Request(request) => return request,
            Message::Notification(_) => {}
            Message::Response(other) => panic!("unexpected {other:?}"),
        }
    }
}

fn globs_of(register: &Request) -> Vec<String> {
    let watchers = &register.params["registrations"][0]["registerOptions"]["watchers"];
    watchers
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["globPattern"].as_str().unwrap().to_owned())
        .collect()
}

fn end_session(conn: &Connection, handle: JoinHandle<Result<Exit, ServerError>>) {
    conn.sender
        .send(Message::Request(Request::new(
            RequestId::from(900),
            "shutdown".to_owned(),
            &Value::Null,
        )))
        .unwrap();
    conn.sender
        .send(Message::Notification(Notification::new(
            "exit".to_owned(),
            &Value::Null,
        )))
        .unwrap();
    handle.join().unwrap().unwrap();
}

#[test]
fn a_client_that_can_watch_files_is_asked_to_watch_the_config() {
    let (linter, _) = Reloadable::new(Vec::new());
    let (conn, handle) = watching_session(linter);
    let register = next_request(&conn);
    assert_eq!(
        register.id,
        RequestId::from("slopvac-watch-config-1".to_owned())
    );
    assert_eq!(register.method, "client/registerCapability");
    assert_eq!(
        register.params,
        json!({"registrations": [{
            "id": "slopvac-watch-config-1",
            "method": "workspace/didChangeWatchedFiles",
            "registerOptions": {"watchers": [
                {"globPattern": "**/slopvac.toml"},
                {"globPattern": "/work/slopvac.toml"},
                {"globPattern": "/shared/base.toml"},
            ]},
        }]})
    );
    end_session(&conn, handle);
}

/// A linter whose list of watched files grows: after a reload, and whenever it lints.
struct Growing {
    watched: Mutex<Vec<String>>,
    on_reload: Option<String>,
    on_lint: Option<String>,
}

impl Growing {
    fn add(&self, path: Option<&String>) {
        if let Some(path) = path {
            self.watched.lock().unwrap().push(path.clone());
        }
    }
}

impl Linter for Growing {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        self.add(self.on_lint.as_ref());
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        self.add(self.on_reload.as_ref());
        Reloaded::default()
    }

    fn watched(&self) -> Vec<PathBuf> {
        self.watched
            .lock()
            .unwrap()
            .iter()
            .map(PathBuf::from)
            .collect()
    }
}

fn growing(on_reload: Option<&str>, on_lint: Option<&str>) -> Growing {
    Growing {
        watched: Mutex::new(vec!["/work/slopvac.toml".to_owned()]),
        on_reload: on_reload.map(str::to_owned),
        on_lint: on_lint.map(str::to_owned),
    }
}

/// The next two requests replace the registration `first`: the new one comes before the
/// removal of the old one, so the old one watches until the client holds the new one.
fn expect_new_registration(conn: &Connection, first: &Request, extra: &str) {
    let register = next_request(conn);
    assert_eq!(register.method, "client/registerCapability");
    assert_ne!(
        register.params["registrations"][0]["id"],
        first.params["registrations"][0]["id"]
    );
    assert_eq!(
        globs_of(&register),
        ["**/slopvac.toml", "/work/slopvac.toml", extra]
    );
    let unregister = next_request(conn);
    assert_eq!(unregister.method, "client/unregisterCapability");
    assert_eq!(
        unregister.params["unregisterations"][0]["id"],
        first.params["registrations"][0]["id"]
    );
}

#[test]
fn linting_a_buffer_that_finds_a_nested_config_registers_its_files() {
    let (conn, handle) = watching_session(growing(None, Some("/work/sub/base.toml")));
    let first = next_request(&conn);
    conn.sender
        .send(Message::Notification(Notification::new(
            "textDocument/didOpen".to_owned(),
            json!({"textDocument": {"uri": URI, "languageId": "markdown", "version": 1, "text": "x"}}),
        )))
        .unwrap();
    expect_new_registration(&conn, &first, "/work/sub/base.toml");
    end_session(&conn, handle);
}

#[test]
fn a_reload_that_adds_an_extended_file_replaces_the_watch_list_with_the_whole_request_pair() {
    let (conn, handle) = watching_session(growing(Some("/shared/new-base.toml"), None));
    let first = next_request(&conn);
    let first_id = first.params["registrations"][0]["id"].clone();
    conn.sender
        .send(Message::Notification(Notification::new(
            "textDocument/didSave".to_owned(),
            json!({"textDocument": {"uri": CONFIG_URI}}),
        )))
        .unwrap();
    let register = next_request(&conn);
    assert_eq!(
        register.id,
        RequestId::from("slopvac-watch-config-2".to_owned())
    );
    assert_eq!(register.method, "client/registerCapability");
    assert_ne!(register.params["registrations"][0]["id"], first_id);
    assert_eq!(
        register.params,
        json!({"registrations": [{
            "id": "slopvac-watch-config-2",
            "method": "workspace/didChangeWatchedFiles",
            "registerOptions": {"watchers": [
                {"globPattern": "**/slopvac.toml"},
                {"globPattern": "/work/slopvac.toml"},
                {"globPattern": "/shared/new-base.toml"},
            ]},
        }]})
    );
    let unregister = next_request(&conn);
    assert_eq!(
        unregister.id,
        RequestId::from("slopvac-unwatch-config-1".to_owned())
    );
    assert_eq!(unregister.method, "client/unregisterCapability");
    assert_eq!(unregister.params["unregisterations"][0]["id"], first_id);
    // `unregisterations` is the spelling the protocol itself uses.
    assert_eq!(
        unregister.params,
        json!({"unregisterations": [{
            "id": "slopvac-watch-config-1",
            "method": "workspace/didChangeWatchedFiles",
        }]})
    );
    end_session(&conn, handle);
}

/// What the server told a [`Drifting`] linter about the files the client's watch covers.
#[derive(Debug, PartialEq, Eq)]
enum Coverage {
    /// [`Linter::reconcile`], with the files the answered registration watches.
    Covered(Vec<PathBuf>),
    /// [`Linter::uncover`].
    Uncovered,
}

/// A linter whose files changed before the client's watch covered them: its check of the
/// files it watches names `drifted` once each time the test sets it, it records what the
/// server told it the watch covers, and each reload records what it was told changed and
/// watches one more file, so the reload shows as a new registration.
struct Drifting {
    drifted: Arc<Mutex<Option<PathBuf>>>,
    covered: Arc<Mutex<Vec<Coverage>>>,
    reloads: Arc<Mutex<Vec<Vec<PathBuf>>>>,
}

impl Linter for Drifting {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, changed: &[PathBuf], _open: &[String]) -> Reloaded {
        self.reloads.lock().unwrap().push(changed.to_vec());
        Reloaded::default()
    }

    fn watched(&self) -> Vec<PathBuf> {
        let reloads = self.reloads.lock().unwrap().len();
        (0..=reloads)
            .map(|n| PathBuf::from(format!("/work/{n}.toml")))
            .collect()
    }

    fn reconcile(&self, covered: &[PathBuf]) -> Vec<PathBuf> {
        self.covered
            .lock()
            .unwrap()
            .push(Coverage::Covered(covered.to_vec()));
        self.drifted.lock().unwrap().take().into_iter().collect()
    }

    fn uncover(&self) {
        self.covered.lock().unwrap().push(Coverage::Uncovered);
    }
}

fn respond(conn: &Connection, request: &Request) {
    conn.sender
        .send(Message::Response(lsp_server::Response::new_ok(
            request.id.clone(),
            Value::Null,
        )))
        .unwrap();
}

/// A registration covers changes only once the client acknowledged it: the acknowledgement
/// of the one the client holds, the first one and each replacement, checks the files the
/// linter watches and tells the linter the files that registration watches, and a file that
/// changed meanwhile reloads, though no event reported it. The acknowledgement of a
/// registration that was replaced checks nothing.
#[test]
fn acknowledging_the_watch_reloads_for_a_file_that_changed_before_it() {
    let reloads = Arc::new(Mutex::new(Vec::new()));
    let covered = Arc::new(Mutex::new(Vec::new()));
    let drifted = Arc::new(Mutex::new(Some(PathBuf::from("/state/provenance.json"))));
    let (conn, handle) = watching_session(Drifting {
        drifted: Arc::clone(&drifted),
        covered: Arc::clone(&covered),
        reloads: Arc::clone(&reloads),
    });
    let first = next_request(&conn);
    assert_eq!(first.method, "client/registerCapability");
    assert!(
        reloads.lock().unwrap().is_empty(),
        "no reload before the ack"
    );
    respond(&conn, &first);
    let second = next_request(&conn);
    assert_eq!(second.method, "client/registerCapability");
    assert_eq!(
        *reloads.lock().unwrap(),
        [vec![PathBuf::from("/state/provenance.json")]]
    );
    let unregister = next_request(&conn);
    assert_eq!(unregister.method, "client/unregisterCapability");

    // The acknowledgement of the replacement checks again.
    *drifted.lock().unwrap() = Some(PathBuf::from("/state/revocations.json"));
    respond(&conn, &second);
    let third = next_request(&conn);
    assert_eq!(third.method, "client/registerCapability");
    assert_eq!(
        *reloads.lock().unwrap(),
        [
            vec![PathBuf::from("/state/provenance.json")],
            vec![PathBuf::from("/state/revocations.json")],
        ]
    );
    let unregister = next_request(&conn);
    assert_eq!(unregister.method, "client/unregisterCapability");

    // Both are replaced, so their late acknowledgements start no check; the shutdown answer
    // after them is the barrier.
    *reloads.lock().unwrap() = Vec::new();
    *drifted.lock().unwrap() = Some(PathBuf::from("/state/trust.json"));
    respond(&conn, &first);
    respond(&conn, &second);
    end_session(&conn, handle);
    assert!(reloads.lock().unwrap().is_empty());
    assert_eq!(
        *covered.lock().unwrap(),
        [
            Coverage::Covered(vec![PathBuf::from("/work/0.toml")]),
            Coverage::Uncovered,
            Coverage::Covered(vec![
                PathBuf::from("/work/0.toml"),
                PathBuf::from("/work/1.toml")
            ]),
            Coverage::Uncovered,
        ]
    );
}

/// A replacement takes the coverage of the registration it replaces before the server asks
/// the client to remove that one: the client can remove it before it takes the replacement,
/// and a change meanwhile sends no event. The linter is told so before the removal request
/// reaches the client.
#[test]
fn replacing_an_acknowledged_watch_uncovers_its_files_before_the_removal_request() {
    let covered = Arc::new(Mutex::new(Vec::new()));
    let (conn, handle) = watching_session(Drifting {
        drifted: Arc::new(Mutex::new(Some(PathBuf::from("/state/provenance.json")))),
        covered: Arc::clone(&covered),
        reloads: Arc::new(Mutex::new(Vec::new())),
    });
    let first = next_request(&conn);
    respond(&conn, &first);
    // The reload for the drifted file replaces the registration.
    assert_eq!(next_request(&conn).method, "client/registerCapability");
    let unregister = next_request(&conn);
    assert_eq!(unregister.method, "client/unregisterCapability");
    assert_eq!(
        *covered.lock().unwrap(),
        [
            Coverage::Covered(vec![PathBuf::from("/work/0.toml")]),
            Coverage::Uncovered,
        ]
    );
    end_session(&conn, handle);
}

/// A client that refuses the watch registration covers no file, so the check after its
/// answer tells the linter that no file is covered, and still reloads for what changed.
#[test]
fn a_refused_watch_registration_covers_no_file() {
    let reloads = Arc::new(Mutex::new(Vec::new()));
    let covered = Arc::new(Mutex::new(Vec::new()));
    let (conn, handle) = watching_session(Drifting {
        drifted: Arc::new(Mutex::new(Some(PathBuf::from("/state/trust.json")))),
        covered: Arc::clone(&covered),
        reloads: Arc::clone(&reloads),
    });
    let first = next_request(&conn);
    assert_eq!(first.method, "client/registerCapability");
    conn.sender
        .send(Message::Response(lsp_server::Response::new_err(
            first.id.clone(),
            lsp_server::ErrorCode::RequestFailed as i32,
            "refused".to_owned(),
        )))
        .unwrap();
    // The reload replaces the registration, so the answer was handled.
    assert_eq!(next_request(&conn).method, "client/registerCapability");
    end_session(&conn, handle);
    assert_eq!(
        *covered.lock().unwrap(),
        [Coverage::Covered(Vec::new()), Coverage::Uncovered]
    );
    assert_eq!(
        *reloads.lock().unwrap(),
        [vec![PathBuf::from("/state/trust.json")]]
    );
}

fn config_failure_published(path: &str, offered: &str, text: &str, offset: usize) -> Value {
    let (linter, on_disk) = Reloadable::new(Vec::new());
    let mut client = Client::start(Server::new(Arc::new(linter)), Some(&[offered]));
    *on_disk.lock().unwrap() = Config::Broken(
        ConfigFailure::new("config-invalid", "bad value", path).at_offset(text, offset),
    );
    save(&client, CONFIG_URI);
    let published = client.diagnostics();
    client.finish().unwrap();
    published
}

#[test]
fn a_config_error_on_a_path_with_a_space_is_published_on_a_valid_file_uri() {
    let published = config_failure_published("/work dir/100%/slopvac.toml", "utf-8", "x", 0);
    assert_eq!(published["uri"], "file:///work%20dir/100%25/slopvac.toml");
}

#[rstest::rstest]
#[case::utf8("utf-8", 7)]
#[case::utf16("utf-16", 5)]
#[case::utf32("utf-32", 4)]
fn a_config_error_column_is_counted_in_the_negotiated_unit(
    #[case] encoding: &str,
    #[case] column: u64,
) {
    // U+1D4B3 is 4 bytes, two UTF-16 units and one scalar. The error is at `bad`, after
    // `X = `.
    let text = "\u{1D4B3} = bad\n";
    let published = config_failure_published("/work/slopvac.toml", encoding, text, 7);
    assert_eq!(
        range_of(&published["diagnostics"][0]),
        [0, column, 0, column]
    );
}

/// A failure with no position of its own (the TOML parser failed) is published on the file
/// start: the protocol requires a range, and config.md anchors it at line 0, character 0.
#[test]
fn a_config_failure_with_no_position_is_published_at_the_file_start() {
    let (linter, on_disk) = Reloadable::new(Vec::new());
    let mut client = Client::start(Server::new(Arc::new(linter)), Some(&["utf-8"]));
    *on_disk.lock().unwrap() = Config::Broken(ConfigFailure::new(
        "config-parse",
        "the parser failed on this input",
        "/work/slopvac.toml",
    ));
    save(&client, CONFIG_URI);
    let published = client.diagnostics();
    client.finish().unwrap();
    let diagnostic = &published["diagnostics"][0];
    assert_eq!(diagnostic["code"], "config-parse");
    assert_eq!(diagnostic["source"], "slopvac");
    assert_eq!(diagnostic["severity"], 1);
    assert_eq!(range_of(diagnostic), [0, 0, 0, 0]);
    assert_eq!(published["diagnostics"].as_array().map(Vec::len), Some(1));
}

#[test]
fn a_change_notice_for_an_encoded_path_of_a_watched_file_reloads() {
    let (mut client, on_disk) = reloadable_client();
    assert_eq!(count(&client.open("We utilize it.\n")), 1);
    *on_disk.lock().unwrap() = Config::Lax;
    // `%73` is `s`: the client may encode any character.
    client.notify(
        "workspace/didChangeWatchedFiles",
        &json!({"changes": [{"uri": "file:///shared/ba%73e.toml", "type": 2}]}),
    );
    assert_eq!(count(&client.diagnostics()), 0);
    client.finish().unwrap();
}

/// Lints text that contains "gate" only after the test lets it. Every lint reports its text
/// on `starts`, and fails with the state it read when it began, so a published result shows
/// which config produced it. A reload swaps the state, then tells the test and waits.
struct Swapping {
    state: Mutex<&'static str>,
    starts: crossbeam_channel::Sender<String>,
    release: crossbeam_channel::Receiver<()>,
    swapped: crossbeam_channel::Sender<()>,
    proceed: crossbeam_channel::Receiver<()>,
}

impl Linter for Swapping {
    fn lint(&self, _path: &str, text: &str) -> Result<Linted, LintError> {
        let state = *self.state.lock().unwrap();
        self.starts.send(text.to_owned()).unwrap();
        if text.contains("gate") {
            self.release.recv_timeout(WAIT).unwrap();
        }
        Err(LintError(format!("state={state}")))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        *self.state.lock().unwrap() = "new";
        self.swapped.send(()).unwrap();
        self.proceed.recv_timeout(WAIT).unwrap();
        Reloaded::default()
    }
}

#[test]
fn a_lint_that_began_before_a_reload_swapped_the_config_is_never_published() {
    let (starts_tx, starts) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded();
    let (swapped_tx, swapped) = crossbeam_channel::unbounded();
    let (proceed, proceed_rx) = crossbeam_channel::unbounded();
    let linter = Swapping {
        state: Mutex::new("old"),
        starts: starts_tx,
        release: release_rx,
        swapped: swapped_tx,
        proceed: proceed_rx,
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    let other = "file:///work/other.md";
    client.open_at(URI, "gate-a");
    assert_eq!(starts.recv_timeout(WAIT).unwrap(), "gate-a");
    client.open_at(other, "plain");
    // The reload swaps the config while the lint of the first document is still running.
    save(&client, CONFIG_URI);
    swapped.recv_timeout(WAIT).unwrap();
    // One release for the lint that runs now, one for the lint after the reload.
    release.send(()).unwrap();
    release.send(()).unwrap();
    // The worker handles one document at a time: it starts this lint only after it dropped
    // or published the result of the first.
    assert_eq!(starts.recv_timeout(WAIT).unwrap(), "plain");
    proceed.send(()).unwrap();
    let mut fresh = std::collections::HashSet::new();
    while fresh.len() < 2 {
        let published = client.diagnostics();
        let uri = published["uri"].as_str().unwrap().to_owned();
        let shown = message(&published);
        assert!(
            shown.ends_with("state=new"),
            "{uri} shows a result of the old config: {shown}"
        );
        fresh.insert(uri);
    }
    client.finish().unwrap();
}

/// Finds a warning about a config while it lints, and hands it over once.
struct Warns(Mutex<Vec<Notice>>);

impl Linter for Warns {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[test]
fn a_warning_found_while_linting_reaches_the_client_once() {
    let notice = notice(
        "config-unknown-rule",
        NoticeLevel::Warning,
        "sub/slopvac.toml:2:1: unknown rule \"a.b\"",
    )
    .with_path("sub/slopvac.toml");
    let mut client = Client::start(Server::new(Arc::new(Warns(Mutex::new(vec![notice])))), None);
    client.open("Plain.\n");
    let shown = client.next_notification();
    assert_eq!(shown.method, "window/showMessage");
    assert_eq!(
        shown.params,
        json!({"type": 2, "message": "sub/slopvac.toml:2:1: unknown rule \"a.b\""})
    );
    client.finish().unwrap();
}

/// A linter whose config fails while a document is linted: the first drain of its failures
/// takes the failure, reports that on `drained` and waits for `release` before it hands it
/// over. A reload loads the config, repaired, with no failure.
struct DrainsBeforeReload {
    failure: Mutex<Option<ConfigFailure>>,
    load: AtomicU64,
    drained: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
}

impl Linter for DrainsBeforeReload {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        Reloaded::default().at_load(self.load.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn take_failures(&self) -> Drained {
        let load = self.load.load(Ordering::SeqCst);
        let Some(failure) = self.failure.lock().unwrap().take() else {
            return Drained::new(load, Vec::new());
        };
        self.drained.send(()).unwrap();
        self.release.recv_timeout(WAIT).unwrap();
        Drained::new(load, vec![failure])
    }
}

/// A config failure that the worker took before a reload repaired the config is not shown
/// after that reload: the repaired config does not read as broken.
#[test]
fn a_config_failure_taken_before_a_good_reload_is_not_shown_after_it() {
    let (drained_tx, drained) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded();
    let linter = DrainsBeforeReload {
        failure: Mutex::new(Some(ConfigFailure::new(
            "config-invalid",
            "bad value for `profile`",
            "/work/sub/slopvac.toml",
        ))),
        load: AtomicU64::new(0),
        drained: drained_tx,
        release: release_rx,
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    client.open_at(URI, "Plain.\n");
    assert_eq!(client.diagnostics()["uri"], URI);
    // The worker holds the failure. The config is repaired and the reload finishes.
    drained.recv_timeout(WAIT).unwrap();
    save(&client, CONFIG_URI);
    client.barrier();
    release.send(()).unwrap();
    // The reload lints the document again, after the worker handled the failure.
    let mut uris = Vec::new();
    loop {
        let uri = client.diagnostics()["uri"].as_str().unwrap().to_owned();
        let done = uri == URI;
        uris.push(uri);
        if done {
            break;
        }
    }
    assert_eq!(uris, [URI]);
    client.finish().unwrap();
}

/// A linter whose second config fails the first time a document under it is linted. The
/// first drain of its failures reports on `paused` and waits for `release` before it takes
/// any, so a reload and a lint can run while the worker waits to drain.
struct PausesBeforeDrain {
    queued: Mutex<Vec<ConfigFailure>>,
    paused: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
    first: AtomicBool,
    load: AtomicU64,
}

/// The config of the documents under `/work/b/`, which fails.
const BROKEN_CONFIG: &str = "/work/b/slopvac.toml";

impl Linter for PausesBeforeDrain {
    fn lint(&self, path: &str, _text: &str) -> Result<Linted, LintError> {
        if path.starts_with("/work/b/") {
            self.queued.lock().unwrap().push(ConfigFailure::new(
                "config-invalid",
                "bad value for `profile`",
                BROKEN_CONFIG,
            ));
            return Err(LintError("config failed".to_owned()));
        }
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        let mut queued = self.queued.lock().unwrap();
        queued.clear();
        Reloaded::default().at_load(self.load.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn take_failures(&self) -> Drained {
        if self.first.swap(false, Ordering::SeqCst) {
            self.paused.send(()).unwrap();
            self.release.recv_timeout(WAIT).unwrap();
        }
        // The load and the failures are taken together, as a reload changes both.
        let mut queued = self.queued.lock().unwrap();
        Drained::new(
            self.load.load(Ordering::SeqCst),
            std::mem::take(&mut *queued),
        )
    }
}

/// A config failure found after a reload finished reaches the client even when the worker
/// began its drain before that reload: here a hover lints a document under a broken config
/// while the worker waits to drain, and the worker's lint of it reuses that result.
#[test]
fn a_config_failure_found_after_a_reload_is_shown_when_the_drain_began_before_it() {
    let (paused_tx, paused) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded();
    let linter = PausesBeforeDrain {
        queued: Mutex::new(Vec::new()),
        paused: paused_tx,
        release: release_rx,
        first: AtomicBool::new(true),
        load: AtomicU64::new(0),
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    client.open_at(URI, "Plain.\n");
    assert_eq!(client.diagnostics()["uri"], URI);
    paused.recv_timeout(WAIT).unwrap();
    // A good reload finishes while the worker waits to drain.
    save(&client, CONFIG_URI);
    client.barrier();
    // A document under the broken config opens, and a hover lints it.
    let broken = "file:///work/b/doc.md";
    client.open_at(broken, "Plain.\n");
    client.request(
        "textDocument/hover",
        &json!({"textDocument": {"uri": broken}, "position": {"line": 0, "character": 0}}),
    );
    release.send(()).unwrap();
    // A later document marks the end: the worker handles it after the drain it waited in.
    // A document opened once it shows marks the drain of its batch, which follows its
    // publication, so a second publication of the failure would come before that one.
    let last = "file:///work/last.md";
    let after = "file:///work/after.md";
    client.open_at(last, "Plain.\n");
    let mut config = Vec::new();
    let mut document = None;
    let mut seen_after = false;
    while !seen_after || document.is_none() {
        let published = client.diagnostics();
        let uri = published["uri"].as_str().unwrap().to_owned();
        let codes: Vec<String> = published["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap_or_default().to_owned())
            .collect();
        match uri.as_str() {
            "file:///work/b/slopvac.toml" => config.push(codes),
            "file:///work/b/doc.md" => document = Some(codes),
            "file:///work/last.md" => client.open_at(after, "Plain.\n"),
            "file:///work/after.md" => seen_after = true,
            _ => {}
        }
    }
    assert_eq!(config, [vec!["config-invalid".to_owned()]]);
    assert_eq!(document, Some(vec!["lsp-lint-incomplete".to_owned()]));
    client.finish().unwrap();
}

/// A linter whose reload reports a config failure and queues the same failure again under
/// the same load, as a catalogue that the worker builds again after an eviction does.
struct FailsAgainUnderTheSameLoad {
    queued: Mutex<Vec<ConfigFailure>>,
    load: AtomicU64,
}

fn invalid_profile() -> ConfigFailure {
    ConfigFailure::new("config-invalid", "bad value for `profile`", BROKEN_CONFIG)
}

impl Linter for FailsAgainUnderTheSameLoad {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        let mut queued = self.queued.lock().unwrap();
        *queued = vec![invalid_profile()];
        let load = self.load.fetch_add(1, Ordering::SeqCst) + 1;
        Reloaded::new(Vec::new(), vec![invalid_profile()]).at_load(load)
    }

    fn take_failures(&self) -> Drained {
        let mut queued = self.queued.lock().unwrap();
        Drained::new(
            self.load.load(Ordering::SeqCst),
            std::mem::take(&mut *queued),
        )
    }
}

/// A failure that a reload shows, and that the worker drains again under the same load, is
/// published once: the client sees no repeat of a diagnostic it shows already.
#[test]
fn a_config_failure_drained_again_under_the_load_that_showed_it_is_not_shown_twice() {
    let linter = FailsAgainUnderTheSameLoad {
        queued: Mutex::new(Vec::new()),
        load: AtomicU64::new(0),
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    // The batch of a document that shows after the first one has drained the first one's.
    let marker = "file:///work/marker.md";
    client.open_at(URI, "Plain.\n");
    assert_eq!(client.diagnostics()["uri"], URI);
    client.open_at(marker, "Plain.\n");
    assert_eq!(client.diagnostics()["uri"], marker);
    save(&client, CONFIG_URI);
    let after = "file:///work/after.md";
    let mut config = Vec::new();
    let mut relinted = std::collections::BTreeSet::new();
    let mut seen_after = false;
    while !seen_after {
        let published = client.diagnostics();
        let uri = published["uri"].as_str().unwrap().to_owned();
        match uri.as_str() {
            "file:///work/b/slopvac.toml" => config.push(published["diagnostics"].clone()),
            "file:///work/after.md" => seen_after = true,
            _ => {
                // Once both documents are linted again, their drains are done.
                if relinted.insert(uri) && relinted.len() == 2 {
                    client.open_at(after, "Plain.\n");
                }
            }
        }
    }
    assert_eq!(config.len(), 1, "{config:?}");
    assert_eq!(config[0][0]["code"], "config-invalid");
    client.finish().unwrap();
}

/// Counts the lints it is asked for, and reports the path of the last one.
struct Counting {
    calls: AtomicUsize,
    last: Mutex<String>,
}

impl Linter for Counting {
    fn lint(&self, path: &str, _text: &str) -> Result<Linted, LintError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        path.clone_into(&mut self.last.lock().unwrap());
        Ok(Linted::default())
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn a_document_whose_path_is_not_utf8_is_reported_incomplete_and_not_linted_under_another_path() {
    let linter = Arc::new(Counting {
        calls: AtomicUsize::new(0),
        last: Mutex::new(String::new()),
    });
    let mut client = Client::start(Server::new(Arc::clone(&linter) as Arc<dyn Linter>), None);
    client.open_at("file:///work/a%FF.md", "Plain.\n");
    let published = client.diagnostics();
    let items = published["diagnostics"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{published}");
    assert_eq!(items[0]["code"], "lsp-lint-incomplete");
    assert_eq!(
        linter.calls.load(Ordering::SeqCst),
        0,
        "linted as {}",
        linter.last.lock().unwrap()
    );
    client.finish().unwrap();
}

#[test]
fn a_document_path_with_an_encoded_slash_is_the_path_with_a_slash() {
    let linter = Arc::new(Counting {
        calls: AtomicUsize::new(0),
        last: Mutex::new(String::new()),
    });
    let mut client = Client::start(Server::new(Arc::clone(&linter) as Arc<dyn Linter>), None);
    client.open_at("file:///work%2Fsub/a%20b.md", "Plain.\n");
    client.diagnostics();
    assert_eq!(*linter.last.lock().unwrap(), "/work/sub/a b.md");
    client.finish().unwrap();
}

#[test]
fn a_config_error_on_a_path_that_is_not_utf8_is_published_on_that_path() {
    use std::os::unix::ffi::OsStringExt;
    let (linter, on_disk) = Reloadable::new(Vec::new());
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(
        b"/work/a\xFF/slopvac.toml".to_vec(),
    ));
    *on_disk.lock().unwrap() = Config::Broken(ConfigFailure::new("config-invalid", "bad", path));
    save(&client, CONFIG_URI);
    let published = client.diagnostics();
    assert_eq!(published["uri"], "file:///work/a%FF/slopvac.toml");
    client.finish().unwrap();
}

/// Whether `glob` matches the whole of `path`, with the glob syntax of VS Code: `*` and `?`
/// stay inside a path segment, `[...]` is a class whose first `]` is a member when it comes
/// right after the opening bracket, and a `]` outside a class reads as an empty class, which
/// matches nothing. `{` and `}` open and close alternatives, so a bare one is never literal.
fn glob_matches(glob: &[char], path: &[char]) -> bool {
    let Some((&first, rest)) = glob.split_first() else {
        return path.is_empty();
    };
    match first {
        '*' => (0..=path.len())
            .take_while(|&n| path[..n].iter().all(|&c| c != '/'))
            .any(|n| glob_matches(rest, &path[n..])),
        '?' => path.first().is_some_and(|&c| c != '/') && glob_matches(rest, &path[1..]),
        '{' | '}' | ']' => false,
        '[' => {
            let members = usize::from(rest.first() == Some(&']'));
            let Some(close) = rest[members..].iter().position(|&c| c == ']') else {
                return false;
            };
            let class = &rest[..members + close];
            path.first().is_some_and(|c| class.contains(c))
                && glob_matches(&rest[members + close + 1..], &path[1..])
        }
        literal => path.first() == Some(&literal) && glob_matches(rest, &path[1..]),
    }
}

fn matches(glob: &str, path: &str) -> bool {
    let glob: Vec<char> = glob.chars().collect();
    let path: Vec<char> = path.chars().collect();
    glob_matches(&glob, &path)
}

#[rstest::rstest]
#[case::brackets_and_wildcards("/work/[a]/{b}/c*d?.toml")]
#[case::closing_bracket_alone("/work/a]b/c.toml")]
#[case::plain("/work/plain/base.toml")]
fn a_watched_path_is_registered_as_a_glob_that_matches_that_path_only(#[case] path: &str) {
    let linter = Growing {
        watched: Mutex::new(vec![path.to_owned()]),
        on_reload: None,
        on_lint: None,
    };
    let (conn, handle) = watching_session(linter);
    let registered = globs_of(&next_request(&conn));
    let glob = &registered[1];
    assert!(matches(glob, path), "{glob} does not match {path}");
    // A neighbour that the unescaped characters would also match stays out.
    for other in [
        "/work/a/b/cXdY.toml",
        // Each differs from the registered path at one wildcard only.
        "/work/[a]/{b}/cXd?.toml",
        "/work/[a]/{b}/c*dY.toml",
        "/work/a/b/c.toml",
        "/work/a/bb/c.toml",
    ] {
        assert!(!matches(glob, other), "{glob} matches {other}");
    }
    end_session(&conn, handle);
}

/// Like [`Swapping`], with a reload that does not wait, and a notice so that the test can
/// tell when the reload is over. Only the first lint of a gate text waits for the test.
struct Overtaken {
    state: Mutex<&'static str>,
    started: crossbeam_channel::Sender<()>,
    release: crossbeam_channel::Receiver<()>,
    gated: std::sync::atomic::AtomicBool,
}

impl Linter for Overtaken {
    fn lint(&self, _path: &str, _text: &str) -> Result<Linted, LintError> {
        let state = *self.state.lock().unwrap();
        if self.gated.swap(false, Ordering::SeqCst) {
            self.started.send(()).unwrap();
            self.release.recv_timeout(WAIT).unwrap();
        }
        Err(LintError(format!("state={state}")))
    }

    fn allow_reasons(&self, _path: &str, _text: &str, _site: usize, _rule: &RuleId) -> Vec<String> {
        Vec::new()
    }

    fn reload(&self, _changed: &[PathBuf], _open: &[String]) -> Reloaded {
        *self.state.lock().unwrap() = "new";
        let notice = notice("config-unknown-rule", NoticeLevel::Warning, "reloaded");
        Reloaded::new(vec![notice], Vec::new())
    }
}

#[test]
fn a_lint_released_after_the_reload_finished_is_never_published() {
    let (started_tx, started) = crossbeam_channel::unbounded();
    let (release, release_rx) = crossbeam_channel::unbounded();
    let linter = Overtaken {
        state: Mutex::new("old"),
        started: started_tx,
        release: release_rx,
        gated: std::sync::atomic::AtomicBool::new(true),
    };
    let mut client = Client::start(Server::new(Arc::new(linter)), None);
    client.open_at(URI, "text");
    started.recv_timeout(WAIT).unwrap();
    save(&client, CONFIG_URI);
    // The reload has finished when its notice reaches the client. The lint began before it
    // and is still waiting.
    let shown = client.next_notification();
    assert_eq!(shown.method, "window/showMessage");
    release.send(()).unwrap();
    // The first diagnostics for the document come from the lint that the reload queued.
    let published = client.diagnostics();
    assert!(message(&published).ends_with("state=new"), "{published}");
    client.finish().unwrap();
}

/// A source buffer is linted for its comments and gets no quick fix; a Markdown buffer with the
/// same text does.
#[rstest::rstest]
#[case::proto("file:///work/a.proto", false)]
#[case::rust("file:///work/a.rs", false)]
#[case::toml("file:///work/a.toml", false)]
#[case::markdown("file:///work/a.md", true)]
fn only_a_prose_buffer_gets_a_quick_fix(#[case] uri: &str, #[case] fix: bool) {
    let mut client = Client::engine(None);
    client.open_at(uri, FLAGGED);
    let published = client.diagnostics();
    assert_eq!(only_diagnostic(&published)["code"], "core:cat.swap");
    let titles: Vec<String> = actions_at(&mut client, uri)
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        titles.iter().any(|t| t.starts_with("Apply slopvac fix")),
        fix,
        "{titles:?}"
    );
    client.finish().unwrap();
}
