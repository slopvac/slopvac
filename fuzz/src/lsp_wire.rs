//! The input of `lsp_wire`: the bytes that `slopvac lsp` reads on standard input.
//!
//! [`decode`] runs [`slopvac_lsp::frame::read_message`], the reader of `run` in `slopvac-lsp`,
//! over the input until it ends or fails. A counting allocator ([`LargestAlloc`]) records the
//! largest single allocation made during each read, so the target can assert that a
//! `Content-Length` over the document cap never reaches an allocation of that size. The
//! measure is of the allocator, not of how the reader is built, so a reader that allocates
//! before it reads in chunks is caught the same way as one that fills a buffer.
//!
//! The messages are then served by `lsp::run_case`. A message that names a document uses
//! `PLACEHOLDER_ROOT`, which the case swaps for its temporary directory.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use lsp_server::Message;
use lsp_types::{InitializeParams, Uri, WorkspaceFolder};
use slopvac_lsp::frame::{FrameError, read_message};

use crate::lsp::MAX_FRAME_BYTES;

/// The most messages one input decodes into.
pub const MAX_MESSAGES: usize = 64;

/// What a read may allocate above the frame cap ([`MAX_FRAME_BYTES`]): headers, the parsed
/// message and the allocator's rounding, 64 KiB. The frame cap is the 64 MiB document cap of
/// `docs/design/0003-release-validation.md` part 3 ("Boundaries") plus a 1 MiB envelope.
pub const ALLOCATION_SLACK: usize = 64 * 1024;

