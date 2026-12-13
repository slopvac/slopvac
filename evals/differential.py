"""Differential checks over the engine: `lint --fix` idempotence, output-format agreement
and no panic.

    python -m evals differential --engine ./slopvac --cache <dir> --out report.json

The contract is `docs/design/0003-release-validation.md`, "Properties and differential
checks". The harness stages the documents that `python -m evals run` lints, through the
same `runner.stage_documents` and `runner.staged_engine_for`, and every golden input of
`tests/golden/v3/inputs.toml`, in a scratch directory. Nothing runs `--fix` on a
repository file, the eval cache or the golden tree: the fix checks run on a second copy.

Checks, per input:

- fix: `lint --fix` runs twice on a copy. The second run must change nothing. In
  `code-comments` mode 3.0 emits no fix, so the first run must change nothing either.
- formats: `json`, `text`, `sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and
  `github` report the same (rule, line, column, severity). A format compares only the
  fields it carries, in its own column unit. Every report is validated against its
  contract first, and an invalid one is an engine error, never an empty finding list.
- crash: exit 101, a signal or a panic message on stderr, in any run.

The report quotes no corpus text: ids, rule ids, lines and columns only. A value that
fails validation is named by its field and never echoed.

Exit 0: every check holds. Exit 1: a check failed. Exit 2: the run is incomplete, and it
wins over exit 1; the report still lists every failed check. Incomplete means an engine
error, a timeout, an engine exit 2 on any fix or format run, a batch failure that no
single input explains, a missing text, an empty selection or a skip that is not in
`ALLOWED_SKIPS`. A batch that fails is rerun one input at a time only to attribute the
failure. The retry never clears it.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET
from collections import Counter
from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, NamedTuple
from urllib.parse import unquote

from . import corpuslib as lib
from . import procs, runner

REPORT_SCHEMA = 1
REPO_ROOT = lib.EVALS_DIR.parent
GOLDEN_TOML = REPO_ROOT / "tests/golden/v3/inputs.toml"
BATCH = runner.BATCH
TIMEOUT = 300  # seconds for one engine call
CODE_COMMENTS = ("--mode", "code-comments")
PANIC = re.compile(r"panicked at|thread '[^']*' panicked|stack backtrace", re.IGNORECASE)
# `lint` exits 0 (pass), 1 (a gate failed) or 2 (incomplete); docs/contract/lint-report.md:34.
LINT_EXITS = frozenset({0, 1, 2})


class Row(NamedTuple):
    """One finding as a format reports it. `spanless` marks a json finding with no `span`."""

    rule: str
    line: int
    column: int | None
    severity: str | None
    spanless: bool = False

    def reported(self) -> list[Any]:
        return [self.rule, self.line, self.column, self.severity]


class ParseError(ValueError):
    """An engine output does not have the documented shape. The message holds no text of it."""


# --- column units ------------------------------------------------------------------------
#
# docs/contract/positions.md:299-307 gives the unit of each format. `json` and `text` count
# code points, which is the baseline. The other columns are converted from it with the
# source line, so the comparison never trusts a unit it inferred from the output.


def _units(unit: str, char: str) -> int:
    if unit == "utf-16":
        return 2 if ord(char) > 0xFFFF else 1
    if unit == "utf-8":
        return len(char.encode("utf-8"))
    return 1


def split_lines(text: str) -> list[str]:
    """Lines by LF, CRLF and a lone CR (positions.md:41), without a leading BOM (:34)."""
    lines = re.split(r"\r\n|\n|\r", text.removeprefix("\ufeff"))
    return lines


def native_column(lines: Sequence[str], line: int, column: int, unit: str) -> int:
    """The column of code-point column `column` on `line`, counted in `unit`."""
    text = lines[line - 1] if 0 < line <= len(lines) else ""
    prefix = text[: column - 1]
    past_end = max(0, column - 1 - len(text))
    return 1 + sum(_units(unit, c) for c in prefix) + past_end


# --- format readers ----------------------------------------------------------------------
#
# Each reader validates its report against the contract before it keeps a row. A report
# of the wrong shape raises `ParseError`, and the caller records an engine error (exit 2).
# A message names a field, never the value that failed.

SEVERITIES = frozenset({"error", "warning", "suggestion"})  # rules.md:33
RULE_ID = runner.RULE_ID_PATTERN  # common.schema.json `RuleId`, as the runner reads it
MAX_RULE_ID = 128
OTHER_SEVERITY = re.compile(
    r"[A-Za-z]{1,16}"
)  # a vocabulary no document maps; not compared
# positions.md:301, 315: slopvac declares UTF-16 code units, so a SARIF run must say so.
SARIF_COLUMN_KIND = "utf16CodeUnits"


def _is_notice(code: str) -> bool:
    """A notice code is kebab-case (runner.CODE_PATTERN); a rule id holds `.` or `:`."""
    return bool(runner.CODE_PATTERN.fullmatch(code))


def _int(value: Any, field_name: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 1:
        raise ParseError(f"{field_name} is not a positive integer")
    return value


def _str(value: Any, field_name: str) -> str:
    if not isinstance(value, str):
        raise ParseError(f"{field_name} is not a string")
    return value


def _rule(value: Any, field_name: str) -> str:
    rule = _str(value, field_name)
    if len(rule) > MAX_RULE_ID or not RULE_ID.fullmatch(rule):
        raise ParseError(f"{field_name} is not a rule id")
    return rule


def _severity(value: Any, field_name: str, *, compared: bool) -> str:
    sev = _str(value, field_name)
    if compared:
        if sev not in SEVERITIES:
            raise ParseError(f"{field_name} is not a documented severity")
    elif not OTHER_SEVERITY.fullmatch(sev):
        raise ParseError(f"{field_name} is not a severity word")
    return sev


def _mapping(value: Any, field_name: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ParseError(f"{field_name} is not an object")
    return value


def _list(value: Any, field_name: str) -> list[Any]:
    if not isinstance(value, list):
        raise ParseError(f"{field_name} is not an array")
    return value


def _need(obj: Mapping[str, Any], key: str, where: str) -> Any:
    if key not in obj:
        raise ParseError(f"{where} lacks the field {key}")
    return obj[key]


def _slot(found: dict[str, list[Row]], path: str) -> list[Row]:
    if path not in found:
        raise ParseError("the output names a file that this run did not pass")
    return found[path]


def _empty(names: Iterable[str]) -> dict[str, list[Row]]:
    return {name: [] for name in names}


def read_json(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    seen: set[str] = set()
    report = _mapping(json.loads(out), "the json report")
    for entry in _list(_need(report, "documents", "the json report"), "documents"):
        entry = _mapping(entry, "a json document")
        path = _str(_need(entry, "path", "a json document"), "document path")
        slot = _slot(found, path)
        if path in seen:
            raise ParseError("the json report lists a document twice")
        seen.add(path)
        for f in _list(_need(entry, "findings", "a json document"), "findings"):
            f = _mapping(f, "a json finding")
            if "origin" in f:
                raise ParseError("a finding with an origin has no comparable position")
            slot.append(
                Row(
                    _rule(_need(f, "rule_id", "a json finding"), "rule_id"),
                    _int(_need(f, "line", "a json finding"), "line"),
                    _int(_need(f, "column", "a json finding"), "column"),
                    _severity(
                        _need(f, "severity", "a json finding"), "severity", compared=True
                    ),
                    "span" not in f,
                )
            )
    if seen != set(names):
        raise ParseError("the json report lacks a document that this run passed")
    return found


TEXT_LINE = re.compile(
    r"^(?P<path>\S+?):(?P<line>\d+):(?P<col>\d+) (?P<sev>\S+) (?P<rule>\S+) ",
    re.MULTILINE,
)
TEXT_SUMMARY = re.compile(r"^(\d+) documents, (\d+) findings \(", re.MULTILINE)


def read_text(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    count = 0
    for m in TEXT_LINE.finditer(out):
        count += 1
        _slot(found, m["path"]).append(
            Row(
                _rule(m["rule"], "rule id"),
                _int(int(m["line"]), "line"),
                _int(int(m["col"]), "column"),
                _severity(m["sev"], "severity", compared=True),
            )
        )
    # The summary line ends the output (lint-report.md:221). Its counts check that no
    # finding line went unread, so an empty output is valid only with a summary.
    summary = TEXT_SUMMARY.findall(out)
    if len(summary) != 1:
        raise ParseError("the text report has no single summary line")
    if int(summary[0][0]) != len(names) or int(summary[0][1]) != count:
        raise ParseError("the text summary does not match the findings or documents read")
    return found


def read_sarif(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    report = _mapping(json.loads(out), "the sarif report")
    for run in _list(_need(report, "runs", "the sarif report"), "runs"):
        run = _mapping(run, "a sarif run")
        if _need(run, "columnKind", "a sarif run") != SARIF_COLUMN_KIND:
            raise ParseError("columnKind is not utf16CodeUnits (positions.md:301)")
        for r in _list(_need(run, "results", "a sarif run"), "results"):
            r = _mapping(r, "a sarif result")
            locations = _list(_need(r, "locations", "a sarif result"), "locations")
            if not locations:
                raise ParseError("a sarif result has no location")
            loc = _mapping(
                _need(
                    _mapping(locations[0], "a location"), "physicalLocation", "a location"
                ),
                "physicalLocation",
            )
            region = _mapping(_need(loc, "region", "a sarif result"), "region")
            art = _mapping(
                _need(loc, "artifactLocation", "a location"), "artifactLocation"
            )
            path = unquote(_str(_need(art, "uri", "artifactLocation"), "uri"))
            col = region.get("startColumn")
            _slot(found, path).append(
                Row(
                    _rule(_need(r, "ruleId", "a sarif result"), "ruleId"),
                    _int(_need(region, "startLine", "region"), "startLine"),
                    None if col is None else _int(col, "startColumn"),
                    _severity(
                        _need(r, "level", "a sarif result"), "level", compared=False
                    ),
                )
            )
    return found


def read_rdjsonl(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for row in out.splitlines():
        if not row.strip():
            continue
        d = _mapping(json.loads(row), "an rdjsonl row")
        code = _mapping(_need(d, "code", "an rdjsonl row"), "code")
        value = _str(_need(code, "value", "code"), "code.value")
        if _is_notice(value):
            continue
        loc = _mapping(_need(d, "location", "an rdjsonl row"), "location")
        rng = _mapping(_need(loc, "range", "location"), "range")
        start = _mapping(_need(rng, "start", "range"), "start")
        col = start.get("column")
        _slot(found, _str(_need(loc, "path", "location"), "path")).append(
            Row(
                _rule(value, "code.value"),
                _int(_need(start, "line", "start"), "line"),
                None if col is None else _int(col, "column"),
                _severity(
                    _need(d, "severity", "an rdjsonl row"), "severity", compared=False
                ),
            )
        )
    return found


def read_codeclimate(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for d in _list(json.loads(out), "the codeclimate report"):
        d = _mapping(d, "a codeclimate issue")
        check = _str(_need(d, "check_name", "a codeclimate issue"), "check_name")
        if _is_notice(check):
            continue
        loc = _mapping(_need(d, "location", "a codeclimate issue"), "location")
        lines = _mapping(_need(loc, "lines", "location"), "lines")
        _slot(found, _str(_need(loc, "path", "location"), "path")).append(
            Row(
                _rule(check, "check_name"),
                _int(_need(lines, "begin", "lines"), "begin"),
                None,
                _severity(
                    _need(d, "severity", "a codeclimate issue"),
                    "severity",
                    compared=False,
                ),
            )
        )
    return found


JUNIT_CASE = re.compile(r"(\S+) (\d+):(\d+)")
JUNIT_OUT = re.compile(r"(\d+):(\d+) (\S+) ")


def read_junit(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    root = ET.fromstring(out)
    if root.tag != "testsuites":
        raise ParseError("the junit root is not testsuites")
    seen: set[str] = set()
    for suite in root.findall("testsuite"):
        if suite.get("name") == "slopvac":  # the notices suite, lint-report.md:243
            continue
        seen.add(suite.get("name", ""))
        for case in suite.findall("testcase"):
            m = JUNIT_CASE.fullmatch(case.get("name", ""))
            if m is None:  # the gate case
                continue
            out_m = JUNIT_OUT.match(case.findtext("system-out", ""))
            if out_m is None:
                raise ParseError("a junit case has no severity in system-out")
            _slot(found, case.get("classname", "")).append(
                Row(
                    _rule(m[1], "case name"),
                    _int(int(m[2]), "line"),
                    _int(int(m[3]), "column"),
                    _severity(out_m[3], "severity", compared=False),
                )
            )
    if seen != set(names):
        raise ParseError(
            "the junit report lacks a suite for a document that this run passed"
        )
    return found


def read_checkstyle(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    root = ET.fromstring(out)
    if root.tag != "checkstyle":
        raise ParseError("the checkstyle root is not checkstyle")
    for file in root.findall("file"):
        name = file.get("name", "")
        for err in file.findall("error"):
            if err.get("line") is None:  # a notice has no line, lint-report.md:244
                continue
            _slot(found, name).append(
                Row(
                    _rule(err.get("source"), "source"),
                    _int(int(err.get("line", "")), "line"),
                    _int(int(err.get("column", "")), "column"),
                    _severity(err.get("severity"), "severity", compared=False),
                )
            )
    return found


GITHUB_LINE = re.compile(
    r"^::(?P<level>\w+) file=(?P<file>[^,]*),line=(?P<line>\d+)(?:,col=(?P<col>\d+))?,"
    r"title=(?P<title>[^:\n]*)::",
    re.MULTILINE,
)


def read_github(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    commands = sum(1 for line in out.splitlines() if line.startswith("::"))
    read = 0
    for m in GITHUB_LINE.finditer(out):
        read += 1
        rule = unquote(m["title"])
        if _is_notice(rule):
            continue
        if m["col"] is None:
            raise ParseError("a github annotation has no column")
        _slot(found, unquote(m["file"])).append(
            Row(
                _rule(rule, "title"),
                _int(int(m["line"]), "line"),
                _int(int(m["col"]), "column"),
                _severity(m["level"], "level", compared=False),
            )
        )
    if read != commands:
        raise ParseError("a github command line does not have the documented shape")
    return found


@dataclass(frozen=True)
class FormatSpec:
    read: Callable[[str, Sequence[str]], dict[str, list[Row]]]
    unit: str | None  # the column unit, or None when the format carries no column
    severity: bool  # a documented severity mapping exists, so severity is compared
    cite: str  # the documentation lines for the unit and the severity decision


_POS = "docs/contract/positions.md"
_SEV = "docs/contract/rules.md:33, docs/contract/lint-report.md:221"
# Severity is compared where a documented table exists. `json` carries the `Severity`
# values (rules.md:33, lint-report.md:429) and `text` prints them (lint-report.md:221).
# For the other formats the documentation maps only root notices (lint-report.md:238-244),
# never a finding, so their severity is not compared. The report lists each of them under
# `coverage_gaps.severity_not_compared`, so no reader takes the gap for agreement.
FORMATS: dict[str, FormatSpec] = {
    "json": FormatSpec(read_json, "code-point", True, f"{_POS}:300; {_SEV}"),
    "text": FormatSpec(read_text, "code-point", True, f"{_POS}:299; {_SEV}"),
    "sarif": FormatSpec(read_sarif, "utf-16", False, f"{_POS}:301"),
    "rdjsonl": FormatSpec(read_rdjsonl, "utf-8", False, f"{_POS}:302"),
    "codeclimate": FormatSpec(read_codeclimate, None, False, f"{_POS}:303"),
    "junit": FormatSpec(read_junit, "code-point", False, f"{_POS}:304"),
    "checkstyle": FormatSpec(read_checkstyle, "code-point", False, f"{_POS}:305"),
    "github": FormatSpec(read_github, "code-point", False, f"{_POS}:307"),
}
SEVERITY_GAP = (
    "severity not compared: finding-severity mapping unpublished (slopvac-8l4.23.49)"
)
SPANLESS_NOTE = (
    "sarif and rdjsonl may omit the column of a finding with no span, one spanless "
    "json row for one missing column; the contract is open (slopvac-8l4.23.50)"
)
# The formats that omit the column of a finding with no span. No contract page says what
# the column of such a finding means, so only these two may omit it (lead ruling pending).
SPANLESS_COLUMN_OMITTED = frozenset({"sarif", "rdjsonl"})

# Skipped inputs that were reviewed and are expected, with the exact reason the harness
# gives. The source is j2/skipped-triage.md: each is a corpus or harness defect that the
# engine never sees, and `evals run` skips it the same way. Any other skip, or a listed id
# with another reason, makes the run incomplete.
ALLOWED_SKIPS: dict[str, str] = {
    "ui-strings.element-hq-element-web.src-i18n-strings-en-en-json-1.afacca": "not valid JSON",
    "ui-strings.go-gitea-gitea.options-locale-locale-en-us-ini-1.216cc5": "not valid INI",
    "twin.mistral.ui-strings.home-assistant-core.homeassistant-components-awair-strings-json.741735": "not valid JSON",
}


# --- inputs ------------------------------------------------------------------------------


@dataclass(frozen=True)
class Item:
    section: str  # "corpus" or "golden"
    key: str  # a document id, or a golden input path
    name: str  # the file name in the work directory
    source: Path
    mode: tuple[str, ...]
    extra: tuple[str, ...]  # engine arguments, as `evals run` passes them


@dataclass(frozen=True)
class Skip:
    reason: str
    documented: bool  # a documented skip does not make the run incomplete


@dataclass(frozen=True)
class Golden:
    id: str
    path: str
    sha256: str
    surface: str


def load_golden(toml_path: Path = GOLDEN_TOML, root: Path = REPO_ROOT) -> list[Golden]:
    data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
    out = []
    for row in data["input"]:
        if row["surface"] not in ("prose", "code-comments"):
            raise runner.EngineError(
                f"golden input {row['path']} has the surface {row['surface']!r}, which is not known"
            )
        out.append(Golden(row["id"], row["path"], row["sha256"], row["surface"]))
    return out


def stage_items(
    engine: runner.Engine,
    manifest: Mapping[str, Any],
    cache: Path,
    golden: Sequence[Golden],
    golden_root: Path,
    stage: Path,
    config: Path | None,
) -> tuple[list[Item], dict[str, Skip], runner.Engine]:
    """Stage every selected document and golden input and list them.

    Documents go through `runner.stage_documents`, the function `evals run` stages with,
    under the engine arguments `runner.staged_engine_for` builds. A golden input runs
    with the engine's own arguments and no config. An input that cannot be staged is
    `skipped` with its reason.
    """
    staged = runner.stage_documents(
        (d for d in manifest["documents"] if runner.default_selector(d)),
        engine,
        cache,
        stage,
        skip_missing=True,
    )
    staged_engine = runner.staged_engine_for(engine, stage, config)
    items: list[Item] = []
    skipped = {
        doc_id: Skip(reason, ALLOWED_SKIPS.get(doc_id) == reason)
        for doc_id, reason in staged.skipped.items()
    }
    for kind, by_path in staged.groups.items():
        for path, doc in by_path.items():
            items.append(
                Item(
                    "corpus",
                    doc["id"],
                    Path(path).name,
                    Path(path),
                    CODE_COMMENTS if kind == "code" else (),
                    staged_engine.extra_args,
                )
            )
    for g in golden:
        source = golden_root / g.path
        if not source.is_file():
            skipped[g.path] = Skip("the golden input is not a file", False)
            continue
        if hashlib.sha256(source.read_bytes()).hexdigest() != g.sha256:
            skipped[g.path] = Skip(
                "the golden input differs from its sha256 in inputs.toml", False
            )
            continue
        # An eval corpus file ends in `.corpus` so prose gates skip it; the golden
        # harness lints it as Markdown (scripts/contract/golden.py:153-154).
        suffix = ".md" if source.suffix == ".corpus" else source.suffix
        target = stage / f"golden-{g.id}{suffix}"
        shutil.copyfile(source, target)
        items.append(
            Item(
                "golden",
                g.path,
                target.name,
                target,
                CODE_COMMENTS if g.surface == "code-comments" else (),
                engine.extra_args,
            )
        )
    names = [i.name for i in items]
    if len(set(names)) != len(names):
        raise runner.EngineError("two inputs stage under one file name")
    return items, skipped, staged_engine


# --- running the engine ------------------------------------------------------------------


@dataclass(frozen=True)
class Run:
    names: tuple[str, ...]
    returncode: int | None  # None: the call timed out
    stdout: str
    stderr: str

    @property
    def crashed(self) -> bool:
        rc = self.returncode
        return rc is not None and (rc == 101 or rc < 0 or bool(PANIC.search(self.stderr)))

    @property
    def clean(self) -> bool:
        """Exit 0 or 1. Exit 2 (incomplete), a timeout and any other exit are not clean."""
        return self.returncode in (0, 1) and not self.crashed


def _call(argv: Sequence[str], names: Sequence[str], cwd: Path, timeout: float) -> Run:
    try:
        proc = procs.run_group(argv, timeout=timeout, cwd=cwd)
    except subprocess.TimeoutExpired:
        return Run(tuple(names), None, "", "")
    return Run(tuple(names), proc.returncode, proc.stdout, proc.stderr)


@dataclass
class Result:
    item: Item
    fix: dict[str, Any] | None = None
    formats: dict[str, dict[str, Any]] = field(default_factory=dict)
    crashes: list[dict[str, Any]] = field(default_factory=list)
    errors: list[str] = field(default_factory=list)

    def note(self, stage: str, run: Run) -> bool:
        """Record a crash or an engine error of `run`; True when the run is usable."""
        if run.crashed:
            self.crashes.append(
                {
                    "stage": stage,
                    "exit": run.returncode,
                    "panic_message": bool(PANIC.search(run.stderr)),
                }
            )
            return False
        if run.returncode is None:
            self.errors.append(f"{stage}: the engine call timed out")
            return False
        if run.returncode == 2:
            self.errors.append(f"{stage}: the engine exited 2, the run is incomplete")
            return False
        if run.returncode not in (0, 1):
            self.errors.append(f"{stage}: the engine exited {run.returncode}")
            return False
        return True

    def to_json(self) -> dict[str, Any]:
        out: dict[str, Any] = {"crashes": self.crashes, "errors": self.errors}
        if self.fix is not None:
            out["fix"] = self.fix
        if self.formats:
            out["formats"] = self.formats
        return out


@dataclass
class Context:
    """What every engine call needs, and the batch outcomes the retries must not erase."""

    command: Sequence[str]
    timeout: float
    batches: list[dict[str, Any]] = field(default_factory=list)


def run_stage(
    ctx: Context,
    stage: str,
    args: Sequence[str],
    by_name: Mapping[str, Result],
    names: Sequence[str],
    cwd: Path,
    restore: Mapping[str, bytes] | None = None,
) -> list[Run]:
    """Run `lint <names> <args>` and return the usable runs.

    A batch that is not clean is recorded in `ctx.batches`, then rerun one input at a
    time. The rerun attributes the failure to the inputs that cause it. It never clears
    it: when no single input fails, the batch outcome stays as an unattributed failure,
    and the run is incomplete. With `restore`, each file gets its earlier bytes before
    its rerun, because the failed call may have rewritten some.
    """
    batch = _call([*ctx.command, "lint", *names, *args], names, cwd, ctx.timeout)
    if len(names) == 1 or batch.clean:
        ok = [by_name[n].note(stage, batch) for n in names]
        return [batch] if all(ok) else []
    entry: dict[str, Any] = {
        "stage": stage,
        "exit": batch.returncode,
        "inputs": len(names),
        "crashed": batch.crashed,
        "attributed": False,
    }
    ctx.batches.append(entry)
    usable = []
    for name in names:
        if restore is not None:
            (cwd / name).write_bytes(restore[name])
        run = _call([*ctx.command, "lint", name, *args], [name], cwd, ctx.timeout)
        if by_name[name].note(stage, run):
            usable.append(run)
        else:
            entry["attributed"] = True
    return usable


def _tuples(rows: Iterable[Row]) -> list[list[Any]]:
    return sorted(
        (r.reported() for r in rows),
        key=lambda r: tuple("" if x is None else str(x) for x in r),
    )


def compare(
    fmt: str, base: list[Row], other: list[Row], lines: Sequence[str]
) -> dict[str, Any]:
    """Compare a format's findings with the json findings, on the fields the format carries.

    A json finding with no `span` still has a `column`. sarif and rdjsonl leave the
    column out of such a finding, and no contract page says what it stands for. Those two
    formats may omit it, one spanless row for one missing column: a row with a span never
    matches, and a second missing column has no spanless row to excuse it. The count is
    `spanless_column_omitted`.
    """
    spec = FORMATS[fmt]

    def project(row: Row, convert: bool) -> Row:
        column = row.column
        if spec.unit is None:
            column = None
        elif convert and column is not None:
            column = native_column(lines, row.line, column, spec.unit)
        return Row(row.rule, row.line, column, row.severity if spec.severity else None)

    expected = Counter(project(r, True) for r in base)
    actual = Counter(project(r, False) for r in other)
    only_json = expected - actual
    only_fmt = actual - expected
    omitted = 0
    if fmt in SPANLESS_COLUMN_OMITTED:
        spanless = Counter(project(r, True) for r in base if r.spanless)
        for row in list(only_json):
            twin = Row(row.rule, row.line, None, row.severity)
            excused = min(only_json[row], spanless[row], only_fmt[twin])
            if excused:
                only_json[row] -= excused
                only_fmt[twin] -= excused
                omitted += excused
        only_json += Counter()
        only_fmt += Counter()
    return {
        "agree": not only_json and not only_fmt,
        "only_in_json": _tuples(only_json.elements()),
        "only_in_format": _tuples(only_fmt.elements()),
        "spanless_column_omitted": omitted,
    }


def check_formats(
    ctx: Context,
    batch: Sequence[Result],
    args: Sequence[str],
    cwd: Path,
) -> None:
    names = [r.item.name for r in batch]
    by_name = {r.item.name: r for r in batch}
    read: dict[str, dict[str, list[Row]]] = {n: {} for n in names}
    for fmt, spec in FORMATS.items():
        stage = f"format:{fmt}"
        for run in run_stage(ctx, stage, ["--format", fmt, *args], by_name, names, cwd):
            try:
                parsed = spec.read(run.stdout, run.names)
            except ParseError as exc:
                detail = str(exc)
            except (ValueError, KeyError, TypeError, IndexError, ET.ParseError) as exc:
                detail = f"unreadable ({type(exc).__name__})"
            else:
                for n in run.names:
                    read[n][fmt] = parsed[n]
                continue
            for n in run.names:
                by_name[n].errors.append(f"{stage}: {detail}")
    for name, result in by_name.items():
        base = read[name].get("json")
        if base is None:
            continue
        text = result.item.source.read_text(encoding="utf-8", errors="strict")
        lines = split_lines(text)
        for fmt in FORMATS:
            if fmt != "json" and fmt in read[name]:
                result.formats[fmt] = compare(fmt, base, read[name][fmt], lines)


def check_fix(
    ctx: Context,
    batch: Sequence[Result],
    args: Sequence[str],
    work: Path,
) -> None:
    """Run `lint --fix` twice on copies of the batch and compare the bytes."""
    by_name = {r.item.name: r for r in batch}
    names = list(by_name)
    original = {n: by_name[n].item.source.read_bytes() for n in names}
    for n in names:
        (work / n).write_bytes(original[n])
    fix_args = ["--fix", "--format", "json", *args]
    usable = set(names)
    snaps = [original]
    for stage in ("fix-1", "fix-2"):
        before = snaps[-1]
        live = [n for n in names if n in usable]
        ran = {
            n
            for run in run_stage(ctx, stage, fix_args, by_name, live, work, before)
            for n in run.names
        }
        usable &= ran
        snaps.append({n: (work / n).read_bytes() for n in names})
    for n in usable:
        first, second = snaps[1][n] != original[n], snaps[2][n] != snaps[1][n]
        findings = []
        if second:
            findings.append("not-idempotent")
        if first and by_name[n].item.mode:
            findings.append("code-comments-fix-changed-bytes")
        by_name[n].fix = {
            "first_run_changed": first,
            "second_run_changed": second,
            "findings": findings,
        }


def run_differential(
    engine: runner.Engine,
    manifest: Mapping[str, Any],
    cache: Path,
    *,
    golden: Sequence[Golden] = (),
    golden_root: Path = REPO_ROOT,
    config: Path | None = None,
    batch: int = BATCH,
    timeout: float = TIMEOUT,
) -> dict[str, Any]:
    if not math.isfinite(timeout) or timeout <= 0:
        raise runner.EngineError(
            "the timeout must be a positive, finite number of seconds"
        )
    if config is not None and not engine.reads_config:
        raise runner.EngineError(f"{engine.name} cannot read a 3.x config")
    if config is not None and not config.is_file():
        raise runner.EngineError(f"config {config} is not a file")
    with tempfile.TemporaryDirectory(prefix="slopvac-differential-") as tmp:
        stage, work = Path(tmp, "stage"), Path(tmp, "work")
        stage.mkdir()
        work.mkdir()
        items, skipped, staged_engine = stage_items(
            engine, manifest, cache, golden, golden_root, stage, config
        )
        ctx = Context(staged_engine.command, timeout)
        results = [Result(i) for i in items]
        groups: dict[tuple[tuple[str, ...], tuple[str, ...]], list[Result]] = {}
        for r in results:
            groups.setdefault((r.item.mode, r.item.extra), []).append(r)
        for (mode, extra), members in groups.items():
            args = [*mode, *extra]
            for start in range(0, len(members), batch):
                chunk = members[start : start + batch]
                check_formats(ctx, chunk, args, stage)
                check_fix(ctx, chunk, args, work)
    return build_report(engine, results, skipped, config, ctx.batches)


def build_report(
    engine: runner.Engine,
    results: Sequence[Result],
    skipped: Mapping[str, Skip],
    config: Path | None,
    batches: Sequence[Mapping[str, Any]],
) -> dict[str, Any]:
    formats: dict[str, dict[str, int]] = {
        f: {"checked": 0, "disagree": 0, "spanless_column_omitted": 0}
        for f in FORMATS
        if f != "json"
    }
    fix = {"checked": 0, "not_idempotent": 0, "code_comments_changed": 0}
    crashes = errors = 0
    sections: dict[str, dict[str, Any]] = {"corpus": {}, "golden": {}}
    for r in results:
        sections[r.item.section][r.item.key] = r.to_json()
        crashes += len(r.crashes)
        errors += len(r.errors)
        if r.fix is not None:
            fix["checked"] += 1
            fix["not_idempotent"] += "not-idempotent" in r.fix["findings"]
            fix["code_comments_changed"] += (
                "code-comments-fix-changed-bytes" in r.fix["findings"]
            )
        for fmt, c in r.formats.items():
            formats[fmt]["checked"] += 1
            formats[fmt]["disagree"] += not c["agree"]
            formats[fmt]["spanless_column_omitted"] += c["spanless_column_omitted"]
    failed = (
        crashes
        + fix["not_idempotent"]
        + fix["code_comments_changed"]
        + sum(f["disagree"] for f in formats.values())
    )
    undocumented = sum(not k.documented for k in skipped.values())
    unattributed = sum(not b["attributed"] for b in batches)
    incomplete = errors + undocumented + unattributed + (0 if results else 1)
    return {
        "schema": REPORT_SCHEMA,
        "engine": {"name": engine.name, "command": list(engine.command)},
        "config": runner.config_record(config),
        "formats": {
            f: {
                "unit": s.unit,
                "severity_compared": s.severity,
                "documentation": s.cite,
            }
            for f, s in FORMATS.items()
        },
        "coverage_gaps": {
            "severity_not_compared": {
                "formats": [f for f, s in FORMATS.items() if not s.severity],
                "reason": SEVERITY_GAP,
            },
            "spanless_column_omitted": SPANLESS_NOTE,
        },
        "summary": {
            "inputs": len(results),
            "fix": fix,
            "formats": formats,
            "crashes": crashes,
            "errors": errors,
            "batch_failures": len(batches),
            "batch_failures_unattributed": unattributed,
            "skipped": len(skipped),
            "skipped_undocumented": undocumented,
            "failed_checks": failed,
            "exit": 2 if incomplete else 1 if failed else 0,
        },
        "batches": list(batches),
        "skipped": {
            k: {"reason": v.reason, "documented": v.documented}
            for k, v in sorted(skipped.items())
        },
        "corpus": dict(sorted(sections["corpus"].items())),
        "golden": dict(sorted(sections["golden"].items())),
    }


def exit_code(report: Mapping[str, Any]) -> int:
    return int(report["summary"]["exit"])


def register(sub: argparse._SubParsersAction) -> None:
    p = sub.add_parser(
        "differential",
        help="check lint --fix idempotence and output-format agreement",
    )
    p.add_argument("--engine", required=True, help="a slopvac command")
    p.add_argument("--cache", help="corpus cache directory")
    p.add_argument("--config", help="3.x config for the corpus documents")
    p.add_argument(
        "--timeout", type=float, default=TIMEOUT, help="seconds per engine call"
    )
    p.add_argument("--out", required=True)
    p.set_defaults(func=cmd_differential)


def cmd_differential(args: argparse.Namespace) -> int:
    cache = Path(args.cache or os.environ.get("SLOPVAC_EVALS_CACHE") or lib.DEFAULT_CACHE)
    engine = runner.Engine.parse(args.engine)
    try:
        report = run_differential(
            engine,
            lib.load_manifest(),
            cache,
            golden=load_golden(),
            config=Path(args.config) if args.config else None,
            timeout=args.timeout,
        )
    except runner.EngineError as exc:
        print(f"evals differential: {exc}", file=sys.stderr)
        return 2
    runner.dump_results(report, Path(args.out))
    return exit_code(report)
