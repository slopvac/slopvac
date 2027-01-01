#!/usr/bin/env python3
"""Entry points for the slopvac 3.0 composite GitHub Action (action.yml).

``resolve-targets``  write the files to lint: the ``paths`` input or changed prose.
``sync``      run ``slopvac plugins sync`` when the project has a plugin lockfile.
``lint``      run the binary once per report format and keep its gate exit code.
``report``    post the rdjsonl findings with reviewdog; never gates the job.
``install``   install slopvac: the pinned ``version`` input, or the latest stable
              release pinned to its exact version and PyPI sha256 hashes.

The binary renders every format itself; this script never reformats findings.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from pathlib import Path
from typing import Any

REVIEW = "github-pr-review"
PR_ANNOTATIONS = "github-pr-annotations"
CHECK = "github-check"
NONE = "none"

# Exit codes of the binary. Only FINDINGS is a verdict that a caller may soften.
OK = 0
FINDINGS = 1
INCOMPLETE = 2

LOCKFILE = ".slopvac/plugins.lock"

# The JSON summary key of each summary output, by output name.
_SUMMARY_KEYS = {
    "score": "score",
    "findings": "findings",
    "errors": "errors",
    "warnings": "warnings",
    "suggestions": "suggestions",
    "passed": "passed",
    "documents": "documents",
    "words": "words",
    "per-100-words": "per_100_words",
}


class ActionError(RuntimeError):
    """Raised for an action failure that should produce exit code 2."""


def _write_paths(paths_file: Path, paths: list[str]) -> None:
    paths_file.parent.mkdir(parents=True, exist_ok=True)
    paths_file.write_bytes(b"".join(path.encode() + b"\0" for path in paths))


def _read_paths(paths_file: Path) -> list[str]:
    try:
        content = paths_file.read_bytes()
    except OSError as exc:
        raise ActionError(f"could not read target path list {paths_file}: {exc}") from exc
    if not content:
        return []
    if not content.endswith(b"\0"):
        raise ActionError(f"target path list is not NUL-terminated: {paths_file}")
    return [path.decode() for path in content.rstrip(b"\0").split(b"\0") if path]


def parse_input_paths(value: str) -> list[str]:
    """Parse the action's space-separated input with shell-style quoting.

    Quoting is required for a path containing spaces (for example,
    ``"docs/release notes.md"``); shlex keeps that path as one argv item.
    """
    try:
        return shlex.split(value, comments=False, posix=True)
    except ValueError as exc:
        raise ActionError(f"invalid paths input: {exc}") from exc


# Probes read only what the clone holds. In a partial clone, git otherwise
# fetches a missing object from the promisor remote, which would fetch the
# untrusted pull request head. Only git 2.45 and later honour this variable
# and --no-lazy-fetch, so _lookup_guard refuses older git on a partial clone.
def _local_only_env() -> dict[str, str]:
    return {**os.environ, "GIT_NO_LAZY_FETCH": "1"}


def _git_ok(*args: str) -> bool:
    done = subprocess.run(
        ["git", *args],
        check=False,
        env=_local_only_env(),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return done.returncode == 0


def _git_out(*args: str) -> str | None:
    done = subprocess.run(
        ["git", *args],
        check=False,
        capture_output=True,
        text=True,
        env=_local_only_env(),
    )
    return done.stdout.strip() if done.returncode == 0 else None


_HISTORY_HINT = (
    "Set fetch-depth: 0 on actions/checkout, check out the base repository "
    "with credentials, or set changed-files-only: false."
)


_NO_LAZY_FETCH_GIT = (2, 45)


def _git_version_text() -> str:
    done = subprocess.run(
        ["git", "--version"], check=False, capture_output=True, text=True
    )
    return done.stdout.strip() if done.returncode == 0 else ""


def _git_version(text: str) -> tuple[int, int]:
    """Parse ``git version 2.45.1.windows.1``; unparseable counts as (0, 0)."""
    found = re.match(r"git version (\d+)\.(\d+)", text)
    return (int(found[1]), int(found[2])) if found else (0, 0)


_PARTIAL_KEYS = r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$"


def _partial_key_status() -> int | None:
    """Exit code of the partial-clone key search, or None if git did not start."""
    env = _local_only_env()
    env.pop("GIT_CONFIG", None)  # redirects `git config` but not `cat-file`
    try:
        return subprocess.run(
            ["git", "config", "--name-only", "--get-regexp", _PARTIAL_KEYS],
            check=False,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode
    except OSError:
        return None


def _is_partial_clone() -> bool:
    """Whether a lookup could lazy-fetch. Reads config only, no object.

    Fails closed on key presence: a value is never parsed, so a promisor set to
    ``false`` on Git older than 2.45 refuses too (an accepted limit). Git
    lowercases section and variable names in ``--get-regexp`` matching (see
    ``git help config``, ``--name-only``), so the pattern is lowercase. Exit 1
    means no key; exit 0 or any other outcome counts as partial.
    """
    return _partial_key_status() != 1


def _lookup_guard() -> list[str] | None:
    """Git options that keep an object lookup local, or None to refuse.

    A clone that is not partial cannot lazy-fetch, so it needs none.
    """
    if not _is_partial_clone():
        return []
    if _git_version(_git_version_text()) < _NO_LAZY_FETCH_GIT:
        return None
    return ["--no-lazy-fetch"]


def _contains_head(head_sha: str, guard: list[str]) -> bool:
    """Whether HEAD is the pull request head or descends from it."""
    return bool(
        re.fullmatch(r"[0-9a-f]{40}", head_sha)
        and _git_ok(*guard, "cat-file", "-e", f"{head_sha}^{{commit}}")
        and _git_ok(*guard, "merge-base", "--is-ancestor", head_sha, "HEAD")
    )


def _diff_range(env: Mapping[str, str], base_sha: str) -> str | None:
    """Return the revision range whose files count as changed, or None on error.

    On pull_request events the comparison is pinned to the event snapshot: the
    first parent of GITHUB_SHA, the merge commit GitHub built for this run. A
    moving base branch or a rebuilt merge ref cannot change it, and a PR-head
    checkout that merged the base branch still diffs against the right base.
    A head checkout lacks that commit, so it is fetched by its SHA alone. Any
    missing history is an error, never a smaller file list.

    A checkout must contain the pull request head, or there is nothing to
    diff. Under pull_request_target, GITHUB_SHA is the base branch tip rather
    than a merge commit, so the comparison uses the event's base SHA, as for a
    push. The Action never fetches the head itself: that event runs with
    secrets, and the head is untrusted.
    """
    head_sha = env.get("PR_HEAD_SHA", "")
    guard = _lookup_guard() if head_sha else []
    if guard is None:
        emit(
            "error",
            "changed-files-only on a partial clone needs Git 2.45 or later, "
            "or a full clone (leave filter unset on actions/checkout).",
        )
        return None
    if head_sha and not _contains_head(head_sha, guard):
        emit(
            "error",
            "the checkout does not contain the pull request head, so there is "
            'nothing to diff. See "Pull requests from forks" in the Action '
            "docs (docs/ci/github-action.md).",
        )
        return None
    if not head_sha or env.get("GITHUB_EVENT_NAME") == "pull_request_target":
        if not _git_ok("cat-file", "-e", f"{base_sha}^{{commit}}"):
            emit("error", f"the merge base is not in this clone. {_HISTORY_HINT}")
            return None
        tip = base_sha
    else:
        snapshot = env.get("GITHUB_SHA", "")
        if not re.fullmatch(r"[0-9a-f]{40}", snapshot):
            emit("error", "GITHUB_SHA is not a full commit SHA; cannot find the base.")
            return None
        if not _git_ok("cat-file", "-e", f"{snapshot}^{{commit}}"):
            _git_ok("fetch", "--no-tags", "--no-recurse-submodules", "origin", snapshot)
        tip = _git_out("rev-parse", "--verify", "--quiet", f"{snapshot}^1") or ""
        if not tip:
            emit(
                "error",
                f"could not read the pull request snapshot {snapshot}. {_HISTORY_HINT}",
            )
            return None
    if not _git_ok("merge-base", tip, "HEAD"):
        emit("error", f"the merge base is not in this clone. {_HISTORY_HINT}")
        return None
    return f"{tip}...HEAD"


def resolve_targets(env: Mapping[str, str] = os.environ) -> int:
    """Write the files to lint to ``$RUNNER_TEMP/slopvac-paths`` and its path to ``list``."""
    paths_file = Path(env.get("RUNNER_TEMP", tempfile.gettempdir())) / "slopvac-paths"
    changed_only = env.get("CHANGED_ONLY") == "true"
    input_paths = parse_input_paths(env.get("INPUT_PATHS", "."))
    base_sha = env.get("BASE_SHA", "")

    if not changed_only:
        paths = input_paths
    elif not base_sha:
        emit(
            "error",
            "changed-files-only requires github.event.pull_request.base.sha. "
            "Fetch the pull request base or set changed-files-only: false.",
        )
        return 1
    else:
        diff_range = _diff_range(env, base_sha)
        if diff_range is None:
            return 1
        diff = subprocess.run(
            [
                "git",
                "diff",
                "-z",
                "--name-only",
                "--diff-filter=d",
                diff_range,
                "--",
                "*.md",
                "*.mdx",
                "*.markdown",
                "*.txt",
                "*.rst",
                "*.html",
            ],
            check=False,
            capture_output=True,
            env=_local_only_env(),
        )
        if diff.returncode != 0:
            emit("error", "could not determine changed prose files")
            _relay_stderr(diff.stderr)
            return 1
        paths = [path.decode() for path in diff.stdout.split(b"\0") if path]
        if not paths:
            emit("notice", "no prose files changed")

    _write_paths(paths_file, paths)
    _write_outputs(env, {"list": paths_file})
    # The runner acts on a workflow command anywhere in a line, so a prefix is
    # not enough: escape the whole name. Only the log line is escaped; the path
    # list written above keeps the real bytes for the linter.
    for path in paths:
        print(f"- {escape_workflow_data(path)}")
    return 0


def _write_outputs(env: Mapping[str, str], values: Mapping[str, object]) -> None:
    target = env.get("GITHUB_OUTPUT")
    if not target:
        return
    with Path(target).open("a", encoding="utf-8") as handle:
        handle.writelines(f"{name}={value}\n" for name, value in values.items())


def workspace_path(raw: str, env: Mapping[str, str]) -> Path:
    """Resolve a report destination and keep it inside ``$GITHUB_WORKSPACE``.

    A relative path is taken from the workspace. The path is normalised
    lexically, then refused when it leaves the workspace or when the workspace
    or any existing component below it, the file included, is a symlink
    (CWE-22, CWE-59). The normalised path is the one the caller writes to, so
    ``a/link/../b`` cannot resolve differently on disk than it did here.
    """
    workspace = Path(env.get("GITHUB_WORKSPACE") or Path.cwd())
    if workspace.is_symlink():
        raise ActionError(f"the workspace {str(workspace)!r} is a symlink")
    base = Path(os.path.realpath(workspace))
    if "\0" in raw:
        raise ActionError("a report path contains a NUL byte")
    candidate = Path(os.path.normpath(base / raw))
    if candidate == base or base not in candidate.parents:
        raise ActionError(f"report path {raw!r} is outside the workspace")
    current = base
    for part in candidate.relative_to(base).parts:
        current /= part
        if current.is_symlink():
            raise ActionError(f"report path {raw!r} goes through a symlink")
    return candidate


# Dependency bots whose pull requests get annotations, not a suggestion review.
DEPENDENCY_BOTS = frozenset({"dependabot[bot]", "renovate[bot]"})


def choose_reporter(env: Mapping[str, str]) -> tuple[str, bool]:
    """Return ``(reviewdog reporter, suggestions)`` for this event.

    ``auto`` tries a pull request review with suggestions only for a pull
    request from the same repository whose workflow actor (``ACTOR``) is not in
    ``DEPENDENCY_BOTS``. The token
    may still be read-only, so ``report`` falls back to annotations when the
    review fails. Other pull requests use annotations, which need no write
    token. Outside pull requests the reporter is a check run.
    """
    requested = env.get("REPORTER", "auto") or "auto"
    if requested not in {"auto", "review", "annotations", "none"}:
        raise ActionError(
            f"reporter must be auto, review, annotations or none, got {requested!r}"
        )
    if requested == "none":
        return NONE, False
    if env.get("EVENT_NAME") not in {"pull_request", "pull_request_target"}:
        return CHECK, False
    same_repo = bool(env.get("HEAD_REPO")) and env.get("HEAD_REPO") == env.get(
        "BASE_REPO"
    )
    can_write = same_repo and env.get("ACTOR") not in DEPENDENCY_BOTS
    if requested == "annotations" or not can_write:
        return PR_ANNOTATIONS, False
    return REVIEW, True


def _binary(env: Mapping[str, str]) -> str:
    return env.get("BINARY") or "slopvac"


def _command(
    env: Mapping[str, str], fmt: str, out: Path, targets: Sequence[str]
) -> list[str]:
    command = [_binary(env), "--offline"]  # policies.md 1.4: no opt-out
    command += ["lint", "--format", fmt, "--out", str(out)]
    if env.get("CONFIG"):
        command += ["--config", env["CONFIG"]]
    if env.get("MIN_SCORE"):
        command += ["--min-score", env["MIN_SCORE"]]
    if env.get("MAX_PER_100"):
        command += ["--max-per-100-words", env["MAX_PER_100"]]
    # "--" keeps a file named like an option from being parsed as one.
    return [*command, "--", *targets]


# The escaper lives in a module of its own, shipped next to this script, so the Markdown
# audit imports the same function. Tests load this file by path, so add its directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_escape import escape_workflow_data  # noqa: E402


def emit(kind: str, message: str) -> None:
    """Print one workflow command, ``kind`` being ``error``, ``warning`` or ``notice``.

    The whole message goes through ``escape_workflow_data``, so a value in it
    (a path, an OS error, a reporter name) cannot end the line or start another
    command. Every ``::<kind>`` line the script prints comes from here.
    """
    print(f"::{kind} title=slopvac::{escape_workflow_data(message)}")


def _relay_stderr(raw: bytes) -> None:
    """Re-emit the binary's stderr line by line through ``escape_workflow_data``.

    The binary echoes PR-controlled text (a file name may hold a newline and
    ``::error::``), so its stderr must never reach the job log raw. This relay is
    for a binary that does not escape its own stderr (see ``escapes_stderr``).
    """
    records = raw.decode("utf-8", errors="replace").split("\n")
    if records[-1] == "":  # the final newline ends a record, it does not start one
        records.pop()
    for record in records:
        # CRLF is one line ending; a lone CR stays and is escaped as %0D.
        text = record.removesuffix("\r")
        print(escape_workflow_data(text), file=sys.stderr)


# The first release whose binary escapes its own stderr when GITHUB_ACTIONS is set
# (slopvac-8l4.12.62), as (major, minor, patch, rc). That release cannot be cut
# without the change. A final release sorts after each of its release candidates.
ESCAPING_RELEASE = (3, 0, 0, 3)
_FINAL = sys.maxsize
# Only the Rust CLI's own `--version` line, `slopvac X.Y.Z` or `slopvac X.Y.Z-rc.N`.
# Any other output, another prerelease form included, keeps the Python relay.
_RUST_VERSION = re.compile(r"slopvac (\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?")


def escapes_stderr(binary: str, env: Mapping[str, str]) -> bool:
    """Whether ``binary`` is a release that escapes its own stderr for the job log.

    The ``version`` and ``binary`` inputs let a workflow run an older or
    unreleased build, so the Action asks the binary. Every doubt, a failed run,
    unreadable output or an older version, answers False, and the Action then
    escapes the stderr itself. Escaping twice only shows `%25` as `%2525`;
    escaping never would let the pull request write workflow commands.
    """
    try:
        done = subprocess.run(
            [binary, "--version"],
            check=False,
            capture_output=True,
            env={**os.environ, **env},
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    if done.returncode != OK:
        return False
    for line in done.stdout.decode("utf-8", errors="replace").splitlines():
        match = _RUST_VERSION.fullmatch(line.removesuffix("\r"))
        if match:
            major, minor, patch, rc = match.groups()
            found = (int(major), int(minor), int(patch), int(rc) if rc else _FINAL)
            return found >= ESCAPING_RELEASE
    return False


# Tells the binary that this script escapes its stderr, so it writes the stderr raw
# and the text is escaped once. Only the stderr escape depends on it.
RELAYED = "SLOPVAC_STDERR_RELAYED"


def _run(command: Sequence[str], env: Mapping[str, str], escapes: bool) -> int:
    """Run the binary and return its exit code.

    When the binary ``escapes`` its own stderr, the stderr goes straight to the
    job log, with GITHUB_ACTIONS set and RELAYED unset so the binary does escape
    it. Otherwise this script relays it escaped, and sets RELAYED so that a
    binary that escapes anyway, such as a build from a checkout, writes it raw.
    """
    if escapes:
        sys.stderr.flush()
        child = {**os.environ, **env, "GITHUB_ACTIONS": "true"}
        child.pop(RELAYED, None)
        done = subprocess.run(command, check=False, env=child)
        return done.returncode
    done = subprocess.run(
        command,
        check=False,
        env={**os.environ, **env, RELAYED: "1"},
        stderr=subprocess.PIPE,
    )
    _relay_stderr(done.stderr)
    return done.returncode


def sync(env: Mapping[str, str] = os.environ) -> int:
    """Run ``plugins sync`` from the lockfile, as its own step before the lint.

    Without a lockfile the step prints a notice and passes. The notice does not
    show that the project needs no plugins: a project that depends on plugins
    must commit ``.slopvac/plugins.lock`` so this step syncs it, because the
    lint step runs ``--offline`` (policies.md, section 1.4). The binary reads
    the lockfile under the project root, the directory of the nearest
    ``slopvac.toml`` or else the working directory, and takes no flags here. It
    exits 0 or 2 (2 for an unreadable or invalid lockfile, a failed fetch or a
    digest mismatch, and in CI a config that names plugins the lockfile lacks).
    Any nonzero exit, and death by signal, fails the action as incomplete.
    """
    lockfile = Path(env.get("LOCKFILE") or LOCKFILE)
    if not lockfile.is_file():
        emit("notice", f"no {lockfile}; skipping plugins sync")
        return OK
    escapes = escapes_stderr(_binary(env), env)
    code = _run([_binary(env), "plugins", "sync"], env, escapes)
    if code != OK:
        emit("error", f"plugins sync failed (status {code})")
        return INCOMPLETE
    return OK


def _write_failed_gate(env: Mapping[str, str], **outputs: object) -> None:
    """Write ``passed=false`` with any other outputs; a broken sink is reported, not raised.

    The incomplete result is already decided, so an output sink that cannot be written
    must not replace the exit 2 with an ``OSError``.
    """
    try:
        _write_outputs(env, {**outputs, "passed": "false"})
    except OSError as err:
        print(f"could not write passed=false ({type(err).__name__})", file=sys.stderr)


def lint(env: Mapping[str, str] = os.environ) -> int:
    """Run the lint step; a refusal that ends it incomplete also writes ``passed=false``.

    When ``GITHUB_OUTPUT`` is writable, every exit 2 from this step reports a failed gate.
    When it is not, ``passed`` stays absent, the refusal is still reported and the step
    still exits 2.
    """
    try:
        return _lint(env)
    except ActionError:
        _write_failed_gate(env)
        raise


def _remove_earlier_report(out: Path) -> None:
    """Remove a report that an earlier use of the Action in the job left at ``out``.

    Otherwise it would stand in for a report that this run failed to write.
    """
    if out.is_file():
        out.unlink()


def _lint(env: Mapping[str, str]) -> int:
    """Run the gate (JSON) first, then each report the caller asked for.

    The JSON run decides the findings verdict, so the binary alone is the gate.
    The other runs only render. Only exit 1 from the JSON run is softened by
    ``fail-on-findings``. Exit 2, any other code and death by signal from any
    run mean the check was incomplete and always fail.
    """
    temp = Path(env.get("RUNNER_TEMP") or ".")
    targets = _read_paths(Path(env["PATH_LIST"])) if env.get("PATH_LIST") else []
    if not targets:
        # 2.x (scripts/action_entry.py in v2.18.1) wrote these values for a run with no targets.
        _write_outputs(
            env,
            {
                "score": 100,
                "findings": 0,
                "errors": 0,
                "warnings": 0,
                "suggestions": 0,
                "passed": "true",
                "documents": 0,
                "words": 0,
                "per-100-words": 0,
            },
        )
        emit("notice", "no target paths; nothing to lint")
        return 0

    reports = {
        "json": Path(env.get("REPORT_JSON") or temp / "slopvac-report.json"),
        "rdjsonl": Path(env.get("RDJSONL_FILE") or "slopvac.rdjsonl"),
    }
    if env.get("SARIF", "true") == "true":
        reports["sarif"] = Path(env.get("SARIF_FILE") or "slopvac.sarif")
    if env.get("CODECLIMATE", "true") == "true":
        reports["codeclimate"] = Path(
            env.get("CODECLIMATE_FILE") or "slopvac-codeclimate.json"
        )
    # The JSON gate report lives in the runner temp directory. Every other
    # destination can come from an input, so none may leave the workspace.
    for fmt in reports.keys() - {"json"}:
        reports[fmt] = workspace_path(str(reports[fmt]), env)

    verdict = OK
    incomplete = False
    escapes = escapes_stderr(_binary(env), env)
    for fmt, out in reports.items():
        out.parent.mkdir(parents=True, exist_ok=True)
        _remove_earlier_report(out)
        code = _run(_command(env, fmt, out, targets), env, escapes)
        if fmt == "json":
            verdict = code
        # Renderers may exit 1 for findings; that is not a failure to render.
        if code not in {OK, FINDINGS}:
            incomplete = True
            emit("error", f"{fmt} run ended abnormally (status {code})")

    outputs: dict[str, object] = {
        f"{fmt}-file": out for fmt, out in reports.items() if out.is_file()
    }
    if reports["json"].is_file():
        summary = json.loads(reports["json"].read_text(encoding="utf-8")).get(
            "summary", {}
        )
        outputs |= {
            name: str(summary[key]).lower()
            for name, key in _SUMMARY_KEYS.items()
            if key in summary
        }
    if incomplete:
        # A step that ends incomplete never reports a pass, whatever the JSON summary says.
        _write_failed_gate(env, **outputs)
        return INCOMPLETE
    _write_outputs(env, outputs)
    if verdict == FINDINGS and env.get("FAIL_ON_FINDINGS", "true") != "false":
        return FINDINGS
    return OK


def report(env: Mapping[str, str] = os.environ) -> int:
    """Post the rdjsonl findings with reviewdog. Reporting never gates the job.

    A review needs a write token that the workflow may not grant, and the
    token's permissions are not observable. So when the review reporter fails,
    retry with annotations, which need no write permission. A missing reviewdog
    or a failed post only warns: the slopvac exit code is the gate.
    """
    reporter, _ = choose_reporter(env)
    if reporter == NONE:
        return 0
    source = Path(env.get("RDJSONL") or "")
    if not source.is_file():
        emit("warning", "no rdjsonl report; skipping reviewdog")
        return 0
    attempts = [reporter, PR_ANNOTATIONS] if reporter == REVIEW else [reporter]
    code = OK
    for index, name in enumerate(attempts):
        command = [
            env.get("REVIEWDOG") or "reviewdog",
            "-f=rdjsonl",
            "-name=slopvac",
            f"-reporter={name}",
            "-filter-mode=added",
            "-fail-level=none",
        ]
        try:
            with source.open("rb") as stdin:
                code = subprocess.run(
                    command, check=False, stdin=stdin, env={**os.environ, **env}
                ).returncode
        except OSError as err:
            emit("warning", f"reviewdog is unavailable: {err}")
            return 0
        if code == 0:
            return 0
        if index + 1 < len(attempts):
            emit(
                "warning",
                f"reviewdog {name} exited {code}; falling back to {attempts[index + 1]}",
            )
    emit("warning", f"reviewdog could not post findings (status {code})")
    return 0


# The one place the default install learns its version and hashes. It is a
# constant, never read from the environment: an inherited variable must not be
# able to supply both the version and the hashes that vouch for it. The hashes
# are PyPI's own metadata, so they tie the installed bytes to what PyPI
# published; they are not an independently signed release provenance.
PYPI_JSON_URL = "https://pypi.org/pypi/slopvac/json"
_STABLE_VERSION = re.compile(r"[0-9]+(\.[0-9]+)*")
_SHA256 = re.compile(r"[0-9a-f]{64}")
_OLD_MAJOR_GUIDANCE = "set `version: 3.0.0` (or later) on this Action"


def fetch_pypi_json() -> Any:
    """Read slopvac's metadata from PyPI over HTTPS."""
    with urllib.request.urlopen(PYPI_JSON_URL, timeout=30) as response:
        return json.load(response)


