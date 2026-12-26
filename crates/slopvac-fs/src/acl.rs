//! Access control lists on an open file.
//!
//! macOS keeps its ACL out of reach of the extended attribute calls, and reading it with
//! `acl_get_fd` is an `unsafe` foreign call that this workspace forbids. So [`entries`] asks
//! `/bin/ls -lde` about the path that the descriptor names, and [`parse_ls`] turns its output
//! into [`AclEntry`] values. The parser is pure and builds on every platform, so a Linux run
//! tests it with captured `ls` text. On other platforms [`entries`] reports no entries.
//!
//! The parser fails closed: a line it cannot read, a gap in the numbering and a right it does
//! not know are errors, never a pass.
//!
//! Linux keeps a POSIX ACL in an extended attribute, so [`has_posix_acl`] reads it from the
//! descriptor. It answers whether the ACL is there; each caller decides whether that refuses
//! its write.

use std::io;

/// Whether an entry grants or refuses its rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The entry grants the rights.
    Allow,
    /// The entry refuses the rights.
    Deny,
}

/// A right or inheritance flag that `ls -e` prints (`printacl` in Apple's `file_cmds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Right {
    /// Read a file.
    Read,
    /// Write a file.
    Write,
    /// Execute a file.
    Execute,
    /// Append to a file.
    Append,
    /// Delete the object.
    Delete,
    /// List a directory.
    List,
    /// Search a directory.
    Search,
    /// Add a file to a directory.
    AddFile,
    /// Add a subdirectory to a directory.
    AddSubdirectory,
    /// Delete an entry of a directory.
    DeleteChild,
    /// Read attributes.
    ReadAttr,
    /// Write attributes.
    WriteAttr,
    /// Read extended attributes.
    ReadExtAttr,
    /// Write extended attributes.
    WriteExtAttr,
    /// Read the ACL and the ownership.
    ReadSecurity,
    /// Change the ACL.
    WriteSecurity,
    /// Change the owner.
    Chown,
    /// New files inherit the entry.
    FileInherit,
    /// New directories inherit the entry.
    DirectoryInherit,
    /// Inheritance stops after one level.
    LimitInherit,
    /// The entry only passes down and does not apply to this directory.
    OnlyInherit,
}

impl Right {
    /// Every right, with the name `ls` prints for it.
    const NAMES: [(&'static str, Right); 21] = [
        ("read", Right::Read),
        ("write", Right::Write),
        ("execute", Right::Execute),
        ("append", Right::Append),
        ("delete", Right::Delete),
        ("list", Right::List),
        ("search", Right::Search),
        ("add_file", Right::AddFile),
        ("add_subdirectory", Right::AddSubdirectory),
        ("delete_child", Right::DeleteChild),
        ("readattr", Right::ReadAttr),
        ("writeattr", Right::WriteAttr),
        ("readextattr", Right::ReadExtAttr),
        ("writeextattr", Right::WriteExtAttr),
        ("readsecurity", Right::ReadSecurity),
        ("writesecurity", Right::WriteSecurity),
        ("chown", Right::Chown),
        ("file_inherit", Right::FileInherit),
        ("directory_inherit", Right::DirectoryInherit),
        ("limit_inherit", Right::LimitInherit),
        ("only_inherit", Right::OnlyInherit),
    ];

    fn parse(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find_map(|(n, right)| (*n == name).then_some(*right))
    }

    /// Whether holding this right lets a principal change the object, its entries, its
    /// attributes or its ACL.
    fn writes(self) -> bool {
        matches!(
            self,
            Right::Write
                | Right::Append
                | Right::AddFile
                | Right::AddSubdirectory
                | Right::Delete
                | Right::DeleteChild
                | Right::WriteAttr
                | Right::WriteExtAttr
                | Right::WriteSecurity
                | Right::Chown
        )
    }
}

/// One entry of an ACL, as `ls -e` prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclEntry {
    /// The principal, for example `group:everyone`.
    pub principal: String,
    /// Whether the entry came from the parent directory.
    pub inherited: bool,
    /// Whether the entry allows or denies.
    pub kind: Kind,
    /// The rights and inheritance flags, in the order `ls` printed them.
    pub rights: Vec<Right>,
}

