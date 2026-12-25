//! Input caps and per-run limits for everything migrate reads.

use std::fs::File;
use std::path::Path;

use cap_std::fs::Dir;

use slopvac_config::{MAX_CONFIG_BYTES, MAX_DOCUMENT_BYTES};
use slopvac_terms::MAX_TERMS_FILE_BYTES;

use crate::Error;
use crate::messages::{MigratePhrase, path_reason};

/// Ceilings on one migrate run, on top of the per-file caps.
///
/// Going over a ceiling stops the run with exit 2 and names the file that crossed it.
/// The file limit counts every directory entry the walk meets, not only the files it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Most directory entries one run walks.
    pub max_files: usize,
    /// Most bytes one run reads in total.
    pub max_bytes: u64,
}

impl Limits {
    /// Limits of `max_files` entries and `max_bytes` bytes per run.
    #[must_use]
    pub fn new(max_files: usize, max_bytes: u64) -> Self {
        Self {
            max_files,
            max_bytes,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(100_000, 1024 * 1024 * 1024)
    }
}

/// Which per-file cap applies to a read.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Kind {
    Config,
    Document,
    Terms,
}

impl Kind {
    fn cap(self) -> u64 {
        match self {
            Self::Config => MAX_CONFIG_BYTES,
            Self::Document => MAX_DOCUMENT_BYTES,
            Self::Terms => MAX_TERMS_FILE_BYTES,
        }
    }

    fn too_large(self, path: &Path) -> Error {
        let (path, cap) = (crate::ambient(path), self.cap());
        match self {
            Self::Config => Error::ConfigTooLarge { path, cap },
            Self::Document => Error::DocumentTooLarge { path, cap },
            Self::Terms => Error::TermsFileTooLarge { path, cap },
        }
    }
}

/// What one run has used so far: walked entries and bytes of text, against its [`Limits`].
#[derive(Debug)]
pub(crate) struct Budget {
    limits: Limits,
    entries: usize,
    bytes: u64,
}

