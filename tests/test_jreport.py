"""jreport.py must fail closed: a missing or malformed report is an error, never a zero count."""

import json
import runpy
import subprocess
import sys
from pathlib import Path

import pytest

JREPORT = Path(__file__).resolve().parents[1] / "docs" / "journeys" / "lib" / "jreport.py"

CLEAN_REPORT = {
    "summary": {
        "passed": True,
        "documents": 1,
        "findings": 0,
        "errors": 0,
        "warnings": 0,
        "score": 100,
    },
    "documents": [
        {"path": "a.md", "gate": {"passed": True}, "score": 100, "findings": []}
    ],
}


def run(*args, stdin=None):
    return subprocess.run(
        [sys.executable, str(JREPORT), *args],
        input=stdin,
        capture_output=True,
        text=True,
        check=False,
    )


def test_zero_finding_control_passes(tmp_path):
    report = tmp_path / "r.json"
    report.write_text(json.dumps(CLEAN_REPORT))
    result = run("lint", str(report))
    assert result.returncode == 0
    lines = result.stdout.splitlines()
    assert lines[0].startswith("S passed=true documents=1 findings=0")
    assert not any(line.startswith("F ") for line in lines)


def test_malformed_json_fails_closed(tmp_path):
    report = tmp_path / "r.json"
    report.write_text('{"summary": ')
    result = run("lint", str(report))
    assert result.returncode != 0
    assert "invalid-json" in result.stdout + result.stderr


def test_empty_file_fails_closed(tmp_path):
    report = tmp_path / "r.json"
    report.write_text("")
    for command in ("lint", "explain"):
        assert run(command, str(report)).returncode != 0
    assert run("get", str(report), "summary").returncode != 0


def test_missing_file_fails_closed(tmp_path):
    for command in ("lint", "explain", "get", "codes"):
        result = run(command, str(tmp_path / "absent.json"))
        assert result.returncode != 0, command
        assert "Traceback" not in result.stderr, command


def test_wrong_shape_fails_closed(tmp_path):
    report = tmp_path / "r.json"
    report.write_text(json.dumps({"unrelated": 1}))
    assert run("lint", str(report)).returncode != 0
    assert run("explain", str(report)).returncode != 0


def test_stdin_malformed_fails_closed():
    assert run("lint", "-", stdin="not json").returncode != 0


def test_usage_error_exits_two():
    assert run().returncode == 2


JOURNEY = """---
id: J99
title: A journey
version: 2
---

### S1 -- First {#S1}
### S2 -- Second {#S2}
"""


BLOCKED_BODY = "## S2 -- BLOCKED\n\nReason: candidate: no such command yet, #1646\n"


def record(
    result="blocked", steps="{S1: pass, S2: blocked}", candidate="3.0.0rc11", body=None
):
    if body is None:
        body = BLOCKED_BODY
    return (
        f"---\njourney: J99\njourney_version: 2\ncandidate: {candidate}\ncommit: abc\n"
        f"date: 2026-12-23T00:00Z\nmode: full\ninterface: cli-rc-wheel\nresult: {result}\n"
        f"steps: {steps}\nfindings: []\n---\n\n## S1 -- PASS\n\n{body}"
    )


JREPORT_MAIN = runpy.run_path(str(JREPORT))["main"]


def run_record(tmp_path, capsys, text, with_journey=True):
    """Run `jreport.py run` in process: a subprocess per case costs more than the check."""
    (tmp_path / "run.md").write_text(text)
    (tmp_path / "journey.md").write_text(JOURNEY)
    args = ["run", str(tmp_path / "run.md")]
    code = JREPORT_MAIN([*args, str(tmp_path / "journey.md")] if with_journey else args)
    out = capsys.readouterr()
    return subprocess.CompletedProcess(args, code, out.out, out.err)


def test_run_record_with_a_candidate_reason_passes(tmp_path, capsys):
    result = run_record(tmp_path, capsys, record())
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == [
        "R blocked candidate=3.0.0rc11 steps=2 pass=1 fail=0 blocked=1 skipped=0",
        "B S2 candidate no such command yet, #1646",
    ]


