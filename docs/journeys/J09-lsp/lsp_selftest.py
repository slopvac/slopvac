"""Check that `lsp_client.py` returns soon after its deadline.

Usage: python3 lsp_selftest.py

A fake server starts a child that inherits every pipe and sleeps, then sleeps
itself. The client gets a short deadline. The test fails unless the client
exits 3 within DEADLINE + GRACE seconds and leaves no process of the fake
server behind. A second case checks that a JSON-RPC error on `hover` exits 5.
"""

import os
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

DEADLINE = 1.0
GRACE = 0.5
CLIENT = Path(__file__).with_name("lsp_client.py")

HOLDER = """#!/bin/sh
sleep 60 &
echo $! > "$HOLDER_PIDS"
sleep 60
"""

ERRORING = """#!/usr/bin/env python3
import json, sys

def read():
    n = 0
    while (line := sys.stdin.buffer.readline()) not in (b"\\r\\n", b"\\n", b""):
        if line.lower().startswith(b"content-length"):
            n = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(n)) if n else None

def send(m):
    b = json.dumps(m).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\\r\\n\\r\\n" % len(b) + b)
    sys.stdout.buffer.flush()

while (m := read()) is not None:
    if m.get("id") is None:
        continue
    if m["method"] == "initialize":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"capabilities": {}}})
    else:
        send({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32603, "message": "boom"}})
"""


def fake(directory: Path, body: str) -> Path:
    """Write a fake `slopvac` that ignores its `lsp` argument."""
    path = directory / "slopvac"
    path.write_text(body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def run_client(binary: Path, env_extra: dict[str, str], actions: list[str]) -> tuple[int, float, str]:
    code = (
        "import sys, lsp_client as c; "
        f"c.TIMEOUT = c.SESSION_TIMEOUT = {DEADLINE}; "
        "sys.exit(c.run('.', sys.argv[1:]))"
    )
    env = {**os.environ, "SLOPVAC": str(binary), **env_extra}
    start = time.monotonic()
    done = subprocess.run(
        [sys.executable, "-c", code, *actions],
        cwd=CLIENT.parent,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    return done.returncode, time.monotonic() - start, done.stderr


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def main() -> int:
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        pids = directory / "pids"
        code, took, err = run_client(
            fake(directory, HOLDER), {"HOLDER_PIDS": str(pids)}, ["init"]
        )
        # Python start-up time counts in `took`; measure it and subtract it.
        base = time.monotonic()
        subprocess.run([sys.executable, "-c", "pass"], check=True)
        startup = time.monotonic() - base
        print(f"holder exit={code} took={took:.2f}s startup={startup:.2f}s")
        assert code == 3, (code, err)
        assert took - startup <= DEADLINE + GRACE, f"took {took:.2f}s"
        time.sleep(0.2)
        child = int(pids.read_text())
        assert not alive(child), "the child of the fake server still runs"

        code, took, err = run_client(
            fake(directory, ERRORING), {}, ["init", "hover=a.md:0:0"]
        )
        print(f"error-reply exit={code} stderr={err.strip()}")
        assert code == 5 and "boom" in err, (code, err)
    print("selftest ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
