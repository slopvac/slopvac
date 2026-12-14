//! The input of `lsp_session`: bytes that decode into a sequence of client messages.
//!
//! The encoding is a flag byte, then operations until the input ends (at most
//! [`MAX_OPERATIONS`]). A missing operand reads as 0, and a text operand is a length byte and
//! that many bytes, read as UTF-8 with replacements.
//!
//! Flag byte:
//!
//! - bits 0-1: the position encodings the client offers: 0 none, 1 `utf-8`, 2 `utf-32`,
//!   3 all three;
//! - bit 2: the client can register file watchers;
//! - bit 3: send no handshake at all (the session is unconstrained);
//! - bit 4: send an `initialize` whose parameters are not `InitializeParams`;
//! - bit 5: send no `initialized` notification.
//!
//! Operation: one byte, taken modulo 12, then its operands. A document operand is a byte that
//! picks one of [`DOCUMENTS`] modulo 8. Every uri is `PLACEHOLDER_ROOT` plus a name, so a
//! later message always matches the document an earlier one opened.
//!
//! | Code | Operation | Operands |
//! | --- | --- | --- |
//! | 0 | `didOpen` | document, version byte, text, repeat byte |
//! | 1 | `didChange` (full text) | document, version byte, text, repeat byte |
//! | 2 | `didClose` | document |
//! | 3 | `didSave` | document |
//! | 4 | `textDocument/codeAction` | document, 4 position bytes, `only` flag byte |
//! | 5 | `textDocument/hover` | document, 2 position bytes |
//! | 6 | `workspace/didChangeWatchedFiles` on the config | none |
//! | 7 | `didSave` of the config | none |
//! | 8 | any notification | method text, parameters text (JSON) |
//! | 9 | any request | id flag byte, method text, parameters text (JSON) |
//! | 10 | `shutdown` | none |
//! | 11 | `exit` | none |
//!
//! The repeat byte repeats the text 1 to 16 times. Parameters text that is not JSON reads as
//! `null`. The seeds in `fuzz/seeds/lsp_session/` use this encoding.

use lsp_server::{Message, Notification, Request, RequestId};
use lsp_types::{
    ClientCapabilities, CodeActionContext, CodeActionKind, CodeActionParams,
    DidChangeTextDocumentParams, DidChangeWatchedFilesClientCapabilities,
    DidChangeWatchedFilesParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, FileChangeType, FileEvent, GeneralClientCapabilities, HoverParams,
    InitializeParams, PartialResultParams, Position, PositionEncodingKind, Range,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentPositionParams, Uri, VersionedTextDocumentIdentifier, WorkDoneProgressParams,
    WorkspaceClientCapabilities, WorkspaceFolder,
};
use serde::Serialize;
use serde_json::Value;

use crate::lsp::{CONFIG, DOCUMENTS, PLACEHOLDER_ROOT};

/// The most operations one input decodes into.
pub const MAX_OPERATIONS: usize = 64;

/// The operation codes, taken modulo this many.
const OPERATIONS: u8 = 12;

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn or_zero(&mut self) -> u8 {
        self.byte().unwrap_or(0)
    }

    fn text(&mut self) -> String {
        let len = usize::from(self.or_zero());
        let end = (self.at + len).min(self.data.len());
        let bytes = &self.data[self.at.min(end)..end];
        self.at = end;
        String::from_utf8_lossy(bytes).into_owned()
    }

    fn repeated_text(&mut self) -> String {
        let text = self.text();
        text.repeat(1 + usize::from(self.or_zero() % 16))
    }
}

fn uri(name: &str) -> Uri {
    format!("{PLACEHOLDER_ROOT}/{name}")
        .parse()
        .expect("a placeholder uri parses")
}

fn document(cursor: &mut Cursor<'_>) -> Uri {
    uri(DOCUMENTS[usize::from(cursor.or_zero()) % DOCUMENTS.len()])
}

fn notification(method: &str, params: impl Serialize) -> Message {
    Message::Notification(Notification::new(method.to_owned(), params))
}

fn identifier(uri: Uri) -> TextDocumentIdentifier {
    TextDocumentIdentifier { uri }
}

fn position(line: u8, character: u8) -> Position {
    Position::new(u32::from(line % 16), u32::from(character % 64))
}

