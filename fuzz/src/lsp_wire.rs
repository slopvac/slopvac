//! The input of `lsp_wire`: the bytes that `slopvac lsp` reads on standard input.
//!
//! [`decode`] runs [`lsp_server::Message::read`], the reader of `Run` in `slopvac-lsp`, over
//! the input until it ends or fails. The reader it reads from counts what it is asked to fill,
//! so the target can assert that a `Content-Length` over the document cap never reaches an
//! allocation of that size.
//!
//! The messages are then served by `lsp::run_case`. A message that names a document uses
//! `PLACEHOLDER_ROOT`, which the case swaps for its temporary directory.

use std::io::{self, BufRead, Read};

use lsp_server::Message;
use lsp_types::{InitializeParams, Uri, WorkspaceFolder};

use crate::lsp::MAX_DOCUMENT_BYTES;

/// The most messages one input decodes into.
pub const MAX_MESSAGES: usize = 64;

/// A reader over a byte slice that records how much it was asked to read at once.
///
/// `Message::read` reads the header lines with `read_line`, then fills a buffer of the claimed
/// length with `read_exact`, which calls [`Read::read`] with that buffer.
#[derive(Debug)]
pub struct CountingReader<'a> {
    data: &'a [u8],
    at: usize,
    /// The largest buffer one `read` call was asked to fill.
    pub largest_fill: usize,
}

impl<'a> CountingReader<'a> {
    /// A reader at the start of `data`.
    #[must_use]
    pub const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            largest_fill: 0,
        }
    }

    /// How many bytes were consumed.
    #[must_use]
    pub const fn consumed(&self) -> usize {
        self.at
    }
}

impl Read for CountingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.largest_fill = self.largest_fill.max(buf.len());
        let rest = &self.data[self.at..];
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.at += n;
        Ok(n)
    }
}

impl BufRead for CountingReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(&self.data[self.at..])
    }

    fn consume(&mut self, amount: usize) {
        self.at = (self.at + amount).min(self.data.len());
    }
}

/// What the reader made of an input.
#[derive(Debug)]
pub struct Decoded {
    /// The messages decoded before the input ended or failed.
    pub messages: Vec<Message>,
    /// The largest buffer the reader was asked to fill.
    pub largest_fill: usize,
    /// The bytes consumed.
    pub consumed: usize,
    /// The reader failed before the end of input.
    pub failed: Option<io::ErrorKind>,
}

/// Read messages from `data` the way `slopvac lsp` reads standard input.
#[must_use]
pub fn decode(data: &[u8]) -> Decoded {
    let mut reader = CountingReader::new(data);
    let mut messages = Vec::new();
    let mut failed = None;
    while messages.len() < MAX_MESSAGES {
        match Message::read(&mut reader) {
            Ok(Some(message)) => messages.push(message),
            Ok(None) => break,
            Err(e) => {
                failed = Some(e.kind());
                break;
            }
        }
    }
    Decoded {
        messages,
        largest_fill: reader.largest_fill,
        consumed: reader.consumed(),
        failed,
    }
}

/// Assert that no read was asked to fill more than the document cap.
///
/// `Message::read` sizes the buffer of a body from `Content-Length` before it reads a byte
/// (`lsp-server` 0.10, `src/msg.rs` lines 288-291), so a claim over the cap allocates that
/// size first. The cap of a document is 64 MiB (`docs/design/0003-release-validation.md`
/// part 3), and a claim above it must fail without an allocation of its size.
///
/// # Panics
/// When `largest_fill` is over [`MAX_DOCUMENT_BYTES`].
pub fn assert_fill_within_cap(largest_fill: usize) {
    assert!(
        u64::try_from(largest_fill).is_ok_and(|n| n <= MAX_DOCUMENT_BYTES),
        "a Content-Length of {largest_fill} bytes was allocated; the cap is {MAX_DOCUMENT_BYTES}"
    );
}