def resolve_latest_pin(
    fetch: Callable[[], Any] = fetch_pypi_json,
) -> tuple[str, list[str]]:
    """Return the latest stable version and the sha256 of each of its wheels.

    PyPI reports the highest non-prerelease, non-yanked version as
    ``info.version`` and lists that release's files in ``urls``. Only wheels
    count: an sdist hash would let uv build code on the runner. Every failure
    raises: the caller must never fall back to an unpinned install.
    """
    try:
        data = fetch()
        version = data["info"]["version"]
        files = [
            f
            for f in data["urls"]
            if not f.get("yanked")
            and f.get("packagetype") == "bdist_wheel"
            and str(f.get("filename", "")).endswith(".whl")
        ]
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as err:
        raise ActionError(f"could not resolve the latest slopvac release: {err}") from err
    if not isinstance(version, str) or not _STABLE_VERSION.fullmatch(version):
        raise ActionError("the latest slopvac release is not a stable version")
    if int(version.split(".")[0]) < 3:
        # The caller refuses a release before 3.0 with upgrade guidance, so it
        # needs no wheel hash, and a 2.x release with only an sdist still gets it.
        return version, []
    try:
        hashes = sorted({f["digests"]["sha256"] for f in files})
    except (KeyError, TypeError) as err:
        raise ActionError(f"could not resolve the latest slopvac release: {err}") from err
    if not hashes or not all(_SHA256.fullmatch(h) for h in hashes):
        raise ActionError(f"no usable wheel sha256 hashes for slopvac {version}")
    return version, hashes