/// Why `ls` output did not parse. The text names no path and no output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AclParseError {
    /// The output had no file line.
    #[error("the listing is empty")]
    Empty,
    /// A line after the file line is not a numbered entry.
    #[error("an ACL line is not an entry")]
    BadLine,
    /// The entries are not numbered from 0 without a gap, so `ls` hid one.
    #[error("the ACL entries are not numbered in order")]
    Numbering,
    /// An entry names a right that this parser does not know.
    #[error("an ACL entry names an unknown right")]
    UnknownRight,
    /// The first line is not an `ls -l` entry line.
    #[error("the listing does not start with a file line")]
    BadHeader,
    /// The file line carries the ACL marker `+` but the listing has no entry.
    #[error("the listing marks an ACL and shows no entry")]
    HiddenEntries,
}

/// The ACL entries of an `ls -lde` listing of one path.
///
/// # Errors
/// [`AclParseError`] for any line it cannot read.
pub fn parse_ls(output: &str) -> Result<Vec<AclEntry>, AclParseError> {
    let mut lines = output.lines();
    let header = lines.next().ok_or(AclParseError::Empty)?;
    if !is_entry_line(header) {
        return Err(AclParseError::BadHeader);
    }
    let mut entries = Vec::new();
    for line in lines {
        let (index, text) = line
            .strip_prefix(' ')
            .and_then(|l| l.split_once(": "))
            .ok_or(AclParseError::BadLine)?;
        if index != entries.len().to_string() {
            return Err(AclParseError::Numbering);
        }
        entries.push(parse_entry(text)?);
    }
    // The tenth column of the mode field is `+` when an ACL is present and `@` for extended
    // attributes alone. An ACL that `ls` counted and did not print would hide an entry.
    if entries.is_empty() && header.as_bytes().get(10) == Some(&b'+') {
        return Err(AclParseError::HiddenEntries);
    }
    Ok(entries)
}

/// Whether `line` is an `ls -l` entry line: a type letter, nine permission characters each
/// from the set its position allows, an optional `@` or `+` marker (a space when absent),
/// whitespace, a numeric link count, then owner, group, size, date and name.
fn is_entry_line(line: &str) -> bool {
    const SETS: [&[u8]; 9] = [
        b"r-", b"w-", b"xsS-", b"r-", b"w-", b"xsS-", b"r-", b"w-", b"xtT-",
    ];
    let b = line.as_bytes();
    if b.len() <= 11
        || !b"-dlcbpsw".contains(&b[0])
        || !SETS.iter().zip(&b[1..10]).all(|(set, c)| set.contains(c))
        || !b" +@".contains(&b[10])
    {
        return false;
    }
    // Bytes 0..11 are ASCII here, so 11 is a character boundary. The marker column is a space
    // when no marker prints, so whitespace follows it either way.
    let rest = &line[11..];
    let fields_follow = if b[10] == b' ' {
        true
    } else {
        rest.starts_with(char::is_whitespace)
    };
    let mut fields = rest.split_whitespace();
    fields_follow
        && fields
            .next()
            .is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit()))
        && fields.count() >= 6
}

/// One entry, the text after `N: `: `<principal>[ inherited] <kind> <rights>`. A principal can
/// hold spaces or a kind word, so the rights split off at the last space and the kind off the
/// end of the rest.
fn parse_entry(text: &str) -> Result<AclEntry, AclParseError> {
    let (head, rights) = text.rsplit_once(' ').ok_or(AclParseError::BadLine)?;
    let (rest, kind) = if let Some(rest) = head.strip_suffix(" allow") {
        (rest, Kind::Allow)
    } else if let Some(rest) = head.strip_suffix(" deny") {
        (rest, Kind::Deny)
    } else {
        return Err(AclParseError::BadLine);
    };
    let (principal, inherited) = rest
        .strip_suffix(" inherited")
        .map_or((rest, false), |p| (p, true));
    if principal.is_empty() || principal.trim() != principal {
        return Err(AclParseError::BadLine);
    }
    let rights = if rights.is_empty() {
        Vec::new()
    } else {
        rights
            .split(',')
            .map(|name| Right::parse(name).ok_or(AclParseError::UnknownRight))
            .collect::<Result<_, _>>()?
    };
    Ok(AclEntry {
        principal: principal.to_owned(),
        inherited,
        kind,
        rights,
    })
}

