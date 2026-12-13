"""Differential checks over the engine: `lint --fix` idempotence, output-format agreement
and no panic.

    python -m evals differential --engine ./slopvac --cache <dir> --out report.json

The contract is `docs/design/0003-release-validation.md`, "Properties and differential
checks". The harness stages the same documents that `python -m evals run` lints, and every
golden input of `tests/golden/v3/inputs.toml`, in a scratch directory. Nothing runs
`--fix` on a repository file, the eval cache or the golden tree: the fix checks run on a
second copy.

Checks, per input:

- fix: `lint --fix` runs twice on a copy. The second run must change nothing. In
  `code-comments` mode 3.0 emits no fix, so the first run must change nothing either.
- formats: `json`, `text`, `sarif`, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and
  `github` report the same (rule, line, column, severity). A format compares only the
  fields it carries, in its own column unit, so an input that differs only in a unit
  still agrees.
- crash: exit 101, a signal or a panic message on stderr, in any run.

The report quotes no corpus text: ids, rule ids, lines and columns only.

Exit 0: every check holds. Exit 1: a check failed. Exit 2: the run is incomplete (an engine
error, a missing text, a timeout, a skipped input), and it wins over exit 1; the report
still lists every failed check.

A skipped input is listed with its reason. One skip has a documented reason and keeps the
exit at 0: a `ui-strings` document that does not parse has no values to lint, and
`python -m evals run` skips it the same way (`evals/strings.py`, `StringsError`). Every
other skip makes the run incomplete.
"""

from __future__ import annotations

import argparse
import hashlib
import json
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
from . import procs, runner, strings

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


def _is_notice(code: str) -> bool:
    """A notice code is kebab-case (runner.CODE_PATTERN); a rule id holds `.` or `:`."""
    return bool(runner.CODE_PATTERN.fullmatch(code))


def _slot(found: dict[str, list[Row]], path: str) -> list[Row]:
    if path not in found:
        raise ParseError("the output names a file that this run did not pass")
    return found[path]


def _empty(names: Iterable[str]) -> dict[str, list[Row]]:
    return {name: [] for name in names}


