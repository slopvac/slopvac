#!/usr/bin/env python3
"""Run the slopvac 3.0.0 release-readiness checklist and print the evidence.

Exit 0 when every item passes, 1 when any item fails, 2 when a tool is missing
and so an item could not run. An exit of 2 never counts as a pass.

Automated items run the configured commands and query the bead tracker. Manual
approvals (security review, signed artifacts, Action and hook contracts, the
policies document) pass only when `release-evidence.toml` records them.

`--tag` names the tag the run is for. The compatibility items read it: on a stable
`vX.Y.Z` tag no preserve row may be pending and the Python preserve tests must run at
least one test that passes (a skipped test does not count), while an `rc/vX.Y.Z-rc.N` tag, or no `--tag`, only reports both.
Any other tag makes the run incomplete.

`--nightly-repo OWNER/NAME` adds the nightly check: the latest full-suite run of nightly.yml on
main, and the latest completed scheduled daily run when it is newer, must have succeeded, or
each of their failed jobs needs an entry in `nightly-waivers.toml` that names that run, a bead
and a reason. The full-suite run is the weekly scheduled one or a dispatch with `scope: full`;
it counts only when it tested an ancestor of `HEAD` and is at most seven days old. An
unreadable status is incomplete (exit 2).

`--release-repo OWNER/NAME` adds the latest release check: GitHub's `releases/latest` of the
repository must be a published stable app release, `vX.Y.Z`, not a plugin, SDK or candidate
release (scripts/release/latest_release.py). An unreadable reply is incomplete (exit 2).

`--candidate` names the `rc/vX.Y.Z-rc.N` tag of the final candidate. The
`release-validation` approval passes only when its recorded `candidate` SHA is that
tag's commit and the checkout's `HEAD`. Without it the item is incomplete. The four
`signed-artifacts-<triple>` records also name the `candidate_tag` they tested, and pass
only under the same checks with that tag equal to `--candidate`.

The `docs-released` item reads the user install surfaces (`DOCS_SURFACES`). On a stable
tag, and in full mode with `--candidate`, it fails when one pins a prerelease version or
says "release candidate". Those runs read the files tracked in the selected tag's commit,
not the working tree. Other runs only list what they found.
"""

from __future__ import annotations

import argparse
import functools
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET
from collections.abc import Callable, Sequence
from dataclasses import asdict, dataclass
from datetime import UTC, date, datetime, timedelta
from pathlib import Path
from unittest import mock
from urllib.parse import urlparse

# The tag forms come from the release workflows' own parser, so the two cannot drift.
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent / "release"))
import latest_release
from release_provenance import tag_kind

PASS, FAIL, INCOMPLETE = "pass", "fail", "incomplete"
_CONFIG = Path(__file__).with_name("release-gate.toml")
_EVIDENCE = Path(__file__).with_name("release-evidence.toml")
_WAIVERS = Path(__file__).with_name("nightly-waivers.toml")

Runner = Callable[[Sequence[str]], subprocess.CompletedProcess[str]]


@dataclass(frozen=True)
class Result:
    id: str
    title: str
    status: str
    evidence: str


REPO_ROOT = Path(__file__).resolve().parents[1]
_PENDING = REPO_ROOT / "docs" / "contract" / "compat" / "pending.toml"

_NEXTEST = ("cargo", "nextest", "run", "--workspace", "--no-tests=fail", "-E")


def _module_tests(prefix: str) -> str:
    """The nextest filterset for the tests whose name starts with `prefix`, in every crate.

    A crate whose integration tests are one `it` binary names each test after its former file
    first (`stdin::compat::preserve::...`), so the prefix may follow one module. Elsewhere it
    starts the name, as before. The filter names no binary: nextest refuses a `binary()` that
    matches none, as in a workspace without an `it` binary.
    """
    return f"test(/^([a-z0-9_]+::)?{prefix}/)"


_PYTEST = ("python3", "-m", "pytest", "-q")
# pytest's exit status when the selection matched no test.
_PYTEST_NO_TESTS = 5
_COMPAT_PYTHON = "compat-preserve-python"
_SDK_CONFORMANCE = "conformance-sdk"

# Each gate item runs exactly one trusted command. A config entry passes only
# when its `run` equals the argv here, so editing release-gate.toml cannot swap
# in a no-op, a looser filter or another runner. Items whose check does not
# exist yet point at its future path and fail until it does.
# The Rust suites the gate once ran itself (golden, accuracy, compat::preserve,
# conformance, the HTML snapshots, migration_e2e) run in `heavy` in the merge queue entry
# of every release PR, which release-build.yml runs beside this gate.
# Only tests no other release job runs stay here.
TRUSTED_COMMANDS: dict[str, tuple[str, ...]] = {
    _COMPAT_PYTHON: (*_PYTEST, "-m", "compat"),
    # Scoped to the SDK's tests: a conformance test elsewhere (C5) must not stand in for V9.
    _SDK_CONFORMANCE: (*_PYTEST, "-m", "conformance", "packages/slopvac-plugin/tests"),
    "conformance-contract": (*_PYTEST, "tests/contract"),
    "perf-budgets": (*_NEXTEST, _module_tests("perf_budget::")),
    "perf-installed-binary": (
        "python3",
        "scripts/perf/binary_bench.py",
        "run",
        "--binary",
        "target/release/slopvac",
        "--budgets",
        "scripts/perf/binary-budgets.toml",
        "--enforce",
    ),
    "landing-real": (*_PYTEST, "-m", "landing_real", "tests/docs/test_landing.py"),
}
MANDATORY_SUITES = tuple(TRUSTED_COMMANDS)

# binary_bench.py exits 3 when its measuring tool (cc or the shim) is missing or
# unusable. That is incomplete evidence; its exit 2 (no binary, bad target) fails.
_PERF_INSTALLED = "perf-installed-binary"
_BENCH_TOOLING_EXIT = 3

# Installed artifacts must be signed and verified on each of these targets.
TARGET_TRIPLES = (
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
)

# Approvals a person gives. Each needs a passing record in the evidence file. The GitHub
# Action and pre-commit hook contracts have no record of their own: the action-contract job
# and tests/test_pre_commit_hooks.py prove them on every change, and the release-validation
# campaign covers their release check.
MANDATORY_EVIDENCE: dict[str, str] = {
    "security-review": "Security review sign-off (plugin host, trust store, OCI client, extraction)",
    **{
        f"signed-artifacts-{triple}": f"Signed installed artifacts on {triple}"
        for triple in TARGET_TRIPLES
    },
    "policies-doc": "Policies document (docs/contract/policies.md) approved",
    "accessibility-manual-pass": "Manual keyboard and screen-reader pass (policies section 2.3)",
    "release-validation": "Release validation campaign approved on the final candidate",
}
_EVIDENCE_KEYS = {"id", "status", "evidence", "approver", "date"}
# The one approval that records the commit it covers, and the key that holds it.
_CANDIDATE_ITEM = "release-validation"
_CANDIDATE_KEY = "candidate"
# The records that release-candidate-smoke.yml writes also name the candidate tag they
# tested, so a record of an earlier candidate cannot stand for the promoted one.
_SMOKE_ITEMS = frozenset(f"signed-artifacts-{triple}" for triple in TARGET_TRIPLES)
_CANDIDATE_TAG_KEY = "candidate_tag"
_TIED_ITEMS = _SMOKE_ITEMS | {_CANDIDATE_ITEM}
_FULL_SHA = re.compile(r"[0-9a-fA-F]{40}")
_ISSUE_KEYS = {"id": str, "status": str, "labels": list}