/// Whether the entry allows a right that changes the object, its entries, its attributes or
/// its ACL. A `deny` entry grants nothing.
#[must_use]
pub fn grants_write(entry: &AclEntry) -> bool {
    entry.kind == Kind::Allow && entry.rights.iter().any(|r| r.writes())
}

/// How long `ls` may run. One `ls -lde` of one file ends in milliseconds; a stalled network
/// filesystem or directory-service lookup would not, and a caller can hold the trust-store
/// lock while it waits, so a few seconds is the most any caller should lose.
#[cfg(target_os = "macos")]
const LS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// The most bytes of stdout, and of stderr, that `ls` may write. The listing of one file is a
/// line plus a short line per entry, so 16 KiB is far above any real ACL.
#[cfg(target_os = "macos")]
const LS_OUTPUT_CAP: usize = 16 * 1024;

/// How often the wait loop looks at the child and the clock.
#[cfg(all(unix, any(target_os = "macos", test)))]
const POLL: std::time::Duration = std::time::Duration::from_millis(5);

/// Why [`bounded`] refused a run. Internal: [`run_bounded`] folds each into [`Unreadable`], so
/// the user-facing text stays one phrase, and a test can tell the causes apart.
#[cfg(all(unix, any(target_os = "macos", test)))]
#[derive(Debug)]
enum Refusal {
    /// The child outlived the deadline.
    Deadline,
    /// Stdout held more than the cap.
    StdoutCap,
    /// Stderr held more than the cap.
    StderrCap,
    /// The child exited with a failure.
    Exit,
    /// A reader thread could not start or its answer did not arrive in time.
    Setup,
    /// The spawn, a wait or a read failed.
    Io(io::Error),
}

/// Run `command` and return its stdout, refusing a child that outlives `deadline`, writes more
/// than `cap` bytes to either stream, or exits with a failure. On a limit or a setup failure
/// the child is killed and reaped through its own handle.
///
/// # Errors
/// A [`Refusal`] naming the cause.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn bounded(
    command: &mut std::process::Command,
    deadline: std::time::Duration,
    cap: usize,
) -> Result<Vec<u8>, Refusal> {
    use crossbeam_channel::{Receiver, bounded as channel};
    use std::io::Read as _;
    use std::process::{Child, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    /// Read at most `cap + 1` bytes of `pipe` on a thread of its own. Never joined: a process
    /// that keeps the pipe open must not hold the caller.
    fn reader(
        pipe: Option<impl std::io::Read + Send + 'static>,
        cap: usize,
        over: &Arc<AtomicBool>,
    ) -> io::Result<Receiver<io::Result<Vec<u8>>>> {
        let (tx, rx) = channel(1);
        let over = Arc::clone(over);
        std::thread::Builder::new().spawn(move || {
            let mut buf = Vec::new();
            let read = match pipe {
                Some(p) => p.take(cap as u64 + 1).read_to_end(&mut buf).map(|_| buf),
                None => Ok(buf),
            };
            if read.as_ref().is_ok_and(|b| b.len() > cap) {
                over.store(true, Ordering::Release);
            }
            let _ = tx.send(read); // The receiver is gone after a refusal.
        })?;
        Ok(rx)
    }

    fn stop(child: &mut Child) {
        let _ = child.kill(); // Fails only when the child already ended.
        let _ = child.wait(); // Reaps it; the error adds nothing.
    }

    let start = Instant::now();
    // The fence wait spends the same budget: a writer that holds the fence past it refuses
    // the lookup before the child starts.
    let mut child = crate::fork_fence::spawn_by(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        start + deadline,
    )
    .map_err(spawn_refusal)?;
    let out_over = Arc::new(AtomicBool::new(false));
    let err_over = Arc::new(AtomicBool::new(false));
    let readers = (
        reader(child.stdout.take(), cap, &out_over),
        reader(child.stderr.take(), cap, &err_over),
    );
    let (Ok(stdout_rx), Ok(stderr_rx)) = readers else {
        stop(&mut child);
        return Err(Refusal::Setup);
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if out_over.load(Ordering::Acquire) => {
                stop(&mut child);
                return Err(Refusal::StdoutCap);
            }
            Ok(None) if err_over.load(Ordering::Acquire) => {
                stop(&mut child);
                return Err(Refusal::StderrCap);
            }
            Ok(None) if start.elapsed() >= deadline => {
                stop(&mut child);
                return Err(Refusal::Deadline);
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => {
                stop(&mut child);
                return Err(Refusal::Io(e));
            }
        }
    };
    let wait = |rx: &Receiver<io::Result<Vec<u8>>>| {
        let left = deadline.saturating_sub(start.elapsed());
        rx.recv_timeout(left)
            .map_err(|_| Refusal::Deadline)?
            .map_err(Refusal::Io)
    };
    let stdout = wait(&stdout_rx)?;
    wait(&stderr_rx)?;
    if out_over.load(Ordering::Acquire) {
        return Err(Refusal::StdoutCap);
    }
    if err_over.load(Ordering::Acquire) {
        return Err(Refusal::StderrCap);
    }
    if !status.success() {
        return Err(Refusal::Exit);
    }
    Ok(stdout)
}

/// The refusal of a spawn that failed: the deadline when the fence was not free by then.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn spawn_refusal(e: io::Error) -> Refusal {
    if e.kind() == io::ErrorKind::TimedOut {
        Refusal::Deadline
    } else {
        Refusal::Io(e)
    }
}

