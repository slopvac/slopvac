//! The view of a container that the `zip` crate reads.
//!
//! When the `zip` crate rejects the end record it finds first, it searches for an earlier
//! one and reserves memory for the directory that record declares, which the preflight
//! never bounded. The preflight makes every check that the crate makes of a record, so the
//! crate accepts the preflighted one. This view keeps that true if the crate's checks
//! change: it shows the crate the input with every end-record signature before the
//! preflighted record turned to zero bytes, so the crate can find no record but that one.
//!
//! The crate reads only metadata through the view: names, headers and the directory. The
//! package inflates entry data from the input itself, so a payload that holds signature
//! bytes reads as it is.

use std::io::{self, Read, Seek, SeekFrom};

/// The signature of the end-of-central-directory record, as it sits in the input.
const SIGNATURE: [u8; 4] = 0x0605_4b50u32.to_le_bytes();

/// The input as the `zip` crate sees it.
pub(crate) struct View<'a> {
    bytes: &'a [u8],
    /// The offset of the preflighted end record. Signatures that start before it are
    /// hidden.
    record: usize,
    /// The read position.
    pos: u64,
}

impl<'a> View<'a> {
    /// A view of `bytes` that shows only the end record at `record`.
    pub(crate) const fn new(bytes: &'a [u8], record: usize) -> Self {
        Self {
            bytes,
            record,
            pos: 0,
        }
    }
}

impl Read for View<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = usize::try_from(self.pos)
            .unwrap_or(usize::MAX)
            .min(self.bytes.len());
        let source = self.bytes.get(start..).unwrap_or_default();
        let n = source.len().min(buf.len());
        let (Some(out), Some(source)) = (buf.get_mut(..n), source.get(..n)) else {
            return Ok(0);
        };
        out.copy_from_slice(source);
        // Hide each signature that starts before the record and reaches into this read.
        let end = start + n;
        for at in start.saturating_sub(SIGNATURE.len() - 1)..end.min(self.record) {
            if self.bytes.get(at..at + SIGNATURE.len()) == Some(&SIGNATURE[..]) {
                let hidden = at.max(start) - start..(at + SIGNATURE.len()).min(end) - start;
                if let Some(bytes) = out.get_mut(hidden) {
                    bytes.fill(0);
                }
            }
        }
        self.pos += u64::try_from(n).unwrap_or(u64::MAX);
        Ok(n)
    }
}

impl Seek for View<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = u64::try_from(self.bytes.len()).unwrap_or(u64::MAX);
        let pos = match to {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(delta) => len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        };
        let pos = pos.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        self.pos = pos;
        Ok(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the whole view from `at` in reads of `step` bytes.
    fn read_all(view: &mut View<'_>, at: u64, step: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; step];
        view.seek(SeekFrom::Start(at)).ok();
        while let Ok(n) = view.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(buf.get(..n).unwrap_or_default());
        }
        out
    }

    #[test]
    fn signatures_before_the_record_read_as_zeros_in_any_read_size() {
        let bytes = b"xxPK\x05\x06yyPK\x05\x06zz".as_slice();
        let record = 8;
        for step in 1..=bytes.len() {
            let mut view = View::new(bytes, record);
            assert_eq!(
                read_all(&mut view, 0, step),
                b"xx\0\0\0\0yyPK\x05\x06zz",
                "reads of {step} bytes"
            );
        }
        let mut view = View::new(bytes, record);
        assert_eq!(read_all(&mut view, 3, 2), b"\0\0\0yyPK\x05\x06zz");
    }

    #[test]
    fn other_bytes_read_as_they_are() {
        let bytes = b"PK\x03\x04 PK\x01\x02 PK\x05".as_slice();
        let mut view = View::new(bytes, bytes.len());
        assert_eq!(read_all(&mut view, 0, 4), bytes);
        assert_eq!(view.seek(SeekFrom::End(-2)).ok(), Some(11));
        assert!(view.seek(SeekFrom::Current(-20)).is_err());
    }
}