def run_process(argv: Sequence[str]) -> subprocess.CompletedProcess[str]:
    """Run a gate command from the repository root, whatever the caller's directory."""
    # The error-code comparison with the previous release (policies.md section 4, V6) must
    # find that release's tag here instead of skipping, so the gate sets the variable.
    # `--tag` reaches it as SLOPVAC_RELEASE_TAG, so a tagged cut skips its own tag.
    env = {**os.environ, "SLOPVAC_REQUIRE_PREVIOUS_RELEASE_LOCK": "1"}
    return subprocess.run(
        argv, capture_output=True, text=True, check=False, cwd=REPO_ROOT, env=env
    )


def _tracker_json(runner: Runner, *args: str) -> list[dict]:
    """Return the tracker's issues.

    Raises ValueError or TypeError unless stdout is a JSON array of objects that carry the
    keys the checks rely on, so empty or malformed output is never "no issues".
    """
    done = runner(["bd", *args, "--json", "--limit", "0"])
    label = f"bd {' '.join(args)}"
    if done.returncode != 0:
        raise RuntimeError(done.stderr.strip() or f"{label} failed")
    try:
        issues = json.loads(done.stdout)
    except json.JSONDecodeError as err:
        raise ValueError(f"{label}: output is not JSON ({err.msg})") from err
    if not isinstance(issues, list):
        raise TypeError(f"{label}: expected a JSON array")
    for index, issue in enumerate(issues):
        if not isinstance(issue, dict):
            raise TypeError(f"{label}: record {index} is not an object")
        for key, kind in _ISSUE_KEYS.items():
            value = issue.get(key)
            if not isinstance(value, kind) or (kind is str and not value):
                raise ValueError(f"{label}: record {index} lacks a valid `{key}`")
    return issues


def _ids(issues: Sequence[dict]) -> list[str]:
    return sorted(issue["id"] for issue in issues)


def check_release_beads_closed(runner: Runner, label: str, allowed: set[str]) -> Result:
    title = f"All {label} beads closed"
    open_ids = [
        i
        for i in _ids(_tracker_json(runner, "list", "--label", label))
        if i not in allowed
    ]
    if open_ids:
        return Result(
            "release-beads", title, FAIL, f"{len(open_ids)} open: {', '.join(open_ids)}"
        )
    return Result("release-beads", title, PASS, "none open")


def check_no_open_stubs(runner: Runner) -> Result:
    title = "Zero open stub beads"
    open_ids = _ids(_tracker_json(runner, "list", "--label", "stub"))
    if open_ids:
        return Result("no-stubs", title, FAIL, f"open: {', '.join(open_ids)}")
    return Result("no-stubs", title, PASS, "none open")


def _mentions(text: str, bead_id: str) -> bool:
    """Match a whole bead id, so `x.1` does not match inside `x.12`."""
    return re.search(rf"(?<![\w.-]){re.escape(bead_id)}(?![\w]|\.\d)", text) is not None


def check_soft_blocked(runner: Runner) -> Result:
    """Fail when an open `soft-blocked` bead still has an open swap bead."""
    title = "No open soft-blocked bead with an open swap bead"
    swaps = _tracker_json(runner, "list", "--label", "stub")
    pairs: set[str] = set()
    for bead in _tracker_json(runner, "list", "--label", "soft-blocked"):
        text = json.dumps(bead)
        linked = {
            d.get("id") or d.get("depends_on_id")
            for d in bead.get("dependencies") or []
        }
        for swap in swaps:
            if (
                swap["id"] in linked
                or _mentions(text, swap["id"])
                or _mentions(json.dumps(swap), bead["id"])
            ):
                pairs.add(f"{bead['id']} -> {swap['id']}")
    if pairs:
        return Result("soft-blocked", title, FAIL, "; ".join(sorted(pairs)))
    return Result("soft-blocked", title, PASS, "none")


def _pin_problem(suite: str, argv: object) -> str | None:
    """Why `argv` is not the trusted command for `suite`, or None."""
    trusted = TRUSTED_COMMANDS[suite]
    if not isinstance(argv, list) or not all(isinstance(a, str) for a in argv):
        return "run must be a list of strings"
    if tuple(argv) != trusted:
        return f"run must be exactly `{' '.join(trusted)}`"
    return None


def check_suites_configured(config: dict) -> Result:
    """Fail unless every mandatory suite is configured with its pinned runner."""
    title = "Every mandatory suite is configured"
    entries: dict[object, dict] = {}
    problems: list[str] = []
    for entry in config.get("command", []):
        if not isinstance(entry, dict):
            problems.append("a command entry is not a table")
        elif not isinstance(entry.get("id"), str):
            problems.append(f"command id must be a string, got {entry.get('id')!r}")
        elif entry.get("id") in entries:
            problems.append(f"duplicate: {entry.get('id')}")
        else:
            entries[entry.get("id")] = entry
    missing = [suite for suite in MANDATORY_SUITES if suite not in entries]
    if missing:
        problems.append(f"missing: {', '.join(missing)}")
    extra = [str(i) for i in entries if i not in TRUSTED_COMMANDS]
    if extra:
        problems.append(f"not a mandatory suite: {', '.join(extra)}")
    for suite in MANDATORY_SUITES:
        if suite in entries:
            bad = _pin_problem(suite, entries[suite].get("run"))
            if bad:
                problems.append(f"{suite}: {bad}")
    if problems:
        return Result("suites-configured", title, FAIL, "; ".join(problems))
    return Result("suites-configured", title, PASS, ", ".join(MANDATORY_SUITES))


# How the run treats its tag: "rc", "stable", "untagged" (no --tag), or None for a tag of
# neither form.
_UNTAGGED = "untagged"


def _run_kind(tag: str | None) -> str | None:
    return _UNTAGGED if tag is None else tag_kind(tag)


def load_toml(path: Path) -> dict:
    """Parse a TOML file from its bytes.

    Text-mode reading would turn a bare carriage return, which TOML forbids, into a
    newline, so a malformed file could parse. Raises OSError, UnicodeDecodeError or
    tomllib.TOMLDecodeError.
    """
    return tomllib.loads(path.read_bytes().decode("utf-8"))


def pending_rows(path: Path) -> list[tuple[str, str]]:
    """The (id, owner) pairs of the pending list, in file order.

    The compatibility matrix reads the list through this function too, so the gate and
    the matrix test accept the same files. Raises ValueError when the file cannot be
    read or parsed or has a top-level key other than `row`, and TypeError when an entry has the wrong shape.
    """
    try:
        data = load_toml(path)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        raise ValueError(f"{path.name} unusable: {err}") from err
    unknown = sorted(set(data) - {"row"})
    if unknown:
        raise ValueError(f"{path.name}: unknown top-level key {', '.join(map(repr, unknown))}; only `row` is read")
    rows = data.get("row", [])
    if not isinstance(rows, list):
        raise TypeError(f"{path.name}: `row` must be an array of tables")
    pairs = []
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise TypeError(f"{path.name}: row {index} is not a table")
        row_id, owner = row.get("id"), row.get("owner")
        if not isinstance(row_id, str) or not row_id:
            raise ValueError(f"{path.name}: row {index} lacks a string `id`")
        if not isinstance(owner, str) or not owner:
            raise ValueError(f"{path.name}: row {row_id} lacks a string `owner`")
        pairs.append((row_id, owner))
    return pairs


