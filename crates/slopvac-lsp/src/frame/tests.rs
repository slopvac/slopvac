//! Tests of the bounded framer: the reproducer frames, each cap and each error kind.

use std::io::{self, BufRead, Cursor, Read};

use lsp_server::Message;
use rstest::rstest;

use super::{
    BODY_CHUNK, FrameError, MAX_BODY_VALUES, MAX_FRAME_BYTES, MAX_HEADER_LINE, MAX_HEADERS,
    read_message,
};

const BODY: &str = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

fn frame(body: &str) -> Vec<u8> {
    let mut out = b"Content-Length: ".to_vec();
    out.extend_from_slice(body.len().to_string().as_bytes());
    out.extend_from_slice(b"\r\n\r\n");
    out.extend_from_slice(body.as_bytes());
    out
}

fn read(bytes: &[u8]) -> Result<Option<Message>, FrameError> {
    read_message(&mut Cursor::new(bytes))
}

/// A reader that counts the bytes handed out, to show a refusal reads no body.
struct Counting<'a> {
    inner: Cursor<&'a [u8]>,
    taken: usize,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.taken += n;
        Ok(n)
    }
}

impl BufRead for Counting<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        self.taken += amt;
        self.inner.consume(amt);
    }
}

#[rstest]
#[case::over_the_cap("Content-Length: 67108865\r\n\r\n", FrameError::TooLarge)]
#[case::oom("Content-Length: 3000000000\r\n\r\n", FrameError::TooLarge)]
#[case::u64_max("Content-Length: 18446744073709551615\r\n\r\n", FrameError::TooLarge)]
#[case::overflow(
    "Content-Length: 18446744073709551616\r\n\r\n",
    FrameError::BadContentLength
)]
fn a_huge_claim_is_refused_before_any_body_byte(#[case] head: &str, #[case] want: FrameError) {
    let mut input = head.as_bytes().to_vec();
    input.extend_from_slice(&[b'x'; 1024]);
    let header_len = head.len();
    let mut reader = Counting {
        inner: Cursor::new(&input),
        taken: 0,
    };
    assert_eq!(read_message(&mut reader).unwrap_err(), want);
    assert!(
        reader.taken <= header_len,
        "read {} bytes, headers are {header_len}",
        reader.taken
    );
}

#[test]
fn exactly_the_cap_passes_the_header_check() {
    assert_eq!(MAX_FRAME_BYTES, 64 * 1024 * 1024);
    // The body is absent, so the frame ends short: the header check let the claim through.
    let err = read(b"Content-Length: 67108864\r\n\r\n").unwrap_err();
    assert_eq!(err, FrameError::ShortBody);
}

#[test]
fn a_header_line_over_the_cap_is_refused() {
    let mut input = b"X-Pad: ".to_vec();
    input.resize(MAX_HEADER_LINE + 10, b'a');
    input.extend_from_slice(b"\r\n\r\n");
    assert_eq!(read(&input).unwrap_err(), FrameError::HeaderTooLong);
}

#[test]
fn an_endless_header_line_is_not_read_whole() {
    let input = vec![b'a'; 10 * MAX_HEADER_LINE];
    let mut reader = Counting {
        inner: Cursor::new(&input),
        taken: 0,
    };
    assert_eq!(
        read_message(&mut reader).unwrap_err(),
        FrameError::HeaderTooLong
    );
    assert!(reader.taken <= MAX_HEADER_LINE + 1);
}

#[test]
fn too_many_headers_are_refused() {
    let mut input = Vec::new();
    for _ in 0..=MAX_HEADERS {
        input.extend_from_slice(b"X-A: b\r\n");
    }
    input.extend_from_slice(&frame(BODY));
    assert_eq!(read(&input).unwrap_err(), FrameError::TooManyHeaders);
}

