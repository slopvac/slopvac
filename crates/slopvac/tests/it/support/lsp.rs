//! A running `slopvac lsp` that a test drives over stdio.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared test support: not every test binary that declares `mod support;` starts a \
              language server"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// What a test body and its helpers return, so a failure is an `Err` and not a panic.
pub(crate) type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A child that is killed and reaped when dropped, so a panicking test leaks no process.
struct Reaper(Child);

impl Drop for Reaper {
    fn drop(&mut self) {
        // The child may already have exited and been reaped; both calls then fail harmlessly.
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// A language-server child process and the frames it has written.
pub(crate) struct Server {
    child: Reaper,
    stdin: ChildStdin,
    frames: Receiver<Value>,
    next_id: u64,
    wait: Duration,
}

impl Server {
    /// Start `cmd`, which runs `slopvac lsp`, and finish the handshake as a client that
    /// advertises `capabilities`. A wait for a frame gives up after `wait`.
    pub(crate) fn spawn(
        mut cmd: Command,
        capabilities: &Value,
        wait: Duration,
    ) -> TestResult<Self> {
        let mut child = Reaper(
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn_fenced()?,
        );
        let stdin = child.0.stdin.take().ok_or("the child has no stdin")?;
        let stdout = child.0.stdout.take().ok_or("the child has no stdout")?;
        let (tx, frames) = channel();
        // A frame that cannot be read ends the thread, which closes the channel, and the
        // waiting test then fails with "the server closed its output".
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut length = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.strip_prefix("Content-Length: ") {
                        length = n.parse::<usize>().ok();
                    }
                }
                let Some(length) = length else {
                    return;
                };
                let mut body = vec![0; length];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                let Ok(value) = serde_json::from_slice(&body) else {
                    return;
                };
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        let mut server = Self {
            child,
            stdin,
            frames,
            next_id: 0,
            wait,
        };
        server.request(
            "initialize",
            &json!({"processId": null, "rootUri": null, "capabilities": capabilities}),
        )?;
        server.notify("initialized", &json!({}))?;
        Ok(server)
    }

    fn send(&mut self, body: &Value) -> TestResult {
        let text = body.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{text}", text.len())?;
        self.stdin.flush()?;
        Ok(())
    }

    pub(crate) fn notify(&mut self, method: &str, params: &Value) -> TestResult {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Answer the server's request `request` with a null result, as a client that took it.
    pub(crate) fn respond(&mut self, request: &Value) -> TestResult {
        self.send(&json!({"jsonrpc": "2.0", "id": request["id"], "result": null}))
    }

    pub(crate) fn request(&mut self, method: &str, params: &Value) -> TestResult {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        self.wait_for(|m| m["id"] == id)?;
        Ok(())
    }

    /// The next frame that satisfies `pred`; earlier frames are dropped.
    pub(crate) fn wait_for(&self, pred: impl Fn(&Value) -> bool) -> TestResult<Value> {
        loop {
            match self.frames.recv_timeout(self.wait) {
                Ok(frame) if pred(&frame) => return Ok(frame),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("no matching message in {:?}", self.wait).into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("the server closed its output".into());
                }
            }
        }
    }

    /// Shut the server down and check that it exits with success.
    pub(crate) fn finish(mut self) -> TestResult {
        self.request("shutdown", &Value::Null)?;
        self.notify("exit", &Value::Null)?;
        if !self.child.0.wait()?.success() {
            return Err("the server exited with a failure".into());
        }
        Ok(())
    }
}