def check_compat_pending(path: Path, tag: str | None) -> Result:
    """Fail on a stable tag while a preserve row has no tagged test; list them otherwise.

    A tag of neither form, or a pending list that cannot be read, is incomplete.
    """
    result_id, title = "compat-pending", "No compatibility preserve row pending"
    kind = _run_kind(tag)
    if kind is None:
        return Result(
            result_id,
            title,
            INCOMPLETE,
            f"tag {tag!r} is neither rc/vX.Y.Z-rc.N nor vX.Y.Z",
        )
    try:
        pairs = pending_rows(path)
    except (TypeError, ValueError) as err:
        return Result(result_id, title, INCOMPLETE, str(err))
    listing = ", ".join(f"{row_id} ({owner})" for row_id, owner in pairs)
    pending = f"{len(pairs)} pending: {listing}" if pairs else "none pending"
    if kind == "stable":
        status = FAIL if pairs else PASS
        return Result(result_id, title, status, f"stable tag {tag}; {pending}")
    if kind == "rc":
        return Result(result_id, title, PASS, f"rc tag {tag}, reported only; {pending}")
    return Result(
        result_id,
        title,
        PASS,
        f"no --tag given, so reported as on an rc tag; {pending}",
    )


# The user install surfaces: the files a user copies an install command or a version pin
# from. On a stable release none of them may pin a prerelease or speak of a release
# candidate, because the stable tree is the final candidate's tree with the version swapped.
DOCS_SURFACES = (
    "README.md",
    "crates/slopvac/PYPI.md",
    "action.yml",
    "docs/ci/*.md",
    "docs/hooks.md",
    "docs/migrate-2-to-3.md",
    "docs/guides/**/*",
    "plugins/*/README.md",
    "packages/*/README.md",
)
# A PEP 440 or SemVer prerelease of an X.Y.Z version, or the words "release candidate".
# PEP 440 spells a prerelease `a`, `b`, `rc` or an alias (`alpha`, `beta`, `c`, `pre`,
# `preview`), or `dev`, with an optional `-`, `_` or `.` before it and before its number,
# which may be left out: `3.0.0rc9`, `3.0.0c14`, `3.0.0.rc14`, `3.0.0rc`, `3.1.0.dev3`.
# SemVer forms such as `3.0.0-rc.14`, `3.0.0-rc.1.2` and `3.1.0-beta.1` are among them. A
# version ends at a character that is neither a word character nor `.` and a digit, so a
# sentence's full stop ends it.
_PRERELEASE = re.compile(
    r"(?<![\d.])\d+\.\d+\.\d+"
    r"[-_.]?(?:rc|c|preview|pre|alpha|beta|a|b|dev)(?:[-_.]?\d+(?:\.\d+)*)?"
    r"(?!\w|\.\d)"
    r"|release candidate",
    re.IGNORECASE,
)
# The version grammars of a Slopvac install pin, as their specs give them: PEP 440,
# Appendix B, and the SemVer 2.0.0 regex of semver.org.
_PEP440_VERSION = re.compile(
    r"v?(?:(?:[0-9]+!)?[0-9]+(?:\.[0-9]+)*"
    r"(?P<pre>[-_.]?(?:a|b|c|rc|alpha|beta|pre|preview)[-_.]?[0-9]*)?"
    r"(?:-[0-9]+|[-_.]?(?:post|rev|r)[-_.]?[0-9]*)?"
    r"(?P<dev>[-_.]?dev[-_.]?[0-9]*)?)"
    r"(?:\+[a-z0-9]+(?:[-_.][a-z0-9]+)*)?",
    re.IGNORECASE,
)
_SEMVER = re.compile(
    r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
    r"(?:-(?P<pre>(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)"
    r"(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?"
    r"(?:\+[0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*)?"
)
_SLOPVAC = r"(?<![\w.-])slopvac(?![\w-])"
_PIN_VALUE = r"[^\s;'\"`)]+"
# `slopvac` with PEP 440 specifiers (pip, pipx, uv), or `slopvac@VERSION` (cargo, Trunk,
# a GitHub Action ref), whose version may follow either grammar.
_SLOPVAC_PIN = re.compile(
    _SLOPVAC + r"(?:\[[^\]]*\])?\s*(?:(?P<specifiers>(?:===|==|~=|!=|<=|>=|<|>)"
    + _PIN_VALUE + r")|@v?(?P<ref>" + _PIN_VALUE + "))"
)
# `cargo install ... slopvac ... --version REQUIREMENT`, within one shell command.
_CARGO_INSTALL = re.compile(r"\bcargo\s+install\b[^;&|]*")
_CARGO_VERSION = re.compile(r"--version(?:=|\s+)[=^~]?(" + _PIN_VALUE + ")")
_DOCS_ID = "docs-released"
_DOCS_TITLE = "User install docs pin no prerelease"
# The hits a row lists before it counts the rest.
_DOCS_SHOWN = 20


def _pep440_prerelease(version: str) -> bool:
    match = _PEP440_VERSION.fullmatch(version)
    return match is not None and bool(match["pre"] or match["dev"])


def _semver_prerelease(version: str) -> bool:
    match = _SEMVER.fullmatch(version)
    return match is not None and match["pre"] is not None


def _prerelease_pins(line: str) -> list[re.Match[str]]:
    """The Slopvac install pins in `line` whose version is a prerelease."""
    pins = []
    for match in _SLOPVAC_PIN.finditer(line):
        if match["ref"] is not None:
            hit = _pep440_prerelease(match["ref"]) or _semver_prerelease(match["ref"])
        else:
            versions = (s.lstrip("=~!<> ") for s in match["specifiers"].split(","))
            hit = any(_pep440_prerelease(v) for v in versions)
        if hit:
            pins.append(match)
    for command in _CARGO_INSTALL.finditer(line):
        version = _CARGO_VERSION.search(line, command.start(), command.end())
        if (
            version is not None
            and re.search(_SLOPVAC, command[0]) is not None
            and _semver_prerelease(version[1])
        ):
            pins.append(version)
    return pins


def _line_hits(line: str) -> list[str]:
    """The prerelease mentions and prerelease pins in `line`, each span once."""
    found = list(_PRERELEASE.finditer(line))
    for pin in _prerelease_pins(line):
        if not any(pin.start() < m.end() and m.start() < pin.end() for m in found):
            found.append(pin)
    return [m[0] for m in sorted(found, key=lambda m: m.start())]


def _surface_regex(pattern: str) -> re.Pattern[str]:
    """`pattern` of DOCS_SURFACES as a regex for a tracked path, with Path.glob's
    meaning: `*` stays inside one directory and `**` spans any number of them."""
    parts = [
        "(?:[^/]+/)*" if segment == "**" else re.escape(segment).replace(r"\*", "[^/]*") + "/"
        for segment in pattern.split("/")
    ]
    return re.compile("".join(parts).removesuffix("/"))


_SURFACE_REGEXES = {pattern: _surface_regex(pattern) for pattern in DOCS_SURFACES}
# A reader of one surface file's bytes; it raises OSError or RuntimeError.
DocsFiles = dict[str, Callable[[], bytes]]


class SymlinkedSurfaceError(OSError):
    """A surface file that is a symlink or lies under one. The gate does not follow it, so
    a link cannot stand in for the document, or reach outside the checkout."""


def _refuse_symlink() -> bytes:
    raise SymlinkedSurfaceError


