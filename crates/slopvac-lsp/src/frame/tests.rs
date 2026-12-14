//! Tests of the bounded framer: the reproducer frames, each cap and each error kind.

use std::io::{self, BufRead, Cursor, Read};

use lsp_server::Message;
use rstest::rstest;

use super::{FrameError, MAX_FRAME_BYTES, MAX_HEADER_LINE, MAX_HEADERS, read_message};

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
    let kind = io::ErrorKind::BrokenPipe;
    assert_eq!(FrameError::Io(kind).io_kind(), kind);
}