/// The session to serve for decoded messages: the messages as they are when the first is an
/// `initialize` request, else the same after a well-formed handshake, so that a body message
/// reaches the handlers.
#[must_use]
pub fn session(messages: Vec<Message>) -> Vec<Message> {
    let starts_with_initialize =
        matches!(messages.first(), Some(Message::Request(r)) if r.method == "initialize");
    if starts_with_initialize || messages.is_empty() {
        return messages;
    }
    let root: Uri = "file:///fuzz-root".parse().expect("a root uri parses");
    let params = InitializeParams {
        workspace_folders: Some(vec![WorkspaceFolder {
            uri: root,
            name: "fuzz".to_owned(),
        }]),
        ..InitializeParams::default()
    };
    let mut session = vec![
        Message::Request(lsp_server::Request::new(
            lsp_server::RequestId::from("fuzz-init".to_owned()),
            "initialize".to_owned(),
            params,
        )),
        Message::Notification(lsp_server::Notification::new(
            "initialized".to_owned(),
            serde_json::json!({}),
        )),
    ];
    session.extend(messages);
    session
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::lsp::{Verdict, run_case};

    fn seeds() -> Vec<(String, Vec<u8>)> {
        let dir = format!("{}/seeds/lsp_wire", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    std::fs::read(&path).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn the_reader_records_the_largest_fill_of_a_claim() {
        let decoded = decode(b"Content-Length: 100\r\n\r\n{}");
        assert!(decoded.messages.is_empty());
        assert_eq!(decoded.largest_fill, 100);
        assert_eq!(decoded.failed, Some(io::ErrorKind::UnexpectedEof));
    }

    #[test]
    fn a_claim_at_the_cap_is_read_to_the_end_of_the_input_and_refused_as_short() {
        let cap = usize::try_from(MAX_DOCUMENT_BYTES).unwrap();
        let decoded = decode(format!("Content-Length: {cap}\r\n\r\n{{}}").as_bytes());
        assert_eq!(decoded.largest_fill, cap);
        assert_eq!(decoded.failed, Some(io::ErrorKind::UnexpectedEof));
        assert_fill_within_cap(decoded.largest_fill);
    }

    #[test]
    #[should_panic(expected = "was allocated")]
    fn a_fill_one_byte_over_the_cap_fails_the_assertion() {
        assert_fill_within_cap(usize::try_from(MAX_DOCUMENT_BYTES).unwrap() + 1);
    }

    /// Finding: `Message::read` sizes its buffer from `Content-Length` before it reads a
    /// byte (`lsp-server` 0.10 `src/msg.rs` 288-291), so this claim allocates 64 MiB and one
    /// byte. Run it with `--ignored` to see the finding; fix it upstream or at the boundary,
    /// then drop the attribute.
    #[test]
    #[ignore = "finding: lsp-server 0.10 allocates the claimed Content-Length before reading"]
    fn a_claim_over_the_cap_does_not_allocate_its_size() {
        let over = usize::try_from(MAX_DOCUMENT_BYTES).unwrap() + 1;
        let decoded = decode(format!("Content-Length: {over}\r\n\r\n{{}}").as_bytes());
        assert_fill_within_cap(decoded.largest_fill);
    }

    #[test]
    fn a_header_that_does_not_parse_ends_the_input_without_a_message() {
        let decoded = decode(b"Content-Length: x\r\n\r\n");
        assert!(decoded.messages.is_empty());
        assert_eq!(decoded.failed, Some(io::ErrorKind::InvalidData));
        assert_eq!(decoded.largest_fill, 0);
    }

    #[test]
    fn two_frames_decode_in_order() {
        let mut data = Vec::new();
        for method in ["a", "b"] {
            let body = format!(r#"{{"jsonrpc":"2.0","method":"{method}"}}"#);
            data.extend(format!("Content-Length: {}\r\n\r\n{body}", body.len()).bytes());
        }
        let decoded = decode(&data);
        let methods: Vec<_> = decoded
            .messages
            .iter()
            .map(|m| match m {
                Message::Notification(n) => n.method.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(methods, ["a", "b"]);
        assert_eq!(decoded.consumed, data.len());
    }

    #[test]
    fn a_session_gets_a_handshake_only_when_it_has_none() {
        let note = Message::Notification(lsp_server::Notification::new(
            "textDocument/didClose".to_owned(),
            serde_json::json!({}),
        ));
        let with = session(vec![note]);
        assert_eq!(with.len(), 3);
        assert!(matches!(&with[0], Message::Request(r) if r.method == "initialize"));
        let same = session(with.clone());
        assert_eq!(same.len(), 3);
        assert!(session(Vec::new()).is_empty());
    }

    #[test]
    fn every_seed_decodes_and_is_served() {
        let seeds = seeds();
        assert!(seeds.len() >= 6);
        for (name, data) in seeds {
            let decoded = decode(&data);
            assert_fill_within_cap(decoded.largest_fill);
            let served = !decoded.messages.is_empty();
            if served {
                assert_eq!(
                    run_case(session(decoded.messages)),
                    Verdict::Checked,
                    "{name}"
                );
            }
            if name.starts_with("j09-") || name == "generated-unknown-method" {
                assert!(served, "{name} decodes to messages");
            }
        }
    }
}
