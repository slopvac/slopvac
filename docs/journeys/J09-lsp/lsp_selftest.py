"""Check that `lsp_client.py` returns soon after its deadline.

Usage: python3 lsp_selftest.py

A fake server starts a child that inherits every pipe and sleeps, then sleeps
itself. The client gets a short deadline. The test fails unless the client
exits 3 within DEADLINE + GRACE seconds, counted from the start of the Python
process, and leaves no process of the fake server behind. A second case checks
that a JSON-RPC error on `hover` exits 5, and a third that a `codeAction`
result that is not null or a list exits 5. Every Python child runs with
PYTHONDONTWRITEBYTECODE=1, and the test fails when a `__pycache__` directory
appears in the checkout.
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


SHAPED = ERRORING.replace(
    '"error": {"code": -32603, "message": "boom"}', '"result": False'
)


def pycaches() -> set[str]:
    """Return every `__pycache__` directory in the checkout."""
    root = Path(__file__).resolve().parents[3]
    found: set[str] = set()
    for here, names, _ in os.walk(root):
        names[:] = [n for n in names if n not in (".git", "target", "node_modules")]
        found.update(os.path.join(here, n) for n in names if n == "__pycache__")
    return found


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
    env = {
        **os.environ,
        "SLOPVAC": str(binary),
        "PYTHONDONTWRITEBYTECODE": "1",
        **env_extra,
    }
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
    before = pycaches()
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        pids = directory / "pids"
        code, took, err = run_client(
            fake(directory, HOLDER), {"HOLDER_PIDS": str(pids)}, ["init"]
        )
        # `took` runs from the start of the Python process, start-up included.
        print(f"holder exit={code} took={took:.2f}s limit={DEADLINE + GRACE:.2f}s")
        assert code == 3, (code, err)
        assert took <= DEADLINE + GRACE, f"took {took:.2f}s"
        time.sleep(0.2)
        child = int(pids.read_text())
        assert not alive(child), "the child of the fake server still runs"

        code, took, err = run_client(
            fake(directory, ERRORING), {}, ["init", "hover=a.md:0:0"]
        )
        print(f"error-reply exit={code} stderr={err.strip()}")
        assert code == 5 and "boom" in err, (code, err)

        code, took, err = run_client(
            fake(directory, SHAPED), {}, ["init", "action=a.md:0:0"]
        )
        print(f"bad-result exit={code} stderr={err.strip()}")
        assert code == 5 and "null or a list" in err, (code, err)
        # `await` returns when the server exits on a header alone, standard input still open.
        code, took, err = run_client(
            fake(directory, "#!/bin/sh\nIFS= read -r line\nexit 2\n"),
            {},
            ["raw=Content-Length: 9\\r\\n\\r\\n", "await"],
        )
        print(f"await-exits exit={code} took={took:.2f}s")
        assert code == 0 and took < DEADLINE, (code, took, err)

        # A server that waits for a body or for end of input is a timeout, exit 3.
        code, took, err = run_client(
            fake(directory, "#!/bin/sh\nsleep 60\n"),
            {},
            ["raw=Content-Length: 9\\r\\n\\r\\n", "await"],
        )
        print(f"await-waits exit={code}")
        assert code == 3, (code, err)
    created = pycaches() - before
    print(f"pycache created={sorted(created)}")
    assert not created, f"bytecode written: {sorted(created)}"
    print("selftest ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