thread_local! {
    // Const-initialised cells with no destructor, so the allocator reads them without
    // allocating or registering a destructor.
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

/// Note an allocation of `size` bytes on this thread while a measure is armed.
fn note(size: usize) {
    if ARMED.with(Cell::get) {
        LARGEST.with(|largest| largest.set(largest.get().max(size)));
    }
}

/// A global allocator that wraps [`System`] and records the largest single allocation made
/// on the calling thread while [`largest_allocation`] runs.
///
/// Register it with `#[global_allocator]` in the target (`fuzz_targets/lsp_wire.rs`), and in
/// this module's tests. A thread other than the one that measures is never counted.
#[derive(Debug, Default)]
pub struct LargestAlloc;

// SAFETY: every method forwards to `System` with the arguments it got, so the contract of
// `GlobalAlloc` holds as it does for `System`. The only addition is `note`, which reads and
// writes const-initialised thread-locals and neither allocates nor panics.
unsafe impl GlobalAlloc for LargestAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract for `layout`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        // SAFETY: the caller upholds `GlobalAlloc::alloc_zeroed`'s contract for `layout`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` come from an earlier call of this allocator, which
        // forwarded to `System`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract for these arguments.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// Run `f` and return its result with the largest single allocation or reallocation that
/// this thread made during it. It counts only when [`LargestAlloc`] is the global allocator.
pub fn largest_allocation<T>(f: impl FnOnce() -> T) -> (T, usize) {
    LARGEST.with(|largest| largest.set(0));
    ARMED.with(|armed| armed.set(true));
    let out = f();
    ARMED.with(|armed| armed.set(false));
    (out, LARGEST.with(Cell::get))
}

/// What the reader made of an input.
#[derive(Debug)]
pub struct Decoded {
    /// The messages decoded before the input ended or failed.
    pub messages: Vec<Message>,
    /// The largest single allocation of any read.
    pub largest_alloc: usize,
    /// The reader failed before the end of input.
    pub failed: Option<FrameError>,
}

/// Read messages from `data` the way `slopvac lsp` reads standard input.
#[must_use]
pub fn decode(data: &[u8]) -> Decoded {
    let mut reader = data;
    let mut messages = Vec::new();
    let mut failed = None;
    let mut largest_alloc = 0;
    while messages.len() < MAX_MESSAGES {
        let (read, largest) = largest_allocation(|| read_message(&mut reader));
        largest_alloc = largest_alloc.max(largest);
        match read {
            Ok(Some(message)) => messages.push(message),
            Ok(None) => break,
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    Decoded {
        messages,
        largest_alloc,
        failed,
    }
}

/// Assert that no read allocated more than the frame cap plus [`ALLOCATION_SLACK`].
///
/// `slopvac_lsp::frame::read_message` refuses a `Content-Length` above `MAX_FRAME_BYTES`
/// before it allocates, and reads a body in steps of `BODY_CHUNK`, so the buffer grows with the
/// bytes that arrive. The frame cap is the 64 MiB document cap plus a 1 MiB envelope
/// (`docs/design/0003-release-validation.md` part 3), and a claim above it must fail without an allocation of its size.
///
/// # Panics
/// When `largest_alloc` is over [`MAX_FRAME_BYTES`] plus [`ALLOCATION_SLACK`].
pub fn assert_allocation_within_cap(largest_alloc: usize) {
    let limit = MAX_FRAME_BYTES + ALLOCATION_SLACK as u64;
    assert!(
        u64::try_from(largest_alloc).is_ok_and(|n| n <= limit),
        "a read allocated {largest_alloc} bytes at once; the cap is {MAX_FRAME_BYTES} \
         plus {ALLOCATION_SLACK} of slack"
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
    use slopvac_lsp::frame::BODY_CHUNK;

    #[global_allocator]
    static ALLOC: LargestAlloc = LargestAlloc;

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
    fn the_allocator_records_the_largest_allocation_of_a_short_claim() {
        let decoded = decode(b"Content-Length: 100000\r\n\r\n{}");
        assert!(decoded.messages.is_empty());
        // `read_message` grows the body buffer by `BODY_CHUNK`, so the claim is never allocated.
        assert!(decoded.largest_alloc >= BODY_CHUNK, "{decoded:?}");
        assert!(decoded.largest_alloc < 2 * BODY_CHUNK, "{decoded:?}");
        assert_eq!(decoded.failed, Some(FrameError::ShortBody));
    }

    #[test]
    fn the_allocator_catches_a_deliberate_oversized_allocation() {
        let over = usize::try_from(MAX_FRAME_BYTES).unwrap() + ALLOCATION_SLACK + 1;
        let ((), largest) = largest_allocation(|| {
            drop(std::hint::black_box(Vec::<u8>::with_capacity(over)));
        });
        assert!(largest >= over, "{largest}");
    }

    #[test]
    fn an_allocation_outside_a_measure_or_on_another_thread_is_not_counted() {
        let ((), largest) = largest_allocation(|| {
            std::thread::spawn(|| drop(std::hint::black_box(vec![0_u8; 1 << 20])))
                .join()
                .unwrap();
        });
        assert!(largest < 1 << 20, "{largest}");
        drop(std::hint::black_box(vec![0_u8; 1 << 20]));
        let ((), none) = largest_allocation(|| ());
        assert_eq!(none, 0);
    }

    #[test]
    fn a_claim_at_the_cap_is_read_to_the_end_of_the_input_and_refused_as_short() {
        let cap = usize::try_from(MAX_FRAME_BYTES).unwrap();
        let decoded = decode(format!("Content-Length: {cap}\r\n\r\n{{}}").as_bytes());
        assert!(decoded.largest_alloc < 2 * BODY_CHUNK, "{decoded:?}");
        assert_eq!(decoded.failed, Some(FrameError::ShortBody));
        assert_allocation_within_cap(decoded.largest_alloc);
    }

    #[test]
    #[should_panic(expected = "bytes at once")]
    fn an_allocation_one_byte_over_the_limit_fails_the_assertion() {
        assert_allocation_within_cap(
            usize::try_from(MAX_FRAME_BYTES).unwrap() + ALLOCATION_SLACK + 1,
        );
    }

    /// A claim one byte over the frame cap is the first that `read_message` refuses as too
    /// large; the claim at the cap is read (above). This pins the protocol bound on its own,
    /// apart from the allocator's allowance.
    #[test]
    fn a_claim_one_byte_over_the_frame_cap_is_refused_as_too_large() {
        let over = MAX_FRAME_BYTES + 1;
        let decoded = decode(format!("Content-Length: {over}\r\n\r\n{{}}").as_bytes());
        assert_eq!(decoded.failed, Some(FrameError::TooLarge));
    }

    /// A claim over the cap is refused by `read_message` (#1222) before any allocation of its
    /// size.
    #[test]
    fn a_claim_over_the_cap_does_not_allocate_its_size() {
        let over = usize::try_from(MAX_FRAME_BYTES).unwrap() + ALLOCATION_SLACK + 1;
        let decoded = decode(format!("Content-Length: {over}\r\n\r\n{{}}").as_bytes());
        assert_eq!(decoded.failed, Some(FrameError::TooLarge));
        assert_allocation_within_cap(decoded.largest_alloc);
    }

    #[test]
    fn a_header_that_does_not_parse_ends_the_input_without_a_message() {
        let decoded = decode(b"Content-Length: x\r\n\r\n");
        assert!(decoded.messages.is_empty());
        assert_eq!(decoded.failed, Some(FrameError::BadContentLength));
        assert!(decoded.largest_alloc < 1 << 16);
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
        assert_eq!(decoded.failed, None);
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
            assert_allocation_within_cap(decoded.largest_alloc);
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