def _under_a_symlink(root: Path, path: Path) -> bool:
    parts = path.relative_to(root).parts
    return any(root.joinpath(*parts[:end]).is_symlink() for end in range(1, len(parts) + 1))


def _working_tree_docs(root: Path) -> DocsFiles:
    found = {
        p for pattern in DOCS_SURFACES for p in root.glob(pattern)
        if p.is_file() or p.is_symlink()
    }
    return {
        p.relative_to(root).as_posix(): _refuse_symlink if _under_a_symlink(root, p) else p.read_bytes
        for p in sorted(found)
    }


def _git_bytes(root: Path, *args: str) -> bytes:
    """The stdout of `git -C root ARGS`; RuntimeError when git fails."""
    done = subprocess.run(
        ["git", "-C", str(root), *args],
        capture_output=True, check=False, stdin=subprocess.DEVNULL,
    )
    if done.returncode != 0:
        error = done.stderr.decode("utf-8", "replace").strip()
        raise RuntimeError(f"git {args[0]} failed: {error or done.returncode}")
    return done.stdout


def _committed_docs(root: Path, commit: str) -> DocsFiles:
    """The surface files tracked in `commit`, read from the commit, not the working tree.
    A tracked symlink (mode 120000) is refused, not read as its link text."""
    listing = _git_bytes(root, "ls-tree", "-r", "-z", commit)
    entries = (e.split("\t", 1) for e in listing.decode("utf-8", "surrogateescape").split("\0") if e)
    modes = {name: meta.split(" ", 1)[0] for meta, name in entries}
    return {
        name: _refuse_symlink
        if modes[name] == "120000"
        else functools.partial(_git_bytes, root, "cat-file", "blob", f"{commit}:{name}")
        for name in sorted(modes)
        if any(regex.fullmatch(name) for regex in _SURFACE_REGEXES.values())
    }


def docs_hits(files: DocsFiles) -> tuple[list[str], list[str]]:
    """The `path:line: match` hits in the install surface `files`, and the files that
    could not be read as UTF-8."""
    hits: list[str] = []
    unreadable: list[str] = []
    for name, read in files.items():
        try:
            text = read().decode("utf-8")
        except SymlinkedSurfaceError:
            unreadable.append(f"{name} (a symlink)")
            continue
        except (OSError, RuntimeError, UnicodeDecodeError) as err:
            unreadable.append(f"{name} ({err.__class__.__name__})")
            continue
        for number, line in enumerate(text.splitlines(), start=1):
            hits += [f"{name}:{number}: {match}" for match in _line_hits(line)]
    return hits, unreadable


def _missing_surfaces(files: DocsFiles) -> list[str]:
    return [
        pattern
        for pattern, regex in _SURFACE_REGEXES.items()
        if not any(regex.fullmatch(name) for name in files)
    ]


def _docs_findings(hits: list[str], unreadable: list[str], missing: list[str]) -> str:
    listing = "; ".join(hits[:_DOCS_SHOWN])
    if len(hits) > _DOCS_SHOWN:
        listing += f"; and {len(hits) - _DOCS_SHOWN} more"
    found = f"{len(hits)} prerelease mentions: {listing}" if hits else "no prerelease mention"
    if unreadable:
        found += f"; unreadable: {', '.join(unreadable)}"
    if missing:
        found += f"; no file for: {', '.join(missing)}"
    return found


def _tag_exists(root: Path, tag: str | None) -> bool:
    """Whether `refs/tags/<tag>` exists in the clone at `root`."""
    try:
        _git_bytes(root, "show-ref", "--verify", "--quiet", f"refs/tags/{tag}")
    except (OSError, RuntimeError):
        return False
    return True


def _docs_selection(
    root: Path, tag: str | None, *, candidate: str | None, full: bool
) -> tuple[str | None, bool]:
    """The tag whose commit the docs item reads, None for the working tree, and whether that
    tag is a stable tag that does not exist yet.

    The stable tag comes last (release-sign.yml's `tag` job creates it), so the release runs
    this gate on the commit it is about to tag, before the tag exists: HEAD stands in for it.
    """
    if full and candidate is not None:
        return candidate, False
    if _run_kind(tag) == "stable":
        return tag, not _tag_exists(root, tag)
    return None, False


def check_docs_released(
    root: Path, tag: str | None, *, candidate: str | None, full: bool
) -> Result:
    """Fail when a user install surface pins a prerelease or says "release candidate".

    The item is enforced on a stable tag, and in full mode with `--candidate`, the
    promotion check. An enforced run reads the files tracked in the commit of the tag it
    selects (`--candidate` in full mode, else the stable `--tag`), so a local edit hides
    nothing. A stable `--tag` that does not exist yet reads HEAD, the commit the release
    tags last. It is incomplete when a selected candidate tag does not resolve, a surface file cannot be
    read, or a DOCS_SURFACES pattern matches no tracked file. Any other run reads the
    working tree, only lists the hits and passes, so a candidate whose docs still name it
    is not held up.
    """
    selected, untagged = _docs_selection(root, tag, candidate=candidate, full=full)
    source = "the working tree"
    if selected is None:
        files = _working_tree_docs(root)
    else:
        ref = "HEAD" if untagged else f"refs/tags/{selected}^{{commit}}"
        try:
            commit = _git_bytes(
                root, "rev-parse", "--verify", "--quiet", ref
            ).decode("ascii").strip()
            files = _committed_docs(root, commit)
        except (OSError, RuntimeError, UnicodeDecodeError) as err:
            reason = f"cannot read the install docs of tag {selected}: {err}"
            return Result(_DOCS_ID, _DOCS_TITLE, INCOMPLETE, reason)
        source = f"HEAD ({commit}), which {selected} will tag" if untagged else f"{selected} ({commit})"
    hits, unreadable = docs_hits(files)
    missing = _missing_surfaces(files)
    found = f"{source}: {_docs_findings(hits, unreadable, missing)}"
    if selected is None:
        return Result(_DOCS_ID, _DOCS_TITLE, PASS, f"reported only, not a promotion; {found}")
    if hits:
        return Result(_DOCS_ID, _DOCS_TITLE, FAIL, found)
    if unreadable or missing:
        return Result(_DOCS_ID, _DOCS_TITLE, INCOMPLETE, found)
    return Result(_DOCS_ID, _DOCS_TITLE, PASS, found)


def _junit_counts(report: Path) -> tuple[int, int]:
    """The (passed, skipped) test counts of a pytest JUnit report.

    A test counts as passed only when both views agree: the `testcase` outcomes and the
    `testsuite` totals (tests minus skipped, failures and errors). Pytest in `--setup-only`
    mode exits 0 and writes an outcome-less `testcase` while its totals say `tests="0"`.

    Raises ValueError when the report is missing or is not JUnit XML.
    """
    try:
        root = ET.parse(report).getroot()
    except (OSError, ET.ParseError) as err:
        raise ValueError(f"no usable junit report: {err}") from err
    suites = list(root.iter("testsuite"))
    try:
        totals = sum(
            int(s.get("tests", 0))
            - int(s.get("skipped", 0))
            - int(s.get("failures", 0))
            - int(s.get("errors", 0))
            for s in suites
        )
    except ValueError as err:
        raise ValueError(f"no usable junit report: {err}") from err
    passed = skipped = 0
    for case in root.iter("testcase"):
        tags = {child.tag for child in case}
        if tags & {"failure", "error"}:
            continue
        if "skipped" in tags:
            skipped += 1
        else:
            passed += 1
    return max(0, min(passed, totals)), skipped


