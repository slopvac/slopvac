"""Run commands so that nothing they start outlives the call.

`subprocess.run(timeout=...)` kills only the direct child. A wrapper that spawns
another process (the model adapter spawns `opencode`) would leave that process
running. Two modes cover this:

- `own_group=True` (the harness): the command starts a new session and becomes
  the leader of its own process group. The harness waits for the leader to exit
  WITHOUT reaping it, signals the group, and only then reaps. An unreaped leader
  keeps its pid and group id reserved, so a recycled pid cannot receive the
  signal.
- `own_group=False` (the adapter): the command stays in the caller's group, so
  the harness's group kill reaches it too. The adapter kills the command's
  descendants itself on a timeout.
"""

from __future__ import annotations

import json
import math
import os
import re
import signal
import subprocess
import threading
import time
from collections import Counter
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

# The adapter must give up before the harness does, so the adapter can report why.
# The credential wait (330s), one credential export (60s) and the model call (500s)
# must stay below the harness limit.
ADAPTER_TIMEOUT = 500
OUTER_TIMEOUT = 900
CREDENTIAL_EXIT = 77
"""Exit code of a model adapter that could not get usable credentials. `label judge`
reads it as a credential outage and stops the run with exit 2."""
POLL_SECONDS = 0.02
# A model command that redacts its own stdout can still hand the harness the reply as
# the model wrote it: `run_group(original_channel=True)` passes it the write end of a
# pipe and names that descriptor in this variable. The reply crosses the pipe only, so
# the scorer reads it in memory and nothing writes it to a file, a log or stdout.
ORIGINAL_FD_ENV = "SLOPVAC_ORIGINAL_FD"


class GroupResult(subprocess.CompletedProcess):
    """A finished command; `original` is what it wrote to `ORIGINAL_FD_ENV`, if asked."""

    original: str | None = None


class UnsupportedPlatform(RuntimeError):
    """The interpreter lacks the wait call the no-reap guarantee depends on."""


def require_noreap_wait() -> None:
    """Fail before any spawn when `os.waitid` is missing.

    macOS gained `os.waitid` in Python 3.13. Without it nothing here can wait for
    a leader without reaping it, and falling back to `wait` or `poll` would free
    the pid and group id before the group kill. So the harness refuses to run.
    """
    if not hasattr(os, "waitid"):
        raise UnsupportedPlatform(
            "evals need os.waitid to wait without reaping the child, and this "
            "Python lacks it (on macOS it needs Python 3.13 or later); "
            "run evals on Python 3.13 or later"
        )