impl Budget {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            limits,
            entries: 0,
            bytes: 0,
        }
    }

    /// Count one directory entry. Call it before storing the entry.
    pub(crate) fn charge_entry(&mut self, path: &Path) -> Result<(), Error> {
        self.entries = self.entries.saturating_add(1);
        if self.entries > self.limits.max_files {
            return Err(Error::RunLimit {
                path: crate::ambient(path),
                what: "files",
                limit: u64::try_from(self.limits.max_files).unwrap_or(u64::MAX),
            });
        }
        Ok(())
    }

    fn charge_bytes(&mut self, path: &Path, len: usize) -> Result<(), Error> {
        self.bytes = self
            .bytes
            .saturating_add(u64::try_from(len).unwrap_or(u64::MAX));
        if self.bytes > self.limits.max_bytes {
            return Err(Error::RunLimit {
                path: crate::ambient(path),
                what: "bytes",
                limit: self.limits.max_bytes,
            });
        }
        Ok(())
    }

    /// Read `path` as UTF-8 text within the cap for `kind` and the run's byte budget.
    pub(crate) fn read(&mut self, path: &Path, kind: Kind) -> Result<String, Error> {
        let file = File::open(path).map_err(|e| Error::io(path, e))?;
        let bytes = slopvac_fs::read_capped(file, kind.cap()).map_err(|e| match e {
            slopvac_fs::Error::CapExceeded { .. } => kind.too_large(path),
            source => Error::read(path, source),
        })?;
        self.charge_bytes(path, bytes.len())?;
        String::from_utf8(bytes).map_err(|_| Error::NotUtf8 {
            path: crate::ambient(path),
        })
    }

    /// Read the regular file at `path` as UTF-8 text, as [`Budget::read`] does, without ever
    /// blocking: the file is opened nonblocking and a FIFO, device or symlink is refused
    /// (`docs/contract/policies.md`, section 1).
    ///
    /// A file over the cap is charged to the run for what was read of it before the refusal
    /// returns: nothing when its size was over the cap, the cap and one byte more when it held
    /// more than its size said.
    pub(crate) fn read_regular(
        &mut self,
        path: &Path,
        shown: &str,
        kind: Kind,
    ) -> Result<String, Error> {
        let read =
            slopvac_fs::read_capped_regular(path, kind.cap(), slopvac_fs::ReadOptions::new());
        self.take_regular(path, shown, kind, read)
    }

    /// Read the regular file at `rel` below the directory `top` as [`Budget::read_regular`]
    /// does, with every component of `rel` opened through a handle on `top` without following
    /// a link. A directory on the way that was swapped for a symlink fails the read with
    /// [`slopvac_fs::InputKind::Symlink`], so the read cannot leave `top`. `path` is
    /// `top` joined with `rel`, for errors.
    pub(crate) fn read_regular_below(
        &mut self,
        top: &Path,
        rel: &Path,
        path: &Path,
        shown: &str,
        kind: Kind,
    ) -> Result<String, Error> {
        let dir = Dir::open_ambient_dir(top, cap_std::ambient_authority())
            .map_err(|e| Error::io(top, e))?;
        let read = slopvac_fs::read_capped_regular_in_with(
            &dir,
            rel,
            kind.cap(),
            slopvac_fs::ReadOptions::new(),
        );
        self.take_regular(path, shown, kind, read)
    }

    /// The text of a nonblocking regular read of `path`, charged to the run, or its refusal.
    fn take_regular(
        &mut self,
        path: &Path,
        shown: &str,
        kind: Kind,
        read: slopvac_fs::Result<Vec<u8>>,
    ) -> Result<String, Error> {
        use slopvac_fs::InputKind;
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(e) => {
                return match e.input_kind() {
                    Some(InputKind::TooLarge) => {
                        let read = e
                            .oversize_bytes_read()
                            .unwrap_or_else(|| kind.cap().saturating_add(1));
                        self.charge_bytes(path, usize::try_from(read).unwrap_or(usize::MAX))?;
                        Err(kind.too_large(path))
                    }
                    Some(InputKind::NotRegular) => Err(Error::Unsafe(path_reason(
                        shown,
                        MigratePhrase::WhyNotRegular.as_static(),
                    ))),
                    Some(InputKind::NotFound) => Err(Error::io(
                        path,
                        std::io::Error::from(std::io::ErrorKind::NotFound),
                    )),
                    _ => Err(Error::read(path, e)),
                };
            }
        };
        self.charge_bytes(path, bytes.len())?;
        String::from_utf8(bytes).map_err(|_| Error::NotUtf8 {
            path: path.display().to_string(),
        })
    }

    /// Read the regular file at `rel` below `root` as UTF-8 text, within the cap for `kind` and
    /// the run's byte budget.
    ///
    /// Every component of `rel` is opened through the handle without following links, so a
    /// parent swapped for a symlink after the caller's checks cannot redirect the read.
    /// `shown` is the path that errors carry. A file that is missing, not regular or hard-linked
    /// is a [`Refused`] for the caller to report. A symlink on the way is [`Error::Unsafe`].
    pub(crate) fn read_in(
        &mut self,
        root: &Dir,
        rel: &Path,
        shown: &Path,
        kind: Kind,
    ) -> Result<Result<String, Refused>, Error> {
        use slopvac_fs::InputKind;
        let bytes = match slopvac_fs::read_capped_regular_in(root, rel, kind.cap()) {
            Ok(bytes) => bytes,
            Err(e) => {
                return match e.input_kind() {
                    Some(InputKind::NotFound) => Ok(Err(Refused::NotFound)),
                    Some(InputKind::NotRegular) => Ok(Err(Refused::NotRegular)),
                    Some(InputKind::MultiplyLinked) => Ok(Err(Refused::MultiplyLinked)),
                    Some(InputKind::TooLarge) => Err(kind.too_large(shown)),
                    Some(InputKind::Symlink) => Err(Error::Unsafe(path_reason(
                        &rel.display().to_string(),
                        MigratePhrase::WhyComponentSymlink.as_static(),
                    ))),
                    Some(InputKind::UnsafePath) => Err(Error::Unsafe(path_reason(
                        &rel.display().to_string(),
                        MigratePhrase::WhyPathLeaves.as_static(),
                    ))),
                    _ => Err(Error::read(shown, e)),
                };
            }
        };
        self.charge_bytes(shown, bytes.len())?;
        String::from_utf8(bytes)
            .map(Ok)
            .map_err(|_| Error::NotUtf8 {
                path: crate::ambient(shown),
            })
    }

    /// Check text that is not read from disk, such as a rewritten document, against the
    /// same cap and budget as a read.
    pub(crate) fn check_text(&mut self, path: &Path, kind: Kind, text: &str) -> Result<(), Error> {
        if u64::try_from(text.len()).map_or(true, |len| len > kind.cap()) {
            return Err(kind.too_large(path));
        }
        self.charge_bytes(path, text.len())
    }

    /// The bytes charged to the run so far.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// Why a confined read found no file to take. The caller reports it at the setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    NotFound,
    NotRegular,
    MultiplyLinked,
}
