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
import stat
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET
from collections import Counter
from collections.abc import Callable, Iterable, Mapping, Sequence
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path
from typing import Any, NamedTuple
from urllib.parse import SplitResult, unquote, urlsplit

from jsonschema import Draft202012Validator, FormatChecker
from jsonschema.exceptions import ValidationError
from jsonschema.protocols import Validator
from jsonschema.validators import validator_for
from referencing import Registry, Resource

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
# schemas/v3/common.schema.json:111-114, `RuleId`: a qualified id `<plugin>:<id>`. Every
# output carries the qualified form, so a bare word is not a rule id.
RULE_ID = re.compile(r"[a-z][a-z0-9-]*:[A-Za-z0-9][A-Za-z0-9._-]*")
SCHEMA_DIR = REPO_ROOT / "schemas/v3"
MAX_RULE_ID = 128
# Each format's word for a finding severity, mapped to the json word.
# docs/contract/lint-report.md, "Finding severity in other formats".
SEVERITY_WORDS: dict[str, dict[str, str]] = {
    "sarif": {"error": "error", "warning": "warning", "note": "suggestion"},
    "rdjsonl": {"ERROR": "error", "WARNING": "warning", "INFO": "suggestion"},
    "codeclimate": {"major": "error", "minor": "warning", "info": "suggestion"},
    "junit": {"error": "error", "warning": "warning", "suggestion": "suggestion"},
    "checkstyle": {"error": "error", "warning": "warning", "info": "suggestion"},
    "github": {"error": "error", "warning": "warning", "notice": "suggestion"},
}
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


def _severity(value: Any, field_name: str, fmt: str | None = None) -> str:
    """The json severity for a format's word; `fmt` None means json or text."""
    sev = _str(value, field_name)
    if fmt is None:
        if sev not in SEVERITIES:
            raise ParseError(f"{field_name} is not a documented severity")
        return sev
    mapped = SEVERITY_WORDS[fmt].get(sev)
    if mapped is None:
        raise ParseError(f"{field_name} is not a severity word that {fmt} documents")
    return mapped