def _check_compat_python(runner: Runner, entry: dict, kind: str | None) -> Result:
    """The Python preserve tests. On a stable tag a test must have run and passed."""
    argv = entry["run"]
    command = f"`{' '.join(argv)}`"
    if kind in ("rc", _UNTAGGED):
        done = runner(argv)
        return _compat_python_exit(entry, command, done, kind)
    with tempfile.TemporaryDirectory(prefix="release-gate-") as tmp:
        report = Path(tmp) / "compat.xml"
        done = runner([*argv, f"--junitxml={report}"])
        result = _compat_python_exit(entry, command, done, kind)
        if result.status != PASS:
            return result
        try:
            passed, skipped = _junit_counts(report)
        except ValueError as err:
            return Result(entry["id"], entry["title"], FAIL, f"{result.evidence}: {err}")
    if passed == 0:
        notice = f"no compat test ran and passed ({skipped} skipped)"
        return Result(entry["id"], entry["title"], FAIL, f"{result.evidence}: {notice}")
    return Result(
        entry["id"],
        entry["title"],
        PASS,
        f"{result.evidence}: {passed} passed, {skipped} skipped",
    )


def _check_sdk_conformance(runner: Runner, entry: dict) -> Result:
    """The Python SDK conformance test (policies.md section 4, V9).

    It fails when no test carries the marker (pytest exit 5) and when a marked test is
    skipped, whatever the kind of tag: a skip is no proof that the example plugin passes.
    """
    argv = entry["run"]
    command = f"`{' '.join(argv)}`"
    with tempfile.TemporaryDirectory(prefix="release-gate-") as tmp:
        report = Path(tmp) / "sdk.xml"
        done = runner([*argv, f"--junitxml={report}"])
        command = f"{command} exit {done.returncode}"
        if done.returncode == _PYTEST_NO_TESTS:
            detail = f"{command}: no test carries the conformance marker"
            return Result(entry["id"], entry["title"], FAIL, detail)
        if done.returncode != 0:
            tail = (done.stdout + done.stderr).strip().splitlines()[-3:]
            return Result(entry["id"], entry["title"], FAIL, f"{command}: {' / '.join(tail)}")
        try:
            passed, skipped = _junit_counts(report)
        except ValueError as err:
            return Result(entry["id"], entry["title"], FAIL, f"{command}: {err}")
    if passed == 0 or skipped:
        notice = f"{passed} passed, {skipped} skipped; every marked test must run and pass"
        return Result(entry["id"], entry["title"], FAIL, f"{command}: {notice}")
    return Result(entry["id"], entry["title"], PASS, f"{command}: {passed} passed")


def _compat_python_exit(
    entry: dict, command: str, done: subprocess.CompletedProcess[str], kind: str | None
) -> Result:
    command = f"{command} exit {done.returncode}"
    if done.returncode == 0:
        return Result(entry["id"], entry["title"], PASS, command)
    if done.returncode == _PYTEST_NO_TESTS:
        notice = f"{command}: no Python test carries the compat marker yet"
        if kind in ("rc", _UNTAGGED):
            return Result(
                entry["id"], entry["title"], PASS, f"{notice}; allowed before stable"
            )
        return Result(entry["id"], entry["title"], FAIL, notice)
    tail = (done.stdout + done.stderr).strip().splitlines()[-3:]
    return Result(entry["id"], entry["title"], FAIL, f"{command}: {' / '.join(tail)}")


def check_command(runner: Runner, entry: dict, kind: str | None = None) -> Result:
    """Run one pinned command. `kind` is the run's tag kind; with no kind given, the
    Python preserve tests are held to the stable-tag rules: at least one must run and
    pass, and an empty selection fails.
    """
    argv = entry["run"]
    tool = "cargo-nextest" if argv[:2] == ["cargo", "nextest"] else argv[0]
    if shutil.which(argv[0]) is None or shutil.which(tool) is None:
        missing = argv[0] if shutil.which(argv[0]) is None else tool
        return Result(
            entry["id"], entry["title"], INCOMPLETE, f"{missing} is not installed"
        )
    if entry["id"] == _COMPAT_PYTHON:
        return _check_compat_python(runner, entry, kind)
    if entry["id"] == _SDK_CONFORMANCE:
        return _check_sdk_conformance(runner, entry)
    done = runner(argv)
    command = f"`{' '.join(argv)}` exit {done.returncode}"
    if done.returncode == 0:
        return Result(entry["id"], entry["title"], PASS, command)
    tail = (done.stdout + done.stderr).strip().splitlines()[-3:]
    detail = f"{command}: {' / '.join(tail)}"
    if entry["id"] == _PERF_INSTALLED and done.returncode == _BENCH_TOOLING_EXIT:
        return Result(entry["id"], entry["title"], INCOMPLETE, detail)
    return Result(entry["id"], entry["title"], FAIL, detail)


def _evidence_problem(item: dict) -> str | None:
    """Why a recorded item does not count as approved, or None."""
    if item.get("status") != "pass":
        return f"status is {item.get('status')!r}, not 'pass'"
    links = item.get("evidence")
    if not isinstance(links, list) or not links:
        return "no evidence links"
    for link in links:
        parsed = urlparse(link) if isinstance(link, str) else None
        if parsed is None or parsed.scheme != "https" or not parsed.netloc:
            return f"evidence link is not https: {link!r}"
    approver = item.get("approver")
    if not isinstance(approver, str) or not approver.strip():
        return "no approver"
    if not isinstance(item.get("date"), date):
        return "date is not a TOML date (YYYY-MM-DD)"
    return None


def _candidate_sha_problem(item: dict) -> str | None:
    sha = item.get(_CANDIDATE_KEY)
    if not isinstance(sha, str) or _FULL_SHA.fullmatch(sha) is None:
        return f"`{_CANDIDATE_KEY}` must be the full 40-hex commit SHA"
    return None


def _candidate_tag_problem(item: dict) -> str | None:
    tag = item.get(_CANDIDATE_TAG_KEY)
    if not isinstance(tag, str) or tag_kind(tag) != "rc":
        return f"`{_CANDIDATE_TAG_KEY}` must be the rc/vX.Y.Z-rc.N tag the run tested"
    return None


def _git_commit(runner: Runner, rev: str) -> str | None:
    """The full commit SHA of `rev`, or None when git cannot resolve it."""
    try:
        done = runner(["git", "rev-parse", "--verify", "--quiet", rev])
    except OSError:
        return None
    out = done.stdout.strip().lower()
    if done.returncode != 0 or _FULL_SHA.fullmatch(out) is None:
        return None
    return out


def check_candidate(
    runner: Runner, tag: str | None, sha: str, recorded_tag: str | None = None
) -> tuple[str, str]:
    """Whether the recorded `sha` is the commit of candidate `tag` and of `HEAD`.

    `recorded_tag`, when a record names one, must be `tag` itself. Returns a (status,
    reason) pair. A missing, malformed or unresolvable tag, or a `HEAD` git cannot read,
    is incomplete. Another tag or another commit is a failure.
    """
    if tag is None:
        return INCOMPLETE, "no --candidate given, so the approval is tied to no commit"
    if tag_kind(tag) != "rc":
        return INCOMPLETE, f"--candidate {tag!r} is not an rc/vX.Y.Z-rc.N tag"
    if recorded_tag is not None and recorded_tag != tag:
        return FAIL, f"the record is for {recorded_tag}, not --candidate {tag}"
    tagged = _git_commit(runner, f"refs/tags/{tag}^{{commit}}")
    if tagged is None:
        return INCOMPLETE, f"tag {tag} does not resolve to a commit"
    if sha.lower() != tagged:
        return FAIL, f"candidate {sha} is not the commit of {tag} ({tagged})"
    head = _git_commit(runner, "HEAD")
    if head is None:
        return INCOMPLETE, "HEAD does not resolve to a commit"
    if head != tagged:
        return FAIL, f"HEAD {head} is not the commit of {tag}; check out the candidate"
    return PASS, f"candidate {tagged} is {tag} and HEAD"


