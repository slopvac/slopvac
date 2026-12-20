"""Differential check tests: a stub engine stands in for the binary.

The stub reports one finding for each `slop` in a document, in the position unit of each
format. Environment variables make it misbehave in one place at a time.
"""

from __future__ import annotations

import hashlib
import json
import re
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

import pytest
from jsonschema import Draft202012Validator

from evals import differential, runner

STUB = r"""
import json, os, sys
from urllib.parse import quote
from xml.sax.saxutils import quoteattr

argv = sys.argv[1:]
if argv[0] == "--version":
    if os.environ.get("STUB_PROBE") == "crash":
        print("thread 'main' panicked at src/lib.rs:1", file=sys.stderr)
        sys.exit(101)
    if os.environ.get("STUB_PROBE") == "exit":
        sys.exit(3)
    print("slopvac 3.0.0")
    sys.exit(0)
assert argv[0] == "lint"
names, i, fmt, mode, fix = [], 1, "text", None, False
while i < len(argv):
    a = argv[i]
    if a == "--format":
        fmt = argv[i + 1]; i += 2
    elif a in ("--mode", "--config", "--disable"):
        if a == "--mode":
            mode = argv[i + 1]
        i += 2
    elif a == "--marker":
        i += 1
    elif a == "--fix":
        fix = True; i += 1
    else:
        names.append(a); i += 1

env = os.environ.get
if env("STUB_LOG"):
    with open(env("STUB_LOG"), "a") as fh:
        fh.write(json.dumps(argv) + "\n")
if env("STUB_PANIC_EXIT2") and any(env("STUB_PANIC_EXIT2") in n for n in names):
    print("thread 'main' panicked at src/lib.rs:1", file=sys.stderr)
    sys.exit(2)
if env("STUB_FIFO") and fix and len(names) == 1:
    os.remove(names[0])
    os.mkfifo(names[0])
    sys.exit(0)
if env("STUB_BATCH_FAIL") and len(names) > 1:
    sys.exit(2)
if env("STUB_CRASH_SINGLE") and len(names) == 1 and env("STUB_CRASH_SINGLE") in names[0]:
    print("thread 'main' panicked at src/lib.rs:1", file=sys.stderr)
    sys.exit(101)
if env("STUB_SYMLINK") and fix and (len(names) > 1) == (env("STUB_SYMLINK") == "batch"):
    os.remove(names[0])
    os.symlink(env("STUB_OUTSIDE"), names[0])
    sys.exit(2 if len(names) > 1 else 0)
if env("STUB_CRASH") and any(env("STUB_CRASH") in n for n in names):
    print("thread 'main' panicked at src/lib.rs:1", file=sys.stderr)
    sys.exit(101)
exit2 = env("STUB_EXIT2") and any(env("STUB_EXIT2") in n for n in names)

if fix:
    for n in names:
        text = open(n, encoding="utf-8").read()
        if env("STUB_FIX") == "grow":
            text += "x"
        elif mode == "code-comments":
            if env("STUB_COMMENT_FIX"):
                text = text.replace("slop", "good")
        else:
            text = text.replace("slop", "good")
        open(n, "w", encoding="utf-8").write(text)

def units(prefix, unit):
    if unit == "utf-16":
        return sum(2 if ord(c) > 0xFFFF else 1 for c in prefix)
    if unit == "utf-8":
        return len(prefix.encode())
    return len(prefix)

found = {}
for n in names:
    rows = []
    for line_no, line in enumerate(open(n, encoding="utf-8").read().split("\n"), 1):
        at = line.find("slop")
        if at >= 0:
            rows.append((line_no, line[:at]))
    found[n] = [r for r in rows for _ in range(2 if env("STUB_DUP") else 1)]
severity = {"json": "warning", "text": env("STUB_TEXT_SEV", "warning")}

def keep(n, rows):
    if fmt == "sarif" and env("STUB_SARIF") == "drop":
        return rows[:-1]
    return rows

if fmt == "json":
    rule = env("STUB_RULE", "core:t.slop")
    template = json.load(open(env("STUB_TEMPLATE")))
    def row(k, ln, p):
        r = dict(template["documents"][0]["findings"][0])
        r.update(rule_id=rule, line=ln, column=len(p) + 1, severity="warning")
        if env("STUB_SPANLESS") and k == 0:
            for key in ("span", "end_line", "end_column"):
                del r[key]
        return r
    docs = []
    for n in names:
        d = json.loads(json.dumps(template["documents"][0]))
        d["path"] = n
        d["findings"] = [row(k, ln, p) for k, (ln, p) in enumerate(found[n])]
        docs.append(d)
    template["documents"] = docs
    print(json.dumps(template))
elif fmt == "text":
    total = 0
    for n in names:
        for ln, p in found[n]:
            total += 1
            print(f"{n}:{ln}:{len(p) + 1} {severity['text']} core:t.slop message")
        print(f"{n}: PASS score 90.0")
    print(f"{len(names)} documents, {total} findings (0 errors, 0 warnings, 0 suggestions): PASS")
elif fmt == "sarif":
    results = []
    for n in names:
        for ln, p in keep(n, found[n]):
            region = {"startLine": ln, "startColumn": units(p, "utf-16") + 1,
                      "endLine": ln, "endColumn": units(p, "utf-16") + 5}
            if env("STUB_SARIF_NOCOL"):
                del region["startColumn"]
            results.append({"ruleId": "core:t.slop", "level": env("STUB_SARIF_LEVEL", "warning"),
                "message": {"text": "m"},
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": quote(n)},
                "region": region}}]})
        if env("STUB_SARIF") == "extra":
            results.append({"ruleId": "core:t.extra", "level": "note", "message": {"text": "m"},
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": n},
                "region": {"startLine": 1, "startColumn": 1, "endLine": 1, "endColumn": 2}}}]})
    for r in results:
        r.update(json.loads(env("STUB_SARIF_RESULT") or "{}"))
    run = {"columnKind": env("STUB_COLUMN_KIND", "utf16CodeUnits"),
        "tool": {"driver": {"name": "slopvac"}}, "results": results}
    run.update(json.loads(env("STUB_SARIF_RUN") or "{}"))
    print(json.dumps({"version": "2.1.0", "runs": [run]}))
elif fmt == "rdjsonl":
    for n in names:
        for ln, p in found[n]:
            col = units(p, "utf-8") + 1
            start = {"line": ln, "column": col}
            end = {"line": ln, "column": col + 4}
            if env("STUB_SARIF_NOCOL"):
                del start["column"]
            print(json.dumps({"code": {"value": "core:t.slop"}, "severity": "WARNING",
                "message": "m", "source": {"name": "slopvac"},
                "location": {"path": n, "range": {"start": start, "end": end}}}))
elif fmt == "codeclimate":
    print(json.dumps([{"type": "issue", "check_name": "core:t.slop", "severity": "minor",
        "description": "m", "fingerprint": "f", "categories": ["Style"],
        "location": {"path": n, "lines": {"begin": ln, "end": ln}}}
        for n in names for ln, p in found[n]]))
elif fmt == "junit":
    print("<testsuites>")
    for n in names:
        print(f"<testsuite name={quoteattr(n)}>")
        for ln, p in found[n]:
            c = len(p) + 1
            print(f"<testcase classname={quoteattr(n)} name=\"core:t.slop {ln}:{c}\">"
                  f"<system-out>{ln}:{c} warning core:t.slop: m</system-out></testcase>")
        print("<testcase classname=" + quoteattr(n) + ' name="gate"/></testsuite>')
    print("</testsuites>")
elif fmt == "checkstyle":
    print("<checkstyle>")
    for n in names:
        print(f"<file name={quoteattr(n)}>")
        for ln, p in found[n]:
            print(f'<error line="{ln}" column="{len(p) + 1}" severity="warning" message="m" source="core:t.slop"/>')
        print("</file>")
    print("</checkstyle>")
elif fmt == "github":
    for n in names:
        for ln, p in found[n]:
            print(f"::warning file={n},line={ln},col={len(p) + 1},title=core%3At.slop::m")
sys.exit(2 if exit2 else 1 if any(found.values()) else 0)
"""