def _mapping(value: Any, field_name: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ParseError(f"{field_name} is not an object")
    return value


def _xml_int(value: str | None, field_name: str) -> int:
    if value is None or not value.isdigit():
        raise ParseError(f"{field_name} is missing or not a number")
    return _int(int(value), field_name)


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


def _schema_validator() -> Draft202012Validator:
    """The lint report schema with every schema of `schemas/v3/` in its registry."""
    resources = []
    for path in sorted(SCHEMA_DIR.glob("*.schema.json")):
        contents = json.loads(path.read_text(encoding="utf-8"))
        resources.append((contents["$id"], Resource.from_contents(contents)))
    schema = json.loads((SCHEMA_DIR / "lint-report.schema.json").read_text("utf-8"))
    return Draft202012Validator(schema, registry=Registry().with_resources(resources))


_VALIDATOR: Draft202012Validator | None = None
# The OASIS SARIF 2.1.0 schema, pinned by crates/slopvac-report/tests/fixtures/README.md.
SARIF_SCHEMA = REPO_ROOT / "crates/slopvac-report/tests/fixtures/sarif-schema-2.1.0.json"
_SARIF_VALIDATOR: Validator | None = None
_RFC3339 = re.compile(
    r"\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:(?P<sec>\d{2})(?:\.\d+)?"
    r"(?:[Zz]|[+-](?:[01]\d|2[0-3]):[0-5]\d)"
)
# A control character, a space, or a `%` without two hex digits after it.
_UNSAFE_URI = re.compile(r"[\x00-\x20\x7f]|%(?![0-9A-Fa-f]{2})")


def _is_date_time(value: object) -> bool:
    """RFC 3339 with a required zone: a strict shape, then a real calendar value."""
    match = _RFC3339.fullmatch(value) if isinstance(value, str) else None
    if match is None:
        return False
    text = match.string.upper()
    if match.group("sec") == "60":  # a leap second: check the rest of the value as :59
        start, end = match.span("sec")
        text = text[:start] + "59" + text[end:]
    fraction = re.search(r"\.(\d+)", text)
    if fraction:  # `fromisoformat` takes at most six digits on older Pythons
        text = text.replace(fraction.group(0), "." + fraction.group(1)[:6].ljust(6, "0"))
    try:
        datetime.fromisoformat(text.replace("Z", "+00:00"))
    except ValueError:
        return False
    return True


def _split_uri(value: object) -> SplitResult | None:
    if not isinstance(value, str) or _UNSAFE_URI.search(value):
        return None
    try:
        return urlsplit(value)
    except ValueError:
        return None


def _is_uri(value: object) -> bool:
    parts = _split_uri(value)
    return parts is not None and bool(parts.scheme)


def _is_uri_reference(value: object) -> bool:
    return _split_uri(value) is not None


# The formats the pinned SARIF schema uses, each checked with the standard library only.
SARIF_FORMATS = {
    "date-time": _is_date_time,
    "uri": _is_uri,
    "uri-reference": _is_uri_reference,
}


def sarif_format_checker() -> FormatChecker:
    """A checker that knows only `SARIF_FORMATS`, so no format is skipped by omission."""
    checker = FormatChecker(formats=())
    for name, check in SARIF_FORMATS.items():
        checker.checks(name)(check)
    return checker


SAFE_NAME = re.compile(r"[A-Za-z0-9_]{1,60}")
_KEYED = {"additionalProperties": "<key>", "patternProperties": "<key>"}


def error_path(error: ValidationError) -> str:
    """The location of a validation error, with no key that the document chose.

    Array indexes stay. A property name stays only when the schema defines it at that point
    (`properties`); any other key, such as an `additionalProperties` map key, is `<key>`.
    """
    path = list(error.absolute_path)
    tokens = list(error.schema_path)
    defined: dict[int, str] = {}
    j = i = 0
    while i < len(tokens) and j < len(path):
        token = tokens[i]
        if token == "properties" and i + 1 < len(tokens):
            defined[j] = str(tokens[i + 1])
            j += 1
            i += 2
        elif token in _KEYED and i + 1 < len(tokens):
            if token == "patternProperties":
                i += 1
            j += 1
            i += 1
        elif token in ("items", "additionalItems") and i + 1 < len(tokens):
            j += 1
            i += 2 if isinstance(tokens[i + 1], int) else 1
        else:
            i += 1
    out = "$"
    for index, part in enumerate(path):
        if isinstance(part, int):
            out += f"[{part}]"
        elif index in defined and defined[index] == part and SAFE_NAME.fullmatch(part):
            out += f".{part}"
        else:
            out += ".<key>"
    return out


def read_json(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    global _VALIDATOR
    found = _empty(names)
    seen: set[str] = set()
    report = _mapping(json.loads(out), "the json report")
    _VALIDATOR = _VALIDATOR or _schema_validator()
    for error in _VALIDATOR.iter_errors(report):
        # The location never holds the value or a key that the document chose.
        where = error_path(error)
        raise ParseError(
            f"the json report does not match schemas/v3/lint-report.schema.json at {where}"
        )
    for entry in report["documents"]:
        path = entry["path"]
        slot = _slot(found, path)
        if path in seen:
            raise ParseError("the json report lists a document twice")
        seen.add(path)
        for f in entry["findings"]:
            if "origin" in f:
                raise ParseError("a finding with an origin has no comparable position")
            slot.append(
                Row(
                    _rule(f["rule_id"], "rule_id"),
                    _int(f["line"], "line"),
                    _int(f["column"], "column"),
                    _severity(f["severity"], "severity"),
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
                _severity(m["sev"], "severity"),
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
    # SARIF 2.1.0: `version`, one run with `tool.driver.name` and `results`, and for each
    # result `ruleId`, `level`, `message.text` and a location with a region. positions.md:315
    # requires `columnKind`.
    global _SARIF_VALIDATOR
    found = _empty(names)
    report = _mapping(json.loads(out), "the sarif report")
    # The whole document must satisfy the SARIF 2.1.0 schema, not only the fields compared.
    if _SARIF_VALIDATOR is None:
        # The pinned schema declares Draft 4, so its `$schema` picks the validator.
        sarif_schema = json.loads(SARIF_SCHEMA.read_text(encoding="utf-8"))
        sarif_class = validator_for(sarif_schema)
        sarif_class.check_schema(sarif_schema)
        _SARIF_VALIDATOR = sarif_class(sarif_schema, format_checker=sarif_format_checker())
    for error in _SARIF_VALIDATOR.iter_errors(report):
        where = error_path(error)
        raise ParseError(
            f"the sarif report does not match the SARIF 2.1.0 schema at {where}"
        )
    if _need(report, "version", "the sarif report") != "2.1.0":
        raise ParseError("the sarif version is not 2.1.0")
    runs = _list(_need(report, "runs", "the sarif report"), "runs")
    if len(runs) != 1:
        raise ParseError("the sarif report does not hold exactly one run")
    run = _mapping(runs[0], "a sarif run")
    if _need(run, "columnKind", "a sarif run") != SARIF_COLUMN_KIND:
        raise ParseError("columnKind is not utf16CodeUnits (positions.md:301)")
    tool = _mapping(_need(run, "tool", "a sarif run"), "tool")
    driver = _mapping(_need(tool, "driver", "tool"), "driver")
    _str(_need(driver, "name", "driver"), "driver.name")
    for r in _list(_need(run, "results", "a sarif run"), "results"):
        r = _mapping(r, "a sarif result")
        _str(
            _need(
                _mapping(_need(r, "message", "a sarif result"), "message"),
                "text",
                "message",
            ),
            "message.text",
        )
        locations = _list(_need(r, "locations", "a sarif result"), "locations")
        if not locations:
            raise ParseError("a sarif result has no location")
        loc = _mapping(
            _need(_mapping(locations[0], "a location"), "physicalLocation", "a location"),
            "physicalLocation",
        )
        region = _mapping(_need(loc, "region", "a sarif result"), "region")
        art = _mapping(_need(loc, "artifactLocation", "a location"), "artifactLocation")
        path = unquote(_str(_need(art, "uri", "artifactLocation"), "uri"))
        col = region.get("startColumn")
        if col is not None:  # a ranged finding ends where positions.md:323-327 says
            _int(_need(region, "endLine", "region"), "endLine")
            _int(_need(region, "endColumn", "region"), "endColumn")
        _slot(found, path).append(
            Row(
                _rule(_need(r, "ruleId", "a sarif result"), "ruleId"),
                _int(_need(region, "startLine", "region"), "startLine"),
                None if col is None else _int(col, "startColumn"),
                _severity(_need(r, "level", "a sarif result"), "level", "sarif"),
            )
        )
    return found


def _notice_row(
    severity: str, allowed: set[str], line: int, column: int | None = 1
) -> None:
    """Check a row that the notice marker identified (lint-report.md:238-247).

    A notice is at line 1, and in rdjsonl at column 1 as well. A row that is not, so a
    finding with an unqualified rule id, is rejected and never skipped as a notice.
    """
    if severity not in allowed or line != 1 or column != 1:
        raise ParseError("a notice row does not have the documented shape")


def read_rdjsonl(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    # reviewdog rdjson: `message`, `location.path`, `location.range.start.line`, `severity`,
    # `source.name` and `code.value`. A notice has an unqualified code, lint-report.md:241.
    found = _empty(names)
    for row in out.splitlines():
        if not row.strip():
            continue
        d = _mapping(json.loads(row), "an rdjsonl row")
        _str(_need(d, "message", "an rdjsonl row"), "message")
        _str(
            _need(
                _mapping(_need(d, "source", "an rdjsonl row"), "source"), "name", "source"
            ),
            "source.name",
        )
        code = _mapping(_need(d, "code", "an rdjsonl row"), "code")
        value = _str(_need(code, "value", "code"), "code.value")
        severity = _str(_need(d, "severity", "an rdjsonl row"), "severity")
        loc = _mapping(_need(d, "location", "an rdjsonl row"), "location")
        path = _str(_need(loc, "path", "location"), "path")
        rng = _mapping(_need(loc, "range", "location"), "range")
        start = _mapping(_need(rng, "start", "range"), "start")
        line = _int(_need(start, "line", "start"), "line")
        col = start.get("column")
        if col is not None and not _is_notice(value):  # positions.md:335-336
            end = _mapping(_need(rng, "end", "range"), "end")
            end_line = _int(_need(end, "line", "end"), "end line")
            end_col = _int(_need(end, "column", "end"), "end column")
            # positions.md:302,310: the end is exclusive, and equal to the start when empty.
            if (end_line, end_col) < (line, _int(col, "column")):
                raise ParseError("an rdjsonl range ends before it begins")
        if _is_notice(value):
            _notice_row(severity, {"INFO", "WARNING"}, line, None if col is None else col)
            _slot(found, path)
            continue
        _slot(found, path).append(
            Row(
                _rule(value, "code.value"),
                line,
                None if col is None else _int(col, "column"),
                _severity(severity, "severity", "rdjsonl"),
            )
        )
    return found


def read_codeclimate(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    # Code Climate issue: `type`, `check_name`, `description`, `categories`, `location`
    # with `path` and `lines.begin`, `severity` and `fingerprint`. positions.md:303.
    found = _empty(names)
    for d in _list(json.loads(out), "the codeclimate report"):
        d = _mapping(d, "a codeclimate issue")
        if _need(d, "type", "a codeclimate issue") != "issue":
            raise ParseError("a codeclimate entry is not an issue")
        _str(_need(d, "description", "a codeclimate issue"), "description")
        _str(_need(d, "fingerprint", "a codeclimate issue"), "fingerprint")
        _list(_need(d, "categories", "a codeclimate issue"), "categories")
        check = _str(_need(d, "check_name", "a codeclimate issue"), "check_name")
        severity = _str(_need(d, "severity", "a codeclimate issue"), "severity")
        loc = _mapping(_need(d, "location", "a codeclimate issue"), "location")
        lines = _mapping(_need(loc, "lines", "location"), "lines")
        begin = _int(_need(lines, "begin", "lines"), "begin")
        if _int(_need(lines, "end", "lines"), "end") < begin:  # inclusive range
            raise ParseError("a codeclimate range ends before it begins")
        path = _str(_need(loc, "path", "location"), "path")
        if _is_notice(check):
            _notice_row(severity, {"info", "minor"}, begin)
            _slot(found, path)
            continue
        _slot(found, path).append(
            Row(
                _rule(check, "check_name"),
                begin,
                None,
                _severity(severity, "severity", "codeclimate"),
            )
        )
    return found


JUNIT_CASE = re.compile(r"(\S+) (\d+):(\d+)")
JUNIT_OUT = re.compile(r"(\d+):(\d+) (\S+) ")
JUNIT_NOTICE_CASE = re.compile(r"[a-z][a-z0-9]*(-[a-z0-9]+)*( \d+)?")


def _junit_fails(case: ET.Element) -> bool:
    return any(case.find(tag) is not None for tag in ("failure", "error"))


def read_junit(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    # JUnit as lint-report.md:243 and positions.md:304 describe it: one suite per document,
    # a test case `<rule> <line>:<col>` for each finding and a case `gate` for the verdict,
    # then a `slopvac` suite of notices.
    found = _empty(names)
    root = ET.fromstring(out)
    if root.tag != "testsuites":
        raise ParseError("the junit root is not testsuites")
    seen: set[str] = set()
    for suite in root.findall("testsuite"):
        name = suite.get("name")
        if name is None:
            raise ParseError("a junit suite has no name")
        if name == "slopvac":
            for case in suite.findall("testcase"):
                if not JUNIT_NOTICE_CASE.fullmatch(case.get("name", "")):
                    raise ParseError(
                        "a junit notice case does not have the documented name"
                    )
                if _junit_fails(case):
                    raise ParseError("a junit notice case fails")
            continue
        _slot(found, name)
        if name in seen:
            raise ParseError("the junit report lists a suite twice")
        seen.add(name)
        gates = 0
        for case in suite.findall("testcase"):
            if case.get("classname") != name:
                raise ParseError("a junit case does not belong to its suite")
            case_name = case.get("name", "")
            if case_name == "gate":
                gates += 1
                continue
            m = JUNIT_CASE.fullmatch(case_name)
            out_m = JUNIT_OUT.match(case.findtext("system-out", ""))
            if m is None or out_m is None:
                raise ParseError("a junit case is neither a finding nor the gate case")
            if _junit_fails(case):
                # Only the gate case fails; a finding case passes at every severity.
                raise ParseError("a junit finding case fails")
            if (m[2], m[3]) != (out_m[1], out_m[2]):
                raise ParseError("a junit case name and its system-out disagree")
            found[name].append(
                Row(
                    _rule(m[1], "case name"),
                    _int(int(m[2]), "line"),
                    _int(int(m[3]), "column"),
                    _severity(out_m[3], "severity", "junit"),
                )
            )
        if gates != 1:
            raise ParseError("a junit suite does not hold exactly one gate case")
    if seen != set(names):
        raise ParseError(
            "the junit report lacks a suite for a document that this run passed"
        )
    return found


def read_checkstyle(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    # Checkstyle: `<file name>` with `<error line column severity source message>`; a
    # notice has no line (lint-report.md:244). positions.md:305.
    found = _empty(names)
    root = ET.fromstring(out)
    if root.tag != "checkstyle":
        raise ParseError("the checkstyle root is not checkstyle")
    covered: set[str] = set()
    for file in root:
        if file.tag != "file" or file.get("name") is None:
            raise ParseError("a checkstyle child is not a named file")
        slot = _slot(found, file.get("name", ""))
        # A document's file has no error or a finding. A file of notices only comes after
        # the documents (lint-report.md:244), so it does not cover one.
        if len(file) == 0 or any(e.get("line") is not None for e in file):
            covered.add(file.get("name", ""))
        for err in file:
            if err.tag != "error":
                raise ParseError("a checkstyle file holds a child that is not an error")
            source = _str(err.get("source"), "source")
            if err.get("line") is None:
                if not _is_notice(source) or err.get("column") is not None:
                    raise ParseError("a checkstyle error has no line and is not a notice")
                # A notice takes `info` or `warning` (lint-report.md, root notices).
                if _severity(err.get("severity"), "severity", "checkstyle") == "error":
                    raise ParseError("a checkstyle notice has a finding severity")
                continue
            _str(err.get("message"), "message")
            slot.append(
                Row(
                    _rule(source, "source"),
                    _xml_int(err.get("line"), "line"),
                    _xml_int(err.get("column"), "column"),
                    _severity(err.get("severity"), "severity", "checkstyle"),
                )
            )
    if covered != set(names):
        raise ParseError("the checkstyle report lacks a file for a document of this run")
    return found


GITHUB_LINE = re.compile(
    r"::(?P<level>error|warning|notice) file=(?P<file>[^,]*),line=(?P<line>\d+)"
    r"(?:,col=(?P<col>\d+))?,title=(?P<title>[^:\n]*)::.*",
    re.DOTALL,
)


def read_github(out: str, names: Sequence[str]) -> dict[str, list[Row]]:
    # Workflow commands (positions.md:307, lint-report.md:247): `::<level> file=,line=,col=,
    # title=::message`, one per line. Every line must be one.
    found = _empty(names)
    for text in out.splitlines():
        m = GITHUB_LINE.fullmatch(text)
        if m is None:
            raise ParseError(
                "a github line is not a workflow command of the documented shape"
            )
        rule = unquote(m["title"])
        if rule == "extract-unsupported" and m["col"] is None:  # lint-report.md:247
            _notice_row(m["level"], {"notice"}, int(m["line"]))
            _slot(found, unquote(m["file"]))
            continue
        if m["col"] is None:
            raise ParseError("a github annotation has no column")
        _slot(found, unquote(m["file"])).append(
            Row(
                _rule(rule, "title"),
                _int(int(m["line"]), "line"),
                _int(int(m["col"]), "column"),
                _severity(m["level"], "level", "github"),
            )
        )
    return found


@dataclass(frozen=True)
class FormatSpec:
    read: Callable[[str, Sequence[str]], dict[str, list[Row]]]
    unit: str | None  # the column unit, or None when the format carries no column
    severity: bool  # a documented severity mapping exists, so severity is compared
    cite: str  # the documentation lines for the unit and the severity decision


_POS = "docs/contract/positions.md"
_MAP = "docs/contract/lint-report.md:246-259"
_SEV = "docs/contract/rules.md:33, docs/contract/lint-report.md:221"
# Severity is compared for every format. `json` carries the `Severity` values
# (rules.md:33, lint-report.md:429), `text` prints them (lint-report.md:221), and each
# other reader maps its own words back with the table in lint-report.md:246-258.
FORMATS: dict[str, FormatSpec] = {
    "json": FormatSpec(read_json, "code-point", True, f"{_POS}:300; {_SEV}"),
    "text": FormatSpec(read_text, "code-point", True, f"{_POS}:299; {_SEV}"),
    "sarif": FormatSpec(read_sarif, "utf-16", True, f"{_POS}:301; {_MAP}"),
    "rdjsonl": FormatSpec(read_rdjsonl, "utf-8", True, f"{_POS}:302; {_MAP}"),
    "codeclimate": FormatSpec(read_codeclimate, None, True, f"{_POS}:303; {_MAP}"),
    "junit": FormatSpec(read_junit, "code-point", True, f"{_POS}:304; {_MAP}"),
    "checkstyle": FormatSpec(read_checkstyle, "code-point", True, f"{_POS}:305; {_MAP}"),
    "github": FormatSpec(read_github, "code-point", True, f"{_POS}:307; {_MAP}"),
}
SPANLESS_NOTE = (
    "sarif and rdjsonl omit the column of a finding with no span and no origin, one "
    "spanless json row for one missing column; docs/contract/positions.md, "
    '"A finding without a span" (slopvac-8l4.23.50)'
)
UNCONFINED_NOTE = (
    "the engine runs unconfined in a scratch cwd; engine writes outside scratch are "
    "tracked in slopvac-8l4.23.32"
)
# The formats that omit the column of a finding with no span. docs/contract/positions.md,
# "A finding without a span", lists which formats omit it, so only these two may.
SPANLESS_COLUMN_OMITTED = frozenset({"sarif", "rdjsonl"})

# Skipped inputs that were reviewed and are expected, with the exact reason the harness
# gives. The source is j2/skipped-triage.md: each is a corpus or harness defect that the
# engine never sees, and `evals run` skips it the same way. Any other skip, or a listed id
# with another reason, makes the run incomplete.
ALLOWED_SKIPS: dict[str, str] = {
    "ui-strings.element-hq-element-web.src-i18n-strings-en-en-json-1.afacca": "not valid JSON",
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
    data: bytes  # the input as staged, read before any engine run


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
                    Path(path).read_bytes(),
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
                target.read_bytes(),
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
    returncode: int | None  # None: the call timed out, or the engine did not start
    stdout: str
    stderr: str
    cwd: Path
    spawn_error: str | None = None  # the class of the error that stopped the spawn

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
        return Run(tuple(names), None, "", "", cwd)
    except (
        OSError,
        UnicodeDecodeError,
    ) as exc:  # spawn errors (FileNotFoundError, PermissionError, ...) and bad stdout
        return Run(tuple(names), None, "", "", cwd, type(exc).__name__)
    return Run(tuple(names), proc.returncode, proc.stdout, proc.stderr, cwd)


# --- scratch files -----------------------------------------------------------------------
#
# An engine may leave a symlink in its working directory. The harness never writes or
# reads through one: each engine call that runs `--fix` gets a directory made fresh with
# `mkdir`, its files are created with O_EXCL and O_NOFOLLOW, and a file is read back only
# when it is still a regular file. The engine itself runs unconfined in that directory;
# its writes outside scratch are tracked in slopvac-8l4.23.32.


class Scratch:
    """Fresh, exclusively created directories under one root that this run created."""

    def __init__(self, root: Path) -> None:
        self.root = root.resolve(strict=True)
        self._count = 0

    def fresh(self) -> Path:
        self._count += 1
        path = self.root / f"call-{self._count}"
        path.mkdir()  # exclusive: raises when the path exists
        if path.resolve(strict=True).parent != self.root:
            raise runner.EngineError("a scratch directory resolves outside its root")
        return path

    def place(self, directory: Path, files: Mapping[str, bytes]) -> None:
        for name, data in files.items():
            if Path(name).name != name:
                raise runner.EngineError("a scratch file name holds a separator")
            fd = os.open(
                directory / name,
                os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW,
                0o600,
            )
            with os.fdopen(fd, "wb") as handle:
                handle.write(data)


def read_regular(path: Path) -> bytes | None:
    """The bytes of a regular file, or None for a link, a directory or a missing path."""
    try:
        # O_NONBLOCK: opening a FIFO that has no writer must not block.
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except OSError:
        return None
    with os.fdopen(fd, "rb") as handle:
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            return None
        os.set_blocking(handle.fileno(), True)
        return handle.read()


@dataclass
class Result:
    item: Item
    fix: dict[str, Any] | None = None
    formats: dict[str, dict[str, Any]] = field(default_factory=dict)
    crashes: list[dict[str, Any]] = field(default_factory=list)
    errors: list[str] = field(default_factory=list)

    def note(self, stage: str, run: Run) -> bool:
        """Record a crash or an engine error of `run`; True when the run is usable."""
        if run.spawn_error:
            self.errors.append(f"{stage}: the engine could not start ({run.spawn_error})")
            return False
        if run.crashed:
            self.crashes.append(
                {
                    "stage": stage,
                    "exit": run.returncode,
                    "panic_message": bool(PANIC.search(run.stderr)),
                }
            )
            if (
                run.returncode == 2
            ):  # the crash is a finding; the exit 2 is still incomplete
                self.errors.append(f"{stage}: the engine exited 2, the run is incomplete")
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
    place: Callable[[Sequence[str]], Path],
) -> list[Run]:
    """Run `lint <names> <args>` and return the usable runs.

    `place(names)` returns the directory for one engine call, with the inputs in it. A
    batch that is not clean is recorded in `ctx.batches`, then rerun one input at a time
    in a directory of its own. The rerun attributes a crash to the inputs that cause it.
    It never clears the batch outcome (see `exit_status`).
    """
    cwd = place(names)
    batch = _call([*ctx.command, "lint", *names, *args], names, cwd, ctx.timeout)
    if len(names) == 1 or batch.clean:
        ok = [by_name[n].note(stage, batch) for n in names]
        return [batch] if all(ok) else []
    entry: dict[str, Any] = {
        "stage": stage,
        "exit": batch.returncode,
        "inputs": len(names),
        "crashed": batch.crashed,
        "attributed": False,  # some rerun crashed too, so a crash finding explains the batch
    }
    ctx.batches.append(entry)
    usable = []
    for name in names:
        run = _call(
            [*ctx.command, "lint", name, *args], [name], place([name]), ctx.timeout
        )
        if by_name[name].note(stage, run):
            usable.append(run)
        elif run.crashed:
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
    column out of such a finding, as docs/contract/positions.md ("A finding without a
    span") describes. Those two formats may omit it, one spanless row for one missing column: a row with a span never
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
        for run in run_stage(
            ctx, stage, ["--format", fmt, *args], by_name, names, lambda _names: cwd
        ):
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
        try:
            lines = split_lines(result.item.data.decode("utf-8"))
        except UnicodeDecodeError:
            result.errors.append(
                "the input is not UTF-8, so its columns cannot be converted"
            )
            continue
        for fmt in FORMATS:
            if fmt != "json" and fmt in read[name]:
                result.formats[fmt] = compare(fmt, base, read[name][fmt], lines)


def check_fix(
    ctx: Context,
    batch: Sequence[Result],
    args: Sequence[str],
    scratch: Scratch,
) -> None:
    """Run `lint --fix` twice on copies of the batch and compare the bytes.

    Each engine call gets a fresh directory that holds the bytes the previous run left, so
    a retry never reuses a directory that an engine has written to.
    """
    by_name = {r.item.name: r for r in batch}
    names = list(by_name)
    fix_args = ["--fix", "--format", "json", *args]
    snaps: list[dict[str, bytes]] = [{n: by_name[n].item.data for n in names}]
    usable = set(names)
    for stage in ("fix-1", "fix-2"):
        before = snaps[-1]

        def place(sub: Sequence[str], before: dict[str, bytes] = before) -> Path:
            directory = scratch.fresh()
            scratch.place(directory, {n: before[n] for n in sub})
            return directory

        live = [n for n in names if n in usable]
        after: dict[str, bytes] = {}
        for run in run_stage(ctx, stage, fix_args, by_name, live, place):
            for n in run.names:
                data = read_regular(run.cwd / n)
                if data is None:
                    by_name[n].errors.append(
                        f"{stage}: the engine left something other than a regular file"
                    )
                else:
                    after[n] = data
        usable &= set(after)
        snaps.append(after)
    for n in usable:
        first, second = snaps[1][n] != snaps[0][n], snaps[2][n] != snaps[1][n]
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


def probe_engine(command: Sequence[str], cwd: Path, timeout: float) -> str | None:
    """The class of the error when the engine cannot be started, else None."""
    run = _call([*command, "--version"], [], cwd, timeout)
    if run.spawn_error:
        return run.spawn_error
    if run.crashed:
        return "ProbeCrashed"
    if run.returncode is None:
        return "ProbeTimeout"
    return None if run.returncode == 0 else f"ProbeExit{run.returncode}"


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
    if config is not None:
        config = config.resolve()
    recorded_config = runner.config_record(config)
    with tempfile.TemporaryDirectory(prefix="slopvac-differential-") as tmp:
        stage, work = Path(tmp, "stage"), Path(tmp, "work")
        stage.mkdir()
        work.mkdir()
        spawn_error = probe_engine(engine.command, stage, timeout)
        if spawn_error:
            # No input can run. The report names the engine and the error class, and the
            # run is incomplete.
            engine_error = {"path": engine.command[0], "error": spawn_error}
            return build_report(engine, [], {}, recorded_config, [], engine_error)
        items, skipped, staged_engine = stage_items(
            engine, manifest, cache, golden, golden_root, stage, config
        )
        ctx = Context(staged_engine.command, timeout)
        scratch = Scratch(work)
        results = [Result(i) for i in items]
        groups: dict[tuple[tuple[str, ...], tuple[str, ...]], list[Result]] = {}
        for r in results:
            groups.setdefault((r.item.mode, r.item.extra), []).append(r)
        for (mode, extra), members in groups.items():
            args = [*mode, *extra]
            for start in range(0, len(members), batch):
                chunk = members[start : start + batch]
                check_formats(ctx, chunk, args, stage)
                check_fix(ctx, chunk, args, scratch)
    runner.check_config_unchanged(config, recorded_config)
    return build_report(engine, results, skipped, recorded_config, ctx.batches, None)


def _unexplained(b: Mapping[str, Any]) -> bool:
    """A batch failure that no crash finding fully explains. Exit 2 is never explained."""
    return b.get("exit") in (2, None) or not (b["crashed"] and b["attributed"])


def exit_status(
    *,
    failed: int,
    errors: int,
    undocumented_skips: int,
    inputs: int,
    batches: Sequence[Mapping[str, Any]],
    engine_error: bool = False,
) -> int:
    """The exit status of a run. Incomplete (2) wins over a failed check (1).

    The run is incomplete when any of these holds: an input has an engine error; a skip is
    not allow-listed; no input ran; the engine did not start; or a failed batch has no
    explanation. A batch failure is explained only when the batch crashed and a rerun of
    one of its inputs crashed as well, because a crash finding then names the input. A
    batch that exited 2, timed out or exited unexpectedly is never explained, whatever the
    reruns do: a rerun that crashes adds a crash finding but does not lower the exit.
    """
    unexplained = any(_unexplained(b) for b in batches)
    if engine_error or errors or undocumented_skips or not inputs or unexplained:
        return 2
    return 1 if failed else 0


def build_report(
    engine: runner.Engine,
    results: Sequence[Result],
    skipped: Mapping[str, Skip],
    config: Mapping[str, Any] | None,
    batches: Sequence[Mapping[str, Any]],
    engine_error: Mapping[str, str] | None,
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
    unexplained = sum(_unexplained(b) for b in batches)
    return {
        "schema": REPORT_SCHEMA,
        "engine": {"name": engine.name, "command": list(engine.command)},
        "engine_error": dict(engine_error) if engine_error else None,
        "config": dict(config) if config is not None else None,
        "formats": {
            f: {
                "unit": s.unit,
                "severity_compared": s.severity,
                "documentation": s.cite,
            }
            for f, s in FORMATS.items()
        },
        "coverage_gaps": {
            "spanless_column_omitted": SPANLESS_NOTE,
            "engine_unconfined": UNCONFINED_NOTE,
        },
        "summary": {
            "inputs": len(results),
            "fix": fix,
            "formats": formats,
            "crashes": crashes,
            "errors": errors,
            "batch_failures": len(batches),
            "batch_failures_unexplained": unexplained,
            "skipped": len(skipped),
            "skipped_undocumented": undocumented,
            "failed_checks": failed,
            "exit": exit_status(
                failed=failed,
                errors=errors,
                undocumented_skips=undocumented,
                inputs=len(results),
                batches=batches,
                engine_error=engine_error is not None,
            ),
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
    if report["engine_error"]:
        err = report["engine_error"]
        print(
            f"evals differential: the engine {err['path']} cannot start ({err['error']})",
            file=sys.stderr,
        )
    return exit_code(report)