def _allowed_keys(name: str) -> set[str]:
    if name in _SMOKE_ITEMS:
        return _EVIDENCE_KEYS | {_CANDIDATE_KEY, _CANDIDATE_TAG_KEY}
    if name == _CANDIDATE_ITEM:
        return _EVIDENCE_KEYS | {_CANDIDATE_KEY}
    return set(_EVIDENCE_KEYS)


def _record_problem(key: str, item: dict) -> str | None:
    """Why the record of mandatory item `key` does not count as approved, or None."""
    bad = _evidence_problem(item)
    if bad is None and key in _TIED_ITEMS:
        bad = _candidate_sha_problem(item)
    if bad is None and key in _SMOKE_ITEMS:
        bad = _candidate_tag_problem(item)
    return bad


def check_evidence(
    path: Path,
    candidate_check: Callable[[str, str | None], tuple[str, str]] | None = None,
) -> list[Result]:
    """One result per mandatory approval, read from the evidence file.

    A missing or malformed file fails every item. Unknown keys, unknown or
    duplicate items add an `evidence-file` failure. The `release-validation` record
    must carry a full `candidate` SHA, and each `signed-artifacts-<triple>` record also
    the `candidate_tag` it tested. Once such a record passes, `candidate_check` (when
    given) decides from the SHA and the recorded tag whether it covers the selected
    candidate.
    """
    try:
        data = load_toml(path)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        reason = f"evidence file {path.name} unusable: {err}"
        return [
            Result(f"evidence:{key}", title, FAIL, reason)
            for key, title in MANDATORY_EVIDENCE.items()
        ]
    problems: list[str] = []
    unknown_top = sorted(set(data) - {"item"})
    if unknown_top:
        problems.append(f"unknown top-level keys: {', '.join(unknown_top)}")
    items = data.get("item", [])
    if not isinstance(items, list) or not all(isinstance(i, dict) for i in items):
        items = []
        problems.append("`item` must be an array of tables")
    records: dict[object, dict] = {}
    for item in items:
        name = item.get("id")
        if not isinstance(name, str):
            problems.append(f"item id must be a string, got {name!r}")
            continue
        unknown = sorted(set(item) - _allowed_keys(name))
        if unknown:
            problems.append(f"item {name!r}: unknown keys {', '.join(unknown)}")
        if name in records:
            problems.append(f"duplicate item {name!r}")
            continue
        if name not in MANDATORY_EVIDENCE:
            problems.append(f"unknown item {name!r}")
        records[name] = item
    results = []
    for key, title in MANDATORY_EVIDENCE.items():
        if key not in records:
            results.append(Result(f"evidence:{key}", title, FAIL, "no record"))
            continue
        item = records[key]
        bad = _record_problem(key, item)
        if bad:
            results.append(Result(f"evidence:{key}", title, FAIL, bad))
            continue
        detail = f"{item['approver']} {item['date']}: {', '.join(item['evidence'])}"
        status = PASS
        if key in _TIED_ITEMS and candidate_check is not None:
            status, reason = candidate_check(
                item[_CANDIDATE_KEY], item.get(_CANDIDATE_TAG_KEY)
            )
            detail = f"{detail}; {reason}"
        results.append(Result(f"evidence:{key}", title, status, detail))
    if problems:
        results.append(
            Result("evidence-file", "Evidence file is valid", FAIL, "; ".join(problems))
        )
    return results


_NIGHTLY_ID = "nightly-green"
_NIGHTLY_TITLE = "The latest nightly on main is green, or each failure is waived"
_NIGHTLY_FAILED = {"failure", "timed_out", "cancelled", "startup_failure", "action_required"}
# The waiver `job` that stands for a run that failed with no failed job to name.
_WHOLE_RUN = "(run)"
# nightly.yml's `run-name` for a run that tests the whole suite on every heavy leg: the weekly
# scheduled run, or a manual dispatch with `scope: full`. The run list carries no dispatch
# inputs, so this title is how the gate tells a full dispatch from a surface one.
_NIGHTLY_FULL_TITLE = "Nightly (full suite)"
# Enough runs of each event to reach the latest full-suite one: one a week among the daily ones.
_NIGHTLY_RUNS_PAGE = 30
# The events whose full-suite runs count as evidence, each listed by its own query.
_NIGHTLY_FULL_EVENTS = ("schedule", "workflow_dispatch")
# The oldest full-suite run that still counts as evidence, by its `created_at`.
_NIGHTLY_FULL_MAX_AGE = timedelta(days=7)


def _gh_json(runner: Runner, path: str) -> dict:
    """A GitHub REST object, or ValueError/RuntimeError when it cannot be read."""
    done = runner(["gh", "api", path])
    if done.returncode != 0:
        raise RuntimeError(f"gh api {path}: {done.stderr.strip() or 'failed'}")
    try:
        data = json.loads(done.stdout)
    except json.JSONDecodeError as err:
        raise ValueError(f"gh api {path}: output is not JSON ({err.msg})") from err
    if not isinstance(data, dict):
        raise TypeError(f"gh api {path}: expected a JSON object")
    return data


def _waiver_problem(entry: object) -> str | None:
    if not isinstance(entry, dict):
        return "a waiver is not a table"
    if not isinstance(entry.get("run"), int) or isinstance(entry.get("run"), bool):
        return "a waiver `run` must be an integer run id"
    for key in ("job", "bead", "reason"):
        value = entry.get(key)
        if not isinstance(value, str) or not value.strip():
            return f"a waiver lacks a string `{key}`"
    return None


_JOBS_PAGE = 100
# GitHub caps a run at a few hundred jobs; more pages than this means a broken reply.
_JOBS_MAX_PAGES = 20


def _nightly_jobs(
    runner: Runner, repo: str, run_id: int, attempt: int
) -> list[tuple[str, str]]:
    """Every (name, conclusion) of the jobs of the completed attempt, across all pages.

    The jobs come from that attempt, not from `filter=latest`, which would follow a rerun
    that started after the run list was read. The whole reply is checked before any waiver
    applies: a row without a string `name` and `conclusion`, a missing `total_count` or one
    that changes between pages, or pages that end short of it or overrun it raise
    ValueError, so a partial list is never judged.
    """
    rows: list[object] = []
    total: object = None
    for page in range(1, _JOBS_MAX_PAGES + 1):
        reply = _gh_json(
            runner,
            f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs"
            f"?per_page={_JOBS_PAGE}&page={page}",
        )
        first, (total, batch) = total, (reply.get("total_count"), reply.get("jobs"))
        if not isinstance(total, int) or isinstance(total, bool) or not isinstance(batch, list):
            raise ValueError(f"run {run_id}: the jobs list is unreadable")
        if first is not None and total != first:
            raise ValueError(
                f"run {run_id}: the jobs total changed from {first} to {total} between pages"
            )
        rows += batch
        if len(rows) >= total or not batch:
            break
    if len(rows) != total:
        raise ValueError(
            f"run {run_id}: the jobs list has {len(rows)} of {total} jobs; reply incomplete"
        )
    jobs = []
    for row in rows:
        if not (
            isinstance(row, dict)
            and isinstance(row.get("name"), str)
            and isinstance(row.get("conclusion"), str)
        ):
            raise ValueError(f"run {run_id}: a job lacks a string `name` or `conclusion`")
        jobs.append((row["name"], row["conclusion"]))
    return jobs