def _wait_exit_noreap(pid: int, timeout: float) -> None:
    """Block until child `pid` has exited, leaving it unreaped. Raises TimeoutExpired."""
    deadline = time.monotonic() + timeout
    while True:
        if os.waitid(os.P_PID, pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None:
            return
        if time.monotonic() >= deadline:
            raise subprocess.TimeoutExpired(str(pid), timeout)
        time.sleep(POLL_SECONDS)


def _kill_group(pgid: int) -> None:
    try:
        os.killpg(pgid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def descendants(pid: int) -> list[int]:
    """Pids below `pid`, deepest first, from the process table."""
    table = subprocess.run(
        ["ps", "-axo", "pid=,ppid="], capture_output=True, text=True, check=False
    ).stdout
    children: dict[int, list[int]] = {}
    for line in table.splitlines():
        parts = line.split()
        if len(parts) == 2:
            children.setdefault(int(parts[1]), []).append(int(parts[0]))
    found: list[int] = []
    stack = [pid]
    while stack:
        for child in children.get(stack.pop(), []):
            found.append(child)
            stack.append(child)
    return list(reversed(found))


def kill_descendants(pid: int) -> None:
    for child in descendants(pid):
        try:
            os.kill(child, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass


class LiveGroups:
    """The process groups a run has started, so an interrupt can kill them all.

    `cancel` sets a flag and kills every registered group. A group registered
    after that dies at once. A group leaves the registry BEFORE its leader is
    reaped, so a recycled pid is never signalled.
    """

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pgids: set[int] = set()
        self.cancelled = threading.Event()

    def add(self, pgid: int) -> None:
        with self._lock:
            self._pgids.add(pgid)
            if self.cancelled.is_set():
                _kill_group(pgid)

    def discard(self, pgid: int) -> None:
        with self._lock:
            self._pgids.discard(pgid)

    def cancel(self) -> None:
        with self._lock:
            self.cancelled.set()
            for pgid in self._pgids:
                _kill_group(pgid)


class OutputDecodeError(UnicodeDecodeError):
    """Stdout was not valid UTF-8. Keeps the exit status and the decoded stderr."""

    def __init__(self, cause: UnicodeDecodeError, returncode: int, stderr: str) -> None:
        super().__init__(*cause.args)
        self.returncode = returncode
        self.stderr = stderr


def run_group(
    argv: Sequence[str],
    *,
    input: str | None = None,
    timeout: float,
    cwd: str | Path | None = None,
    env: Mapping[str, str] | None = None,
    own_group: bool = True,
    live: LiveGroups | None = None,
    original_channel: bool = False,
) -> GroupResult:
    """Like `subprocess.run(capture_output=True, text=True)`, with cleanup.

    The command's own exit ends the wait, not the closing of its pipes, so a
    leftover child that holds a pipe cannot stall the call. Raises
    `subprocess.TimeoutExpired` once everything is dead. An interrupt also cleans
    up before it propagates. Stdout must be valid UTF-8 (`OutputDecodeError`, a
    `UnicodeDecodeError` that carries the exit status and stderr, otherwise); stderr
    is decoded with replacement characters.

    With `original_channel`, the command also gets the write end of a pipe, named
    by `ORIGINAL_FD_ENV`, and the result's `original` holds what it wrote there
    (see `ORIGINAL_FD_ENV`).
    """
    require_noreap_wait()
    pass_fds: tuple[int, ...] = ()
    reader_fd = None
    if original_channel:
        reader_fd, writer_fd = os.pipe()
        pass_fds = (writer_fd,)
        env = {**(os.environ if env is None else env), ORIGINAL_FD_ENV: str(writer_fd)}
    try:
        proc = subprocess.Popen(
            list(argv),
            stdin=subprocess.PIPE if input is not None else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            cwd=cwd,
            env=None if env is None else dict(env),
            start_new_session=own_group,
            pass_fds=pass_fds,
        )
    except BaseException:
        if reader_fd is not None:
            os.close(reader_fd)
        raise
    finally:
        for fd in pass_fds:
            os.close(fd)
    if live is not None and own_group:
        live.add(proc.pid)
    out: list[str] = []
    err: list[str] = []
    original: list[str] = []
    failures: list[BaseException] = []

    def read(stream: Any, sink: list[str]) -> None:
        try:
            sink.append(stream.read())
        except Exception as exc:  # e.g. UnicodeDecodeError; re-raised in the caller
            failures.append(exc)

    def read_lossy(stream: Any, sink: list[str]) -> None:
        # Stderr is diagnostic: bad bytes must not hide the exit status.
        try:
            sink.append(stream.buffer.read().decode("utf-8", errors="replace"))
        except Exception as exc:
            failures.append(exc)

    threads = [
        threading.Thread(target=read, args=(proc.stdout, out), daemon=True),
        threading.Thread(target=read_lossy, args=(proc.stderr, err), daemon=True),
    ]
    if reader_fd is not None:
        stream = open(reader_fd, encoding="utf-8")

        def read_original() -> None:
            with stream:
                read(stream, original)

        threads.append(threading.Thread(target=read_original, daemon=True))
    if input is not None:
        threads.append(threading.Thread(target=_feed, args=(proc, input), daemon=True))
    for thread in threads:
        thread.start()

    def cleanup() -> None:
        if own_group:
            _kill_group(proc.pid)  # the leader is still unreaped here
        else:
            kill_descendants(proc.pid)
            proc.kill()
        if live is not None:
            live.discard(proc.pid)
        proc.wait()
        for thread in threads:
            thread.join(timeout=5)

    try:
        _wait_exit_noreap(proc.pid, timeout)
    except BaseException as exc:
        cleanup()
        if isinstance(exc, subprocess.TimeoutExpired):
            # Carry what the command flushed before the kill.
            raise subprocess.TimeoutExpired(
                exc.cmd, exc.timeout, stderr="".join(err)
            ) from None
        raise
    if own_group:
        # Anything the command left behind dies with it, which also closes the
        # pipes the reader threads wait on.
        _kill_group(proc.pid)
    if live is not None:
        live.discard(proc.pid)
    proc.wait()
    for thread in threads:
        thread.join(timeout=5)
    if failures:
        first = failures[0]
        if isinstance(first, UnicodeDecodeError):
            raise OutputDecodeError(first, proc.returncode, "".join(err)) from None
        raise first
    result = GroupResult(list(argv), proc.returncode, "".join(out), "".join(err))
    result.original = "".join(original) if reader_fd is not None else None
    return result


def _feed(proc: subprocess.Popen, text: str) -> None:
    stdin = proc.stdin
    if stdin is None:
        return
    try:
        stdin.write(text)
        stdin.close()
    except (BrokenPipeError, ValueError, OSError):
        pass


# A fixed list of credential field names, matched case-insensitively. Snake, kebab,
# camel and Pascal case all fit one pattern (`access_token`, `accessToken`,
# `AccessToken`), and an `aws` prefix is allowed. The name must be the whole field,
# so `max_tokens`, `token_budget` and `tokens` are ordinary settings, not secrets.
_CREDENTIAL_WORDS = (
    r"(?:(?:access|refresh|id|session)[_-]?token|token"
    r"|secret[_-]?access[_-]?key|secret|password|api[_-]?key|authorization)"
)
CREDENTIAL_NAME = rf"(?:aws[_-]?)?{_CREDENTIAL_WORDS}(?![A-Za-z0-9_-])"


# `name = value` or `"name": "value"`, with the quotes and spacing of JSON, env files
# and headers. Only the value is replaced; the name, the separator and the quotes
# stay, so the shape of the text (and its word count) does not change. The value is
# a quoted string (escaped quotes included, or cut off by the end of the line), an
# auth scheme and its token, or a bare run up to a delimiter, however short.
def _structured_re(scheme_gap: str) -> re.Pattern[str]:
    return re.compile(
        rf"""(?ix)
    (?P<head>(?P<q>["']?)(?<![A-Za-z0-9_]){CREDENTIAL_NAME}(?P=q)\s*[:=]\s*)
    (?P<val>"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'
        |"[^\n]*|'[^\n]*
        |(?P<scheme>(?:bearer|basic|token){scheme_gap})[^\s,;&}}\]"']+
        |[^\s,;&}}\]"']+)"""
    )


# Policy 1 lets a scheme and its value sit on different lines (`\s+`); policy 2 keeps
# them on one line, and redacts an `Authorization` header first (`HEADER_RE`).
STRUCTURED_RE_V1 = _structured_re(r"\s+")
STRUCTURED_RE = _structured_re(r"[ \t]+")
# An `Authorization:` or `Proxy-Authorization:` header, any scheme. The whole value
# goes, with the indented lines it wraps onto, up to a quote that closes it. It
# becomes one placeholder on the header's line. A `Bearer`, `Basic` or `token` scheme
# stays in front of it, as `STRUCTURED_RE` writes it, so a second pass leaves the
# result as it is.
HEADER_RE = re.compile(
    r"""(?ix)
    (?P<head>(?<![A-Za-z0-9_-])(?:proxy-)?authorization[ \t]*:[ \t]*)
    (?P<val>[^\r\n"']*(?:\r?\n[ \t]+[^\r\n"']*)*)"""
)
_SCHEME_RE = re.compile(r"(?i)(bearer|basic|token)(?![^\s])")


def _replace_header(match: re.Match[str]) -> str:
    value = match["val"].strip()
    if not value:
        return match[0]
    scheme = _SCHEME_RE.match(value)
    return match["head"] + (scheme[1] + " " if scheme else "") + _PLACEHOLDER


PEM_RE = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
    re.DOTALL,
)
_PLACEHOLDER = "<redacted>"
# Vendor key formats that carry a fixed prefix, so no field name is needed. Each
# prefix is followed by a long run of the vendor's alphabet, which keeps prose such
# as `sk-learn` or `ghp` alone.
VENDOR_KEY_RE = re.compile(
    r"""(?x)(?<![A-Za-z0-9_-])(?:
        gh[pousr]_[A-Za-z0-9]{30,}
        |github_pat_[A-Za-z0-9_]{30,}
        |glpat-[A-Za-z0-9_-]{16,}
        |xox[abposr]-[A-Za-z0-9-]{10,}
        |sk-(?:proj-|ant-)?[A-Za-z0-9_-]{20,}
        |[sr]k_(?:live|test)_[A-Za-z0-9]{16,}
        |AIza[A-Za-z0-9_-]{35}
        |npm_[A-Za-z0-9]{36}
        |eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+
    )(?![A-Za-z0-9_-])"""
)
# `Bearer value` with no field name before it, e.g. in prose or a log line. The value
# must look like a token (16+ characters with a digit, or 24+) so `bearer of bad news`
# and `Bearer abc123def` stay. A value never ends in a period, so a sentence keeps its
# full stop, and the length and digit tests read the value without it. A path (see
# `_path_shaped`) is left alone.
BARE_BEARER_RE = re.compile(
    r"(?i)\b(bearer[ \t]+)(?P<val>[A-Za-z0-9._~+/=-]*[A-Za-z0-9_~+/=-])"
)
# `./x`, `../x`, `/x`, `~/x`, or a value with a path separator and a file extension.
_PATH_START = ("./", "../", "/", "~/")
_EXTENSION_RE = re.compile(r"\.[A-Za-z0-9]{1,16}\Z")


def _path_shaped(value: str) -> bool:
    return value.startswith(_PATH_START) or (
        "/" in value and _EXTENSION_RE.search(value) is not None
    )


def _replace_bare_bearer(match: re.Match[str]) -> str:
    value = match["val"]
    token_like = len(value) >= 24 or (
        len(value) >= 16 and any(c.isdigit() for c in value)
    )
    if not token_like or _path_shaped(value):
        return match[0]
    return match[1] + _PLACEHOLDER


# A random-looking value in credential context: the field name ends in key, token,
# secret or password (`client_secret`, `my_key`) and a `=` or `:` follows. Only then is
# the value judged by shape, so Base64 fixtures and digests elsewhere are never touched.
# A trailing sentence period is not part of the value. A name starts only where a
# run of name characters starts, so each candidate is scanned once and the cost stays
# linear in dotted or hyphenated text.
_CONTEXT_RUN_RE = re.compile(
    r"""(?ix)
    (?P<head>(?<![\w.-])[\w.-]*(?:api[_-]?key|key|token|secret|password|passwd)["']?
        [ \t]*[:=][ \t]*["']?)
    (?P<run>[A-Za-z0-9+/_-]{20,}={0,2})(?![A-Za-z0-9+/_=-])"""
)
ENTROPY_BITS = 3.8
_HEX_RE = re.compile(r"[0-9a-f]+", re.IGNORECASE)


def _entropy(value: str) -> float:
    counts = Counter(value)
    return -sum(n / len(value) * math.log2(n / len(value)) for n in counts.values())


def _replace_random_run(match: re.Match[str]) -> str:
    run = match["run"]
    mixed = (
        any(c.isdigit() for c in run)
        and any(c.isupper() for c in run)
        and any(c.islower() for c in run)
    )
    random_like = mixed and not _HEX_RE.fullmatch(run) and _entropy(run) >= ENTROPY_BITS
    return match["head"] + _PLACEHOLDER if random_like else match[0]


def _replace_value(match: re.Match[str]) -> str:
    value = match["val"]
    if value[0] in "\"'":
        closed = len(value) > 1 and value[-1] == value[0]
        return match["head"] + value[0] + _PLACEHOLDER + (value[0] if closed else "")
    return match["head"] + (match["scheme"] or "") + _PLACEHOLDER


# Policy 2 replaces a credential field whose value is a whole JSON object
# (`"access_token": {...}`, with nothing after it in the field) by the JSON string
# `"<redacted>"`, so the document stays valid and no part of the object survives. Any
# other value, `API_KEY={...` and an object with text after it included, is redacted
# as policy 1 does. A second pass leaves the result as it is. Policy 1 is frozen.
_FIELD_END_RE = re.compile(r"[ \t]*(?:[,}\]\r\n]|\Z)")


def _object_end(match: re.Match[str]) -> int | None:
    """Where the JSON object in `match`'s value ends, or None for any other value."""
    if not match["val"].startswith("{"):
        return None
    try:
        value, end = json.JSONDecoder().raw_decode(match.string, match.start("val"))
    except ValueError:
        return None
    if not isinstance(value, dict) or not _FIELD_END_RE.match(match.string, end):
        return None
    return end


def _redact_structured_v2(text: str) -> str:
    parts: list[str] = []
    pos = 0
    while (match := STRUCTURED_RE.search(text, pos)) is not None:
        parts.append(text[pos : match.start()])
        end = _object_end(match)
        if end is None:
            parts.append(_replace_value(match))
            pos = match.end()
        else:
            parts.append(f'{match["head"]}"{_PLACEHOLDER}"')
            pos = end
    parts.append(text[pos:])
    return "".join(parts)


# The redaction policy is part of a journal's identity: a stored answer is redacted
# again on resume, and the review prompt (so its job id) is built from the result.
# Policy 1 is the original rules; a journal that names no policy uses it.
REDACTION_POLICY = 2
REDACTION_POLICIES = (1, 2)


def known_policy(policy: object) -> bool:
    """An int (never a bool, which Python counts as 0 or 1) in `REDACTION_POLICIES`."""
    return (
        isinstance(policy, int)
        and not isinstance(policy, bool)
        and policy in REDACTION_POLICIES
    )


def redact_credentials(text: str, policy: int = REDACTION_POLICY) -> str:
    """Remove credentials only: key ids, private keys and `name: value` secrets.

    Ordinary text, paths and long words stay as they are, so it is safe to run over
    a model answer that is stored and later rescored. `policy` picks the rule set;
    see `REDACTION_POLICY`.
    """
    if not known_policy(policy):
        raise ValueError(f"unknown redaction policy {policy!r}")
    text = PEM_RE.sub("<private-key>", text)
    text = re.sub(r"\b(?:AKIA|ASIA)[A-Z0-9]{12,}\b", "<key>", text)
    if policy == 1:
        return STRUCTURED_RE_V1.sub(_replace_value, text)
    text = VENDOR_KEY_RE.sub("<key>", text)
    text = HEADER_RE.sub(_replace_header, text)
    text = _redact_structured_v2(text)
    text = BARE_BEARER_RE.sub(_replace_bare_bearer, text)
    return _CONTEXT_RUN_RE.sub(_replace_random_run, text)


def redact(text: str) -> str:
    """Remove paths and token-like strings before text is printed or stored."""
    text = redact_credentials(text)
    text = re.sub(r"/(?:Users|home)/[^\s'\"]+", "<path>", text)
    text = re.sub(r"/(?:private/)?var/folders/[^\s'\"]+", "<path>", text)
    text = re.sub(r"\b(?:AKIA|ASIA)[A-Z0-9]{12,}\b", "<key>", text)
    text = re.sub(
        r"(?i)\b(bearer|token|secret|password|api[_-]?key)\b\s*[=:]?\s*\S+",
        r"\1 <redacted>",
        text,
    )
    return re.sub(r"\b[A-Za-z0-9+/_-]{32,}={0,2}", "<redacted>", text)


# --- token usage side channel --------------------------------------------------------
#
# The adapter keeps stdout for the answer alone. It reports token usage as the
# LAST stderr line: USAGE_PREFIX, then a JSON object of non-negative integers.
# Only that last non-empty line counts. The adapter folds every diagnostic onto one
# line (`one_line`), so error text cannot start a line of its own and pose as usage.

USAGE_PREFIX = "slopvac-usage "
USAGE_KEYS = ("input", "output", "reasoning", "cache_read", "cache_write")


def format_usage_line(usage: Mapping[str, int]) -> str:
    return USAGE_PREFIX + json.dumps(dict(usage), sort_keys=True)


def one_line(text: str) -> str:
    """Fold every line break and control character to a space."""
    return re.sub(r"[\x00-\x1f\x7f\u2028\u2029\x85]+", " ", text)


def parse_usage_line(stderr: str) -> dict[str, int] | None:
    """The usage from the last non-empty line of `stderr`, if it is a usage line."""
    lines = [line for line in stderr.splitlines() if line.strip()]
    if not lines or not lines[-1].startswith(USAGE_PREFIX):
        return None
    try:
        data = json.loads(lines[-1].removeprefix(USAGE_PREFIX))
    except (ValueError, RecursionError):  # bad JSON, a huge integer, or deep nesting
        return None
    if not isinstance(data, dict):
        return None
    usage = {
        key: value
        for key, value in data.items()
        if key in USAGE_KEYS
        and isinstance(value, int)
        and not isinstance(value, bool)
        and value >= 0
    }
    return usage or None


def strip_usage_lines(stderr: str) -> str:
    return "\n".join(
        line for line in stderr.splitlines() if not line.startswith(USAGE_PREFIX)
    )


def sum_usage(parts: Sequence[Mapping[str, int] | None]) -> dict[str, int] | None:
    """Add usage over several invocations. One missing report makes the total unknown."""
    if not parts:
        return None
    total: dict[str, int] = {}
    for part in parts:
        if part is None:
            return None
        for key, value in part.items():
            total[key] = total.get(key, 0) + value
    return total
