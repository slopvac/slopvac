#!/usr/bin/env python3
"""Pipe every input of the minimised `lsp_wire` corpus into the installed `slopvac lsp`.

`docs/design/0003-release-validation.md` part 3 ("Boundaries") requires that the binary exits
0, 1 or 2 within 10 seconds for each input, with no panic or signal. The `lsp_wire` target
reaches the reader of `slopvac lsp` as a library; this script reaches the binary that ships,
as the wheel installs it.

For each regular file of the corpus the script runs `<binary> lsp` with the file on standard
input, in a fresh scratch directory that is its working directory and holds its `HOME` and
XDG paths, with `SLOPVAC_OFFLINE=1`, and with standard error captured. The corpus bytes reach
the binary unchanged, so a document uri in an input can name any path. The binary
canonicalises document paths and discovers host configuration, so an input could make it read
host files. The sandbox contains that.

Sandbox (`--sandbox`, default `bwrap`): on Linux each input runs under bubblewrap, with the
host read-only, `/tmp` and the real home directory hidden behind empty tmpfs mounts, only the
scratch directory writable, no network and its own process ids. If `bwrap` cannot build a
sandbox (it is missing, or user namespaces are off), the script exits 2 and names the cause.
It never falls back on its own. `--sandbox none` runs the binary unsandboxed, prints a warning
on standard error and exists for the stub tests on macOS.

An input fails when:

  - the exit status is not in `--ok-exit-codes` (0, 1 and 2 by default; a signal shows as a
    negative status and always fails);
  - the process still runs after the timeout (the script kills that exact process, then
    the process group it started, drains its pipes for a bounded time and closes them);
  - standard error holds `panicked at`, whatever the exit status.

The script prints a summary, writes one JSON record per failure to `--json` when given, and
exits 1 when any input failed, 0 when none did, and 2 when it could not run (no binary, no
corpus, no inputs, no usable sandbox).

Usage: lsp_pipe_check.py --binary PATH --corpus DIR [--timeout 10] [--json OUT]
                         [--ok-exit-codes 0,1,2] [--sandbox {bwrap,none}]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pwd
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from pathlib import Path

DEFAULT_TIMEOUT = 10.0
OK_EXIT_CODES = (0, 1, 2)
PANIC_MARKER = "panicked at"
# Bytes of standard error kept in a failure record.
STDERR_KEPT = 2000
# Seconds to wait for a killed process to be reaped.
REAP_WAIT = 5.0
# Seconds to drain the pipes of a killed process. A descendant outside the killed group can
# keep a pipe open for good, so the wait is bounded and the script closes the pipes itself.
DRAIN_WAIT = 5.0
SANDBOXES = ("bwrap", "none")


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


class SandboxError(Exception):
    """The sandbox cannot be built here. The message names the cause."""


def real_home() -> Path:
    """The home directory of the user, from the account database when `HOME` is unset."""
    return Path(os.environ.get("HOME") or pwd.getpwuid(os.getuid()).pw_dir).resolve()


def bwrap_command(binary: Path, case: Path, home: Path, command: list[str]) -> list[str]:
    """The `bwrap` command line that runs `command` for one input.

    The host is read-only. `/tmp` and the real home directory `home` are empty tmpfs mounts, so
    a document path cannot reach host files there. The binary and the case directory are
    bound back after them, because either may live under those mounts. The case directory
    is the one writable path, with no network and a private pid namespace, and the sandbox
    dies with the script.
    """
    argv = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]
    argv += ["--tmpfs", "/tmp"]
    if str(home) != "/":
        argv += ["--tmpfs", str(home)]
    argv += ["--ro-bind", str(binary), str(binary), "--bind", str(case), str(case)]
    argv += ["--unshare-net", "--unshare-pid", "--die-with-parent", "--chdir", str(case)]
    return [*argv, "--", *command]


def probe_sandbox() -> None:
    """Build one sandbox that runs `true`. Raises `SandboxError` naming why it cannot."""
    if shutil.which("bwrap") is None:
        raise SandboxError(
            "bwrap is not on PATH; install bubblewrap or pass --sandbox none"
        )
    true = shutil.which("true") or "/usr/bin/true"
    with tempfile.TemporaryDirectory(prefix="lsp-pipe-probe-") as scratch:
        case = Path(scratch).resolve()
        argv = bwrap_command(Path(true).resolve(), case, real_home(), [true])
        try:
            done = subprocess.run(
                argv, capture_output=True, timeout=REAP_WAIT * 2, check=False
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            raise SandboxError(f"bwrap did not run: {error}") from error
    if done.returncode != 0:
        why = done.stderr.decode("utf-8", errors="replace").strip().splitlines()
        raise SandboxError(
            f"bwrap cannot build a sandbox (exit {done.returncode}): "
            f"{why[0] if why else 'no message'}"
        )


def drain(process: subprocess.Popen[bytes]) -> tuple[bytes, bool]:
    """Read what a killed process left on its pipes, for at most `DRAIN_WAIT` seconds.

    Returns the standard error and whether the drain finished. When a descendant that left the
    killed group holds a pipe open, the drain does not finish: the pipes are closed here.
    """
    try:
        _, stderr = process.communicate(timeout=DRAIN_WAIT)
        return stderr, True
    except subprocess.TimeoutExpired as expired:
        partial = expired.stderr if isinstance(expired.stderr, bytes) else b""
        for pipe in (process.stdout, process.stderr):
            if pipe is not None:
                pipe.close()
        return partial, False


def run_input(
    binary: Path,
    path: Path,
    timeout: float,
    case: Path,
    ok_exit_codes: tuple[int, ...] = OK_EXIT_CODES,
    sandbox: str = "bwrap",
) -> Failure | None:
    """Run the binary on one input in the directory `case`. `None` when it kept the contract."""
    home = case / "home"
    home.mkdir()
    command = [str(binary), "lsp"]
    if sandbox == "bwrap":
        command = bwrap_command(binary, case, real_home(), command)
    started = time.monotonic()
    with path.open("rb") as stdin:
        process = subprocess.Popen(
            command,
            stdin=stdin,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=case,
            env=scratch_env(home),
            start_new_session=True,
        )
        try:
            _, stderr = process.communicate(timeout=timeout)
            kind = ""
        except subprocess.TimeoutExpired:
            kill_tree(process)
            stderr, _ = drain(process)
            kind = "timeout"
    seconds = time.monotonic() - started
    text = stderr.decode("utf-8", errors="replace")
    if not kind and PANIC_MARKER in text:
        kind = "panic"
    if not kind and (process.returncode < 0 or process.returncode not in ok_exit_codes):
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
    sandbox: str = "bwrap",
) -> tuple[int, list[Failure]]:
    """Run every input, each in a fresh case directory. Returns the input count and failures."""
    files = inputs(corpus)
    failures: list[Failure] = []
    with tempfile.TemporaryDirectory(prefix="lsp-pipe-check-") as scratch:
        for number, path in enumerate(files):
            case = Path(scratch).resolve() / f"case-{number}"
            case.mkdir()
            failure = run_input(binary, path, timeout, case, ok_exit_codes, sandbox)
            if failure is not None:
                failures.append(failure)
    return len(files), failures


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--binary", type=Path, required=True, help="the slopvac binary")
    parser.add_argument("--corpus", type=Path, required=True, help="the minimised corpus")
    parser.add_argument(
        "--timeout", type=float, default=DEFAULT_TIMEOUT, help="seconds per input"
    )
    parser.add_argument(
        "--ok-exit-codes",
        default=",".join(str(code) for code in OK_EXIT_CODES),
        help="comma-separated exit statuses that pass (default 0,1,2, the spec's contract); "
        "a signal always fails",
    )
    parser.add_argument(
        "--sandbox",
        choices=SANDBOXES,
        default="bwrap",
        help="bwrap (default) runs each input under bubblewrap and exits 2 when it cannot; "
        "none runs the binary as it is and exists for the stub tests",
    )
    parser.add_argument(
        "--json", type=Path, help="write one JSON record per failure here"
    )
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
    if args.sandbox == "bwrap":
        try:
            probe_sandbox()
        except SandboxError as error:
            print(f"::error::{error}", file=sys.stderr)
            return 2
    else:
        print(
            "::warning::--sandbox none: the binary runs unsandboxed and a corpus input can "
            "make it read host files; use it for stub tests only",
            file=sys.stderr,
        )
    total, failures = check(
        args.binary.resolve(), args.corpus, args.timeout, ok_exit_codes, args.sandbox
    )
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
