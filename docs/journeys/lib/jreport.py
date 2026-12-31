#!/usr/bin/env python3
"""Summarize the structured output of slopvac for the journeys J01 to J06.

Usage:
  jreport.py lint FILE         one line per summary, document, finding, unchecked entry,
                               notice and plugin score of a `lint --format json` report
  jreport.py explain FILE      one line per input, config file, setting and replaced value of a
                               `lint --explain-config --format json` report
  jreport.py get FILE KEY...   print the value at each dotted KEY as compact JSON
  jreport.py codes FILE        print the message id of each `error[...]`, `warning[...]`
                               or `notice[...]` line, in order
  jreport.py run FILE [JOURNEY]
                               check a run record (docs/journeys/RUN-TEMPLATE.md) and print
                               one summary line and one line per blocked step

FILE is a path, or `-` for standard input. Standard library only.

`lint` prints, in this order:
  S passed=<bool> documents=<n> findings=<n> errors=<n> warnings=<n> score=<x>
  D <path> passed=<bool> score=<x> genre=<id>/<source>
  F <path> <line> <rule_id>          sorted by path, line and rule
  U <path> <code>                    unchecked entries of a document
  N <code> <path>                    root notices
  P <path> <hook> <status>           scorer hook results, when the report has them
`explain` prints, per input and leaving out the built-in `core` layer:
  I <path> root=<config_root> profile=<profile> genre=<id>/<source>
  C <path> <layer> <file>            config sources
  V <path> <key> <value> <layer> <file>:<line>:<column>
  X <path> <key> <value> <layer> <file>:<line>:<column>   a value that V replaced
The value prints as JSON. A source without a file prints `-` as its location.
A KEY of `get` names object members and list indexes with dots, such as
`documents.0.genre.id`. A missing key prints `<absent>`. Values print as JSON,
so a boolean is `true` or `false` and a string keeps its quotes.
`run` prints, for a run record that holds:
  R <result> candidate=<version> steps=<n> pass=<n> fail=<n> blocked=<n> skipped=<n>
  B <step> <kind> <reason>           one per blocked step, in the order of `steps`
A run record is valid when its front matter has every key of the template, `candidate`
is a published version such as `3.0.0rcNN` (the `SLOPVAC_VERSION` of the run), every step
result is pass, fail, blocked or skipped, and `result` is `fail` when a step failed,
else `blocked` when a step is blocked, else `pass`. Each blocked step needs a section
`## <step> -- BLOCKED` whose `Reason:` line names one kind, `candidate`, `environment`
or `prior-failure`, and a reason. A `candidate` reason also cites the bead or pull
request (`slopvac-...` or `#<n>`) that brings the feature, because the journey states
3.0 behaviour and only the run says that this candidate lacks it. With JOURNEY, the
path of the `journey.md`, `journey` and `journey_version` must match its front matter
and `steps` must name each of its steps once and no other step. Front matter that repeats a key
or a `steps` entry is invalid. A section `## <step> -- PASS|FAIL|BLOCKED|SKIPPED` (the
`\u2014` separator of older records also reads) must name the result that `steps` gives that
step, and a step marked `fail` or `blocked` needs one. Front matter parsing is
`journeys.py`'s, so the linter and this check read a record alike.
The helper fails closed. When FILE is missing, is not one JSON value, or lacks the
expected shape, it prints `invalid-json` (`invalid-run` for `run`) to standard output and the cause to standard
error, and exits 1. A pipeline that counts lines from an invalid report therefore cannot
report a clean zero: run the helper to a file first and check its exit code. It exits 2
for a usage error. `get` still prints `<absent>` for a missing key of a valid report.
"""

import importlib.util
import json
import re
import sys
from pathlib import Path