def read_json(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    seen: set[str] = set()
    for entry in json.loads(out)["documents"]:
        slot = _slot(found, entry["path"])
        seen.add(entry["path"])
        for f in entry.get("findings", []):
            if "origin" in f:
                raise ParseError("a finding with an origin has no comparable position")
            slot.append(
                Row(f["rule_id"], f["line"], f["column"], f["severity"], "span" not in f)
            )
    if seen != set(names):
        raise ParseError("the json report lacks a document that this run passed")
    return found


TEXT_LINE = re.compile(
    r"^(?P<path>\S+?):(?P<line>\d+):(?P<col>\d+) (?P<sev>error|warning|suggestion) (?P<rule>\S+) ",
    re.MULTILINE,
)


def read_text(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for m in TEXT_LINE.finditer(out):
        _slot(found, m["path"]).append(
            Row(m["rule"], int(m["line"]), int(m["col"]), m["sev"])
        )
    return found


def read_sarif(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for run in json.loads(out)["runs"]:
        for r in run["results"]:
            loc = r["locations"][0]["physicalLocation"]
            region = loc.get("region")
            if region is None:
                raise ParseError("a SARIF result has no region")
            path = unquote(loc["artifactLocation"]["uri"])
            _slot(found, path).append(
                Row(
                    r["ruleId"],
                    region["startLine"],
                    region.get("startColumn"),
                    r["level"],
                )
            )
    return found


def read_rdjsonl(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for row in out.splitlines():
        if not row.strip():
            continue
        d = json.loads(row)
        rule = d["code"]["value"]
        if _is_notice(rule):
            continue
        start = d["location"]["range"]["start"]
        _slot(found, d["location"]["path"]).append(
            Row(rule, start["line"], start.get("column"), d["severity"])
        )
    return found


def read_codeclimate(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for d in json.loads(out):
        if _is_notice(d["check_name"]):
            continue
        loc = d["location"]
        _slot(found, loc["path"]).append(
            Row(d["check_name"], loc["lines"]["begin"], None, d["severity"])
        )
    return found


JUNIT_CASE = re.compile(r"(\S+) (\d+):(\d+)")
JUNIT_SEVERITY = re.compile(r"\d+:\d+ (\S+) ")


def read_junit(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for suite in ET.fromstring(out).iter("testsuite"):
        if suite.get("name") == "slopvac":  # the notices suite, lint-report.md:243
            continue
        for case in suite.findall("testcase"):
            m = JUNIT_CASE.fullmatch(case.get("name", ""))
            if m is None:  # the gate case
                continue
            sev = JUNIT_SEVERITY.match(case.findtext("system-out", ""))
            _slot(found, case.get("classname", "")).append(
                Row(m[1], int(m[2]), int(m[3]), sev[1] if sev else None)
            )
    return found


def read_checkstyle(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    found = _empty(names)
    for file in ET.fromstring(out).iter("file"):
        for err in file.iter("error"):
            if err.get("line") is None:  # a notice has no line, lint-report.md:244
                continue
            _slot(found, file.get("name", "")).append(
                Row(
                    err.get("source", ""),
                    int(err.get("line", "")),
                    int(err.get("column", "")),
                    err.get("severity"),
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
    for m in GITHUB_LINE.finditer(out):
        rule = unquote(m["title"])
        if _is_notice(rule):
            continue
        if m["col"] is None:
            raise ParseError("a github annotation has no column")
        _slot(found, unquote(m["file"])).append(
            Row(rule, int(m["line"]), int(m["col"]), m["level"])
        )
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
# never a finding, so their severity is not compared and the report says so.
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


# --- inputs ------------------------------------------------------------------------------


@dataclass(frozen=True)
class Item:
    section: str  # "corpus" or "golden"
    key: str  # a document id, or a golden input path
    name: str  # the file name in the work directory
    source: Path
    mode: tuple[str, ...]
    config: Path | None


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
) -> tuple[list[Item], dict[str, Skip]]:
    """Copy every selected document and golden input into `stage` and list them.

    The selection is the one `python -m evals run` makes (`runner.default_selector`), and
    the staging mirrors `runner.run_engine`. An input that cannot be staged is `skipped`
    with its reason.
    """
    items: list[Item] = []
    skipped: dict[str, Skip] = {}
    for doc in (d for d in manifest["documents"] if runner.default_selector(d)):
        plan = runner.classify(doc, engine)
        if isinstance(plan, str):
            skipped[doc["id"]] = Skip(plan, False)
            continue
        kind, suffix = plan
        target = stage / f"{doc['id']}{suffix}"
        try:
            text = runner.text_path(doc, cache)
            if kind == "strings":
                target.write_text(
                    strings.extract_file(doc["format"], text).text, encoding="utf-8"
                )
            else:
                shutil.copyfile(text, target)
        except runner.MissingText as exc:
            skipped[doc["id"]] = Skip(str(exc), False)
            continue
        except strings.StringsError as exc:
            skipped[doc["id"]] = Skip(str(exc), True)
            continue
        items.append(
            Item(
                "corpus",
                doc["id"],
                target.name,
                target,
                CODE_COMMENTS if kind == "code" else (),
                config,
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
                None,
            )
        )
    names = [i.name for i in items]
    if len(set(names)) != len(names):
        raise runner.EngineError("two inputs stage under one file name")
    return items, skipped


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
    def incomplete(self) -> bool:
        return self.returncode is None or (
            not self.crashed and self.returncode not in LINT_EXITS
        )


def _call(argv: Sequence[str], names: Sequence[str], cwd: Path, timeout: float) -> Run:
    try:
        proc = procs.run_group(argv, timeout=timeout, cwd=cwd)
    except subprocess.TimeoutExpired:
        return Run(tuple(names), None, "", "")
    return Run(tuple(names), proc.returncode, proc.stdout, proc.stderr)


def invoke(
    command: Sequence[str],
    args: Sequence[str],
    names: Sequence[str],
    cwd: Path,
    timeout: float,
    restore: Mapping[str, bytes] | None = None,
) -> list[Run]:
    """Run `lint <names> <args>` once. After a crash or a timeout, run each name alone.

    The second pass pins the failure to one input. With `restore`, each file gets its
    earlier bytes first, because the failed call may have rewritten some of them.
    """
    run = _call([*command, "lint", *names, *args], names, cwd, timeout)
    if len(names) == 1 or not (run.crashed or run.incomplete):
        return [run]
    runs = []
    for name in names:
        if restore is not None:
            (cwd / name).write_bytes(restore[name])
        runs.append(_call([*command, "lint", name, *args], [name], cwd, timeout))
    return runs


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
        if run.returncode not in LINT_EXITS:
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
    column out of such a finding, and no document says what it stands for, so a finding
    that differs only in that way is not a disagreement. It is counted in
    `spanless_column_omitted`.
    """
    spec = FORMATS[fmt]

    def project(row: Row, convert: bool) -> Row:
        column = row.column
        if spec.unit is None:
            column = None
        elif convert and column is not None:
            column = native_column(lines, row.line, column, spec.unit)
        return Row(
            row.rule,
            row.line,
            column,
            row.severity if spec.severity else None,
        )

    spanless = {project(r, True) for r in base if r.spanless}
    only_json = Counter(project(r, True) for r in base) - Counter(
        project(r, False) for r in other
    )
    only_fmt = Counter(project(r, False) for r in other) - Counter(
        project(r, True) for r in base
    )
    omitted = 0
    for row in list(only_json.elements()):
        twin = Row(row.rule, row.line, None, row.severity)
        if row in spanless and spec.unit is not None and only_fmt[twin] > 0:
            only_json[row] -= 1
            only_fmt[twin] -= 1
            omitted += 1
    only_json += Counter()
    only_fmt += Counter()
    return {
        "agree": not only_json and not only_fmt,
        "only_in_json": _tuples(only_json.elements()),
        "only_in_format": _tuples(only_fmt.elements()),
        "spanless_column_omitted": omitted,
    }


def check_formats(
    command: Sequence[str],
    batch: Sequence[Result],
    args: Sequence[str],
    cwd: Path,
    timeout: float,
) -> None:
    names = [r.item.name for r in batch]
    by_name = {r.item.name: r for r in batch}
    read: dict[str, dict[str, list[Row]]] = {n: {} for n in names}
    for fmt, spec in FORMATS.items():
        for run in invoke(command, ["--format", fmt, *args], names, cwd, timeout):
            ok = [by_name[n].note(f"format:{fmt}", run) for n in run.names]
            if not all(ok):
                continue
            try:
                parsed = spec.read(run.stdout, run.names)
            except (
                ParseError,
                ValueError,
                KeyError,
                TypeError,
                IndexError,
                ET.ParseError,
            ) as exc:
                for n in run.names:
                    by_name[n].errors.append(
                        f"format:{fmt}: the output cannot be read ({type(exc).__name__})"
                    )
                continue
            for n in run.names:
                read[n][fmt] = parsed[n]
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
    command: Sequence[str],
    batch: Sequence[Result],
    args: Sequence[str],
    work: Path,
    timeout: float,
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
        for run in invoke(
            command, fix_args, [n for n in names if n in usable], work, timeout, before
        ):
            for n in run.names:
                if not by_name[n].note(stage, run):
                    usable.discard(n)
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
    if config is not None and not config.is_file():
        raise runner.EngineError(f"config {config} is not a file")
    with tempfile.TemporaryDirectory(prefix="slopvac-differential-") as tmp:
        stage, work = Path(tmp, "stage"), Path(tmp, "work")
        stage.mkdir()
        work.mkdir()
        items, skipped = stage_items(
            engine,
            manifest,
            cache,
            golden,
            golden_root,
            stage,
            config.resolve() if config else None,
        )
        results = [Result(i) for i in items]
        groups: dict[tuple[tuple[str, ...], Path | None], list[Result]] = {}
        for r in results:
            groups.setdefault((r.item.mode, r.item.config), []).append(r)
        for (mode, cfg), members in groups.items():
            args = [*mode, *(("--config", str(cfg)) if cfg else ())]
            for start in range(0, len(members), batch):
                chunk = members[start : start + batch]
                check_formats(engine.command, chunk, args, stage, timeout)
                check_fix(engine.command, chunk, args, work, timeout)
    return build_report(engine, results, skipped, config)


def build_report(
    engine: runner.Engine,
    results: Sequence[Result],
    skipped: Mapping[str, Skip],
    config: Path | None,
) -> dict[str, Any]:
    formats: dict[str, dict[str, int]] = {
        f: {"checked": 0, "disagree": 0} for f in FORMATS if f != "json"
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
    failed = (
        crashes
        + fix["not_idempotent"]
        + fix["code_comments_changed"]
        + sum(f["disagree"] for f in formats.values())
    )
    undocumented = sum(not k.documented for k in skipped.values())
    incomplete = errors + undocumented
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
        "summary": {
            "inputs": len(results),
            "fix": fix,
            "formats": formats,
            "crashes": crashes,
            "errors": errors,
            "skipped": len(skipped),
            "skipped_undocumented": undocumented,
            "failed_checks": failed,
            "exit": 2 if incomplete else 1 if failed else 0,
        },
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