#[rstest]
#[case::missing(b"X-A: b\r\n\r\n".as_slice(), FrameError::NoContentLength)]
#[case::repeated(b"Content-Length: 1\r\nContent-Length: 1\r\n\r\nx".as_slice(), FrameError::BadContentLength)]
#[case::signed_plus(b"Content-Length: +5\r\n\r\n".as_slice(), FrameError::BadContentLength)]
#[case::signed_minus(b"Content-Length: -5\r\n\r\n".as_slice(), FrameError::BadContentLength)]
#[case::inner_space(b"Content-Length: 1 2\r\n\r\n".as_slice(), FrameError::BadContentLength)]
#[case::empty(b"Content-Length:\r\n\r\n".as_slice(), FrameError::BadContentLength)]
#[case::hex(b"Content-Length: 0x10\r\n\r\n".as_slice(), FrameError::BadContentLength)]
#[case::bare_newline(b"Content-Length: 2\n\n{}".as_slice(), FrameError::BadHeader)]
#[case::no_colon(b"Content-Length 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::space_before_colon(b"Content-Length : 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::empty_name(b": 2\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::leading_space_name(b" X-A: b\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::bad_name_byte(b"X(A): b\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::embedded_cr(b"X-A: b\rc\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::cr_before_length_end(b"Content-Length: 2\r\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::nul(b"X-A: b\0c\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::control(b"X-A: b\x01c\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::delete(b"X-A: b\x7fc\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::non_ascii_value(b"X-A: caf\xc3\xa9\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::invalid_utf8_value(b"X-A: \xff\xfe\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
#[case::non_ascii_name(b"X-\xc3\xa9: b\r\nContent-Length: 2\r\n\r\n{}".as_slice(), FrameError::BadHeader)]
fn a_bad_header_block_is_refused(#[case] input: &[u8], #[case] want: FrameError) {
    assert_eq!(read(input).unwrap_err(), want);
}

#[test]
fn a_body_short_by_one_byte_is_refused() {
    let mut input = frame(BODY);
    input.pop();
    assert_eq!(read(&input).unwrap_err(), FrameError::ShortBody);
}

#[test]
fn invalid_json_and_invalid_utf8_are_refused() {
    assert_eq!(read(&frame("{not json")).unwrap_err(), FrameError::BadJson);
    let mut input = b"Content-Length: 2\r\n\r\n".to_vec();
    input.extend_from_slice(&[0xff, 0xfe]);
    assert_eq!(read(&input).unwrap_err(), FrameError::BadJson);
}

#[test]
fn end_of_input_before_a_header_is_none() {
    assert!(read(b"").unwrap().is_none());
}

#[test]
fn end_of_input_inside_the_headers_is_an_error() {
    let err = read(b"Content-Length: 5\r\n").unwrap_err();
    assert_eq!(err, FrameError::Io(io::ErrorKind::UnexpectedEof));
}

#[test]
fn a_content_type_header_and_any_case_are_accepted() {
    let mut input = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
    input.extend_from_slice(b"content-LENGTH:");
    input.extend_from_slice(&frame(BODY)[b"Content-Length:".len()..]);
    let message = read(&input).unwrap().unwrap();
    assert!(matches!(message, Message::Notification(n) if n.method == "exit"));
}

/// The two headers a real client sends, and values that stay legal: a tab, trailing blanks
/// and no space after the colon.
#[rstest]
#[case::length_only(b"Content-Length: 47\r\n\r\n".as_slice())]
#[case::real_client(b"Content-Length: 47\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n".as_slice())]
#[case::tab_in_value(b"X-A: a\tb\r\nContent-Length: 47\r\n\r\n".as_slice())]
#[case::tab_after_colon(b"X-A:\tb\r\nContent-Length:\t47\r\n\r\n".as_slice())]
#[case::trailing_blanks(b"X-A: b \t\r\nContent-Length: 47 \t\r\n\r\n".as_slice())]
#[case::no_space_and_empty_value(b"X-A:\r\nX-B:b\r\nContent-Length:47\r\n\r\n".as_slice())]
#[case::token_punctuation(b"X-!#$%&'*+.^_`|~: b\r\nContent-Length: 47\r\n\r\n".as_slice())]
fn well_formed_headers_are_accepted(#[case] head: &[u8]) {
    assert_eq!(BODY.len(), 47);
    let mut input = head.to_vec();
    input.extend_from_slice(BODY.as_bytes());
    let message = read(&input).unwrap().unwrap();
    assert!(matches!(message, Message::Notification(n) if n.method == "exit"));
}

#[test]
fn two_frames_back_to_back() {
    let mut input = frame(BODY);
    input.extend_from_slice(&frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"shutdown","params":null}"#,
    ));
    let mut reader = Cursor::new(input);
    let first = read_message(&mut reader).unwrap().unwrap();
    let second = read_message(&mut reader).unwrap().unwrap();
    assert!(matches!(first, Message::Notification(_)));
    assert!(matches!(second, Message::Request(r) if r.method == "shutdown"));
    assert!(read_message(&mut reader).unwrap().is_none());
}

