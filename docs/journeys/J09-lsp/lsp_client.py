"""Drive `slopvac lsp` over standard input and output for the J09 journey.

Usage: lsp_client.py ROOT ACTION [ACTION...]

The environment variable SLOPVAC names the binary. Each ACTION is a word or
`name=value`, run in order against one server process:

  init[=ENC,ENC[+watch]]  send `initialize`, with these position encodings; `+watch`
                       offers dynamic registration of workspace/didChangeWatchedFiles
  initialized          send the `initialized` notification
  open=FILE[:SRC]      didOpen for FILE, with the text of SRC (default FILE)
  change=FILE[:SRC]    didChange for FILE, with the text of SRC
  save=FILE, close=FILE, watch=FILE (didChangeWatchedFiles, type changed)
  copy=SRC:DST         copy a file inside ROOT, as an editor save would
  wait[=SECONDS]       print the messages that arrive until the server is quiet
  hover=FILE:LINE:COL, action=FILE:LINE:COL  (0-based, as LSP counts)
  frame=JSON           send this JSON-RPC message with a correct header
  raw=TEXT             write TEXT to the server as bytes (\\r and \\n escapes)
  shutdown, exit       the shutdown handshake; `exit` prints the exit code
  eof                  close standard input; print the exit code and stderr
  await                wait for the server to exit with standard input still open; print
                       the exit code and stderr (exit 3 when it does not exit in time)

The run kills and reaps the server, prints a message and ends with exit 3
(exit 4 for a failed shutdown) when any of these holds:

  - a reply or an exit takes longer than TIMEOUT seconds;
  - the whole session takes longer than SESSION_TIMEOUT seconds, so a server
    that keeps sending messages cannot renew the wait;
  - `shutdown` gets anything but a reply with an explicit `"result": null`.

`hover` and `action` also need a reply with an explicit `result`. A `codeAction`
result must be null or a list, and a `hover` result must be null or an object
with `contents`. A JSON-RPC error, a closed output, a reply with no `result`
and a result of another shape end the run with exit 5 and print the problem, so
a rejected query never reads as `hover none` or `actions count=0`. A server
that sends no reply at all is a timeout, exit 3.

The client writes to the server on its own thread, and it reads standard
output and standard error on two more, so a full pipe in either direction
never blocks the main thread or the server. The server starts in its own
process group, and the client kills the whole group at the end, so a child of
the server that holds a pipe open cannot keep the client waiting. The script
returns within a fraction of a second after a deadline passes. Run
`lsp_selftest.py` to check that.
"""

import contextlib
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

Message = dict[str, Any]

TIMEOUT = 30.0
SESSION_TIMEOUT = 120.0
QUIET = 2.0
STDERR_LIMIT = 1 << 20
JOIN_LIMIT = 0.2
EXIT_TIMEOUT = 3
EXIT_SHUTDOWN = 4
EXIT_RPC = 5


class Timeout(Exception):
    """A reply, an exit or the whole session took longer than its limit."""


class RpcFailed(Exception):
    """A request got a JSON-RPC error or no reply with a `result` member."""


class ShutdownFailed(Exception):
    """`shutdown` did not get a reply with an explicit `"result": null`."""


