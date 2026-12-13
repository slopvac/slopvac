"""Differential check tests: a stub engine stands in for the binary.

The stub reports one finding for each `slop` in a document, in the position unit of each
format. Environment variables make it misbehave in one place at a time.
"""

from __future__ import annotations

import hashlib
import json
import sys
from pathlib import Path

import pytest

from evals import differential, runner

STUB = r"""
import json, os, sys
from urllib.parse import quote
from xml.sax.saxutils import quoteattr

argv = sys.argv[1:]
assert argv[0] == "lint"
names, i, fmt, mode, fix = [], 1, "text", None, False
while i < len(argv):
    a = argv[i]
    if a == "--format":
        fmt = argv[i + 1]; i += 2
    elif a in ("--mode", "--config"):
        if a == "--mode":
            mode = argv[i + 1]
        i += 2
    elif a == "--fix":
        fix = True; i += 1
    else:
        names.append(a); i += 1

env = os.environ.get
if env("STUB_CRASH") and any(env("STUB_CRASH") in n for n in names):
    print("thread 'main' panicked at src/lib.rs:1", file=sys.stderr)
    sys.exit(101)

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
    found[n] = rows
severity = {"json": "warning", "text": env("STUB_TEXT_SEV", "warning")}

def keep(n, rows):
    if fmt == "sarif" and env("STUB_SARIF") == "drop":
        return rows[:-1]
    return rows

if fmt == "json":
    docs = [{"path": n, "findings": [
        {"rule_id": "core:t.slop", "line": ln, "column": len(p) + 1,
         "severity": "warning", "span": {"start": 0, "end": 1}}
        for ln, p in found[n]]} for n in names]
    print(json.dumps({"documents": docs}))
elif fmt == "text":
    for n in names:
        for ln, p in found[n]:
            print(f"{n}:{ln}:{len(p) + 1} {severity['text']} core:t.slop message")
        print(f"{n}: PASS score 90.0")
elif fmt == "sarif":
    results = []
    for n in names:
        for ln, p in keep(n, found[n]):
            results.append({"ruleId": "core:t.slop", "level": env("STUB_SARIF_LEVEL", "warning"),
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": quote(n)},
                "region": {"startLine": ln, "startColumn": units(p, "utf-16") + 1}}}]})
        if env("STUB_SARIF") == "extra":
            results.append({"ruleId": "core:t.extra", "level": "note",
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": n},
                "region": {"startLine": 1, "startColumn": 1}}}]})
    print(json.dumps({"runs": [{"results": results}]}))
elif fmt == "rdjsonl":
    for n in names:
        for ln, p in found[n]:
            col = units(p, "utf-8") + 1
            print(json.dumps({"code": {"value": "core:t.slop"}, "severity": "WARNING",
                "location": {"path": n, "range": {"start": {"line": ln, "column": col}}}}))
elif fmt == "codeclimate":
    print(json.dumps([{"check_name": "core:t.slop", "severity": "minor",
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
            print(f'<error line="{ln}" column="{len(p) + 1}" severity="warning" source="core:t.slop"/>')
        print("</file>")
    print("</checkstyle>")
elif fmt == "github":
    for n in names:
        for ln, p in found[n]:
            print(f"::warning file={n},line={ln},col={len(p) + 1},title=core%3At.slop::m")
sys.exit(1 if any(found.values()) else 0)
"""

TEXT = "plain slop here\n"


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
        "STUB_TEXT_SEV",
    ):
        monkeypatch.delenv(name, raising=False)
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


def test_severity_is_compared_for_text_and_not_for_sarif(stub, tmp_path, monkeypatch):
    monkeypatch.setenv("STUB_TEXT_SEV", "error")
    monkeypatch.setenv("STUB_SARIF_LEVEL", "note")
    report = run(stub, tmp_path, [doc("a")])
    formats = report["corpus"]["a"]["formats"]
    assert not formats["text"]["agree"]
    assert formats["sarif"]["agree"]
    assert report["formats"]["sarif"]["severity_compared"] is False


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


def test_a_ui_strings_document_that_does_not_parse_is_a_documented_skip(stub, tmp_path):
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