TEXT = "plain slop here\n"
TEMPLATE = Path(__file__).parent / "fixtures" / "differential" / "lint-report.json"


def doc(doc_id, fmt="markdown"):
    return {
        "id": doc_id,
        "origin": "human",
        "format": fmt,
        "committed": False,
        "source": {},
    }


@pytest.fixture
def stub(tmp_path, monkeypatch):
    script = tmp_path / "stub.py"
    script.write_text(STUB)
    for name in (
        "STUB_CRASH",
        "STUB_FIX",
        "STUB_COMMENT_FIX",
        "STUB_SARIF",
        "STUB_SARIF_LEVEL",
        "STUB_SARIF_RESULT",
        "STUB_SARIF_RUN",
        "STUB_TEXT_SEV",
        "STUB_BATCH_FAIL",
        "STUB_EXIT2",
        "STUB_RULE",
        "STUB_SPANLESS",
        "STUB_DUP",
        "STUB_SARIF_NOCOL",
        "STUB_COLUMN_KIND",
        "STUB_JSON",
        "STUB_LOG",
        "STUB_CRASH_SINGLE",
        "STUB_SYMLINK",
        "STUB_OUTSIDE",
        "STUB_PROBE",
        "STUB_PANIC_EXIT2",
        "STUB_FIFO",
    ):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("STUB_TEMPLATE", str(TEMPLATE))
    return runner.Engine("stub", (sys.executable, str(script)))


def run(stub, tmp_path, docs, texts=None, **kwargs):
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True, exist_ok=True)
    for d in docs:
        text = (texts or {}).get(d["id"], TEXT)
        if text is not None:
            (cache / "docs" / f"{d['id']}.txt").write_text(text, encoding="utf-8")
    return differential.run_differential(stub, {"documents": docs}, cache, **kwargs)


def test_a_stable_fix_and_agreeing_formats_exit_zero(stub, tmp_path):
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 0
    assert report["corpus"]["a"]["fix"] == {
        "first_run_changed": True,
        "second_run_changed": False,
        "findings": [],
    }
    assert all(c["agree"] for c in report["corpus"]["a"]["formats"].values())


def test_columns_agree_across_units_for_text_beyond_ascii(stub, tmp_path):
    # The same slop sits at code point 4, UTF-16 unit 5 and byte 8.
    report = run(stub, tmp_path, [doc("a")], {"a": "é😀 slop\n"})
    assert differential.exit_code(report) == 0