def _judge_nightly_run(runner: Runner, repo: str, run: object, waivers: Path) -> Result:
    """Pass when `run` succeeded, or every failed job of it has a waiver naming the run."""
    if not isinstance(run, dict):
        raise TypeError("a nightly run is not a JSON object")
    run_id, conclusion = run.get("id"), run.get("conclusion")
    attempt = run.get("run_attempt")
    if not isinstance(run_id, int) or not isinstance(conclusion, str):
        raise ValueError("the latest nightly run lacks an `id` or a `conclusion`")
    where = f"run {run_id} ({run.get('html_url', 'no url')})"
    if conclusion == "success":
        return Result(_NIGHTLY_ID, _NIGHTLY_TITLE, PASS, f"{where} succeeded")
    if not isinstance(attempt, int) or isinstance(attempt, bool):
        raise ValueError(f"{where} lacks an integer `run_attempt`")
    jobs = _nightly_jobs(runner, repo, run_id, attempt)
    failed = sorted(
        name for name, job_conclusion in jobs if job_conclusion in _NIGHTLY_FAILED
    ) or [_WHOLE_RUN]
    try:
        entries = load_toml(waivers).get("waiver", [])
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        raise ValueError(f"{waivers.name} unusable: {err}") from err
    if not isinstance(entries, list):
        raise TypeError(f"{waivers.name}: `waiver` must be an array of tables")
    for entry in entries:
        bad = _waiver_problem(entry)
        if bad:
            raise ValueError(f"{waivers.name}: {bad}")
    waived = {e["job"] for e in entries if e["run"] == run_id}
    open_jobs = [job for job in failed if job not in waived]
    if open_jobs:
        return Result(
            _NIGHTLY_ID,
            _NIGHTLY_TITLE,
            FAIL,
            f"{where} is {conclusion}; no waiver with a bead and a reason for: "
            + ", ".join(open_jobs),
        )
    return Result(
        _NIGHTLY_ID,
        _NIGHTLY_TITLE,
        PASS,
        f"{where} is {conclusion}; every failure is waived: " + ", ".join(failed),
    )


def _nightly_runs(runner: Runner, repo: str, event: str) -> list[object]:
    """The latest completed nightly.yml runs on main started by `event`, newest first."""
    runs = _gh_json(
        runner,
        f"repos/{repo}/actions/workflows/nightly.yml/runs"
        f"?event={event}&branch=main&status=completed&per_page={_NIGHTLY_RUNS_PAGE}",
    ).get("workflow_runs")
    if not isinstance(runs, list):
        raise ValueError(f"the {event} nightly run list is unreadable")
    return runs


def _run_created(run: dict) -> datetime:
    """The run's `created_at`, or ValueError when it is not a UTC-offset ISO timestamp."""
    created = run.get("created_at")
    try:
        when = datetime.fromisoformat(created) if isinstance(created, str) else None
    except ValueError:
        when = None
    if when is None or when.tzinfo is None:
        raise ValueError(f"nightly run {run.get('id')} lacks a readable `created_at`")
    return when


def _full_suite_problem(runner: Runner, run: dict, created: datetime, now: datetime) -> str | None:
    """Why full-suite `run` is no evidence for the release commit, `HEAD`, or None."""
    if now - created > _NIGHTLY_FULL_MAX_AGE:
        return f"run {run.get('id')} was created {created.isoformat()}, over 7 days ago"
    sha = run.get("head_sha")
    if not isinstance(sha, str) or _FULL_SHA.fullmatch(sha) is None:
        return f"run {run.get('id')} lacks a full `head_sha`"
    try:
        known = runner(["git", "cat-file", "-e", f"{sha}^{{commit}}"]).returncode == 0
        ancestor = known and (
            runner(["git", "merge-base", "--is-ancestor", sha, "HEAD"]).returncode == 0
        )
    except OSError:
        known = ancestor = False
    if not ancestor:
        why = "not an ancestor of HEAD" if known else "not in this checkout"
        return f"run {run.get('id')} tested {sha}, {why}"
    return None


def _full_suite_evidence(
    runner: Runner, schedule: list[object], dispatch: list[object], now: datetime
) -> dict:
    """The newest full-suite run, scheduled or dispatched, that counts for `HEAD`.

    It counts when it tested an ancestor of `HEAD` and is at most `_NIGHTLY_FULL_MAX_AGE`
    old. ValueError when none among the listed runs does, naming why each one does not.
    """
    full = [
        (run, _run_created(run))
        for run in (*schedule, *dispatch)
        if isinstance(run, dict) and run.get("display_title") == _NIGHTLY_FULL_TITLE
    ]
    full.sort(key=lambda pair: pair[1], reverse=True)
    skipped = []
    for run, created in full:
        problem = _full_suite_problem(runner, run, created, now)
        if problem is None:
            return run
        skipped.append(problem)
    raise ValueError(
        f"no completed full-suite nightly ({_NIGHTLY_FULL_TITLE!r}) on main from the last "
        f"7 days on an ancestor of HEAD among the latest {_NIGHTLY_RUNS_PAGE} scheduled and "
        f"{_NIGHTLY_RUNS_PAGE} dispatched runs" + (f": {'; '.join(skipped)}" if skipped else "")
    )


def check_nightly(
    runner: Runner, repo: str, waivers: Path, *, now: datetime | None = None
) -> Result:
    """Pass when the latest full-suite nightly run on main succeeded, and the latest daily one.

    The full-suite run (`_NIGHTLY_FULL_TITLE`) is the weekly scheduled one or a dispatch
    with `scope: full`, whichever is newer, among those that tested an ancestor of `HEAD`
    and were created at most seven days before `now`. The latest completed scheduled daily
    run is judged too when it is newer: a full run reruns every daily job, so it supersedes
    an older daily run, and a daily pass does not clear a failure that only the whole suite
    shows. Otherwise every failed job of a judged run needs a waiver in `waivers` that names
    the run, a bead and a reason. Anything that cannot be read is incomplete, never a pass:
    no completed scheduled run, no full-suite run that counts, an unreadable run list or
    waiver file.
    """
    now = now or datetime.now(UTC)
    runs = _nightly_runs(runner, repo, "schedule")
    if not runs or not isinstance(runs[0], dict):
        raise ValueError("no completed nightly run on main to judge")
    dispatch = _nightly_runs(runner, repo, "workflow_dispatch")
    full = _full_suite_evidence(runner, runs, dispatch, now)
    daily = next(
        (
            run
            for run in runs
            if isinstance(run, dict) and run.get("display_title") != _NIGHTLY_FULL_TITLE
        ),
        None,
    )
    newer_daily = daily is not None and _run_created(daily) > _run_created(full)
    judged = [daily, full] if newer_daily else [full]
    results = [_judge_nightly_run(runner, repo, run, waivers) for run in judged]
    status = FAIL if any(r.status == FAIL for r in results) else PASS
    return Result(
        _NIGHTLY_ID, _NIGHTLY_TITLE, status, "; ".join(r.evidence for r in results)
    )