class Session:
    """One server process, with three threads that own its pipes.

    The reader thread puts each message of standard output in `inbox`. The writer
    thread sends what the main thread puts in `outbox`, so a server that stops
    reading its input blocks the writer and never the main thread. The stderr
    thread reads standard error as it comes, so a full pipe never stops the server.
    """

    def __init__(self) -> None:
        self.deadline = time.monotonic() + SESSION_TIMEOUT
        self.proc = subprocess.Popen(
            [os.environ["SLOPVAC"], "lsp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        )
        stdin, stdout, stderr = self.proc.stdin, self.proc.stdout, self.proc.stderr
        if stdin is None or stdout is None or stderr is None:
            raise RuntimeError("the server started without its pipes")
        self.inbox: queue.Queue[Message | None] = queue.Queue()
        self.outbox: queue.Queue[bytes | None] = queue.Queue()
        self.stderr_text = bytearray()
        self.next_id = 1
        self.threads = [
            threading.Thread(target=self._read, args=(stdout,), daemon=True),
            threading.Thread(target=self._write, args=(stdin,), daemon=True),
            threading.Thread(target=self._drain_stderr, args=(stderr,), daemon=True),
        ]
        for thread in self.threads:
            thread.start()

    def _read(self, out: Any) -> None:
        """Put each message in `inbox`, then None when the stream ends or breaks."""
        try:
            while True:
                length = 0
                while True:
                    line = out.readline()
                    if not line:
                        return
                    if line in (b"\r\n", b"\n"):
                        break
                    name, _, value = line.decode().partition(":")
                    if name.lower() == "content-length":
                        length = int(value)
                self.inbox.put(json.loads(out.read(length)))
        except (OSError, ValueError):
            return
        finally:
            self.inbox.put(None)

    def _write(self, stdin: Any) -> None:
        """Send each item of `outbox`; None closes the pipe."""
        try:
            while (data := self.outbox.get()) is not None:
                stdin.write(data)
                stdin.flush()
        except (OSError, ValueError):
            return
        finally:
            with contextlib.suppress(OSError, ValueError):
                stdin.close()

    def _drain_stderr(self, err: Any) -> None:
        """Read standard error to its end; keep the first STDERR_LIMIT bytes."""
        try:
            while chunk := err.read1(65536):
                room = STDERR_LIMIT - len(self.stderr_text)
                self.stderr_text += chunk[: max(room, 0)]
        except (OSError, ValueError):
            return

    def remaining(self) -> float:
        """Seconds left in the session; raise Timeout when none are left."""
        left = self.deadline - time.monotonic()
        if left <= 0:
            raise Timeout(f"the session took longer than {SESSION_TIMEOUT:.0f} s")
        return left

    def send(self, message: Message) -> None:
        body = json.dumps(message).encode()
        self.outbox.put(b"Content-Length: %d\r\n\r\n" % len(body) + body)

    def notify(self, method: str, params: Any) -> None:
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def get(self, wait: float) -> Message | None:
        """Return the next message, or None when the server closed its output.

        Raise queue.Empty when nothing arrives within `wait` seconds, and Timeout
        when the session deadline comes first.
        """
        left = self.remaining()
        try:
            return self.inbox.get(timeout=min(wait, left))
        except queue.Empty:
            if wait > left:
                raise Timeout(
                    f"the session took longer than {SESSION_TIMEOUT:.0f} s"
                ) from None
            raise

    def request(self, method: str, params: Any) -> tuple[Message | None, list[Message]]:
        """Send a request; return its reply and the messages that came first."""
        ident = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        limit = time.monotonic() + TIMEOUT
        seen: list[Message] = []
        while True:
            left = limit - time.monotonic()
            try:
                if left <= 0:
                    raise queue.Empty
                message = self.get(left)
            except queue.Empty:
                raise Timeout(f"no reply to {method} within {TIMEOUT:.0f} s") from None
            if message is None:
                return None, seen
            if message.get("id") == ident and "method" not in message:
                return message, seen
            seen.append(message)

    def drain(self, quiet: float) -> list[Message]:
        """Collect messages until the server has been quiet for `quiet` seconds."""
        seen: list[Message] = []
        while True:
            try:
                message = self.get(quiet)
            except queue.Empty:
                return seen
            if message is None:
                return seen
            seen.append(message)

    def exit_code(self) -> int:
        try:
            code = self.proc.wait(timeout=min(TIMEOUT, self.remaining()))
        except subprocess.TimeoutExpired:
            raise Timeout(f"the server did not exit within {TIMEOUT:.0f} s") from None
        self.threads[2].join(JOIN_LIMIT)
        return code

    def stderr_first_line(self) -> str:
        lines = bytes(self.stderr_text).decode(errors="replace").strip().splitlines()
        return lines[0] if lines else "(empty)"

    def end(self) -> None:
        """Kill the server's process group, reap the server and release the pipes.

        A reader thread may still block on a pipe that a child of the server
        holds. Closing a buffered stream waits for that thread's lock, so the
        client closes a stream only after its thread has stopped. A thread that
        has not stopped is a daemon and ends with the script.
        """
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(self.proc.pid, signal.SIGKILL)
        self.proc.wait()
        self.outbox.put(None)
        for thread in self.threads:
            thread.join(JOIN_LIMIT)
        pipes = (self.proc.stdout, self.proc.stderr)
        for thread, pipe in zip(self.threads[::2], pipes, strict=True):
            if pipe is not None and not thread.is_alive():
                pipe.close()


def show(message: Message) -> None:
    """Print one line for a server message, and one per diagnostic."""
    method = message.get("method")
    if method == "textDocument/publishDiagnostics":
        params = message["params"]
        found = params["diagnostics"]
        codes = ",".join(sorted({str(d.get("code")) for d in found}))
        print(f"diagnostics {Path(params['uri']).name} count={len(found)} codes={codes}")
        for d in found:
            start, end = d["range"]["start"], d["range"]["end"]
            print(
                f"  {d.get('code')} severity={d.get('severity')} "
                f"{start['line']}:{start['character']}-{end['line']}:{end['character']}"
            )
    elif method == "window/showMessage":
        params = message.get("params") or {}
        text = json.dumps(params.get("message"), ensure_ascii=True)
        print(f"server-message {method} type={params.get('type')} message={text}")
    elif method in ("client/registerCapability", "client/unregisterCapability"):
        params = message.get("params") or {}
        entries = params.get("registrations") or params.get("unregisterations") or []
        for entry in entries:
            options = entry.get("registerOptions") or {}
            globs = sorted(w["globPattern"] for w in options.get("watchers", []))
            print(f"server-request {method} {entry.get('method')} globs={json.dumps(globs)}")
    elif method:
        print(f"server-message {method}")
    else:
        error = message.get("error")
        detail = f" error={error['code']}" if error else ""
        print(f"reply id={message.get('id')}{detail}")


def doc_uri(root: Path, name: str) -> str:
    return (root / name).resolve().as_uri()


def initialize(session: Session, root: Path, value: str) -> int:
    names, _, extra = value.partition("+")
    encodings = names.split(",") if names else ["utf-16"]
    capabilities: dict[str, Any] = {"general": {"positionEncodings": encodings}}
    if extra == "watch":
        capabilities["workspace"] = {"didChangeWatchedFiles": {"dynamicRegistration": True}}
    reply, _ = session.request(
        "initialize",
        {
            "processId": os.getpid(),
            "rootUri": root.as_uri(),
            "workspaceFolders": [{"uri": root.as_uri(), "name": "w"}],
            "capabilities": capabilities,
        },
    )
    result = (reply or {}).get("result")
    if result is None:
        print(f"initialize failed: {reply}")
        return EXIT_TIMEOUT
    caps = result["capabilities"]
    print(f"initialize ok server={result.get('serverInfo', {}).get('name')}")
    print("capabilities " + ",".join(sorted(caps)))
    print(f"positionEncoding {caps.get('positionEncoding')}")
    return 0


def document(
    session: Session, root: Path, versions: dict[str, int], name: str, value: str
) -> None:
    file, _, source = value.partition(":")
    text = (root / (source or file)).read_text(encoding="utf-8")
    versions[file] = versions.get(file, 0) + 1
    item = {"uri": doc_uri(root, file), "version": versions[file]}
    if name == "open":
        opened = {**item, "languageId": "markdown", "text": text}
        session.notify("textDocument/didOpen", {"textDocument": opened})
    else:
        change = {"textDocument": item, "contentChanges": [{"text": text}]}
        session.notify("textDocument/didChange", change)


def explicit_result(method: str, reply: Message | None) -> Any:
    """Return the `result` of a reply; raise RpcFailed on an error or no result."""
    if reply is None:
        raise RpcFailed(f"{method} got no reply")
    if "error" in reply:
        raise RpcFailed(f"{method} failed: {reply['error']}")
    if "result" not in reply:
        raise RpcFailed(f"{method} reply has no result: {reply}")
    return reply["result"]


def query(session: Session, root: Path, name: str, value: str) -> None:
    file, line, col = value.split(":")
    start = {"line": int(line), "character": int(col)}
    target = {"uri": doc_uri(root, file)}
    if name == "hover":
        reply, seen = session.request(
            "textDocument/hover", {"textDocument": target, "position": start}
        )
    else:
        end = {"line": int(line), "character": int(col) + 1}
        reply, seen = session.request(
            "textDocument/codeAction",
            {
                "textDocument": target,
                "range": {"start": start, "end": end},
                "context": {"diagnostics": []},
            },
        )
    for message in seen:
        show(message)
    result = explicit_result(f"textDocument/{name}", reply)
    if name == "hover":
        print(hover_line(result))
    else:
        if not isinstance(result, list):
            raise RpcFailed(f"textDocument/codeAction result is not null or a list: {result!r}")
        print(f"actions count={len(result)}")
        for item in result:
            changes = item.get("edit", {}).get("changes", {}).values()
            new = [edit["newText"] for edits in changes for edit in edits]
            print(
                f"  action kind={item.get('kind')} edits={len(new)} "
                f"new={json.dumps(new)} title={item.get('title')}"
            )


def hover_line(result: Any) -> str:
    """Return the line for a hover result: null, or an object with `contents`."""
    if result is None:
        return "hover none"
    contents = result.get("contents") if isinstance(result, dict) else None
    text = contents.get("value") if isinstance(contents, dict) else contents
    if not isinstance(text, str):
        raise RpcFailed(f"textDocument/hover result is not null or an object with contents: {result!r}")
    return "hover " + text.replace("\n", " | ")


def shutdown(session: Session) -> None:
    """Run the shutdown request; only a reply with `"result": null` is a success."""
    reply, seen = session.request("shutdown", None)
    for message in seen:
        show(message)
    if reply is None or "error" in reply or reply.get("result", 0) is not None:
        raise ShutdownFailed(f"shutdown failed: {reply}")
    print("shutdown result=null")


def step(session: Session, root: Path, versions: dict[str, int], action: str) -> int:
    name, _, value = action.partition("=")
    if name == "init":
        return initialize(session, root, value)
    if name == "initialized":
        session.notify("initialized", {})
    elif name in ("open", "change"):
        document(session, root, versions, name, value)
    elif name in ("save", "close"):
        method = "textDocument/didSave" if name == "save" else "textDocument/didClose"
        session.notify(method, {"textDocument": {"uri": doc_uri(root, value)}})
    elif name == "watch":
        change = {"uri": doc_uri(root, value), "type": 2}
        session.notify("workspace/didChangeWatchedFiles", {"changes": [change]})
    elif name == "copy":
        source, _, target = value.partition(":")
        shutil.copyfile(root / source, root / target)
    elif name == "wait":
        for message in session.drain(float(value or QUIET)):
            show(message)
    elif name in ("hover", "action"):
        query(session, root, name, value)
    elif name == "frame":
        session.send(json.loads(value))
    elif name == "raw":
        session.outbox.put(value.encode().decode("unicode_escape").encode())
    elif name == "shutdown":
        shutdown(session)
    elif name in ("exit", "eof", "await"):
        if name == "exit":
            session.notify("exit", None)
        elif name == "eof":
            session.outbox.put(None)
        print(f"server-exit={session.exit_code()}")
        print("stderr " + session.stderr_first_line())
    else:
        print(f"unknown action {action}", file=sys.stderr)
        return EXIT_TIMEOUT
    return 0


def run(root: str, actions: list[str]) -> int:
    path = Path(root).resolve()
    session = Session()
    versions: dict[str, int] = {}
    try:
        for action in actions:
            code = step(session, path, versions, action)
            if code:
                return code
        return 0
    except Timeout as err:
        print(f"error: {err}; the client killed the server", file=sys.stderr)
        return EXIT_TIMEOUT
    except RpcFailed as err:
        print(f"error: {err}", file=sys.stderr)
        return EXIT_RPC
    except ShutdownFailed as err:
        print(f"error: {err}", file=sys.stderr)
        return EXIT_SHUTDOWN
    finally:
        session.end()


if __name__ == "__main__":
    sys.exit(run(sys.argv[1], sys.argv[2:]))
