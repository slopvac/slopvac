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
The helper fails closed. When FILE is missing, is not one JSON value, or lacks the
expected shape, it prints `invalid-json` to standard output and the cause to standard
error, and exits 1. A pipeline that counts lines from an invalid report therefore cannot
report a clean zero: run the helper to a file first and check its exit code. It exits 2
for a usage error. `get` still prints `<absent>` for a missing key of a valid report.
"""

import json
import re
import sys

ABSENT = "<absent>"
CODE = re.compile(r"^(?:error|warning|notice)\[([a-z0-9-]+)\]")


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


def main(argv):
    if len(argv) < 2 or argv[0] not in ("lint", "explain", "get", "codes"):
        print("usage: jreport.py lint|explain|get|codes FILE [KEY...]", file=sys.stderr)
        return 2
    command, path = argv[0], argv[1]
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
