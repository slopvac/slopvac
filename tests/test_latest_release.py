from __future__ import annotations

import importlib.util
import json
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release" / "latest_release.py"
SPEC = importlib.util.spec_from_file_location("latest_release", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
latest = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(latest)

RECORDED = ROOT / "crates" / "slopvac-update" / "tests" / "fixtures" / "recorded"


def answer(body: str, code: int = 0):
    def runner(argv):
        assert argv == ["gh", "api", "repos/o/r/releases/latest"], argv
        return subprocess.CompletedProcess(argv, code, body, "rate limited")

    return runner


@pytest.mark.parametrize(
    ("fixture", "code"),
    [("github-release-latest.json", 0), ("github-release-latest-sdk.json", 1)],
    ids=["recorded-app-release", "recorded-sdk-release"],
)
def test_a_recorded_latest_release_passes_only_when_it_is_an_app_release(fixture, code):
    body = (RECORDED / fixture).read_text(encoding="utf-8")
    assert latest.main(["o/r"], answer(body)) == code


@pytest.mark.parametrize(
    ("body", "code"),
    [("not json", 0), (json.dumps([]), 0), (json.dumps({"tag_name": 1}), 0), ("{}", 1)],
    ids=["not-json", "not-an-object", "tag-not-a-string", "gh-failed"],
)
def test_an_unreadable_reply_exits_2(body, code):
    assert latest.main(["o/r"], answer(body, code)) == 2


@pytest.mark.parametrize(
    "flags",
    [
        {"prerelease": False},
        {"draft": False},
        {"draft": None, "prerelease": False},
        {"draft": False, "prerelease": None},
        {"draft": "false", "prerelease": False},
        {"draft": False, "prerelease": "false"},
        {"draft": 0, "prerelease": False},
    ],
    ids=[
        "missing-draft",
        "missing-prerelease",
        "null-draft",
        "null-prerelease",
        "string-draft",
        "string-prerelease",
        "integer-draft",
    ],
)
def test_a_release_without_boolean_false_flags_is_an_incomplete_reply(flags):
    body = json.dumps({"tag_name": "v9.0.0", **flags})
    assert latest.main(["o/r"], answer(body)) == 2


def test_a_missing_argument_exits_2():
    assert latest.main([], answer("{}")) == 2