@pytest.mark.parametrize(
    "text",
    [
        record(body=""),
        record(body="## S2 -- BLOCKED\n\nIt did not run.\n"),
        record(body="## S2 -- BLOCKED\n\nReason: candidate: not there yet\n"),
        record(
            body="## S2 -- BLOCKED\n\n## S3 -- PASS\n\nReason: environment: no host\n"
        ),
        record(result="pass"),
        record(result="pass", steps="{S1: skipped, S2: skipped}"),
        record(steps="{S1: pass, S2: maybe}"),
        record(steps="{S1: pass}"),
        record(steps="{S1: pass, S2: blocked, S3: pass}"),
        record(candidate="3.0.0rcN"),
        record().replace("candidate: 3.0.0rc11\n", ""),
        record().replace("journey_version: 2", "journey_version: 1"),
        "",
        # Contradictory records: the map and the sections must agree both ways.
        record(result="pass", steps="{S1: pass, S2: pass}", body=BLOCKED_BODY),
        record(body="## S2 -- PASS\n\nReason: environment: no host\n"),
        record(result="fail", steps="{S1: pass, S2: fail}", body=""),
        record(result="fail", steps="{S1: pass, S2: fail}", body="## S2 -- PASS\n"),
        record(result="pass", steps="{S1: pass, S2: pass}", body="## S2 - PASS\n"),
        record(result="pass", steps="{S1: pass, S2: pass}", body="## S3 -- PASS\n"),
        record(body=BLOCKED_BODY + "\n## S2 -- BLOCKED\n\nReason: environment: x\n"),
        record().replace("result: blocked\n", "result: blocked\nresult: pass\n"),
        record().replace("mode: full\n", "mode: full\nmode: smoke\n"),
        record(steps="{S1: pass, S1: fail, S2: blocked}"),
    ],
    ids=[
        "no-section",
        "no-reason",
        "candidate-cites-nothing",
        "reason-in-another-section",
        "result-disagrees",
        "nothing-passed",
        "unknown-result",
        "step-absent",
        "step-extra",
        "placeholder-candidate",
        "no-candidate",
        "other-version",
        "empty",
        "pass-step-with-blocked-section",
        "blocked-step-with-pass-section",
        "fail-step-without-section",
        "fail-step-with-pass-section",
        "malformed-heading",
        "section-for-unnamed-step",
        "two-sections-for-one-step",
        "duplicate-result-key",
        "duplicate-mode-key",
        "duplicate-step-entry",
    ],
)
def test_incomplete_run_record_fails_closed(tmp_path, capsys, text):
    result = run_record(tmp_path, capsys, text)
    assert result.returncode == 1
    assert result.stdout == "invalid-run\n"
    assert "Traceback" not in result.stderr


@pytest.mark.parametrize(
    "text",
    [
        record(result="pass", steps="{S1: pass, S2: skipped}", body="## S2 -- SKIPPED\n"),
        record(result="pass", steps="{S1: pass, S2: pass}", body="## S2 \u2014 PASS\n"),
        record(
            result="fail",
            steps="{S1: pass, S2: fail}",
            body="## S2 -- FAIL\n\nExpected 0, saw 1.\n",
        ),
    ],
    ids=["skipped-section", "em-dash-heading-of-older-records", "fail-section"],
)
def test_matching_sections_pass(tmp_path, capsys, text):
    result = run_record(tmp_path, capsys, text)
    assert result.returncode == 0, result.stderr


def test_filled_run_template_passes(tmp_path, capsys):
    template = (JREPORT.parents[1] / "RUN-TEMPLATE.md").read_text()
    assert run_record(tmp_path, capsys, template, with_journey=False).returncode == 1
    filled = (
        template.replace("journey: J00", "journey: J99")
        .replace("3.0.0rcN\n", "3.0.0rc11\n", 1)
        .replace('<git rev-parse "rc/v3.0.0-rc.N^{commit}">', "abc123")
        .replace("YYYY-MM-DDTHH:MMZ", "2026-12-23T00:00Z")
        .replace("(<shell>, <OS> <architecture>)", "(fish, linux x86_64)")
        .replace("#0000", "#1646")
    )
    result = run_record(tmp_path, capsys, filled)
    assert result.returncode == 1  # the template names journey_version 1, JOURNEY is 2
    result = run_record(
        tmp_path, capsys, filled.replace("journey_version: 1", "journey_version: 2")
    )
    assert result.returncode == 0, result.stderr
