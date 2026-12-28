//! The values granted to code plugins in this process, and their redaction from host output
//! (config.md, section 1.3.1; threat-model.md, P12 and TM-8a).
//!
//! Every launch registers the values it passes to the child ([`register`]) before the child
//! starts, from the one function that builds a plugin command. The CLI writes every byte of
//! its standard output, its standard error, its log and every report file through
//! [`redact`] or a [`RedactingWriter`], so each exact occurrence of a registered value becomes
//! `[redacted:<NAME>]`. The guarantee is exact substrings only: an encoded or transformed form
//! of a value (base64, JSON or terminal escapes, a value split across fields) is not found,
//! and a plugin's own channels (its files, its network) are outside the host's output.
//!
//! Only values of [`MIN_LEN`] bytes or more are registered. A shorter value is no credential
//! (`CI=true`, `LANG=C`), and replacing it would corrupt ordinary output, so a short secret
//! must not be granted. A registered value is redacted wherever host output holds it,
//! including where the findings quote it as ordinary text.
//!
//! The registry is process-wide because one process is one run. A long-lived process keeps
//! every value that any launch of it passed.

use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::{PoisonError, RwLock};

use crate::EnvValue;

/// One granted variable: its name and the exact bytes of its value.
struct Granted {
    name: String,
    value: Vec<u8>,
}

/// The values every launch of this process passed, longest first.
static GRANTED: RwLock<Vec<Granted>> = RwLock::new(Vec::new());

/// The shortest value that is redacted, in bytes.
pub const MIN_LEN: usize = 8;

/// Record the variables `env` that a launch passes to its child. A value shorter than
/// [`MIN_LEN`] is skipped: it is no credential, and it occurs in ordinary output.
pub fn register(env: &[(String, EnvValue)]) {
    if env.iter().all(|(_, v)| v.expose().len() < MIN_LEN) {
        return;
    }
    let mut granted = GRANTED.write().unwrap_or_else(PoisonError::into_inner);
    for (name, value) in env {
        let value = value.expose().as_bytes();
        if value.len() < MIN_LEN || granted.iter().any(|g| g.value == value) {
            continue;
        }
        granted.push(Granted {
            name: name.clone(),
            value: value.to_vec(),
        });
    }
    // Longest first, so a value that holds a shorter one is replaced whole.
    granted.sort_by_key(|g| std::cmp::Reverse(g.value.len()));
}

/// The name of the first registered value that `text` holds, if any.
#[must_use]
pub fn name_in(text: &str) -> Option<String> {
    name_in_bytes(text.as_bytes())
}

/// The name of the first registered value that `bytes` hold, if any. The bytes need not be
/// text, so a caller can check what it read before it parses it.
#[must_use]
pub fn name_in_bytes(bytes: &[u8]) -> Option<String> {
    let granted = GRANTED.read().unwrap_or_else(PoisonError::into_inner);
    granted
        .iter()
        .find(|g| find(bytes, &g.value).is_some())
        .map(|g| g.name.clone())
}

/// `bytes` with each occurrence of a registered value replaced by `[redacted:<NAME>]`.
#[must_use]
pub fn redact(bytes: &[u8]) -> Cow<'_, [u8]> {
    let granted = GRANTED.read().unwrap_or_else(PoisonError::into_inner);
    redact_with(&granted, bytes)
}

/// The mask that replaces a value that a marker, or a marker with the text beside it, still
/// holds. It is shorter than [`MIN_LEN`], so it holds no value, and each pass that writes it
/// shortens the text, so the passes end.
const MASK: &[u8] = b"[*]";