def test_a_second_fix_that_changes_the_file_is_not_idempotent(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_FIX", "grow")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 1
    assert report["corpus"]["a"]["fix"]["findings"] == ["not-idempotent"]
    assert report["summary"]["fix"]["not_idempotent"] == 1


def test_a_format_that_drops_a_finding_disagrees(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_SARIF", "drop")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 1
    sarif = report["corpus"]["a"]["formats"]["sarif"]
    assert sarif["only_in_json"] == [["core:t.slop", 1, 7, "warning"]] or sarif[
        "only_in_json"
    ] == [["core:t.slop", 1, 7, None]]
    assert sarif["only_in_format"] == []
    assert report["corpus"]["a"]["formats"]["text"]["agree"]


def test_a_format_that_adds_a_finding_disagrees(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_SARIF", "extra")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 1
    sarif = report["corpus"]["a"]["formats"]["sarif"]
    assert sarif["only_in_json"] == []
    assert [r[0] for r in sarif["only_in_format"]] == ["core:t.extra"]


def test_severity_is_compared_for_text_and_for_sarif(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_TEXT_SEV", "error")
    monkeypatch.setenv("STUB_SARIF_LEVEL", "note")
    report = run(stub, tmp_path, [doc("a")])
    formats = report["corpus"]["a"]["formats"]
    assert not formats["text"]["agree"]
    # note maps to suggestion (lint-report.md, "Finding severity in other formats"), and
    # the json finding is a warning.
    assert not formats["sarif"]["agree"]
    assert all(s["severity_compared"] for s in report["formats"].values())


def test_a_crash_is_a_finding_for_the_input_that_caused_it_only(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_CRASH", "boom")
    report = run(stub, tmp_path, [doc("boom"), doc("fine")])
    assert differential.exit_code(report) == 1
    crashes = report["corpus"]["boom"]["crashes"]
    assert crashes and all(c["exit"] == 101 and c["panic_message"] for c in crashes)
    assert {c["stage"] for c in crashes} >= {"format:json", "fix-1"}
    assert report["corpus"]["fine"]["crashes"] == []
    assert report["corpus"]["fine"]["fix"]["second_run_changed"] is False
    assert all(c["agree"] for c in report["corpus"]["fine"]["formats"].values())


def test_a_missing_text_makes_the_run_incomplete(stub, tmp_path):
    report = run(stub, tmp_path, [doc("a"), doc("gone")], {"gone": None})
    assert differential.exit_code(report) == 2
    assert "gone" in report["skipped"]
    assert "gone" not in report["corpus"]
    assert report["corpus"]["a"]["fix"]["findings"] == []


def test_a_reviewed_ui_strings_skip_keeps_the_exit_at_zero(stub, tmp_path, monkeypatch):
    monkeypatch.setitem(differential.ALLOWED_SKIPS, "j", "not valid JSON")
    report = run(stub, tmp_path, [doc("a"), doc("j", "json")], {"j": "{not json"})
    assert differential.exit_code(report) == 0
    assert report["skipped"]["j"]["documented"] is True
    assert report["summary"]["skipped_undocumented"] == 0


def test_comment_mode_must_not_change_bytes(stub, tmp_path, monkeypatch):
    clean = run(stub, tmp_path, [doc("c", "python")])
    assert differential.exit_code(clean) == 0
    assert clean["corpus"]["c"]["fix"]["first_run_changed"] is False
    monkeypatch.setenv("STUB_COMMENT_FIX", "1")
    report = run(stub, tmp_path, [doc("c", "python")])
    assert differential.exit_code(report) == 1
    assert report["corpus"]["c"]["fix"]["findings"] == ["code-comments-fix-changed-bytes"]


def test_a_golden_input_is_checked_and_a_changed_one_is_skipped(stub, tmp_path):
    root = tmp_path / "golden"
    root.mkdir()
    (root / "ok.md").write_text(TEXT)
    (root / "bad.md").write_text(TEXT)
    digest = hashlib.sha256(TEXT.encode()).hexdigest()
    golden = [
        differential.Golden("ok", "ok.md", digest, "prose"),
        differential.Golden("bad", "bad.md", "0" * 64, "prose"),
    ]
    report = run(stub, tmp_path, [], golden=golden, golden_root=root)
    assert list(report["golden"]) == ["ok.md"]
    assert list(report["skipped"]) == ["bad.md"]
    assert differential.exit_code(report) == 2
    assert (root / "ok.md").read_text() == TEXT  # --fix ran on a copy


def test_the_report_quotes_no_corpus_text(stub, tmp_path):
    text = "secret-phrase slop\n"
    report = run(stub, tmp_path, [doc("a")], {"a": text})
    assert "secret-phrase" not in json.dumps(report)


def test_the_repository_golden_table_loads():
    golden = differential.load_golden()
    assert golden and all((differential.REPO_ROOT / g.path).is_file() for g in golden)


def test_the_cli_writes_the_report_and_returns_its_exit_code(stub, tmp_path, monkeypatch):
    from evals import __main__ as cli

    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    (cache / "docs" / "a.txt").write_text(TEXT)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": [doc("a")]})
    monkeypatch.setattr(differential, "load_golden", lambda: [])
    out = tmp_path / "report.json"
    code = cli.main(
        [
            "differential",
            "--engine",
            " ".join(stub.command),
            "--cache",
            str(cache),
            "--out",
            str(out),
        ]
    )
    assert code == 0
    assert json.loads(out.read_text())["summary"]["exit"] == 0


def test_the_exit_code_of_an_incomplete_run_wins_over_a_failed_check(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_FIX", "grow")
    report = run(stub, tmp_path, [doc("a"), doc("gone")], {"gone": None})
    assert report["summary"]["failed_checks"] == 1
    assert differential.exit_code(report) == 2


def test_an_unusable_config_is_refused(stub, tmp_path):
    with pytest.raises(runner.EngineError, match="is not a file"):
        run(stub, tmp_path, [doc("a")], config=Path(tmp_path / "nope.toml"))


def test_an_unlisted_skip_makes_the_run_incomplete(stub, tmp_path):
    report = run(stub, tmp_path, [doc("a"), doc("j", "json")], {"j": "{not json"})
    assert differential.exit_code(report) == 2
    assert report["skipped"]["j"]["documented"] is False
    assert report["summary"]["skipped_undocumented"] == 1


def test_a_listed_id_with_another_reason_is_not_a_reviewed_skip(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setitem(differential.ALLOWED_SKIPS, "j", "not valid INI")
    report = run(stub, tmp_path, [doc("a"), doc("j", "json")], {"j": "{not json"})
    assert differential.exit_code(report) == 2


def test_a_selection_where_everything_is_skipped_exits_two(stub, tmp_path, monkeypatch):
    monkeypatch.setitem(differential.ALLOWED_SKIPS, "j", "not valid JSON")
    report = run(stub, tmp_path, [doc("j", "json")], {"j": "{not json"})
    assert report["summary"]["inputs"] == 0
    assert differential.exit_code(report) == 2


def test_an_engine_exit_two_is_incomplete_even_when_nothing_changed(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_EXIT2", "a.")
    report = run(stub, tmp_path, [doc("a"), doc("b")])
    assert differential.exit_code(report) == 2
    assert report["corpus"]["a"]["errors"]
    assert "fix" not in report["corpus"]["a"]
    assert report["corpus"]["b"]["errors"] == []
    assert report["corpus"]["b"]["fix"]["findings"] == []


def test_a_batch_failure_that_the_retries_clear_still_counts(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_BATCH_FAIL", "1")
    report = run(stub, tmp_path, [doc("a"), doc("b")])
    assert differential.exit_code(report) == 2
    assert report["summary"]["batch_failures_unexplained"] > 0
    assert {b["attributed"] for b in report["batches"]} == {False}
    assert report["batches"][0]["exit"] == 2


def test_a_batch_crash_is_attributed_to_the_input_and_recorded(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_CRASH", "boom")
    report = run(stub, tmp_path, [doc("boom"), doc("fine")])
    assert report["batches"] and all(
        b["attributed"] and b["crashed"] for b in report["batches"]
    )
    assert report["summary"]["batch_failures_unexplained"] == 0
    assert differential.exit_code(report) == 1


def test_a_sarif_run_with_another_column_kind_is_rejected(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_COLUMN_KIND", "unicodeCodePoints")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    assert any("columnKind" in e for e in report["corpus"]["a"]["errors"])


def test_a_sarif_level_outside_the_schema_enum_is_rejected(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_SARIF_LEVEL", "loud")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any("SARIF 2.1.0 schema at $.runs[0].results[0].level" in e for e in errors)
    assert "loud" not in json.dumps(report)


def test_a_map_key_from_the_sarif_report_never_reaches_the_report(
    stub, tmp_path, monkeypatch
):
    seeded = {"artifacts": [{"location": {"uri": "a"}, "hashes": {"SEEDEDKEY": 5}}]}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any("SARIF 2.1.0 schema at $.runs[0].artifacts[0].hashes.<key>" in e for e in errors)
    assert "SEEDEDKEY" not in json.dumps(report)


def test_error_path_keeps_defined_properties_and_hides_map_keys():
    schema = {
        "type": "object",
        "properties": {"m": {"type": "object", "additionalProperties": {"type": "string"}}},
    }
    (error,) = Draft202012Validator(schema).iter_errors({"m": {"zz": 1}})
    assert differential.error_path(error) == "$.m.<key>"


def test_sarif_is_checked_with_the_draft_its_schema_declares(stub, tmp_path, monkeypatch):
    # `ruleIndex` is an integer that the comparison does not read. Draft 4 rejects 1.0.
    monkeypatch.setenv("STUB_SARIF_RESULT", '{"ruleIndex": 1.0}')
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any("SARIF 2.1.0 schema at $.runs[0].results[0].ruleIndex" in e for e in errors)


def test_rule_text_from_the_engine_is_rejected_and_never_reaches_the_report(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_RULE", "secret phrase from the document")
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    assert "secret" not in json.dumps(report)
    assert any("rule_id" in e for e in report["corpus"]["a"]["errors"])


def test_one_spanless_row_excuses_one_missing_column_in_sarif_and_rdjsonl(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_SPANLESS", "1")
    monkeypatch.setenv("STUB_SARIF_NOCOL", "1")
    report = run(stub, tmp_path, [doc("a")])
    formats = report["corpus"]["a"]["formats"]
    assert formats["sarif"]["agree"] and formats["sarif"]["spanless_column_omitted"] == 1
    assert formats["rdjsonl"]["spanless_column_omitted"] == 1
    assert report["summary"]["formats"]["sarif"]["spanless_column_omitted"] == 1
    assert report["summary"]["formats"]["junit"]["spanless_column_omitted"] == 0


def test_one_spanless_row_cannot_excuse_a_ranged_duplicate(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_SPANLESS", "1")
    monkeypatch.setenv("STUB_DUP", "1")
    monkeypatch.setenv("STUB_SARIF_NOCOL", "1")
    report = run(stub, tmp_path, [doc("a")])
    sarif = report["corpus"]["a"]["formats"]["sarif"]
    assert not sarif["agree"] and sarif["spanless_column_omitted"] == 1
    assert len(sarif["only_in_json"]) == 1 and len(sarif["only_in_format"]) == 1
    assert differential.exit_code(report) == 1


def test_a_ranged_row_with_no_column_is_a_disagreement(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_SARIF_NOCOL", "1")
    report = run(stub, tmp_path, [doc("a")])
    sarif = report["corpus"]["a"]["formats"]["sarif"]
    assert not sarif["agree"] and sarif["spanless_column_omitted"] == 0


def test_the_report_names_the_spanless_coverage_gap(stub, tmp_path):
    report = run(stub, tmp_path, [doc("a")])
    assert "severity_not_compared" not in report["coverage_gaps"]
    assert "slopvac-8l4.23.50" in report["coverage_gaps"]["spanless_column_omitted"]


def test_engine_arguments_and_the_config_reach_every_invocation(
    stub, tmp_path, monkeypatch
):
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    engine = runner.Engine(
        stub.name, stub.command, extra_args=("--marker",), reads_config=True
    )
    report = run(engine, tmp_path, [doc("a")], config=config)
    assert differential.exit_code(report) == 0
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    assert len(calls) == len(differential.FORMATS) + 2  # eight formats, two fix runs
    assert all("--marker" in c and "--config" in c for c in calls)


def test_the_checked_in_config_names_only_rules_that_comment_mode_is_known_to_skip():
    named = set(
        tomllib.loads((runner.lib.EVALS_DIR / "eval.toml").read_text())["rules"]
    )
    assert named == {"ste-words.word-outside-controlled-vocabulary"}, (
        "evals/eval.toml names a rule the test does not know: check it against "
        "code-comments mode and add it to COMMENT_UNRUN_RULES if comment mode "
        "does not run it"
    )
    assert runner.COMMENT_UNRUN_RULES == (
        "core:ste-words.word-outside-controlled-vocabulary",
    )


def _code_and_prose_calls(log):
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    code = [c for c in calls if "code-comments" in c]
    prose = [c for c in calls if "code-comments" not in c]
    assert code and prose
    return code, prose


def _assert_qualified_disable_on_code_only(code, prose):
    flags = ["--disable", "core:ste-words.word-outside-controlled-vocabulary"]
    for c in code:
        i = c.index("--disable")
        assert c[i : i + 2] == flags
    assert not any("--disable" in c for c in prose)


def test_differential_code_comment_runs_disable_the_qualified_unrun_rule(
    stub, tmp_path, monkeypatch
):
    # slopvac-8l4.23.133: code-comment linting does not run the vocabulary sweep owner
    # eval.toml enables by name, so the engine exited 2 on every code document.
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    engine = runner.Engine(stub.name, stub.command, reads_config=True)
    run(engine, tmp_path, [doc("c", "python"), doc("p")], config=config)
    _assert_qualified_disable_on_code_only(*_code_and_prose_calls(log))


def test_evals_run_code_comment_runs_disable_the_qualified_unrun_rule(
    stub, tmp_path, monkeypatch
):
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    for name in ("c", "p"):
        (cache / "docs" / f"{name}.txt").write_text(TEXT, encoding="utf-8")
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    engine = runner.Engine(stub.name, stub.command, reads_config=True)
    manifest = {"documents": [doc("c", "python"), doc("p")]}
    runner.run_engine(engine, manifest, cache, config=config)
    _assert_qualified_disable_on_code_only(*_code_and_prose_calls(log))


def test_code_comment_runs_without_a_config_get_only_the_mode():
    assert runner.code_comment_args(None) == ("--mode", "code-comments")


def test_a_symlinked_config_is_resolved_for_lint_and_the_report(
    stub, tmp_path, monkeypatch
):
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    real = tmp_path / "real"
    real.mkdir()
    (real / "words.toml").write_text("schema_version = 3\n")
    (real / "eval.toml").write_text('schema_version = 3\n[terms]\nblocklists = ["words.toml"]\n')
    (tmp_path / "link").mkdir()
    link = tmp_path / "link" / "eval.toml"
    link.symlink_to(real / "eval.toml")
    engine = runner.Engine(stub.name, stub.command, reads_config=True)
    report = run(engine, tmp_path, [doc("a")], config=link)
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    target = str((real / "eval.toml").resolve())
    assert all(c[c.index("--config") + 1] == target for c in calls)
    assert report["config"]["blocklists"] == [
        {"name": "words.toml", "sha256": runner.lib.sha256_text("schema_version = 3\n")}
    ]


def test_golden_inputs_get_the_engine_arguments_and_no_config(
    stub, tmp_path, monkeypatch
):
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    root = tmp_path / "golden"
    root.mkdir()
    (root / "ok.md").write_text(TEXT)
    digest = hashlib.sha256(TEXT.encode()).hexdigest()
    engine = runner.Engine(stub.name, stub.command, extra_args=("--marker",))
    run(
        engine,
        tmp_path,
        [],
        golden=[differential.Golden("ok", "ok.md", digest, "prose")],
        golden_root=root,
    )
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    assert calls and all("--marker" in c and "--config" not in c for c in calls)


@pytest.mark.parametrize("bad", [float("inf"), float("nan"), 0.0, -1.0])
def test_a_timeout_that_is_not_finite_and_positive_is_refused_before_any_spawn(
    stub, tmp_path, monkeypatch, bad
):
    log = tmp_path / "calls.jsonl"
    monkeypatch.setenv("STUB_LOG", str(log))
    with pytest.raises(runner.EngineError, match="timeout"):
        run(stub, tmp_path, [doc("a")], timeout=bad)
    assert not log.exists()


def test_the_cli_exits_two_for_a_bad_timeout(stub, tmp_path, monkeypatch, capsys):
    from evals import __main__ as cli

    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": []})
    monkeypatch.setattr(differential, "load_golden", lambda: [])
    code = cli.main(
        [
            "differential",
            "--engine",
            " ".join(stub.command),
            "--cache",
            str(tmp_path),
            "--timeout",
            "inf",
            "--out",
            str(tmp_path / "r.json"),
        ]
    )
    assert code == 2
    assert "timeout" in capsys.readouterr().err


def test_only_sarif_and_rdjsonl_may_omit_the_column_of_a_spanless_row():
    base = [differential.Row("core:t.x", 1, 3, "warning", True)]
    missing = [differential.Row("core:t.x", 1, None, "warning")]
    assert differential.compare("sarif", base, missing, ["abc"])["agree"]
    assert not differential.compare("junit", base, missing, ["abc"])["agree"]
    assert not differential.compare("github", base, missing, ["abc"])["agree"]


# --- contract validation: a valid report from the stub, one field mutated -----------------


def valid_output(tmp_path, monkeypatch, fmt, text="intro\nplain slop here\n"):
    """What the stub prints for `a.md` in one format: a report that validates."""
    import subprocess

    for name in ("STUB_RULE", "STUB_SPANLESS", "STUB_DUP", "STUB_SARIF_NOCOL"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("STUB_TEMPLATE", str(TEMPLATE))
    work = tmp_path / f"valid-{fmt}"
    work.mkdir()
    (work / "a.md").write_text(text)
    script = tmp_path / "valid-stub.py"
    script.write_text(STUB)
    proc = subprocess.run(
        [sys.executable, str(script), "lint", "a.md", "--format", fmt],
        cwd=work,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 1, proc.stderr
    return proc.stdout


def edit_json(mutate):
    def go(out):
        data = json.loads(out)
        mutate(data)
        return json.dumps(data)

    return go


def edit_jsonl(mutate):
    def go(out):
        rows = [json.loads(line) for line in out.splitlines()]
        mutate(rows)
        return "\n".join(json.dumps(r) for r in rows)

    return go


def edit_xml(mutate):
    def go(out):
        root = ET.fromstring(out)
        mutate(root)
        return ET.tostring(root, encoding="unicode")

    return go


def finding(data):
    return data["documents"][0]["findings"][0]


def set_item(container, key, value):
    container[key] = value


JSON_MUTATIONS = {
    "no summary": lambda d: d.pop("summary"),
    "no version": lambda d: d.pop("slopvac_version"),
    "no findings": lambda d: d["documents"][0].pop("findings"),
    "no documents key": lambda d: d.pop("documents"),
    "no document": lambda d: d.update(documents=[]),
    "unqualified rule": lambda d: set_item(finding(d), "rule_id", "slop"),
    "line zero": lambda d: set_item(finding(d), "line", 0),
    "boolean column": lambda d: set_item(finding(d), "column", True),
    "unknown severity": lambda d: set_item(finding(d), "severity", "fatal"),
    "no column": lambda d: finding(d).pop("column"),
}


def first_result(d):
    return d["runs"][0]["results"][0]


SARIF_MUTATIONS = {
    "no runs": lambda d: d.update(runs=[]),
    "two runs": lambda d: d["runs"].append(d["runs"][0]),
    "wrong version": lambda d: d.update(version="2.0.0"),
    "no tool": lambda d: d["runs"][0].pop("tool"),
    "no driver name": lambda d: d["runs"][0]["tool"]["driver"].pop("name"),
    "no results": lambda d: d["runs"][0].pop("results"),
    "no message": lambda d: first_result(d).pop("message"),
    "no locations": lambda d: set_item(first_result(d), "locations", []),
    "no level": lambda d: first_result(d).pop("level"),
    "level outside the documented words": lambda d: set_item(
        first_result(d), "level", "none"
    ),
    "json word for the suggestion level": lambda d: set_item(
        first_result(d), "level", "suggestion"
    ),
    "unqualified rule": lambda d: set_item(first_result(d), "ruleId", "slop"),
    "no end line": lambda d: first_result(d)["locations"][0]["physicalLocation"][
        "region"
    ].pop("endLine"),
    "no end column": lambda d: first_result(d)["locations"][0]["physicalLocation"][
        "region"
    ].pop("endColumn"),
    "no start line": lambda d: first_result(d)["locations"][0]["physicalLocation"][
        "region"
    ].pop("startLine"),
}

def same_line_reversed(rng):
    # Keep the start line and put the end column below the start column.
    rng["end"]["line"] = rng["start"]["line"]
    rng["start"]["column"] = rng["end"]["column"] + 1


RDJSONL_MUTATIONS = {
    "no message": lambda rows: rows[0].pop("message"),
    "no source": lambda rows: rows[0].pop("source"),
    "no code": lambda rows: rows[0].pop("code"),
    "no severity": lambda rows: rows[0].pop("severity"),
    "lower-case severity": lambda rows: set_item(rows[0], "severity", "warning"),
    "severity outside the documented words": lambda rows: set_item(
        rows[0], "severity", "FATAL"
    ),
    "no end": lambda rows: rows[0]["location"]["range"].pop("end"),
    "no range": lambda rows: rows[0]["location"].pop("range"),
    "unqualified rule": lambda rows: set_item(rows[0]["code"], "value", "slop"),
    "notice that is not at column 1": lambda rows: rows[0]["code"].update(
        value="some-notice"
    ),
    "range that ends before it begins": lambda rows: rows[0]["location"][
        "range"
    ]["end"].update(line=1, column=1),
    "range that ends before it begins on the same line": lambda rows: same_line_reversed(
        rows[0]["location"]["range"]
    ),
}

CODECLIMATE_MUTATIONS = {
    "not a list": lambda rows: None,
    "no type": lambda rows: rows[0].pop("type"),
    "wrong type": lambda rows: set_item(rows[0], "type", "other"),
    "no fingerprint": lambda rows: rows[0].pop("fingerprint"),
    "no categories": lambda rows: rows[0].pop("categories"),
    "no lines": lambda rows: rows[0]["location"].pop("lines"),
    "range that ends before it begins": lambda rows: rows[0]["location"][
        "lines"
    ].update(begin=3, end=2),
    "upper-case severity": lambda rows: set_item(rows[0], "severity", "MINOR"),
    "severity outside the documented words": lambda rows: set_item(
        rows[0], "severity", "blocker"
    ),
    "unqualified rule": lambda rows: set_item(rows[0], "check_name", "slop"),
    "notice that is not on line 1": lambda rows: rows[0].update(
        check_name="some-notice", severity="info"
    ),
}


def junit_case(root):
    return root.find("testsuite").find("testcase")


JUNIT_MUTATIONS = {
    "wrong root": lambda r: setattr(r, "tag", "suites"),
    "no suite": lambda r: r.remove(r.find("testsuite")),
    "unnamed suite": lambda r: r.find("testsuite").attrib.pop("name"),
    "duplicate suite": lambda r: r.append(r.find("testsuite")),
    "case of another suite": lambda r: junit_case(r).set("classname", "b.md"),
    "case that is no finding or gate": lambda r: junit_case(r).set("name", "garbage"),
    "no system-out": lambda r: junit_case(r).remove(junit_case(r).find("system-out")),
    "unqualified rule": lambda r: junit_case(r).set("name", "slop 1:7"),
    "name and system-out contradict": lambda r: junit_case(r).set(
        "name", "core:t.slop 2:9"
    ),
    "severity outside the documented words": lambda r: junit_case(r)
    .find("system-out")
    .__setattr__("text", "2:7 fatal core:t.slop: m"),
    "severity word of another format": lambda r: junit_case(r)
    .find("system-out")
    .__setattr__("text", "2:7 minor core:t.slop: m"),
    "failure on a finding case": lambda r: ET.SubElement(
        junit_case(r), "failure", {"message": "m"}
    ),
    "error on a finding case": lambda r: ET.SubElement(
        junit_case(r), "error", {"message": "m"}
    ),
    "no gate case": lambda r: r.find("testsuite").remove(
        r.find("testsuite").findall("testcase")[-1]
    ),
    "two gate cases": lambda r: r.find("testsuite").append(
        r.find("testsuite").findall("testcase")[-1]
    ),
}


def add_notice_case(root, child=None):
    suite = ET.SubElement(root, "testsuite", {"name": "slopvac"})
    case = ET.SubElement(
        suite, "testcase", {"classname": "a.md", "name": "extract-unsupported 1"}
    )
    ET.SubElement(case, "system-out").text = "info extract-unsupported: m"
    if child is not None:
        ET.SubElement(case, child, {"message": "m"})


def test_a_passing_junit_notice_case_is_accepted(tmp_path, monkeypatch):
    root = ET.fromstring(valid_output(tmp_path, monkeypatch, "junit"))
    add_notice_case(root)
    rows = differential.FORMATS["junit"].read(ET.tostring(root, encoding="unicode"), ["a.md"])
    assert [(r.rule, r.line) for r in rows["a.md"]] == [("core:t.slop", 2)]


@pytest.mark.parametrize("child", ["failure", "error"])
def test_a_junit_notice_case_that_fails_is_rejected(child, tmp_path, monkeypatch):
    root = ET.fromstring(valid_output(tmp_path, monkeypatch, "junit"))
    add_notice_case(root, child)
    with pytest.raises(differential.ParseError, match="notice case fails"):
        differential.FORMATS["junit"].read(ET.tostring(root, encoding="unicode"), ["a.md"])


def test_an_rdjsonl_range_with_equal_endpoints_is_accepted(tmp_path, monkeypatch):
    rows = [json.loads(x) for x in valid_output(tmp_path, monkeypatch, "rdjsonl").splitlines()]
    rng = rows[0]["location"]["range"]
    rng["end"] = dict(rng["start"])
    out = "\n".join(json.dumps(x) for x in rows) + "\n"
    found = differential.FORMATS["rdjsonl"].read(out, ["a.md"])["a.md"]
    assert [(r.rule, r.line) for r in found] == [("core:t.slop", 2)]


def first_error_less(root, severity="info"):
    ET.SubElement(
        root.find("file"),
        "error",
        {"source": "extract-unsupported", "severity": severity, "message": "m"},
    )


def first_error(root):
    return root.find("file").find("error")


CHECKSTYLE_MUTATIONS = {
    "wrong root": lambda r: setattr(r, "tag", "report"),
    "unnamed file": lambda r: r.find("file").attrib.pop("name"),
    "child that is not a file": lambda r: setattr(r.find("file"), "tag", "dir"),
    "child that is not an error": lambda r: setattr(first_error(r), "tag", "warning"),
    "no column": lambda r: first_error(r).attrib.pop("column"),
    "severity outside the documented words": lambda r: first_error(r).set(
        "severity", "fatal"
    ),
    "severity word of another format": lambda r: first_error(r).set(
        "severity", "suggestion"
    ),
    "no message": lambda r: first_error(r).attrib.pop("message"),
    "no line on a qualified rule": lambda r: first_error(r).attrib.pop("line"),
    "unqualified rule": lambda r: first_error(r).set("source", "slop"),
    "no file element": lambda r: r.remove(r.find("file")),
    "notice at the fatal severity": lambda r: first_error_less(r, "fatal"),
    "notice at the error severity": lambda r: first_error_less(r, "error"),
    "only a notice file": lambda r: [
        r.find("file").remove(first_error(r)),
        first_error_less(r),
    ],
}

GITHUB_MUTATIONS = {
    "not a command": lambda out: "free text\n" + out,
    "no column": lambda out: out.replace(",col=7", ""),
    "extra annotation with a kebab-case title": lambda out: (
        out + "::notice file=a.md,line=1,title=some-notice::m\n"
    ),
    "extract-unsupported with a column": lambda out: (
        out + "::notice file=a.md,line=1,col=1,title=extract-unsupported::m\n"
    ),
    "unknown level": lambda out: out.replace("::warning", "::fatal"),
    "level word of another format": lambda out: out.replace(
        "::warning", "::suggestion"
    ),
    "notice at an error level": lambda out: out.replace(
        "core%3At.slop", "some-notice"
    ).replace("::warning", "::error"),
}


def mutated_cases():
    for name, mutate in JSON_MUTATIONS.items():
        yield "json", name, edit_json(mutate)
    for name, mutate in SARIF_MUTATIONS.items():
        yield "sarif", name, edit_json(mutate)
    for name, mutate in RDJSONL_MUTATIONS.items():
        yield "rdjsonl", name, edit_jsonl(mutate)
    for name, mutate in CODECLIMATE_MUTATIONS.items():
        if name == "not a list":
            yield "codeclimate", name, lambda out: json.dumps(json.loads(out)[0])
        else:
            yield "codeclimate", name, edit_json(mutate)
    for name, mutate in JUNIT_MUTATIONS.items():
        yield "junit", name, edit_xml(mutate)
    for name, mutate in CHECKSTYLE_MUTATIONS.items():
        yield "checkstyle", name, edit_xml(mutate)
    for name, mutate in GITHUB_MUTATIONS.items():
        yield "github", name, mutate
    yield "text", "no summary", lambda out: out.rsplit("\n", 2)[0] + "\n"
    yield (
        "text",
        "summary of another count",
        lambda out: out.replace("1 findings", "0 findings"),
    )
    yield "text", "unknown severity", lambda out: out.replace(" warning ", " fatal ", 1)


@pytest.mark.parametrize("fmt", list(differential.FORMATS))
def test_a_valid_report_reads_in_every_format(fmt, tmp_path, monkeypatch):
    out = valid_output(tmp_path, monkeypatch, fmt)
    rows = differential.FORMATS[fmt].read(out, ["a.md"])["a.md"]
    assert [(r.rule, r.line) for r in rows] == [("core:t.slop", 2)]


@pytest.mark.parametrize(
    "fmt, name, mutate",
    [pytest.param(f, n, m, id=f"{f}-{n}") for f, n, m in mutated_cases()],
)
def test_a_report_with_one_field_changed_is_rejected_and_never_read_as_empty(
    fmt, name, mutate, tmp_path, monkeypatch
):
    out = mutate(valid_output(tmp_path, monkeypatch, fmt))
    with pytest.raises(differential.ParseError) as err:
        differential.FORMATS[fmt].read(out, ["a.md"])
    assert "plain" not in str(err.value) and "slop here" not in str(err.value)


SEVERITY_EDITS = {
    "json": lambda out, w: re.sub(r'"severity": "warning"', f'"severity": "{w}"', out),
    "text": lambda out, w: out.replace(" warning core:t.slop", f" {w} core:t.slop", 1),
    "sarif": lambda out, w: out.replace('"level": "warning"', f'"level": "{w}"'),
    "rdjsonl": lambda out, w: out.replace('"severity": "WARNING"', f'"severity": "{w}"'),
    "codeclimate": lambda out, w: out.replace('"severity": "minor"', f'"severity": "{w}"'),
    "junit": lambda out, w: out.replace(" warning core:t.slop", f" {w} core:t.slop"),
    "checkstyle": lambda out, w: out.replace('severity="warning"', f'severity="{w}"'),
    "github": lambda out, w: out.replace("::warning ", f"::{w} "),
}
# docs/contract/lint-report.md, "Finding severity in other formats": the word for
# error, warning and suggestion.
SEVERITY_TABLE = {
    "json": ("error", "warning", "suggestion"),
    "text": ("error", "warning", "suggestion"),
    "sarif": ("error", "warning", "note"),
    "rdjsonl": ("ERROR", "WARNING", "INFO"),
    "codeclimate": ("major", "minor", "info"),
    "junit": ("error", "warning", "suggestion"),
    "checkstyle": ("error", "warning", "info"),
    "github": ("error", "warning", "notice"),
}


@pytest.mark.parametrize(
    ("fmt", "word", "expected"),
    [
        pytest.param(fmt, word, norm, id=f"{fmt}-{word}")
        for fmt, words in SEVERITY_TABLE.items()
        for word, norm in zip(words, ("error", "warning", "suggestion"), strict=True)
    ],
)
def test_each_documented_severity_word_reads_as_its_normalized_severity(
    fmt, word, expected, tmp_path, monkeypatch
):
    out = SEVERITY_EDITS[fmt](valid_output(tmp_path, monkeypatch, fmt), word)
    rows = differential.FORMATS[fmt].read(out, ["a.md"])["a.md"]
    assert [r.severity for r in rows] == [expected]


@pytest.mark.parametrize(
    ("level", "agrees"), [("error", False), ("warning", True), ("note", False)]
)
def test_a_sarif_level_other_than_the_json_severity_is_a_disagreement(
    level, agrees, stub, tmp_path, monkeypatch
):
    # The json finding is a warning, so only `warning` agrees; `note` is a suggestion.
    monkeypatch.setenv("STUB_SARIF_LEVEL", level)
    report = run(stub, tmp_path, [doc("a")])
    assert report["corpus"]["a"]["formats"]["sarif"]["agree"] is agrees


def test_a_notice_row_is_skipped_only_when_it_has_the_documented_shape(
    tmp_path, monkeypatch
):
    row = {
        "code": {"value": "extract-unsupported"},
        "location": {"path": "a.md", "range": {"start": {"line": 1, "column": 1}}},
        "message": "m",
        "severity": "INFO",
        "source": {"name": "slopvac"},
    }
    assert differential.read_rdjsonl(json.dumps(row), ["a.md"]) == {"a.md": []}
    github = "::notice file=a.md,line=1,title=extract-unsupported::m\n"
    assert differential.read_github(github, ["a.md"]) == {"a.md": []}


# --- exit precedence ------------------------------------------------------------------


def batch(*, crashed, attributed, exit: int | None = 101):
    return {"crashed": crashed, "attributed": attributed, "exit": exit}


@pytest.mark.parametrize(
    "case, expected",
    [
        (dict(), 0),
        (dict(failed=1), 1),
        (dict(errors=1), 2),
        (dict(errors=1, failed=3), 2),
        (dict(undocumented_skips=1), 2),
        (dict(inputs=0), 2),
        (dict(engine_error=True), 2),
        (dict(engine_error=True, failed=4), 2),
        (dict(inputs=0, failed=1), 2),
        (dict(undocumented_skips=2, failed=1), 2),
        (dict(errors=2, undocumented_skips=1, inputs=0, engine_error=True), 2),
        # A timed-out batch has no exit status; a rerun crash does not explain it.
        (dict(batches=[batch(crashed=True, attributed=True, exit=None)], failed=1), 2),
        (dict(batches=[batch(crashed=True, attributed=True, exit=None)], failed=0), 2),
        # A batch that exited 1 or 101 and crashed, with a crash finding, is exit 1.
        (dict(batches=[batch(crashed=True, attributed=True, exit=1)], failed=1), 1),
        # An explained batch never lowers an error elsewhere in the run.
        (dict(batches=[batch(crashed=True, attributed=True)], errors=1, failed=1), 2),
        # A batch that exited 2 stays incomplete when a rerun crashes (the review probe).
        (dict(batches=[batch(crashed=False, attributed=True)], failed=1), 2),
        (dict(batches=[batch(crashed=False, attributed=False)], failed=0), 2),
        # A batch crash that a rerun crash explains is a crash finding, so exit 1.
        (dict(batches=[batch(crashed=True, attributed=True)], failed=1), 1),
        # A batch crash that no rerun reproduces is not explained.
        (dict(batches=[batch(crashed=True, attributed=False)], failed=1), 2),
        (dict(batches=[batch(crashed=True, attributed=True, exit=2)], failed=1), 2),
        (
            dict(
                batches=[
                    batch(crashed=True, attributed=True),
                    batch(crashed=False, attributed=True),
                ],
                failed=2,
            ),
            2,
        ),
    ],
)
def test_exit_precedence(case, expected):
    args: dict[str, Any] = dict(failed=0, errors=0, undocumented_skips=0, inputs=3, batches=[])
    args.update(case)
    assert differential.exit_status(**args) == expected


def test_a_batch_exit_two_followed_by_a_rerun_crash_is_exit_two(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_BATCH_FAIL", "1")
    monkeypatch.setenv("STUB_CRASH_SINGLE", "boom")
    report = run(stub, tmp_path, [doc("boom"), doc("fine")])
    assert report["corpus"]["boom"]["crashes"]
    assert report["summary"]["failed_checks"] > 0
    assert report["summary"]["batch_failures_unexplained"] > 0
    assert differential.exit_code(report) == 2


# --- the harness's own files ----------------------------------------------------------


@pytest.mark.parametrize("where", ["batch", "single"])
def test_a_symlink_left_by_the_engine_never_makes_the_harness_touch_its_target(
    stub, tmp_path, monkeypatch, where
):
    outside = tmp_path / "outside.txt"
    outside.write_text("outside\n")
    monkeypatch.setenv("STUB_SYMLINK", where)
    monkeypatch.setenv("STUB_BATCH_FAIL", "1")
    monkeypatch.setenv("STUB_OUTSIDE", str(outside))
    report = run(stub, tmp_path, [doc("a"), doc("b")])
    assert outside.read_text() == "outside\n"
    assert differential.exit_code(report) == 2
    if where == "single":
        assert any(
            "regular file" in e for d in report["corpus"].values() for e in d["errors"]
        )


def test_scratch_files_are_created_exclusively_and_without_following_links(tmp_path):
    scratch = differential.Scratch(tmp_path)
    directory = scratch.fresh()
    outside = tmp_path / "outside.txt"
    outside.write_text("outside")
    (directory / "a.md").symlink_to(outside)
    with pytest.raises(FileExistsError):
        scratch.place(directory, {"a.md": b"x"})
    assert outside.read_text() == "outside"
    assert differential.read_regular(directory / "a.md") is None
    assert scratch.fresh() != directory
    with pytest.raises(differential.runner.EngineError):
        scratch.place(scratch.fresh(), {"../escape": b"x"})


# --- an engine that does not start ----------------------------------------------------


def test_an_engine_that_is_missing_is_an_incomplete_run_with_a_named_error(tmp_path):
    engine = runner.Engine("slopvac", (str(tmp_path / "no-such-engine"),))
    report = run(engine, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    assert report["engine_error"] == {
        "path": str(tmp_path / "no-such-engine"),
        "error": "FileNotFoundError",
    }
    assert report["summary"]["inputs"] == 0


def test_an_engine_that_cannot_be_executed_is_reported_by_its_error_class(tmp_path):
    plain = tmp_path / "engine"
    plain.write_text("not executable\n")
    report = run(runner.Engine("slopvac", (str(plain),)), tmp_path, [doc("a")])
    assert report["engine_error"]["error"] == "PermissionError"
    assert differential.exit_code(report) == 2


def test_the_cli_exits_two_without_a_traceback_for_a_missing_engine(
    tmp_path, monkeypatch, capsys
):
    from evals import __main__ as cli

    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": []})
    monkeypatch.setattr(differential, "load_golden", lambda: [])
    out = tmp_path / "r.json"
    code = cli.main(
        [
            "differential",
            "--engine",
            str(tmp_path / "nope"),
            "--cache",
            str(tmp_path),
            "--out",
            str(out),
        ]
    )
    err = capsys.readouterr().err
    assert code == 2
    assert "FileNotFoundError" in err and "Traceback" not in err
    assert json.loads(out.read_text())["engine_error"]["error"] == "FileNotFoundError"


def test_the_report_states_that_the_engine_is_unconfined(stub, tmp_path):
    report = run(stub, tmp_path, [doc("a")])
    assert "slopvac-8l4.23.32" in report["coverage_gaps"]["engine_unconfined"]


def test_the_documented_github_notice_is_the_only_one_skipped():
    out = "::notice file=a.md,line=1,title=extract-unsupported::m\n"
    assert differential.read_github(out, ["a.md"]) == {"a.md": []}


def test_a_notice_only_checkstyle_file_does_not_cover_a_document():
    out = (
        '<checkstyle><file name="a.md"><error source="extract-unsupported" '
        'severity="info" message="m"/></file></checkstyle>'
    )
    with pytest.raises(differential.ParseError):
        differential.read_checkstyle(out, ["a.md"])
    empty = '<checkstyle><file name="a.md"/></checkstyle>'
    assert differential.read_checkstyle(empty, ["a.md"]) == {"a.md": []}


def test_a_lint_exit_two_with_a_panic_is_exit_two_with_the_crash_listed(
    stub, tmp_path, monkeypatch
):
    monkeypatch.setenv("STUB_PANIC_EXIT2", "boom")
    report = run(stub, tmp_path, [doc("boom")])
    assert report["corpus"]["boom"]["crashes"]
    assert differential.exit_code(report) == 2


def test_an_attributed_batch_that_exited_two_stays_exit_two(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_BATCH_FAIL", "1")
    monkeypatch.setenv("STUB_CRASH_SINGLE", "boom")
    report = run(stub, tmp_path, [doc("boom"), doc("fine")])
    assert differential.exit_code(report) == 2


@pytest.mark.parametrize(
    "mode, error", [("crash", "ProbeCrashed"), ("exit", "ProbeExit3")]
)
def test_a_probe_that_crashes_or_fails_is_a_listed_harness_failure(
    stub, tmp_path, monkeypatch, mode, error
):
    monkeypatch.setenv("STUB_PROBE", mode)
    report = run(stub, tmp_path, [doc("a")])
    assert report["engine_error"]["error"] == error
    assert differential.exit_code(report) == 2


def test_a_fifo_left_by_the_engine_is_rejected_without_blocking(
    stub, tmp_path, monkeypatch
):
    import signal

    monkeypatch.setenv("STUB_FIFO", "1")
    signal.alarm(60)  # a hang fails the test instead of the session
    try:
        report = run(stub, tmp_path, [doc("a")])
    finally:
        signal.alarm(0)
    assert any("regular file" in e for e in report["corpus"]["a"]["errors"])
    assert differential.exit_code(report) == 2


def _schema_formats(node) -> set[str]:
    found: set[str] = set()
    if isinstance(node, dict):
        if isinstance(node.get("format"), str):
            found.add(node["format"])
        for value in node.values():
            found |= _schema_formats(value)
    elif isinstance(node, list):
        for value in node:
            found |= _schema_formats(value)
    return found


def test_every_format_in_the_pinned_sarif_schema_has_a_checker():
    schema = json.loads(differential.SARIF_SCHEMA.read_text(encoding="utf-8"))
    used = _schema_formats(schema)
    assert used, "the pinned schema declares no format"
    missing = used - set(differential.sarif_format_checker().checkers)
    assert not missing, f"unregistered formats would be skipped silently: {sorted(missing)}"


@pytest.mark.parametrize(
    ("fmt", "good", "bad"),
    [
        ("date-time", ["2024-02-29T10:00:00Z", "2024-01-01T00:00:00.5+02:00",
                       "2016-12-31T23:59:60Z", "2024-01-01T00:00:00+23:59"],
         ["not-a-timestamp", "2024-01-01T00:00:00", "2024-02-30T00:00:00Z", "2024-01-01",
          "2024-05-01T12:00:00+00:60", "2024-05-01T12:00:00+24:00", "2024-05-01T12:00:61Z"]),
        ("uri", ["https://example.com/x", "file:///a/b", "https://example.com/%2Fx"],
         ["a/b", "https://exa mple.com", "http://[::1", "https://a\nb",
          "https://example.com/%zz", "https://example.com/%2"]),
        ("uri-reference", ["a/b", "#frag", "https://example.com", "docs/a%20b.md"],
         ["a b", "http://[::1", "a\tb", "docs/bad%zz.md"]),
    ],
)
def test_the_sarif_format_checker_accepts_and_rejects(fmt, good, bad):
    checker = differential.sarif_format_checker()
    assert all(checker.conforms(v, fmt) for v in good)
    assert not any(checker.conforms(v, fmt) for v in bad)


def test_a_sarif_timestamp_that_is_not_a_timestamp_is_rejected(stub, tmp_path, monkeypatch):
    seeded = {"artifacts": [{"location": {"uri": "a"}, "lastModifiedTimeUtc": "not-a-timestamp"}]}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any("SARIF 2.1.0 schema at $.runs[0].artifacts[0].lastModifiedTimeUtc" in e for e in errors)
    assert "not-a-timestamp" not in json.dumps(report)


def test_a_sarif_timestamp_with_a_zone_passes(stub, tmp_path, monkeypatch):
    seeded = {"artifacts": [{"location": {"uri": "a"}, "lastModifiedTimeUtc": "2024-05-01T12:00:00Z"}]}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    assert differential.exit_code(run(stub, tmp_path, [doc("a")])) == 0


def test_a_sarif_uri_without_a_scheme_is_rejected(stub, tmp_path, monkeypatch):
    seeded = {"tool": {"driver": {"name": "slopvac", "informationUri": "no scheme here"}}}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any("SARIF 2.1.0 schema at $.runs[0].tool.driver.informationUri" in e for e in errors)
    assert "no scheme here" not in json.dumps(report)


def test_a_sarif_uri_with_a_scheme_passes(stub, tmp_path, monkeypatch):
    seeded = {"tool": {"driver": {"name": "slopvac", "informationUri": "https://example.com/x"}}}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    assert differential.exit_code(run(stub, tmp_path, [doc("a")])) == 0


@pytest.mark.parametrize(
    ("seeded", "where"),
    [
        pytest.param(
            {"tool": {"driver": {"name": "slopvac", "informationUri": "https://example.com/%zz"}}},
            "$.runs[0].tool.driver.informationUri",
            id="information-uri-bad-escape",
        ),
        pytest.param(
            {"artifacts": [{"location": {"uri": "docs/bad%zz.md"}}]},
            "$.runs[0].artifacts[0].location.uri",
            id="artifact-uri-bad-escape",
        ),
        pytest.param(
            {"artifacts": [{"location": {"uri": "a"}, "lastModifiedTimeUtc": "2024-05-01T12:00:00+00:60"}]},
            "$.runs[0].artifacts[0].lastModifiedTimeUtc",
            id="offset-minutes-out-of-range",
        ),
    ],
)
def test_a_sarif_value_outside_its_format_is_rejected_by_the_reader(
    stub, tmp_path, monkeypatch, seeded, where
):
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    report = run(stub, tmp_path, [doc("a")])
    assert differential.exit_code(report) == 2
    errors = report["corpus"]["a"]["errors"]
    assert any(f"SARIF 2.1.0 schema at {where}" in e for e in errors), errors


def test_a_sarif_leap_second_passes_the_reader(stub, tmp_path, monkeypatch):
    seeded = {"artifacts": [{"location": {"uri": "a"}, "lastModifiedTimeUtc": "2016-12-31T23:59:60Z"}]}
    monkeypatch.setenv("STUB_SARIF_RUN", json.dumps(seeded))
    assert differential.exit_code(run(stub, tmp_path, [doc("a")])) == 0