def _report_only_on_a_candidate(kind: str | None, result: Result) -> Result:
    """Keep a red or unreadable nightly from blocking a release candidate.

    A candidate's release build runs the heavy tier on its own commit (release-build.yml),
    so the nightly item only reports there, with its status in the evidence. A stable tag
    still blocks.
    """
    if kind != "rc" or result.status == PASS:
        return result
    evidence = f"reported, not blocking a candidate: {result.status}: {result.evidence}"
    return Result(result.id, result.title, PASS, evidence)


_LATEST_ID = "latest-release"
_LATEST_TITLE = "GitHub's latest release is a stable app release (vX.Y.Z)"


def check_latest_release(runner: Runner, repo: str) -> Result:
    """Pass when `releases/latest` of `repo` is a published, non-prerelease `vX.Y.Z`."""
    release = _gh_json(runner, f"repos/{repo}/releases/latest")
    bad = latest_release.problem(release)
    if bad:
        return Result(_LATEST_ID, _LATEST_TITLE, FAIL, bad)
    return Result(_LATEST_ID, _LATEST_TITLE, PASS, f"latest release: {release['tag_name']}")


def _guard(result_id: str, title: str, fn: Callable[[], Result]) -> Result:
    try:
        return fn()
    except FileNotFoundError as err:
        return Result(result_id, title, INCOMPLETE, f"{err.filename} is not installed")
    except (RuntimeError, TypeError, ValueError) as err:
        return Result(result_id, title, INCOMPLETE, str(err))


def _command_results(config: dict, runner: Runner, kind: str | None) -> list[Result]:
    """Run the pinned commands; check_suites_configured reports the rest."""
    return [
        check_command(runner, entry, kind)
        for entry in config.get("command", [])
        if isinstance(entry, dict)
        and isinstance(entry.get("id"), str)
        and entry.get("id") in TRUSTED_COMMANDS
        and _pin_problem(entry["id"], entry.get("run")) is None
    ]


def run_gate(
    config: dict,
    runner: Runner = run_process,
    evidence: Path = _EVIDENCE,
    *,
    commands_only: bool = False,
    tag: str | None = None,
    pending: Path = _PENDING,
    candidate: str | None = None,
    nightly_repo: str | None = None,
    waivers: Path = _WAIVERS,
    release_repo: str | None = None,
    docs_root: Path = REPO_ROOT,
) -> list[Result]:
    """Run every item, or with `commands_only` just the pinned commands.

    Command-only mode skips the tracker queries and the evidence file. It still
    checks that every mandatory suite is configured with its pinned argv, the
    pending compatibility rows for `tag` and the install docs under `docs_root`. Full
    mode also ties the `release-validation` approval to the `candidate` tag, and holds
    the install docs to the stable rules.
    """
    kind = _run_kind(tag)
    checked = [
        check_suites_configured(config),
        check_compat_pending(pending, tag),
        check_docs_released(docs_root, tag, candidate=candidate, full=not commands_only),
    ]
    if nightly_repo:
        repo = nightly_repo
        nightly = _guard(
            _NIGHTLY_ID,
            _NIGHTLY_TITLE,
            lambda: check_nightly(runner, repo, waivers),
        )
        checked.append(_report_only_on_a_candidate(kind, nightly))
    if release_repo:
        owner = release_repo
        checked.append(
            _guard(_LATEST_ID, _LATEST_TITLE, lambda: check_latest_release(runner, owner))
        )
    if commands_only:
        return [*checked, *_command_results(config, runner, kind)]
    beads = config.get("beads", {})
    label = beads.get("release_label", "release:3.0.0")
    allowed = set(beads.get("allowed_open", []))
    results = [
        _guard(
            "release-beads",
            f"All {label} beads closed",
            lambda: check_release_beads_closed(runner, label, allowed),
        ),
        _guard("no-stubs", "Zero open stub beads", lambda: check_no_open_stubs(runner)),
        _guard(
            "soft-blocked",
            "No open soft-blocked bead with an open swap bead",
            lambda: check_soft_blocked(runner),
        ),
        *checked,
    ]
    results += _command_results(config, runner, kind)
    # Five records are tied to the candidate; git resolves its tag and HEAD once.
    resolve_once = functools.cache(lambda *argv: runner(list(argv)))
    return results + check_evidence(
        evidence,
        lambda sha, recorded_tag: check_candidate(
            lambda argv: resolve_once(*argv), candidate, sha, recorded_tag
        ),
    )


def exit_code(results: Sequence[Result]) -> int:
    if any(r.status == FAIL for r in results):
        return 1
    return 2 if any(r.status == INCOMPLETE for r in results) else 0


def render_markdown(results: Sequence[Result]) -> str:
    lines = ["| Item | Status | Evidence |", "| --- | --- | --- |"]
    lines += [
        f"| {r.title} | {r.status.upper()} | {r.evidence.replace('|', '/')} |"
        for r in results
    ]
    return "\n".join(lines)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=_CONFIG)
    parser.add_argument("--evidence", type=Path, default=_EVIDENCE)
    parser.add_argument(
        "--json", action="store_true", help="print JSON instead of a table"
    )
    parser.add_argument(
        "--commands-only",
        action="store_true",
        help="run only the pinned commands; skip the tracker and evidence items",
    )
    parser.add_argument(
        "--tag",
        help="the tag this run is for (rc/vX.Y.Z-rc.N or vX.Y.Z); without it the "
        "compatibility items report as on an rc tag",
    )
    parser.add_argument(
        "--pending",
        type=Path,
        default=_PENDING,
        help="the pending preserve rows (default: docs/contract/compat/pending.toml)",
    )
    parser.add_argument(
        "--candidate",
        help="the rc/vX.Y.Z-rc.N tag of the final candidate; the release-validation "
        "approval passes only when it covers that tag's commit and HEAD",
    )
    parser.add_argument(
        "--nightly-repo",
        metavar="OWNER/NAME",
        help="also require the latest nightly on main to be green or waived in "
        "scripts/nightly-waivers.toml; fails closed when the status cannot be read",
    )
    parser.add_argument("--waivers", type=Path, default=_WAIVERS)
    parser.add_argument(
        "--release-repo",
        metavar="OWNER/NAME",
        help="also require GitHub's latest release of the repository to be a stable "
        "vX.Y.Z app release; fails closed when it cannot be read",
    )
    args = parser.parse_args(argv)
    config = load_toml(args.config)
    with mock.patch.dict(os.environ):
        # The release identity of the run: `--tag`, else the candidate being promoted, so
        # V6 never compares a checked-out candidate with its own lock. Compatibility-mode
        # selection keeps using `--tag` alone.
        identity = args.tag or args.candidate
        if identity:
            os.environ["SLOPVAC_RELEASE_TAG"] = identity
        else:
            os.environ.pop("SLOPVAC_RELEASE_TAG", None)
        results = run_gate(
            config,
            run_process,
            args.evidence,
            commands_only=args.commands_only,
            tag=args.tag,
            pending=args.pending,
            candidate=args.candidate,
            nightly_repo=args.nightly_repo,
            waivers=args.waivers,
            release_repo=args.release_repo,
        )
    if args.json:
        print(json.dumps([asdict(r) for r in results], indent=2))
    else:
        print(render_markdown(results))
    return exit_code(results)


if __name__ == "__main__":
    sys.exit(main())