def install(
    env: Mapping[str, str] = os.environ,
    fetch: Callable[[], Any] = fetch_pypi_json,
) -> int:
    """Install slopvac into ``$UV_TOOL_BIN_DIR``; an empty ``VERSION`` is pinned by hash."""
    version = env.get("VERSION", "")
    if version:
        return subprocess.run(
            ["uv", "tool", "install", "--quiet", f"slopvac=={version}"], check=False
        ).returncode
    version, hashes = resolve_latest_pin(fetch)
    if not hashes:
        # A 2.x wheel imports its dependencies before it can print a version, and
        # `--no-deps` leaves them out: refuse from the validated version instead.
        emit("error", f"slopvac {version} is older than 3.0; {_OLD_MAJOR_GUIDANCE}")
        return 1
    print(f"Resolved slopvac {version}; sha256 {', '.join(hashes)}", flush=True)
    work = Path(env.get("RUNNER_TEMP") or tempfile.gettempdir())
    bin_dir = Path(env["UV_TOOL_BIN_DIR"])
    venv = work / "slopvac-venv"
    requirements = work / "slopvac-requirements.txt"
    requirements.write_text(
        f"slopvac=={version}"
        + "".join(f" \\\n    --hash=sha256:{h}" for h in hashes)
        + "\n",
        encoding="utf-8",
    )
    # 3.x ships one dependency-free binary wheel per platform, so every wheel's
    # hash goes in and uv checks the one it picks. `--only-binary :all:` keeps uv
    # from building a source distribution, and `--no-deps` keeps the pin complete.
    for command in (
        ["uv", "venv", "--quiet", str(venv)],
        [
            "uv",
            "pip",
            "install",
            "--quiet",
            "--python",
            str(venv / "bin" / "python"),
            "--require-hashes",
            "--only-binary",
            ":all:",
            "--no-deps",
            "-r",
            str(requirements),
        ],
    ):
        code = subprocess.run(command, check=False).returncode
        if code:
            raise ActionError(
                f"`uv {command[1]}` failed with status {code}; refusing an unpinned install"
            )
    bin_dir.mkdir(parents=True, exist_ok=True)
    link = bin_dir / "slopvac"
    link.unlink(missing_ok=True)
    link.symlink_to(venv / "bin" / "slopvac")
    return 0


def main(argv: Sequence[str]) -> int:
    commands = {
        "resolve-targets": resolve_targets,
        "sync": sync,
        "lint": lint,
        "report": report,
        "install": install,
    }
    if len(argv) != 2 or argv[1] not in commands:
        print("usage: action_v3.py resolve-targets|sync|lint|report|install", file=sys.stderr)
        return 2
    try:
        return commands[argv[1]]()
    except ActionError as err:
        emit("error", str(err))
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
