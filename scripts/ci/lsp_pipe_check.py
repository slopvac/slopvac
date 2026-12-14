#!/usr/bin/env python3
"""Pipe every input of the minimised `lsp_wire` corpus into the installed `slopvac lsp`.

`docs/design/0003-release-validation.md` part 3 ("Boundaries") requires that the binary exits
0 or 1 within 10 seconds for each input, with no panic. The `lsp_wire` target reaches the
reader of `slopvac lsp` as a library; this script reaches the binary that ships, as the wheel
installs it.

For each regular file of the corpus the script runs `<binary> lsp` with the file on standard
input, in a scratch working directory with `HOME` and the XDG paths inside a scratch
directory, and with standard error captured. An input fails when:

  - the exit status is not in `--ok-exit-codes` (0 and 1 by default, as the spec says; a
    signal shows as a negative status);
  - the process still runs after the timeout (the script kills that exact process, then
    the process group it started);
  - standard error holds `panicked at`, whatever the exit status.

The script prints a summary, writes one JSON record per failure to `--json` when given, and
exits 1 when any input failed, 0 when none did, and 2 when it could not run (no binary, no
corpus, no inputs).

Usage: lsp_pipe_check.py --binary PATH --corpus DIR [--timeout 10] [--json OUT]
                         [--ok-exit-codes 0,1]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from pathlib import Path

DEFAULT_TIMEOUT = 10.0
OK_EXIT_CODES = (0, 1)
PANIC_MARKER = "panicked at"
# Bytes of standard error kept in a failure record.
STDERR_KEPT = 2000
# Seconds to wait for a killed process to be reaped.
REAP_WAIT = 5.0


@dataclass(frozen=True)
class Failure:
    """One input that broke the contract."""

    input: str
    sha256: str
    kind: str
    exit_code: int | None
    seconds: float
    stderr: str


def scratch_env(home: Path) -> dict[str, str]:
    """An environment whose home, config, cache and data paths lie inside `home`."""
    env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_DATA_HOME": str(home / ".local" / "share"),
        "XDG_STATE_HOME": str(home / ".local" / "state"),
        "TMPDIR": str(home),
        "SLOPVAC_OFFLINE": "1",
    }
    for name in ("PATH", "LANG", "LC_ALL"):
        if name in os.environ:
            env[name] = os.environ[name]
    return env


def kill_tree(process: subprocess.Popen[bytes]) -> None:
    """Kill the exact child, then the process group that it leads.

    The child starts in its own session, so its process group id is its pid, and a
    grandchild that it started dies with it.
    """
    process.kill()
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass
    try:
        process.wait(timeout=REAP_WAIT)
    except subprocess.TimeoutExpired:
        pass


def run_input(
    binary: Path,
    path: Path,
    timeout: float,
    home: Path,
    cwd: Path,
    ok_exit_codes: tuple[int, ...] = OK_EXIT_CODES,
) -> Failure | None:
    """Run the binary on one input. `None` when it kept the contract."""
    started = time.monotonic()
    with path.open("rb") as stdin:
        process = subprocess.Popen(
            [str(binary), "lsp"],
            stdin=stdin,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=cwd,
            env=scratch_env(home),
            start_new_session=True,
        )
        try:
            _, stderr = process.communicate(timeout=timeout)
            kind = ""
        except subprocess.TimeoutExpired:
            kill_tree(process)
            _, stderr = process.communicate()
            kind = "timeout"
    seconds = time.monotonic() - started
    text = stderr.decode("utf-8", errors="replace")
    if not kind and PANIC_MARKER in text:
        kind = "panic"
    if not kind and process.returncode not in ok_exit_codes:
        kind = "exit"
    if not kind:
        return None
    return Failure(
        input=str(path),
        sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
        kind=kind,
        exit_code=None if kind == "timeout" else process.returncode,
        seconds=round(seconds, 3),
        stderr=text[:STDERR_KEPT],
    )


def inputs(corpus: Path) -> list[Path]:
    """The regular files of the corpus, in name order, with symlinks left out."""
    return sorted(p for p in corpus.iterdir() if p.is_file() and not p.is_symlink())


def check(
    binary: Path,
    corpus: Path,
    timeout: float,
    ok_exit_codes: tuple[int, ...] = OK_EXIT_CODES,
) -> tuple[int, list[Failure]]:
    """Run every input. Returns the number of inputs and the failures."""
    files = inputs(corpus)
    failures: list[Failure] = []
    with tempfile.TemporaryDirectory(prefix="lsp-pipe-check-") as scratch:
        home = Path(scratch) / "home"
        cwd = Path(scratch) / "cwd"
        home.mkdir()
        cwd.mkdir()
        for path in files:
            failure = run_input(binary, path, timeout, home, cwd, ok_exit_codes)
            if failure is not None:
                failures.append(failure)
    return len(files), failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--binary", type=Path, required=True, help="the slopvac binary")
    parser.add_argument("--corpus", type=Path, required=True, help="the minimised corpus")
    parser.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT, help="seconds per input")
    parser.add_argument(
        "--ok-exit-codes",
        default="0,1",
        help="comma-separated exit statuses that pass (default 0,1, the spec's contract)",
    )
    parser.add_argument("--json", type=Path, help="write one JSON record per failure here")
    args = parser.parse_args(argv)
    try:
        ok_exit_codes = tuple(int(code) for code in args.ok_exit_codes.split(","))
    except ValueError:
        parser.error("--ok-exit-codes takes integers separated by commas")

    if not (args.binary.is_file() and os.access(args.binary, os.X_OK)):
        print(f"::error::not an executable file: {args.binary}", file=sys.stderr)
        return 2
    if not args.corpus.is_dir():
        print(f"::error::not a directory: {args.corpus}", file=sys.stderr)
        return 2
    total, failures = check(args.binary.resolve(), args.corpus, args.timeout, ok_exit_codes)
    if total == 0:
        print(f"::error::no input files in {args.corpus}", file=sys.stderr)
        return 2
    if args.json is not None:
        args.json.write_text(
            "".join(json.dumps(asdict(f), sort_keys=True) + "\n" for f in failures),
            encoding="utf-8",
        )
    for failure in failures:
        code = "" if failure.exit_code is None else f" exit {failure.exit_code}"
        print(f"FAIL {failure.kind}{code} {failure.input} sha256={failure.sha256[:12]}")
    print(f"{total} inputs, {len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
