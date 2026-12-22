"""jreport.py must fail closed: a missing or malformed report is an error, never a zero count."""

import json
import subprocess
import sys
from pathlib import Path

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