/// The `initialize` request and the `initialized` notification a flag byte asks for.
fn handshake(flags: u8) -> Vec<Message> {
    let offered = match flags & 0b11 {
        0 => None,
        1 => Some(vec![PositionEncodingKind::UTF8]),
        2 => Some(vec![PositionEncodingKind::UTF32]),
        _ => Some(vec![
            PositionEncodingKind::UTF8,
            PositionEncodingKind::UTF32,
            PositionEncodingKind::UTF16,
        ]),
    };
    let watch = (flags & 0b100 != 0).then(|| WorkspaceClientCapabilities {
        did_change_watched_files: Some(DidChangeWatchedFilesClientCapabilities {
            dynamic_registration: Some(true),
            relative_pattern_support: None,
        }),
        ..WorkspaceClientCapabilities::default()
    });
    let params = InitializeParams {
        workspace_folders: Some(vec![WorkspaceFolder {
            uri: PLACEHOLDER_ROOT.parse().expect("a root uri parses"),
            name: "fuzz".to_owned(),
        }]),
        capabilities: ClientCapabilities {
            general: Some(GeneralClientCapabilities {
                position_encodings: offered,
                ..GeneralClientCapabilities::default()
            }),
            workspace: watch,
            ..ClientCapabilities::default()
        },
        ..InitializeParams::default()
    };
    let params = if flags & 0b1_0000 != 0 {
        Value::from(7)
    } else {
        serde_json::to_value(params).expect("initialize parameters serialize")
    };
    let mut messages = vec![Message::Request(Request {
        id: RequestId::from(1),
        method: "initialize".to_owned(),
        params,
    })];
    if flags & 0b10_0000 == 0 {
        messages.push(notification("initialized", serde_json::json!({})));
    }
    messages
}

/// Decode `data` into the client messages of a session.
#[must_use]
pub fn decode(data: &[u8]) -> Vec<Message> {
    let mut cursor = Cursor { data, at: 0 };
    let flags = cursor.or_zero();
    let mut messages = if flags & 0b1000 == 0 {
        handshake(flags)
    } else {
        Vec::new()
    };
    let mut next_id = 2_i32;
    for _ in 0..MAX_OPERATIONS {
        let Some(code) = cursor.byte() else { break };
        let message = match code % OPERATIONS {
            0 => {
                let uri = document(&mut cursor);
                let version = i32::from(cursor.or_zero());
                let text = cursor.repeated_text();
                notification(
                    "textDocument/didOpen",
                    DidOpenTextDocumentParams {
                        text_document: TextDocumentItem {
                            uri,
                            language_id: "markdown".to_owned(),
                            version,
                            text,
                        },
                    },
                )
            }
            1 => {
                let uri = document(&mut cursor);
                let version = i32::from(cursor.or_zero());
                let text = cursor.repeated_text();
                notification(
                    "textDocument/didChange",
                    DidChangeTextDocumentParams {
                        text_document: VersionedTextDocumentIdentifier { uri, version },
                        content_changes: vec![TextDocumentContentChangeEvent {
                            range: None,
                            range_length: None,
                            text,
                        }],
                    },
                )
            }
            2 => notification(
                "textDocument/didClose",
                DidCloseTextDocumentParams {
                    text_document: identifier(document(&mut cursor)),
                },
            ),
            3 => notification(
                "textDocument/didSave",
                DidSaveTextDocumentParams {
                    text_document: identifier(document(&mut cursor)),
                    text: None,
                },
            ),
            4 => {
                let uri = document(&mut cursor);
                let (a, b, c, d) = (
                    cursor.or_zero(),
                    cursor.or_zero(),
                    cursor.or_zero(),
                    cursor.or_zero(),
                );
                let only = cursor.or_zero() % 2 == 1;
                let params = CodeActionParams {
                    text_document: identifier(uri),
                    range: Range::new(position(a, b), position(c, d)),
                    context: CodeActionContext {
                        diagnostics: Vec::new(),
                        only: only.then(|| vec![CodeActionKind::QUICKFIX]),
                        trigger_kind: None,
                    },
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                };
                request(&mut next_id, "textDocument/codeAction", params)
            }
            5 => {
                let uri = document(&mut cursor);
                let (line, character) = (cursor.or_zero(), cursor.or_zero());
                let params = HoverParams {
                    text_document_position_params: TextDocumentPositionParams {
                        text_document: identifier(uri),
                        position: position(line, character),
                    },
                    work_done_progress_params: WorkDoneProgressParams::default(),
                };
                request(&mut next_id, "textDocument/hover", params)
            }
            6 => notification(
                "workspace/didChangeWatchedFiles",
                DidChangeWatchedFilesParams {
                    changes: vec![FileEvent {
                        uri: uri(CONFIG),
                        typ: FileChangeType::CHANGED,
                    }],
                },
            ),
            7 => notification(
                "textDocument/didSave",
                DidSaveTextDocumentParams {
                    text_document: identifier(uri(CONFIG)),
                    text: None,
                },
            ),
            8 => {
                let method = cursor.text();
                let params = json_or_null(&cursor.text());
                Message::Notification(Notification { method, params })
            }
            9 => {
                let by_name = cursor.or_zero() % 2 == 1;
                let method = cursor.text();
                let params = json_or_null(&cursor.text());
                let id = if by_name {
                    RequestId::from(format!("r{next_id}"))
                } else {
                    RequestId::from(next_id)
                };
                next_id = next_id.wrapping_add(1);
                Message::Request(Request { id, method, params })
            }
            10 => request(&mut next_id, "shutdown", Value::Null),
            _ => notification("exit", Value::Null),
        };
        messages.push(message);
    }
    messages
}