/// [`bounded`] with every refusal folded into [`Unreadable`]; a spawn or read error keeps its
/// own [`io::Error`].
///
/// This leaf crate keeps its own runner: the workspace's other bounded runners live in crates
/// that depend on this one and sit on their own errors.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn run_bounded(
    command: &mut std::process::Command,
    deadline: std::time::Duration,
    cap: usize,
) -> io::Result<Vec<u8>> {
    bounded(command, deadline, cap).map_err(|r| match r {
        Refusal::Io(e) => e,
        _ => io::Error::other(Unreadable),
    })
}

/// Whether two stats name one object: the same device and inode.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn same_object(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// Refuse unless `path`, stat without following a link, is the object `held` describes. A stat
/// error refuses too.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn require_same_object(path: &std::path::Path, held: &std::fs::Metadata) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(named) if same_object(&named, held) => Ok(()),
        _ => Err(io::Error::other(Unreadable)),
    }
}

/// Why the entries of an open file could not be read.
#[derive(Debug, thiserror::Error)]
#[error("the access control list could not be read")]
pub struct Unreadable;

/// The ACL entries of the file that `fd` holds. Linux and other platforms report none: the
/// caller's mode check stands for them.
///
/// # Errors
/// An [`io::Error`] when the path of the descriptor or the `ls` run fails, or when its output
/// does not parse. A caller treats an error as a refusal, never as an empty ACL.
#[cfg(target_os = "macos")]
pub fn entries(fd: impl std::os::fd::AsFd) -> io::Result<Vec<AclEntry>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let held = std::fs::File::from(fd.as_fd().try_clone_to_owned()?).metadata()?;
    let path = rustix::fs::getpath(fd.as_fd())?;
    // `ls` prints the name unescaped, so a newline in it would split the file line and could
    // pass for an entry. Do not guess: refuse.
    if path.to_bytes().contains(&b'\n') {
        return Err(io::Error::other(Unreadable));
    }
    let path = std::path::Path::new(OsStr::from_bytes(path.to_bytes()));
    // The path names the object the descriptor holds when `ls` starts and when it ends, or the
    // listing may describe another object than the file that the caller reads.
    require_same_object(path, &held)?;
    let output = run_bounded(
        std::process::Command::new("/bin/ls")
            .env_clear()
            .env("LC_ALL", "C")
            .arg("-lde")
            .arg("--")
            .arg(path),
        LS_DEADLINE,
        LS_OUTPUT_CAP,
    )?;
    require_same_object(path, &held)?;
    parse_ls(&String::from_utf8_lossy(&output)).map_err(|_| io::Error::other(Unreadable))
}

/// The ACL entries of the file that `fd` holds. Linux and other platforms report none: the
/// caller's mode check stands for them.
///
/// # Errors
/// Never on this platform.
#[cfg(not(target_os = "macos"))]
pub fn entries(_: impl std::os::fd::AsFd) -> io::Result<Vec<AclEntry>> {
    Ok(Vec::new())
}

/// Which POSIX ACL [`has_posix_acl`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosixAcl {
    /// The access ACL of the file itself, which a replacement file would lose.
    Access,
    /// The default ACL of a directory, which new files in it inherit.
    Default,
}