#[test]
fn an_error_names_no_client_bytes() {
    let text = FrameError::BadJson.to_string();
    assert!(!text.contains("secret"));
    assert_eq!(FrameError::TooLarge.to_string(), "frame too large");
}

#[test]
fn io_kinds_keep_the_lsp_io_failed_wording() {
    assert_eq!(FrameError::TooLarge.io_kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        FrameError::ShortBody.io_kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(
        FrameError::OutOfMemory.io_kind(),
        io::ErrorKind::OutOfMemory
    );
    let kind = io::ErrorKind::BrokenPipe;
    assert_eq!(FrameError::Io(kind).io_kind(), kind);
}

/// A reader that hands out at most `step` bytes per call, and so splits a body.
struct Trickle<'a> {
    inner: Cursor<&'a [u8]>,
    step: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.step);
        self.inner.read(&mut buf[..n])
    }
}

impl BufRead for Trickle<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }
}

#[test]
fn a_body_that_arrives_in_pieces_and_spans_chunks_is_read_whole() {
    let pad = " ".repeat(BODY_CHUNK * 2 + 17);
    let body = format!("{BODY}{pad}");
    let input = frame(&body);
    let mut reader = Trickle {
        inner: Cursor::new(&input),
        step: 1000,
    };
    let message = read_message(&mut reader).unwrap().unwrap();
    assert!(matches!(message, Message::Notification(n) if n.method == "exit"));
}

#[test]
fn a_body_ending_inside_a_later_chunk_is_short() {
    // A frame that claims three chunks and sends one chunk and a few bytes.
    let mut input = frame(&" ".repeat(BODY_CHUNK * 3));
    input.truncate(input.len() - 2 * BODY_CHUNK + 5);
    assert_eq!(read(&input).unwrap_err(), FrameError::ShortBody);
}

/// A notification whose `params` is an array of `count - 1` zeros: its `count - 2` commas and
/// its bracket make `count - 1` counted bytes.
fn zeros(count: usize) -> String {
    let items = vec!["0"; count - 1].join(",");
    format!(r#"{{"jsonrpc":"2.0","method":"x","params":[{items}]}}"#)
}

#[test]
fn a_body_at_the_value_budget_decodes_and_one_more_is_refused() {
    // The object's `{` and its two commas add three to the array's `count - 1`.
    let at = zeros(MAX_BODY_VALUES - 2);
    assert!(matches!(read(&frame(&at)), Ok(Some(_))));
    let over = zeros(MAX_BODY_VALUES - 1);
    assert_eq!(read(&frame(&over)).unwrap_err(), FrameError::TooManyValues);
}

#[test]
fn separators_inside_strings_are_not_counted() {
    let text = ",[{".repeat(MAX_BODY_VALUES);
    let body = format!(r#"{{"jsonrpc":"2.0","method":"x","params":{{"text":"{text}"}}}}"#);
    assert!(matches!(read(&frame(&body)), Ok(Some(_))));
}

#[test]
fn an_escaped_quote_does_not_end_a_string() {
    // `\\"` is an escaped backslash then a closing quote; `\"` is an escaped quote.
    let text = r#"\",[{"#.repeat(MAX_BODY_VALUES);
    let body = format!(r#"{{"jsonrpc":"2.0","method":"x","params":{{"text":"{text}"}}}}"#);
    assert!(matches!(read(&frame(&body)), Ok(Some(_))));
    let text = r#"\\",[{"#.repeat(MAX_BODY_VALUES);
    let body = format!(r#"{{"jsonrpc":"2.0","method":"x","params":{{"text":"{text}"}}}}"#);
    // Here the quote closes the string, so the separators after it are counted.
    assert!(read(&frame(&body)).is_err());
}

#[test]
fn a_string_ending_in_an_escaped_backslash_closes_and_later_values_are_counted() {
    // `"\\"` is a valid string holding one backslash. The array after it crosses the budget,
    // so a scanner that took the closing quote for an escaped one would miss it.
    let items = vec!["0"; MAX_BODY_VALUES + 1].join(",");
    let body = format!(r#"{{"jsonrpc":"2.0","method":"x","params":["\\",{items}]}}"#);
    assert!(serde_json::from_str::<serde_json::Value>(&body).is_ok());
    assert_eq!(read(&frame(&body)).unwrap_err(), FrameError::TooManyValues);
}
