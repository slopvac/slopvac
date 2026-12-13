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
    let path = rustix::fs::getpath(fd)?;
    // `ls` prints the name unescaped, so a newline in it would split the file line and could
    // pass for an entry. Do not guess: refuse.
    if path.to_bytes().contains(&b'\n') {
        return Err(io::Error::other(Unreadable));
    }
    let output = std::process::Command::new("/bin/ls")
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .arg("-lde")
        .arg("--")
        .arg(OsStr::from_bytes(path.to_bytes()))
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(Unreadable));
    }
    parse_ls(&String::from_utf8_lossy(&output.stdout)).map_err(|_| io::Error::other(Unreadable))
}

/// The ACL entries of the file that `fd` holds. Linux and other platforms report none: the
/// caller's mode check stands for them.
///
/// # Errors
/// Never on this platform.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the same signature as macOS, where the read can fail"
)]
pub fn entries(_: impl std::os::fd::AsFd) -> io::Result<Vec<AclEntry>> {
    Ok(Vec::new())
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