fn request(next_id: &mut i32, method: &str, params: impl Serialize) -> Message {
    let id = RequestId::from(*next_id);
    *next_id = next_id.wrapping_add(1);
    Message::Request(Request::new(id, method.to_owned(), params))
}

fn json_or_null(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// The bytes of the handshake and operations for a test: the inverse of [`decode`] for text
/// that has no length byte over 255. Used by the unit tests and by whoever writes a seed.
#[must_use]
pub fn text_operand(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = vec![u8::try_from(bytes.len()).expect("a text operand of at most 255 bytes")];
    out.extend_from_slice(bytes);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::lsp::{Verdict, run_case};

    fn methods(messages: &[Message]) -> Vec<String> {
        messages
            .iter()
            .map(|m| match m {
                Message::Request(r) => r.method.clone(),
                Message::Notification(n) => n.method.clone(),
                Message::Response(_) => "response".to_owned(),
            })
            .collect()
    }

    #[test]
    fn an_empty_input_is_a_handshake() {
        assert_eq!(methods(&decode(&[])), ["initialize", "initialized"]);
    }

    #[test]
    fn the_flags_choose_the_handshake() {
        assert!(decode(&[0b1000]).is_empty());
        assert_eq!(methods(&decode(&[0b10_0000])), ["initialize"]);
        let Message::Request(init) = &decode(&[0b1_0000])[0] else {
            panic!("a request")
        };
        assert_eq!(init.params, Value::from(7));
        let Message::Request(init) = &decode(&[0b111])[0] else {
            panic!("a request")
        };
        let params: InitializeParams = serde_json::from_value(init.params.clone()).unwrap();
        let general = params.capabilities.general.unwrap();
        assert_eq!(general.position_encodings.unwrap().len(), 3);
        assert!(
            params
                .capabilities
                .workspace
                .unwrap()
                .did_change_watched_files
                .unwrap()
                .dynamic_registration
                .unwrap()
        );
    }

    #[test]
    fn each_operation_decodes_to_its_method_and_a_document_uri_the_next_one_matches() {
        let mut data = vec![0];
        data.extend([0, 2, 1]); // didOpen of d2.html, version 1
        data.extend(text_operand("Hi.\n"));
        data.push(1); // repeated twice
        data.extend([5, 2, 3, 4]); // hover on the same document
        data.extend([1, 2, 2]); // didChange of the same document
        data.extend(text_operand("x"));
        data.push(0);
        data.extend([2, 2, 3, 2, 10, 11]); // close, save, shutdown, exit
        let messages = decode(&data);
        assert_eq!(
            methods(&messages)[2..],
            [
                "textDocument/didOpen",
                "textDocument/hover",
                "textDocument/didChange",
                "textDocument/didClose",
                "textDocument/didSave",
                "shutdown",
                "exit"
            ]
        );
        let Message::Notification(open) = &messages[2] else {
            panic!("a notification")
        };
        assert_eq!(
            open.params["textDocument"]["uri"],
            "file:///fuzz-root/d2.html"
        );
        assert_eq!(open.params["textDocument"]["text"], "Hi.\nHi.\n");
        let Message::Request(hover) = &messages[3] else {
            panic!("a request")
        };
        assert_eq!(
            hover.params["textDocument"]["uri"],
            "file:///fuzz-root/d2.html"
        );
        assert_eq!(
            hover.params["position"],
            serde_json::json!({"line": 3, "character": 4})
        );
    }

    #[test]
    fn a_raw_request_keeps_its_method_and_reads_bad_json_as_null() {
        let mut data = vec![0, 9, 1];
        data.extend(text_operand("x/y"));
        data.extend(text_operand("{not json"));
        let messages = decode(&data);
        let Message::Request(raw) = &messages[2] else {
            panic!("a request")
        };
        assert_eq!(raw.method, "x/y");
        assert_eq!(raw.params, Value::Null);
        assert_eq!(raw.id, RequestId::from("r2".to_owned()));
    }

    #[test]
    fn the_operation_count_is_capped() {
        let data = [vec![0], vec![11; MAX_OPERATIONS + 40]].concat();
        assert_eq!(decode(&data).len(), 2 + MAX_OPERATIONS);
    }

    #[test]
    fn a_text_operand_longer_than_the_input_reads_what_is_left() {
        let messages = decode(&[0, 0, 0, 1, 200, b'a']);
        let Message::Notification(open) = &messages[2] else {
            panic!("a notification")
        };
        assert_eq!(open.params["textDocument"]["text"], "a");
    }

    #[test]
    fn every_seed_is_served_and_checked() {
        let dir = format!("{}/seeds/lsp_session", env!("CARGO_MANIFEST_DIR"));
        let mut served = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let data = std::fs::read(&path).unwrap();
            assert_eq!(
                run_case(decode(&data)),
                Verdict::Checked,
                "{}",
                path.display()
            );
            served += 1;
        }
        assert!(served >= 9);
    }
}