/// [`redact`] over the values `granted`. Each value becomes its marker; then, while the result
/// still holds a value, because a marker or a marker beside the text around it forms one, that
/// value becomes [`MASK`].
fn redact_with<'a>(granted: &[Granted], bytes: &'a [u8]) -> Cow<'a, [u8]> {
    let mut out = Cow::Borrowed(bytes);
    for g in granted {
        if find(&out, &g.value).is_some() {
            let marker = format!("[redacted:{}]", g.name);
            out = Cow::Owned(replace_all(&out, &g.value, marker.as_bytes()));
        }
    }
    loop {
        let Some(g) = granted
            .iter()
            .find(|g| g.value.len() > MASK.len() && find(&out, &g.value).is_some())
        else {
            return out;
        };
        out = Cow::Owned(replace_all(&out, &g.value, MASK));
    }
}

/// `bytes` with each occurrence of `needle` replaced by `with`.
fn replace_all(bytes: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut next = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = find(rest, needle) {
        next.extend_from_slice(&rest[..at]);
        next.extend_from_slice(with);
        rest = &rest[at + needle.len()..];
    }
    next.extend_from_slice(rest);
    next
}

/// The offset of the first `needle` in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The length of the longest end of `bytes` that is a proper start of a value of `granted`,
/// so a value split across two writes is still found whole.
fn partial_tail<'a>(granted: impl IntoIterator<Item = &'a Granted>, bytes: &[u8]) -> usize {
    granted
        .into_iter()
        .filter_map(|g| {
            (1..g.value.len().min(bytes.len() + 1))
                .rev()
                .find(|&n| bytes.ends_with(&g.value[..n]))
        })
        .max()
        .unwrap_or(0)
}

/// The length of the end of `bytes` to hold back. It is the longest end that can start a
/// value. A held end can still become a marker or [`MASK`], which starts with `[`, so while
/// what precedes it ends with a proper start of a value that holds `[` after its first byte,
/// that start is held too: no value can then begin in bytes already passed on.
fn held_tail(granted: &[Granted], bytes: &[u8]) -> usize {
    let mut keep = partial_tail(granted, bytes);
    if keep == 0 {
        return 0;
    }
    let joins = || {
        granted
            .iter()
            .filter(|g| g.value.iter().skip(1).any(|&b| b == b'['))
    };
    loop {
        let more = partial_tail(joins(), &bytes[..bytes.len() - keep]);
        if more == 0 {
            return keep;
        }
        keep += more;
    }
}

/// A writer that redacts every registered value from the bytes it passes on.
///
/// It is a streaming matcher: it holds back an end of the output that could start a value,
/// until a later write shows whether it does, and, before a held end, a start of a value
/// that the marker replacing that end could complete (`held_tail`). `flush` passes on only what cannot start a
/// value and keeps the rest, so a value split across writes with flushes between is still
/// found whole. [`RedactingWriter::finish`], or drop, passes on what it holds at the end of
/// the stream.
///
/// A failed write or flush of `inner` poisons the writer, and so does a panic in `inner`:
/// the poison is set before each call into `inner` and cleared only when the call succeeds.
/// `inner` may have taken a prefix of the failed bytes, and a retry could join that prefix
/// and the replay into a value, so the writer never passes on the bytes it holds again.
/// From then on every write, flush and `finish` fails with the kind of the first error
/// (`Other` after a panic), and drop writes nothing. The output then ends early. An
/// `Interrupted` write or flush is retried, so it never poisons the writer.
pub struct RedactingWriter<W: Write> {
    inner: W,
    held: Vec<u8>,
    poisoned: Option<io::ErrorKind>,
    /// Whether bytes went to `inner` since its last flush.
    unflushed: bool,
}

impl<W: Write> RedactingWriter<W> {
    /// Redact what is written to `inner`.
    pub const fn new(inner: W) -> Self {
        Self {
            inner,
            held: Vec::new(),
            poisoned: None,
            unflushed: false,
        }
    }

