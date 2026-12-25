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

/// Signal the current members of the process group of an unreaped leader with `SIGKILL`: the
/// leader and the descendants still in its group. This is best effort. A descendant that left
/// the group is not reached, and the call can fail, for example with a permission error; the
/// error is not returned.
pub fn kill_group(child: &Child) {
    signal_group(Pid::from_child(child), Signal::KILL);
}

/// Send `signal` to the current members of the process group `leader` heads. The caller keeps
/// the leader unreaped. Best effort: the call can fail, for example with a permission error,
/// and the error is not returned.
pub(crate) fn signal_group(leader: Pid, signal: Signal) {
    let _ = kill_process_group(leader, signal);
}

#[cfg(test)]
mod tests {
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::io::Read as _;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use super::*;

    /// A leader that starts a grandchild and waits: the group kill ends both, the exit shows
    /// without a reap, and the leader is reaped last. The grandchild writes one readiness
    /// byte, then holds the pipe; EOF after the kill proves it died.
    #[test]
    fn kill_group_ends_the_leader_and_a_descendant_it_started() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "(printf r; exec sleep 60) & wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = lead(&mut command).spawn_fenced().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut byte = [0_u8; 1];
            let ready = stdout.read(&mut byte).unwrap_or(0);
            let _ = sender.send(ready);
            let mut rest = Vec::new();
            let eof = if stdout.read_to_end(&mut rest).is_ok() {
                0
            } else {
                2
            };
            let _ = sender.send(eof);
        });
        let ready = receiver.recv_timeout(Duration::from_secs(10));
        if ready != Ok(1) {
            signal_group(Pid::from_child(&child), Signal::KILL);
            let _ = child.wait();
            panic!("the descendant never signalled readiness: {ready:?}");
        }
        assert!(!has_exited(&child).unwrap());

        kill_group(&child);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !has_exited(&child).unwrap() {
            if Instant::now() >= deadline {
                signal_group(Pid::from_child(&child), Signal::KILL);
                let _ = child.wait();
                panic!("the leader outlived the kill");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // The grandchild holds a write end of the pipe: a clean EOF shows it died. The leader
        // stays unreaped until here, so a failure can still signal the group by its saved id.
        let eof = receiver.recv_timeout(Duration::from_secs(10));
        if eof != Ok(0) {
            signal_group(Pid::from_child(&child), Signal::KILL);
            let _ = child.wait();
            panic!("the descendant outlived the kill: {eof:?}");
        }
        child.wait().unwrap();
    }

    /// Once the leader is reaped, the probe reports the error instead of a false answer.
    #[test]
    fn has_exited_errors_for_a_reaped_child() {
        let mut command = Command::new("true");
        let mut child = lead(&mut command).spawn_fenced().unwrap();
        child.wait().unwrap();
        assert!(has_exited(&child).is_err());
    }
}