/// Whether reading an ACL attribute says there is one: a value means yes, no attribute or no
/// ACL support means no, and a value too big for the buffer means yes.
///
/// # Errors
/// Any other read error, which a caller treats as a refusal, never as no ACL.
pub fn posix_acl_decision(read: Result<usize, rustix::io::Errno>) -> io::Result<bool> {
    use rustix::io::Errno;
    match read {
        Ok(len) => Ok(len > 0),
        Err(Errno::RANGE) => Ok(true),
        Err(Errno::NODATA | Errno::NOTSUP) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Whether the file that `fd` holds carries the POSIX ACL `which`, read from its extended
/// attribute (`system.posix_acl_access` or `system.posix_acl_default`).
///
/// # Errors
/// An attribute read that fails for another reason than a missing attribute or no ACL support.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn has_posix_acl(fd: impl std::os::fd::AsFd, which: PosixAcl) -> io::Result<bool> {
    let name = match which {
        PosixAcl::Access => "system.posix_acl_access",
        PosixAcl::Default => "system.posix_acl_default",
    };
    let mut buffer = [0u8; 4096];
    posix_acl_decision(rustix::fs::fgetxattr(fd, name, &mut buffer[..]))
}

/// Whether the file that `fd` holds carries the POSIX ACL `which`. Only Linux keeps a POSIX
/// ACL in an extended attribute, so other platforms report none here.
///
/// # Errors
/// Never on this platform.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        clippy::unnecessary_wraps,
        reason = "the same signature as the platforms that read an ACL and can fail"
    )
)]
pub fn has_posix_acl(_: impl std::os::fd::AsFd, _: PosixAcl) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    const FILE: &str = "-rw-------+ 1 u  staff  3 Jan  1 00:00 /tmp/k\n";

    fn listing(entries: &[&str]) -> String {
        let mut out = FILE.to_owned();
        for (i, e) in entries.iter().enumerate() {
            writeln!(out, " {i}: {e}").unwrap();
        }
        out
    }

    #[test]
    fn a_file_without_an_acl_has_no_entries() {
        assert_eq!(
            parse_ls("-rw------- 1 u  staff  3 Jan  1 00:00 /tmp/k\n"),
            Ok(Vec::new())
        );
    }

    #[test]
    fn an_allow_entry_for_another_principal_is_one_entry() {
        let got = parse_ls(&listing(&["user:other allow read"])).unwrap();
        assert_eq!(
            got,
            [AclEntry {
                principal: "user:other".into(),
                inherited: false,
                kind: Kind::Allow,
                rights: vec![Right::Read],
            }]
        );
        assert!(!grants_write(&got[0]));
    }

    #[test]
    fn the_home_directory_default_is_a_deny_that_grants_nothing() {
        let got = parse_ls(&listing(&["group:everyone deny delete"])).unwrap();
        assert_eq!(got[0].kind, Kind::Deny);
        assert!(!grants_write(&got[0]));
    }

    #[test]
    fn an_inherited_entry_with_flags_is_read_in_order() {
        let got = parse_ls(&listing(&[
            "user:a b inherited allow add_file,delete_child,file_inherit",
        ]))
        .unwrap();
        assert_eq!(got[0].principal, "user:a b");
        assert!(got[0].inherited);
        assert_eq!(
            got[0].rights,
            [Right::AddFile, Right::DeleteChild, Right::FileInherit]
        );
        assert!(grants_write(&got[0]));
    }

    #[test]
    fn a_principal_may_hold_a_kind_word() {
        let got = parse_ls(&listing(&["user:allow deny allow read"])).unwrap();
        assert_eq!(got[0].principal, "user:allow deny");
        assert_eq!(got[0].kind, Kind::Allow);
    }

    #[test]
    fn an_unknown_right_fails() {
        assert_eq!(
            parse_ls(&listing(&["user:o allow read,teleport"])),
            Err(AclParseError::UnknownRight)
        );
    }

    #[test]
    fn a_gap_in_the_numbering_fails() {
        let text = format!("{FILE} 1: user:o allow read\n");
        assert_eq!(parse_ls(&text), Err(AclParseError::Numbering));
    }

    #[test]
    fn a_marked_listing_with_no_entry_fails() {
        assert_eq!(parse_ls(FILE), Err(AclParseError::HiddenEntries));
    }

    #[test]
    fn a_header_that_is_not_an_ls_entry_line_fails() {
        for header in [
            "junk",
            "total 0",
            "ls: /tmp/k: No such file or directory",
            "-rw-------",
            "-rw------- 1 u",
            "xrw------- 1 u  staff  3 Jan  1 00:00 /tmp/k",
            "-rw-r?----- 1 u  staff  3 Jan  1 00:00 /tmp/k",
            // The reviewer's line: an impossible mode and a link count that is no number.
            "-rrrrrrrrr nope u staff 3 Jan 1 00:00 key",
            // One position class each: write in the read slot, read in the write slot, a
            // setuid letter in the other-execute slot, a sticky letter in the user-execute slot.
            "-wrx------ 1 u  staff  3 Jan  1 00:00 k",
            "-rrx------ 1 u  staff  3 Jan  1 00:00 k",
            "-rw-r-tr-- 1 u  staff  3 Jan  1 00:00 k",
            "-rwt------ 1 u  staff  3 Jan  1 00:00 k",
            "-rw-r--r-s 1 u  staff  3 Jan  1 00:00 k",
            // No separator after the marker, a link count that is no number, a sign.
            "-rw-------+1 u  staff  3 Jan  1 00:00 k",
            "-rw------- x u  staff  3 Jan  1 00:00 k",
            "-rw------- +1 u  staff  3 Jan  1 00:00 k",
        ] {
            assert_eq!(
                parse_ls(&format!("{header}\n")),
                Err(AclParseError::BadHeader),
                "{header}"
            );
        }
    }

    #[test]
    fn a_header_with_every_legal_mode_shape_parses() {
        for header in [
            "-rw------- 1 u  staff  3 Jan  1 00:00 k",
            "-rw-------@ 1 u  staff  3 Jan  1 00:00 k",
            "-rwsr-sr-t 1 u  staff  3 Jan  1 00:00 k",
            "drwxrwxrwT+ 12 u  staff  3 Jan  1 00:00 k",
            "-rwSr-Sr-x  1 u  staff  3 Jan  1 00:00 k",
        ] {
            let got = parse_ls(&format!("{header}\n"));
            // A `+` header with no entry is the one legal shape that still fails closed.
            let want = if header.contains('+') {
                Err(AclParseError::HiddenEntries)
            } else {
                Ok(Vec::new())
            };
            assert_eq!(got, want, "{header}");
        }
    }

    #[test]
    fn an_empty_listing_fails() {
        assert_eq!(parse_ls(""), Err(AclParseError::Empty));
    }

    #[test]
    fn a_line_that_is_not_an_entry_fails() {
        for line in [
            "junk",
            " 0: nobody",
            " 0: user:o maybe read",
            " 0:  allow read",
        ] {
            let text = format!("{FILE}{line}\n");
            assert!(parse_ls(&text).is_err(), "{line}");
        }
    }

    #[cfg(unix)]
    mod bounded {
        use super::super::*;
        use std::process::Command;
        use std::time::Duration;

        const SHORT: Duration = Duration::from_millis(150);
        const CAP: usize = 64;

        fn sh(script: &str) -> Command {
            let mut c = Command::new("/bin/sh");
            c.arg("-c").arg(script);
            c
        }

        #[test]
        fn a_quick_small_success_returns_its_stdout() {
            let got = run_bounded(&mut sh("printf ok"), Duration::from_secs(30), CAP).unwrap();
            assert_eq!(got, b"ok");
        }

        #[test]
        fn a_child_past_the_deadline_is_refused() {
            // `exec` keeps the shell's pid, so the kill reaches the sleeper itself.
            assert_eq!(
                refusal(&bounded(&mut sh("exec sleep 30"), SHORT, CAP)),
                "deadline"
            );
        }

        const LONG: Duration = Duration::from_secs(30);

        /// A child that writes `n` bytes to `fd` and exits 0, so only the cap can refuse it.
        fn writes(n: usize, fd: u8) -> Command {
            sh(&format!("head -c {n} /dev/zero >&{fd}"))
        }

        fn refusal(result: &Result<Vec<u8>, Refusal>) -> &'static str {
            match result {
                Ok(_) => "ok",
                Err(Refusal::Deadline) => "deadline",
                Err(Refusal::StdoutCap) => "stdout cap",
                Err(Refusal::StderrCap) => "stderr cap",
                Err(Refusal::Exit) => "exit",
                Err(Refusal::Setup) => "setup",
                Err(Refusal::Io(_)) => "io",
            }
        }

        #[test]
        fn exactly_the_cap_on_either_stream_passes() {
            let got = bounded(&mut writes(CAP, 1), LONG, CAP).unwrap();
            assert_eq!(got.len(), CAP);
            assert_eq!(refusal(&bounded(&mut writes(CAP, 2), LONG, CAP)), "ok");
        }

        #[test]
        fn one_byte_past_the_cap_on_stdout_is_refused_by_the_cap() {
            assert_eq!(
                refusal(&bounded(&mut writes(CAP + 1, 1), LONG, CAP)),
                "stdout cap"
            );
        }

        #[test]
        fn one_byte_past_the_cap_on_stderr_is_refused_by_the_cap() {
            assert_eq!(
                refusal(&bounded(&mut writes(CAP + 1, 2), LONG, CAP)),
                "stderr cap"
            );
        }

        #[test]
        fn the_refusals_fold_into_one_unreadable_error() {
            let err = run_bounded(&mut writes(CAP + 1, 1), LONG, CAP).unwrap_err();
            assert!(err.get_ref().unwrap().is::<Unreadable>(), "{err}");
        }

        #[test]
        fn a_failing_exit_is_refused() {
            assert_eq!(refusal(&bounded(&mut sh("exit 3"), LONG, CAP)), "exit");
        }

        /// A fence held for writing does not stretch the budget. With the fence held and the
        /// budget spent, the runner refuses at its deadline before the fence is released, and
        /// the child never starts. A runner that waits on the fence shows as a waiting spawn of
        /// its thread and fails the loop below; one that starts the child past the fence gives
        /// up on no fence on its thread. Both looks are at the runner's own thread, so spawns of
        /// other tests in the same process do not count.
        #[test]
        fn a_held_fence_and_a_spent_budget_refuse_without_starting_the_child() {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("started");
            let mut cmd = sh(": > \"$1\"");
            cmd.arg("sh").arg(&marker);
            let writer = crate::fork_fence::writing();
            let runner = std::thread::spawn(move || {
                let got = refusal(&bounded(&mut cmd, Duration::ZERO, CAP));
                (got, crate::fork_fence::timed_out_here())
            });
            let id = runner.thread().id();
            while !runner.is_finished() {
                assert!(
                    !crate::fork_fence::is_waiting(id),
                    "the runner waits on the held fence past its budget"
                );
                std::thread::yield_now();
            }
            let (got, timed_out) = runner.join().unwrap();
            drop(writer);
            assert_eq!(got, "deadline");
            assert_eq!(timed_out, 1, "the runner did not give up on the fence");
            assert!(!marker.exists(), "the child started");
        }

        #[test]
        fn a_path_that_names_another_object_than_the_held_file_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let held_path = dir.path().join("held");
            let other = dir.path().join("other");
            std::fs::write(&held_path, b"a").unwrap();
            std::fs::write(&other, b"b").unwrap();
            let held = std::fs::File::open(&held_path).unwrap().metadata().unwrap();
            assert!(require_same_object(&held_path, &held).is_ok());
            let err = require_same_object(&other, &held).unwrap_err();
            assert!(err.get_ref().unwrap().is::<Unreadable>(), "{err}");
            // A missing path is a stat error and refuses too.
            assert!(require_same_object(&dir.path().join("gone"), &held).is_err());
            // A symlink to the held file is a different object to a no-follow stat.
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&held_path, &link).unwrap();
            assert!(require_same_object(&link, &held).is_err());
        }
    }

    #[test]
    fn only_an_allow_with_a_write_like_right_grants_write() {
        for right in [
            "add_file",
            "add_subdirectory",
            "delete",
            "delete_child",
            "writeattr",
            "writeextattr",
            "writesecurity",
            "chown",
            "write",
            "append",
        ] {
            let allow = parse_ls(&listing(&[&format!("user:o allow {right}")])).unwrap();
            let deny = parse_ls(&listing(&[&format!("user:o deny {right}")])).unwrap();
            assert!(grants_write(&allow[0]), "{right}");
            assert!(!grants_write(&deny[0]), "{right}");
        }
        for right in [
            "read",
            "list",
            "search",
            "execute",
            "readattr",
            "file_inherit",
        ] {
            let allow = parse_ls(&listing(&[&format!("user:o allow {right}")])).unwrap();
            assert!(!grants_write(&allow[0]), "{right}");
        }
    }
}