def _shared():
    """`docs/journeys/journeys.py`: one parser for journeys and run records."""
    path = Path(__file__).resolve().parents[1] / "journeys.py"
    spec = importlib.util.spec_from_file_location("journeys_shared", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


journeys = _shared()

ABSENT = "<absent>"
CODE = re.compile(r"^(?:error|warning|notice)\[([a-z0-9-]+)\]")
RUN_KEYS = (
    "journey",
    "journey_version",
    "candidate",
    "commit",
    "date",
    "mode",
    "interface",
    "result",
    "steps",
    "findings",
)
RESULTS = ("pass", "fail", "blocked", "skipped")
CANDIDATE = re.compile(r"^3\.\d+\.\d+(?:rc\d+)?$")
HEADING = re.compile(r"^## (S\d+[a-z]?) (?:--|\u2014) (PASS|FAIL|BLOCKED|SKIPPED)\s*$")
REASON = re.compile(r"^Reason: (candidate|environment|prior-failure): (\S.*)$", re.M)
CITES = re.compile(r"(?:slopvac-[0-9a-z.]+|#\d+)")


class Invalid(Exception):
    """The report is missing, unreadable or malformed."""


def read(path):
    try:
        if path == "-":
            return sys.stdin.read()
        with open(path, encoding="utf-8") as handle:
            return handle.read()
    except (OSError, ValueError) as error:
        raise Invalid(f"cannot read {path}: {error}") from error


def load(path):
    try:
        return json.loads(read(path))
    except ValueError as error:
        raise Invalid(f"{path} is not one JSON value: {error}") from error


def dump(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def lookup(value, key):
    for part in key.split("."):
        if isinstance(value, list) and part.isdigit() and int(part) < len(value):
            value = value[int(part)]
        elif isinstance(value, dict) and part in value:
            value = value[part]
        else:
            return ABSENT
    return dump(value)


def lint(report):
    s = report["summary"]
    print(
        f"S passed={dump(s['passed'])} documents={s['documents']} findings={s['findings']}"
        f" errors={s['errors']} warnings={s['warnings']} score={s['score']}"
    )
    docs = report["documents"]
    for d in docs:
        g = d.get("genre") or {}
        print(
            f"D {d['path']} passed={dump(d['gate']['passed'])} score={d['score']}"
            f" genre={g.get('id')}/{g.get('source')}"
        )
    rows = sorted(
        (d["path"], f["line"], f["rule_id"]) for d in docs for f in d["findings"]
    )
    for path, line, rule in rows:
        print(f"F {path} {line} {rule}")
    for d in docs:
        for u in d.get("unchecked", []):
            print(f"U {d['path']} {u.get('code')}")
    for n in report.get("notices", []):
        print(f"N {n.get('code')} {n.get('path', '-')}")
    for d in docs:
        for p in d.get("plugin_scores") or []:
            print(f"P {d['path']} {p['hook']} {p['status']}")


def where(source):
    if "file" not in source:
        return "-"
    return f"{source['file']}:{source.get('line', '-')}:{source.get('column', '-')}"


def explain(report):
    for i in report["inputs"]:
        path, g = i["path"], i.get("genre") or {}
        print(
            f"I {path} root={i['config_root']} profile={i.get('profile')}"
            f" genre={g.get('id')}/{g.get('source')}"
        )
        for c in i["config_sources"]:
            if c["layer"] != "core":
                print(f"C {path} {c['layer']} {c.get('file', '-')}")
        for v in i["settings"]:
            if v["source"]["layer"] == "core":
                continue
            print(
                f"V {path} {v['key']} {dump(v['value'])} {v['source']['layer']} {where(v['source'])}"
            )
            for r in v.get("replaced", []):
                if r["source"]["layer"] != "core":
                    print(
                        f"X {path} {v['key']} {dump(r['value'])} {r['source']['layer']}"
                        f" {where(r['source'])}"
                    )


def front_matter(text, path):
    """The front matter of a run record or a journey, parsed by `journeys.py`."""
    problems = []
    fields = journeys.parse_frontmatter(text, problems)
    if fields is None:
        raise Invalid(f"{path} has no terminated front matter")
    if problems:
        raise Invalid(f"{path}: front matter has {'; '.join(problems)}")
    return fields


def sections(text, path):
    """Map each `## S<n> -- <STATUS>` heading of a run record to its section body."""
    found, marks = {}, list(re.finditer(r"^## .*$", text, re.M))
    for i, mark in enumerate(marks):
        if not re.match(r"## S\d", mark.group(0)):
            continue
        head = HEADING.match(mark.group(0))
        if not head:
            raise Invalid(
                f"{path}: malformed section heading {mark.group(0)!r}"
                " (want `## S<n> -- PASS|FAIL|BLOCKED|SKIPPED`)"
            )
        step = head.group(1)
        if step in found:
            raise Invalid(f"{path}: step {step} has two sections")
        end = marks[i + 1].start() if i + 1 < len(marks) else len(text)
        found[step] = (head.group(2).lower(), text[mark.end() : end])
    return found


def run_record(path, journey_path):
    text = read(path)
    fm = front_matter(text, path)
    missing = [key for key in RUN_KEYS if key not in fm]
    if missing:
        raise Invalid(f"{path} lacks {', '.join(missing)}")
    candidate, steps = fm["candidate"], fm["steps"]
    if not isinstance(candidate, str) or not CANDIDATE.match(candidate):
        raise Invalid(
            f"{path}: candidate {candidate!r} is not a version such as 3.0.0rc11"
        )
    if not isinstance(steps, dict) or not steps:
        raise Invalid(f"{path}: steps holds no step result")
    bad = {s: r for s, r in steps.items() if r not in RESULTS}
    if bad:
        raise Invalid(f"{path}: step results outside {RESULTS}: {bad}")
    counts = {r: sum(1 for v in steps.values() if v == r) for r in RESULTS}
    want = "fail" if counts["fail"] else "blocked" if counts["blocked"] else "pass"
    if counts["pass"] == 0 and want == "pass":
        raise Invalid(f"{path}: no step passed, so the run is no pass")
    if fm["result"] != want:
        raise Invalid(f"{path}: result is {fm['result']!r}, the steps give {want!r}")
    found = sections(text, path)
    for step, (shown, _) in found.items():
        if step not in steps:
            raise Invalid(f"{path}: section for {step}, which `steps` does not name")
        if shown != steps[step]:
            raise Invalid(
                f"{path}: `steps` marks {step} {steps[step]!r}, its section says {shown.upper()}"
            )
    reasons = []
    for step, result in steps.items():
        if result in ("fail", "blocked") and step not in found:
            raise Invalid(
                f"{path}: {result} step {step} has no `## {step} -- {result.upper()}` section"
            )
        if result != "blocked":
            continue
        reason = REASON.search(found[step][1])
        if not reason:
            raise Invalid(
                f"{path}: blocked step {step} has no `Reason: <kind>: <text>` line"
            )
        if reason.group(1) == "candidate" and not CITES.search(reason.group(2)):
            raise Invalid(
                f"{path}: the candidate reason of {step} cites no bead or pull request"
            )
        reasons.append((step, reason.group(1), reason.group(2)))
    if journey_path is not None:
        journey_text = read(journey_path)
        jfm = front_matter(journey_text, journey_path)
        for key, jkey in (("journey", "id"), ("journey_version", "version")):
            if fm[key] != jfm.get(jkey):
                raise Invalid(
                    f"{path}: {key} {fm[key]!r} differs from the journey's {jfm.get(jkey)!r}"
                )
        ids = [
            m.group(1)
            for m in map(journeys.STEP_HEADING.match, journey_text.splitlines())
            if m
        ]
        if sorted(steps) != sorted(ids) or len(ids) != len(set(ids)):
            extra, absent = sorted(set(steps) - set(ids)), sorted(set(ids) - set(steps))
            raise Invalid(
                f"{path}: steps differ from the journey: extra {extra}, absent {absent}"
            )
    print(
        f"R {want} candidate={candidate} steps={len(steps)} pass={counts['pass']}"
        f" fail={counts['fail']} blocked={counts['blocked']} skipped={counts['skipped']}"
    )
    for step, kind, reason in reasons:
        print(f"B {step} {kind} {reason}")


def main(argv):
    if len(argv) < 2 or argv[0] not in ("lint", "explain", "get", "codes", "run"):
        print(
            "usage: jreport.py lint|explain|get|codes|run FILE [KEY...|JOURNEY]",
            file=sys.stderr,
        )
        return 2
    command, path = argv[0], argv[1]
    if command == "run":
        if len(argv) > 3:
            print("usage: jreport.py run FILE [JOURNEY]", file=sys.stderr)
            return 2
        try:
            run_record(path, argv[2] if len(argv) == 3 else None)
            return 0
        except Invalid as error:
            print("invalid-run")
            print(f"jreport: {error}", file=sys.stderr)
            return 1
    try:
        if command == "codes":
            for line in read(path).splitlines():
                match = CODE.match(line)
                if match:
                    print(match.group(1))
            return 0
        value = load(path)
        if command in ("lint", "explain"):
            try:
                (lint if command == "lint" else explain)(value)
            except (KeyError, TypeError, AttributeError) as error:
                raise Invalid(f"{path} has an unexpected shape: {error!r}") from error
            return 0
        for key in argv[2:]:
            print(lookup(value, key))
        return 0
    except Invalid as error:
        print("invalid-json")
        print(f"jreport: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
