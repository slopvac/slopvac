//! Leading a process group, watching its leader and ending the group.
//!
//! The one home of these calls for the plugin host, the credential helpers, the OCI and
//! git helpers and `slopvac report`. A child that leads its own group can be killed together
//! with everything it started, and the kill is safe only while the leader is unreaped: an
//! unreaped leader keeps its pid, and a group id stays in use while its leader's pid does, so
//! neither can name an unrelated process. So [`has_exited`] observes the exit without reaping,
//! and the caller reaps after [`kill_group`]. The calls use std and `rustix`, with no `unsafe`.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};

/// Make the child of `cmd` the leader of a new process group.
pub fn lead(cmd: &mut Command) -> &mut Command {
    cmd.process_group(0)
}

/// Whether the leader has exited. The exit stays unreaped, so its pid still names its process
/// group and the group can be signalled safely.
///
/// # Errors
///
/// Returns the error of `waitid`, for example when the child was already reaped.
pub fn has_exited(child: &Child) -> io::Result<bool> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(waitid(WaitId::Pid(Pid::from_child(child)), options)?.is_some())
}

/// End the process group of an unreaped leader: the leader and everything it started. An error
/// means the group is already empty, so none is returned.
pub fn kill_group(child: &Child) {
    signal_group(Pid::from_child(child), Signal::KILL);
}

/// Send `signal` to the process group `leader` heads. The caller keeps the leader unreaped. An
/// error means the group is already empty, so none is returned.
pub(crate) fn signal_group(leader: Pid, signal: Signal) {
    let _ = kill_process_group(leader, signal);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

    use std::io::{BufRead as _, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use rustix::process::test_kill_process;

    use super::*;

    /// A leader that starts a grandchild and waits: the group kill ends both, the exit shows
    /// without a reap, and the leader is reaped last.
    #[test]
    fn kill_group_ends_the_leader_and_a_descendant_it_started() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = lead(&mut command).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grandchild = Pid::from_raw(line.trim().parse().unwrap()).unwrap();
        assert!(!has_exited(&child).unwrap());

        kill_group(&child);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !has_exited(&child).unwrap() {
            assert!(Instant::now() < deadline, "the leader outlived the kill");
            std::thread::sleep(Duration::from_millis(5));
        }
        child.wait().unwrap();
        while test_kill_process(grandchild).is_ok() {
            assert!(
                Instant::now() < deadline,
                "the descendant outlived the kill"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Once the leader is reaped, the probe reports the error instead of a false answer.
    #[test]
    fn has_exited_errors_for_a_reaped_child() {
        let mut command = Command::new("true");
        let mut child = lead(&mut command).spawn().unwrap();
        child.wait().unwrap();
        assert!(has_exited(&child).is_err());
    }
}
