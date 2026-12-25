//! `PATH` layouts for the trusted `gh` lookup of `slopvac report` (threat model TM-94): a
//! stand-in `gh` in a trusted directory, and one in each kind of untrusted directory.
#![allow(dead_code, reason = "each test binary uses part of the layouts")]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::ffi::OsString;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Where an untrusted `gh` sits, one case for each kind that TM-94 names.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Untrusted {
    /// A relative `PATH` entry. Written as an absolute path, its directory would be trusted.
    Relative,
    /// A directory inside the project.
    Project,
    /// A directory that others can write.
    Others,
    /// A directory that a group other than `admin` can write.
    Group,
}

/// A scratch tree for one run. `work` is the project: it holds a `slopvac.toml`, and a binary
/// run starts in its `sub` directory, so only the config makes `work` the project root.
pub(crate) struct Layout {
    _dir: tempfile::TempDir,
    /// The canonical root of the tree.
    pub(crate) base: PathBuf,
    /// The project root.
    pub(crate) work: PathBuf,
    logs: PathBuf,
}

impl Layout {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let work = base.join("work");
        let logs = base.join("logs");
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(work.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        Self {
            _dir: dir,
            base,
            work,
            logs,
        }
    }

    /// The directory a binary run starts in.
    pub(crate) fn cwd(&self) -> PathBuf {
        self.work.join("sub")
    }

    /// The body file of a run.
    pub(crate) fn body(&self) -> PathBuf {
        self.base.join("body.md")
    }

    /// A trusted directory `name` that holds a stand-in, and the log of that stand-in.
    pub(crate) fn trusted(&self, name: &str) -> (PathBuf, PathBuf) {
        self.trusted_with(name, "")
    }

    /// Like [`Layout::trusted`], with a stand-in that copies the file `spare` to `into/gh` when
    /// it answers `auth`, so a second `gh` appears on `PATH` while the run goes on.
    pub(crate) fn trusted_planting(
        &self,
        name: &str,
        spare: &Path,
        into: &Path,
    ) -> (PathBuf, PathBuf) {
        let copy = format!(
            "/bin/cp -p '{}' '{}'; ",
            spare.display(),
            into.join("gh").display()
        );
        self.trusted_with(name, &copy)
    }

    /// A trusted directory `name` whose `gh` is a link to a native stand-in named `tool`, as a
    /// mise shim is a link to `mise`, and the log where the stand-in writes the program name of
    /// each call, one per line. A script cannot serve here: the kernel starts a script with its
    /// own path, not with the name it was given.
    pub(crate) fn trusted_link(&self, name: &str) -> (PathBuf, PathBuf) {
        let dir = self.base.join(name);
        let log = self.logs.join(format!("{name}.log"));
        std::fs::create_dir_all(&dir).unwrap();
        let log_text = log.to_str().unwrap();
        assert!(
            !log_text.contains(['"', '\\']),
            "the log path needs a C escape: {log_text}"
        );
        let source = dir.join("tool.c");
        let tool = dir.join("tool");
        std::fs::write(&source, STAND_IN_C.replace("LOG_PATH", log_text)).unwrap();
        let built = std::process::Command::new("cc")
            .arg("-o")
            .arg(&tool)
            .arg(&source)
            .status_fenced()
            .expect("a C compiler (`cc`, which Rust links with) builds the stand-in");
        assert!(built.success(), "cc failed: {built:?}");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("tool", dir.join("gh")).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, log)
    }

    fn trusted_with(&self, name: &str, on_auth: &str) -> (PathBuf, PathBuf) {
        let dir = self.base.join(name);
        let log = self.logs.join(format!("{name}.log"));
        stand_in(&dir, &log, on_auth, 0o755);
        (dir, log)
    }

    /// A stand-in in an untrusted directory of `kind`: the `PATH` entry that names it, relative
    /// to `from` for [`Untrusted::Relative`], and the log of the stand-in.
    pub(crate) fn untrusted(&self, kind: Untrusted, from: &Path) -> (OsString, PathBuf) {
        let log = self.logs.join("untrusted.log");
        let (dir, mode) = match kind {
            Untrusted::Relative => (self.base.join("relative"), 0o755),
            Untrusted::Project => (self.work.join("bin"), 0o755),
            Untrusted::Others => (self.base.join("others"), 0o777),
            Untrusted::Group => (self.base.join("group"), 0o775),
        };
        stand_in(&dir, &log, "", mode);
        if matches!(kind, Untrusted::Group) {
            let gid = std::fs::metadata(&dir).unwrap().gid();
            assert_ne!(
                Some(gid),
                admin_gid(),
                "the group of {} is admin, which the lookup trusts",
                dir.display()
            );
        }
        let entry = match kind {
            Untrusted::Relative => relative_to(from, &dir),
            _ => dir,
        };
        (entry.into_os_string(), log)
    }
}