    /// Run `op` on `inner` unless the writer is poisoned. The poison is armed before `op`
    /// and cleared only when it succeeds, so a panic in `inner` leaves the writer poisoned
    /// and unwinding, or drop, cannot replay the bytes.
    fn guard(&mut self, op: impl FnOnce(&mut Self) -> io::Result<()>) -> io::Result<()> {
        if let Some(kind) = self.poisoned {
            return Err(kind.into());
        }
        self.poisoned = Some(io::ErrorKind::Other);
        let done = op(self);
        match &done {
            Ok(()) => self.poisoned = None,
            Err(err) => {
                self.poisoned = Some(err.kind());
                self.held = Vec::new();
            }
        }
        done
    }

    /// Flush `inner`, retrying `Interrupted` as `write_all` does for a write.
    fn flush_inner(&mut self) -> io::Result<()> {
        loop {
            match self.inner.flush() {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                done => {
                    if done.is_ok() {
                        self.unflushed = false;
                    }
                    return done;
                }
            }
        }
    }

    /// Pass on the redacted output, keeping back a possible start of a value unless `all`.
    fn pass_on(&mut self, all: bool) -> io::Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        let granted = GRANTED.read().unwrap_or_else(PoisonError::into_inner);
        let redacted = redact_with(&granted, &self.held).into_owned();
        let keep = if all {
            0
        } else {
            held_tail(&granted, &redacted)
        };
        drop(granted);
        let (ready, rest) = redacted.split_at(redacted.len() - keep);
        if !ready.is_empty() {
            self.unflushed = true;
            self.inner.write_all(ready)?;
        }
        self.held = rest.to_vec();
        Ok(())
    }

    /// End the stream: pass on what is held, redacted, and flush `inner` when bytes went to
    /// it since its last flush. A writer with nothing new leaves `inner` alone, so ending it
    /// never waits on a stream that another thread holds, such as standard output while the
    /// `lsp` stdout writer is blocked on a client that stopped reading.
    ///
    /// # Errors
    ///
    /// The error of `inner`.
    pub fn finish(&mut self) -> io::Result<()> {
        self.guard(|w| {
            w.pass_on(true)?;
            if w.unflushed {
                w.flush_inner()?;
            }
            Ok(())
        })
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.guard(|w| {
            w.held.extend_from_slice(buf);
            w.pass_on(false)
        })?;
        Ok(buf.len())
    }

    /// Flush what cannot start a value. A possible start of one stays held: a flush is not the
    /// end of the stream.
    fn flush(&mut self) -> io::Result<()> {
        self.guard(|w| {
            w.pass_on(false)?;
            w.flush_inner()
        })
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        // Nothing reports a failed last write; the stream is gone. A poisoned writer writes
        // nothing here.
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use super::*;

    fn granted(pairs: &[(&str, &str)]) -> Vec<Granted> {
        pairs
            .iter()
            .map(|(n, v)| Granted {
                name: (*n).to_owned(),
                value: v.as_bytes().to_vec(),
            })
            .collect()
    }

    /// Every occurrence is replaced, and text without a value is borrowed unchanged.
    #[test]
    fn each_occurrence_is_replaced_by_the_name() {
        let g = granted(&[("TOKEN", "s3cret")]);
        assert_eq!(
            redact_with(&g, b"a s3cret, s3cret b").as_ref(),
            b"a [redacted:TOKEN], [redacted:TOKEN] b"
        );
        assert!(matches!(redact_with(&g, b"plain"), Cow::Borrowed(_)));
    }

    /// A value written in two pieces is held back and found whole.
    #[test]
    fn a_value_split_across_writes_is_found() {
        register(&[("SPLIT".to_owned(), EnvValue::from("abcdef0123".to_owned()))]);
        let mut out = Vec::new();
        {
            let mut w = RedactingWriter::new(&mut out);
            w.write_all(b"x abcde").unwrap();
            w.write_all(b"f0123 y\n").unwrap();
        }
        assert_eq!(out, b"x [redacted:SPLIT] y\n");
        assert_eq!(name_in("--abcdef0123--").as_deref(), Some("SPLIT"));
        assert_eq!(name_in("abcdef012"), None);
    }

    /// An end that starts a value but never completes it is held, then written whole at drop.
    #[test]
    fn an_unmatched_held_prefix_is_written_at_the_end() {
        register(&[("TAIL".to_owned(), EnvValue::from("tailvalue42".to_owned()))]);
        let mut out = Vec::new();
        {
            let mut w = RedactingWriter::new(&mut out);
            w.write_all(b"ends with tailval").unwrap();
        }
        assert_eq!(out, b"ends with tailval");
    }

    /// A flush is not the end of the stream: a value written in pieces with a flush after
    /// each is found whole, at every split point and one byte per write, and `finish` then
    /// writes a held end that is not a value.
    #[test]
    fn a_value_split_across_flushed_writes_is_found() {
        register(&[(
            "FLUSHV".to_owned(),
            EnvValue::from("patch-end\n".to_owned()),
        )]);
        let value: &[u8] = b"patch-end\n";
        let run = |pieces: &[&[u8]]| {
            let mut out = Vec::new();
            {
                let mut w = RedactingWriter::new(&mut out);
                for piece in pieces {
                    w.write_all(piece).unwrap();
                    w.flush().unwrap();
                }
            }
            out
        };
        for cut in 1..value.len() {
            let (a, b) = value.split_at(cut);
            let out = run(&[b"--- a\n", a, b, b"tail"]);
            assert_eq!(out, b"--- a\n[redacted:FLUSHV]tail", "split at {cut}");
        }
        let bytes: Vec<&[u8]> = value.chunks(1).collect();
        assert_eq!(run(&bytes), b"[redacted:FLUSHV]");
        let mut out = Vec::new();
        let mut w = RedactingWriter::new(&mut out);
        w.write_all(b"patch-e").unwrap();
        w.flush().unwrap();
        w.finish().unwrap();
        drop(w);
        assert_eq!(out, b"patch-e");
    }

    /// A marker that replaces a held end can complete, with bytes before it, a second value
    /// that holds `[` after its first byte. Those bytes are held until the end is settled, so
    /// the output never holds either value, at every write split and with a flush after each
    /// write. A value with a lone `[` or the word `redacted` is still granted and replaced.
    #[test]
    fn a_marker_never_completes_a_value_with_bytes_already_written() {
        register(&[
            ("ENDV".to_owned(), EnvValue::from("close-end\n".to_owned())),
            (
                "LEADV".to_owned(),
                EnvValue::from("lead[redacted:ENDV]".to_owned()),
            ),
            ("BRACKV".to_owned(), EnvValue::from("abcdefg[".to_owned())),
            (
                "WORDV".to_owned(),
                EnvValue::from("redacted-word".to_owned()),
            ),
        ]);
        let leaked = |out: &[u8]| {
            [
                &b"close-end\n"[..],
                b"lead[redacted:ENDV]",
                b"abcdefg[",
                b"redacted-word",
            ]
            .into_iter()
            .filter(|v| find(out, v).is_some())
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .collect::<Vec<_>>()
        };
        for (text, want) in [
            (&b"leadclose-end\n"[..], &b"[*]"[..]),
            (b"abcdefgclose-end\n", b"[redacted:BRACKV]redacted:ENDV]"),
        ] {
            for cut in 1..text.len() {
                let (a, b) = text.split_at(cut);
                let mut out = Vec::new();
                {
                    let mut w = RedactingWriter::new(&mut out);
                    w.write_all(a).unwrap();
                    w.flush().unwrap();
                    w.write_all(b).unwrap();
                    w.flush().unwrap();
                    w.finish().unwrap();
                }
                assert_eq!(
                    leaked(&out),
                    Vec::<String>::new(),
                    "split at {cut}: {:?}",
                    String::from_utf8_lossy(&out)
                );
                assert_eq!(
                    String::from_utf8_lossy(&out),
                    String::from_utf8_lossy(want),
                    "split at {cut}"
                );
            }
        }
        assert_eq!(
            redact(b"x abcdefg[ redacted-word [ y").as_ref(),
            b"x [redacted:BRACKV] [redacted:WORDV] [ y"
        );
    }

    /// A value of exactly [`MIN_LEN`] bytes is registered; 7 bytes and an empty value are not.
    #[test]
    fn the_floor_is_eight_bytes() {
        register(&[
            ("EMPTYV".to_owned(), EnvValue::from(String::new())),
            ("SEVENV".to_owned(), EnvValue::from("7bytes!".to_owned())),
            ("EIGHTV".to_owned(), EnvValue::from("8bytes!!".to_owned())),
        ]);
        assert_eq!(
            redact(b"a 7bytes! 8bytes!! b").as_ref(),
            b"a 7bytes! [redacted:EIGHTV] b"
        );
        assert_eq!(redact(b"").as_ref(), b"");
    }

    /// The match is case-sensitive: another case of a value is not the value.
    #[test]
    fn the_match_is_case_sensitive() {
        register(&[("CASEV".to_owned(), EnvValue::from("MixedCase42".to_owned()))]);
        assert_eq!(
            redact(b"mixedcase42 MixedCase42").as_ref(),
            b"mixedcase42 [redacted:CASEV]"
        );
    }

    /// Two launches of one process add up: the values of both are redacted.
    #[test]
    fn the_values_of_every_launch_are_kept() {
        register(&[(
            "FIRSTV".to_owned(),
            EnvValue::from("first-launch-1".to_owned()),
        )]);
        register(&[(
            "SECONDV".to_owned(),
            EnvValue::from("second-launch-2".to_owned()),
        )]);
        assert_eq!(
            redact(b"first-launch-1 second-launch-2").as_ref(),
            b"[redacted:FIRSTV] [redacted:SECONDV]"
        );
    }

    /// Of two values that overlap in the text, neither is left whole, and a value that holds
    /// another is replaced as a whole.
    #[test]
    fn overlapping_values_leave_neither_whole() {
        let g = granted(&[("LEFTV", "abcdefgh12"), ("RIGHTV", "gh12zzzzzz")]);
        let out = redact_with(&g, b"<abcdefgh12zzzzzz>").into_owned();
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains("abcdefgh12") && !text.contains("gh12zzzzzz"),
            "{text}"
        );
        let g = granted(&[("OUTERV", "outer-inner-value"), ("INNERV", "inner-value")]);
        assert_eq!(
            redact_with(&g, b"outer-inner-value").as_ref(),
            b"[redacted:OUTERV]"
        );
    }

    /// A marker that holds a value, alone or with the text beside it, is masked, so the output
    /// never holds the value.
    #[test]
    fn a_marker_that_holds_a_value_is_masked() {
        let g = granted(&[("MARKV", "[redacted:MARKV]")]);
        assert_eq!(
            redact_with(&g, b"x [redacted:MARKV] y").as_ref(),
            b"x [*] y"
        );
        let g = granted(&[("NAMEV", "acted:NAMEV")]);
        assert_eq!(redact_with(&g, b"acted:NAMEV").as_ref(), b"[red[*]]");
        let g = granted(&[("JOINV", "B]tail-xx"), ("B", "bbbbbbbb")]);
        let out = redact_with(&g, b"bbbbbbbbtail-xx").into_owned();
        assert!(find(&out, b"B]tail-xx").is_none(), "{out:?}");
    }

    /// A value under 8 bytes is not registered, so it is never replaced.
    #[test]
    fn a_short_value_is_not_registered() {
        register(&[("SHORTV".to_owned(), EnvValue::from("q7z!x".to_owned()))]);
        assert_eq!(name_in("a q7z!x b"), None);
        assert_eq!(redact(b"a q7z!x b").as_ref(), b"a q7z!x b");
    }

    /// A sink that takes `first` bytes of its first write, fails write number `block_at` once
    /// with `WouldBlock`, and takes every other write whole. Its flush fails while `fail_flush`.
    struct Flaky {
        got: Vec<u8>,
        first: usize,
        block_at: usize,
        writes: usize,
        fail_flush: bool,
    }

    impl Write for Flaky {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            match self.writes {
                1 => {
                    let n = self.first.min(buf.len());
                    self.got.extend_from_slice(&buf[..n]);
                    Ok(n)
                }
                n if n == self.block_at => Err(io::ErrorKind::WouldBlock.into()),
                _ => {
                    self.got.extend_from_slice(buf);
                    Ok(buf.len())
                }
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush {
                Err(io::ErrorKind::BrokenPipe.into())
            } else {
                Ok(())
            }
        }
    }

    /// A write that fails after `inner` took a prefix poisons the writer: the held bytes,
    /// whose delivery is unknown, are never written again, so the prefix and a replay cannot
    /// join into a value. Every later write, flush and `finish` fails with the first error's
    /// kind, and drop writes nothing.
    #[test]
    fn a_failed_write_is_never_replayed() {
        register(&[("REPLAYV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let mut sink = Flaky {
            got: Vec::new(),
            first: 3,
            block_at: 2,
            writes: 0,
            fail_flush: false,
        };
        {
            let mut w = RedactingWriter::new(&mut sink);
            let err = w.write_all(b"abcde").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        }
        assert_eq!(String::from_utf8_lossy(&sink.got), "abc");
        sink.got.clear();
        sink.writes = 0;
        {
            let mut w = RedactingWriter::new(&mut sink);
            w.write_all(b"abcde").unwrap_err();
            for _ in 0..2 {
                let kinds = [w.write(b"more").map(drop), w.flush(), w.finish()]
                    .map(|r| r.map_err(|e| e.kind()));
                assert_eq!(kinds, [Err(io::ErrorKind::WouldBlock); 3]);
            }
        }
        assert_eq!(String::from_utf8_lossy(&sink.got), "abc");
        let mut sink = Flaky {
            got: Vec::new(),
            first: usize::MAX,
            block_at: 0,
            writes: 0,
            fail_flush: true,
        };
        {
            let mut w = RedactingWriter::new(&mut sink);
            w.write_all(b"ends abcabc").unwrap();
            assert_eq!(w.flush().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(
                w.write(b"de").map_err(|e| e.kind()).err(),
                Some(io::ErrorKind::BrokenPipe)
            );
        }
        assert_eq!(String::from_utf8_lossy(&sink.got), "ends ");
    }

    /// A stream whose writes and flushes all succeed is written whole, redacted, at `finish`.
    #[test]
    fn a_successful_stream_is_written_whole() {
        register(&[(
            "WHOLEV".to_owned(),
            EnvValue::from("wholevalue1".to_owned()),
        )]);
        let mut out = Vec::new();
        {
            let mut w = RedactingWriter::new(&mut out);
            w.write_all(b"a whole").unwrap();
            w.flush().unwrap();
            w.write_all(b"value1 b whole").unwrap();
            w.finish().unwrap();
            w.write_all(b" after").unwrap();
        }
        assert_eq!(out, b"a [redacted:WHOLEV] b whole after");
    }

    /// A sink that takes `first` bytes of its first write and every later write whole,
    /// panics on write number `panic_write` and on flush number `panic_flush`, and fails
    /// flush number `interrupt_flush` with `Interrupted`. It counts every call.
    #[derive(Default)]
    struct Panicky {
        got: Vec<u8>,
        first: usize,
        panic_write: usize,
        panic_flush: usize,
        interrupt_flush: usize,
        writes: usize,
        flushes: usize,
    }

    impl Write for Panicky {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            assert_ne!(self.writes, self.panic_write, "sink write panics");
            let n = if self.writes == 1 {
                self.first.min(buf.len())
            } else {
                buf.len()
            };
            self.got.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushes += 1;
            assert_ne!(self.flushes, self.panic_flush, "sink flush panics");
            if self.flushes == self.interrupt_flush {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        }
    }

    /// The writer state after `run` drives a redactor over `sink` for its whole lifetime:
    /// whether a panic unwound out of it, the bytes the sink took, and its write and flush
    /// counts.
    fn unwind(
        mut sink: Panicky,
        run: impl FnOnce(&mut RedactingWriter<&mut Panicky>),
    ) -> (bool, String, usize, usize) {
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut w = RedactingWriter::new(&mut sink);
            run(&mut w);
        }))
        .is_err();
        (
            panicked,
            String::from_utf8_lossy(&sink.got).into_owned(),
            sink.writes,
            sink.flushes,
        )
    }

    /// A sink that takes a prefix of a write and then panics is never called again, so drop
    /// cannot replay the held bytes and join the prefix and the replay into a value.
    #[test]
    fn a_panicking_write_is_never_replayed() {
        register(&[("PANICV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let sink = Panicky {
            first: 3,
            panic_write: 2,
            ..Panicky::default()
        };
        let got = unwind(sink, |w| {
            let _ = w.write_all(b"abcde");
        });
        assert_eq!(got, (true, "abc".to_owned(), 2, 0));
    }

    /// A sink whose flush panics is never called again: drop writes nothing more.
    #[test]
    fn a_panicking_flush_ends_the_output() {
        register(&[("PANICV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let sink = Panicky {
            first: usize::MAX,
            panic_flush: 1,
            ..Panicky::default()
        };
        let got = unwind(sink, |w| {
            w.write_all(b"xab").unwrap();
            let _ = w.flush();
        });
        assert_eq!(got, (true, "x".to_owned(), 1, 1));
    }

    /// A sink that panics inside `finish` is never called again, so drop cannot replay what
    /// `finish` was writing.
    #[test]
    fn a_panicking_finish_is_never_replayed() {
        register(&[("PANICV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let sink = Panicky {
            first: 1,
            panic_write: 2,
            ..Panicky::default()
        };
        let got = unwind(sink, |w| {
            w.write_all(b"ab").unwrap();
            let _ = w.finish();
        });
        assert_eq!(got, (true, "a".to_owned(), 2, 0));
    }

    /// An `Interrupted` flush is retried, as `write_all` retries an `Interrupted` write, so
    /// it neither fails nor poisons the writer.
    #[test]
    fn an_interrupted_flush_is_retried() {
        register(&[("PANICV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let sink = Panicky {
            first: usize::MAX,
            interrupt_flush: 1,
            ..Panicky::default()
        };
        let got = unwind(sink, |w| {
            w.write_all(b"one ").unwrap();
            w.flush().unwrap();
            w.write_all(b"two").unwrap();
            w.finish().unwrap();
        });
        assert_eq!(got, (false, "one two".to_owned(), 2, 3));
    }

    /// A writer that passed nothing on since its last flush leaves `inner` alone at the end,
    /// so its drop never waits on a stream that another thread holds, as the stdout writer of
    /// `slopvac lsp` does while the client stopped reading.
    #[test]
    fn an_end_with_nothing_new_does_not_flush() {
        register(&[("PANICV".to_owned(), EnvValue::from("abcabcde".to_owned()))]);
        let untouched = Panicky {
            first: usize::MAX,
            panic_flush: 1,
            ..Panicky::default()
        };
        assert_eq!(unwind(untouched, |_| {}), (false, String::new(), 0, 0));
        let flushed = Panicky {
            first: usize::MAX,
            panic_flush: 2,
            ..Panicky::default()
        };
        let got = unwind(flushed, |w| {
            w.write_all(b"one").unwrap();
            w.flush().unwrap();
            w.finish().unwrap();
        });
        assert_eq!(got, (false, "one".to_owned(), 1, 1));
    }
}
