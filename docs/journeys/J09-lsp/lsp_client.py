"""Drive `slopvac lsp` over standard input and output for the J09 journey.

Usage: lsp_client.py ROOT ACTION [ACTION...]

The environment variable SLOPVAC names the binary. Each ACTION is a word or
`name=value`, run in order against one server process:

  init[=ENC,ENC]       send `initialize`, with these position encodings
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

A reply or an exit that takes longer than TIMEOUT seconds ends the run with
exit 3, so a silent server never hangs a step. The server process always ends
before the script does.
"""

import contextlib
import json
import os
import queue
import shutil
import subprocess
import sys
import threading
from pathlib import Path

TIMEOUT = 30.0
QUIET = 2.0


class Timeout(Exception):
    """The server did not answer within TIMEOUT seconds."""


class Session:
    """One server process, with a reader thread and a queue of its messages."""

    def __init__(self):
        self.proc = subprocess.Popen(
            [os.environ["SLOPVAC"], "lsp"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        stdin, stdout, stderr = self.proc.stdin, self.proc.stdout, self.proc.stderr
        if stdin is None or stdout is None or stderr is None:
            raise RuntimeError("the server started without its pipes")
        self.stdin = stdin
        self.stdout = stdout
        self.stderr = stderr
        self.inbox = queue.Queue()
        self.next_id = 1
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        out = self.stdout
        while True:
            length = 0
            while True:
                line = out.readline()
                if not line:
                    self.inbox.put(None)
                    return
                if line in (b"\r\n", b"\n"):
                    break
                name, _, value = line.decode().partition(":")
                if name.lower() == "content-length":
                    length = int(value)
            self.inbox.put(json.loads(out.read(length)))

    def write(self, data):
        with contextlib.suppress(BrokenPipeError):
            self.stdin.write(data)
            self.stdin.flush()

    def send(self, message):
        body = json.dumps(message).encode()
        self.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def get(self, timeout=TIMEOUT):
        try:
            return self.inbox.get(timeout=timeout)
        except queue.Empty:
            return "quiet"

    def request(self, method, params):
        """Send a request; return its reply and the messages that came first."""
        ident = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        seen = []
        while True:
            message = self.get()
            if message == "quiet":
                raise Timeout(method)
            if message is None:
                return None, seen
            if message.get("id") == ident and "method" not in message:
                return message, seen
            seen.append(message)

    def drain(self, quiet):
        seen = []
        while True:
            message = self.get(quiet)
            if message in ("quiet", None):
                return seen
            seen.append(message)

    def exit_code(self):
        try:
            return self.proc.wait(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            raise Timeout("server exit") from None

    def end(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait()
        with contextlib.suppress(BrokenPipeError):
            self.stdin.close()


def show(message):
    """Print one line for a server message, and one per diagnostic."""
    method = message.get("method")
    if method == "textDocument/publishDiagnostics":
        params = message["params"]
        found = params["diagnostics"]
        codes = sorted({str(d.get("code")) for d in found})
        print(f"diagnostics {Path(params['uri']).name} count={len(found)} codes={','.join(codes)}")
        for d in found:
            start, end = d["range"]["start"], d["range"]["end"]
            print(f"  {d.get('code')} severity={d.get('severity')} {start['line']}:{start['character']}-{end['line']}:{end['character']}")
    elif method:
        print(f"server-message {method}")
    else:
        error = message.get("error")
        detail = f" error={error['code']}" if error else ""
        print(f"reply id={message.get('id')}{detail}")


def stderr_line(session):
    lines = session.stderr.read().decode().strip().splitlines()
    print("stderr " + (lines[0] if lines else "(empty)"))


def doc_uri(root, name):
    return (root / name).resolve().as_uri()


def initialize(session, root, value):
    encodings = value.split(",") if value else ["utf-16"]
    reply, _ = session.request(
        "initialize",
        {
            "processId": os.getpid(),
            "rootUri": root.as_uri(),
            "workspaceFolders": [{"uri": root.as_uri(), "name": "w"}],
            "capabilities": {"general": {"positionEncodings": encodings}},
        },
    )
    result = (reply or {}).get("result")
    if result is None:
        print(f"initialize failed: {reply}")
        return 3
    caps = result["capabilities"]
    print(f"initialize ok server={result.get('serverInfo', {}).get('name')}")
    print("capabilities " + ",".join(sorted(caps)))
    print(f"positionEncoding {caps.get('positionEncoding')}")
    return 0


def document(session, root, versions, name, value):
    file, _, source = value.partition(":")
    text = (root / (source or file)).read_text(encoding="utf-8")
    versions[file] = versions.get(file, 0) + 1
    item = {"uri": doc_uri(root, file), "version": versions[file]}
    if name == "open":
        session.notify("textDocument/didOpen", {"textDocument": {**item, "languageId": "markdown", "text": text}})
    else:
        session.notify("textDocument/didChange", {"textDocument": item, "contentChanges": [{"text": text}]})


def query(session, root, name, value):
    file, line, col = value.split(":")
    start = {"line": int(line), "character": int(col)}
    target = {"uri": doc_uri(root, file)}
    if name == "hover":
        reply, seen = session.request("textDocument/hover", {"textDocument": target, "position": start})
    else:
        end = {"line": int(line), "character": int(col) + 1}
        reply, seen = session.request(
            "textDocument/codeAction",
            {"textDocument": target, "range": {"start": start, "end": end}, "context": {"diagnostics": []}},
        )
    for message in seen:
        show(message)
    result = (reply or {}).get("result")
    if name == "hover":
        print("hover none" if result is None else "hover " + result["contents"]["value"].replace("\n", " | "))
    else:
        print(f"actions count={len(result or [])}")
        for item in result or []:
            edits = sum(len(e) for e in item.get("edit", {}).get("changes", {}).values())
            print(f"  action kind={item.get('kind')} edits={edits} title={item.get('title')}")


def step(session, root, versions, action):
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
        session.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": doc_uri(root, value), "type": 2}]})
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
        session.write(value.encode().decode("unicode_escape").encode())
    elif name == "shutdown":
        reply, seen = session.request("shutdown", None)
        for message in seen:
            show(message)
        print("shutdown result=null" if reply and reply.get("result") is None else f"shutdown reply={reply}")
    elif name in ("exit", "eof"):
        if name == "exit":
            session.notify("exit", None)
        else:
            session.stdin.close()
        print(f"server-exit={session.exit_code()}")
        stderr_line(session)
    else:
        print(f"unknown action {action}")
        return 3
    return 0


def run(root, actions):
    root = Path(root).resolve()
    session = Session()
    versions = {}
    try:
        for action in actions:
            code = step(session, root, versions, action)
            if code:
                return code
        return 0
    except Timeout as err:
        print(f"timeout after {TIMEOUT:.0f} s: {err}")
        return 3
    finally:
        session.end()


if __name__ == "__main__":
    sys.exit(run(sys.argv[1], sys.argv[2:]))