/// The native stand-in of [`Layout::trusted_link`]. It appends the last part of its program
/// name to the log at `LOG_PATH`, then answers `auth` with success, `issue list` with an empty
/// list and any other call with an issue URL.
const STAND_IN_C: &str = r#"
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
    FILE *log = fopen("LOG_PATH", "a");
    if (!log) return 3;
    const char *base = strrchr(argv[0], '/');
    fprintf(log, "%s\n", base ? base + 1 : argv[0]);
    fclose(log);
    if (argc > 1 && strcmp(argv[1], "auth") == 0) return 0;
    if (argc > 2 && strcmp(argv[1], "issue") == 0 && strcmp(argv[2], "list") == 0) {
        puts("[]");
        return 0;
    }
    puts("https://github.com/slopvac/slopvac/issues/94");
    return 0;
}
"#;

/// Write a stand-in `gh` into `dir`, then set the mode of `dir`. Each call appends its
/// arguments to `log`, one per line, and then a line `--`. The stand-in runs `on_auth` and
/// succeeds for `auth`, prints an empty list for `issue list` and prints an issue URL for any
/// other call.
fn stand_in(dir: &Path, log: &Path, on_auth: &str, mode: u32) {
    std::fs::create_dir_all(dir).unwrap();
    let log = log.display();
    let script = format!(
        "#!/bin/sh\n\
         for a in \"$@\"; do printf '%s\\n' \"$a\" >> '{log}'; done\n\
         printf '%s\\n' -- >> '{log}'\n\
         if [ \"$1\" = auth ]; then {on_auth}exit 0; fi\n\
         if [ \"$2\" = list ]; then echo '[]'; exit 0; fi\n\
         echo https://github.com/slopvac/slopvac/issues/94\n"
    );
    let gh = dir.join("gh");
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The calls in a stand-in's log, each as its list of arguments. Empty when it never ran.
pub(crate) fn calls(log: &Path) -> Vec<Vec<String>> {
    let Ok(text) = std::fs::read_to_string(log) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    let mut call = Vec::new();
    for line in text.lines() {
        if line == "--" {
            all.push(std::mem::take(&mut call));
        } else {
            call.push(line.to_owned());
        }
    }
    all
}

/// The program names in the log of a [`Layout::trusted_link`] stand-in, one for each call.
pub(crate) fn names(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The first two arguments of each call, such as `auth status` or `issue create`.
pub(crate) fn call_names(log: &Path) -> Vec<String> {
    calls(log).iter().map(|call| call[..2].join(" ")).collect()
}

/// `to` as a path relative to `from`: up to the root, then down to `to`. Both are absolute.
fn relative_to(from: &Path, to: &Path) -> PathBuf {
    let mut relative = PathBuf::new();
    for _ in from.components().skip(1) {
        relative.push("..");
    }
    relative.push(to.strip_prefix("/").unwrap());
    relative
}

/// The id of the group named `admin` in `/etc/group`.
fn admin_gid() -> Option<u32> {
    std::fs::read_to_string("/etc/group")
        .ok()?
        .lines()
        .find_map(|line| {
            let mut fields = line.split(':');
            if fields.next()? != "admin" {
                return None;
            }
            fields.nth(1)?.parse().ok()
        })
}
