"""`task release` sends each version to the workflow that can publish it."""

from __future__ import annotations

import os
import stat
import subprocess
from pathlib import Path

import pytest

pytest_plugins = ["task_bin"]

ROOT = Path(__file__).resolve().parents[1]

FAKE = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$FAKE_LOG"
if [[ "$(basename "$0")" == gh ]]; then echo "https://example.test/run/1"; fi
exit "${FAKE_EXIT:-0}"
"""


def release(
    task: str,
    tmp_path: Path,
    version: str | None,
    tag_exists: bool = True,
    form: str = "positional",
    inherited: str | None = None,
):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name in ("git", "gh"):
        tool = bin_dir / name
        tool.write_text(FAKE)
        tool.chmod(tool.stat().st_mode | stat.S_IEXEC)
    log = tmp_path / "calls.log"
    env = {
        **{k: v for k, v in os.environ.items() if k != "VERSION"},
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "FAKE_LOG": str(log),
        "FAKE_EXIT": "0" if tag_exists else "2",
    }
    if inherited is not None:
        env["VERSION"] = inherited
    args = {
        "positional": ["--", version] if version is not None else [],
        "named": [f"VERSION={version}"],
    }[form]
    done = subprocess.run(
        [task, "-x", "release", *args],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    calls = log.read_text().splitlines() if log.exists() else []
    return done, [c for c in calls if not c.startswith("ls-remote")]


@pytest.mark.parametrize("version", ["3.0.0", "3.4.12", "10.0.1"])
def test_version_three_and_later_dispatch_the_wheel_publisher_with_its_tag(
    task_bin, tmp_path, version
):
    done, calls = release(task_bin, tmp_path, version)
    assert done.returncode == 0, done.stderr
    assert calls == [
        f"workflow run publish-pypi.yml --ref v{version} -f tag=v{version} -f dry-run=false"
    ]
    assert done.stdout.splitlines() == [
        "https://example.test/run/1",
        "Run checks for a passed candidate, then waits for the pypi environment approval.",
    ]


@pytest.mark.parametrize("version", ["2.19.3", "2.0.0", "0.9.1"])
def test_earlier_versions_dispatch_the_python_publisher(task_bin, tmp_path, version):
    done, calls = release(task_bin, tmp_path, version)
    assert done.returncode == 0, done.stderr
    assert calls == [
        f"workflow run publish-lint.yml --ref v{version} -f dry-run=false -f target=pypi"
    ]
    assert done.stdout.splitlines()[1] == "Run waits for the pypi environment approval."


@pytest.mark.parametrize("version", ["3.0", "v3.0.0", "03.0.0", "3.0.0-rc.1", "x"])
def test_a_version_that_is_not_plain_xyz_dispatches_nothing(task_bin, tmp_path, version):
    done, calls = release(task_bin, tmp_path, version)
    assert done.returncode == 2
    assert calls == []


def test_a_missing_tag_dispatches_nothing(task_bin, tmp_path):
    done, calls = release(task_bin, tmp_path, "3.0.0", tag_exists=False)
    assert done.returncode == 1
    assert "does not exist on origin" in done.stderr
    assert calls == []


def test_an_inherited_version_alone_dispatches_nothing(task_bin, tmp_path):
    done, calls = release(task_bin, tmp_path, None, inherited="3.0.0")
    assert done.returncode == 2
    assert "expected one version" in done.stderr
    assert calls == []


def test_the_named_form_does_not_carry_a_version_either(task_bin, tmp_path):
    done, calls = release(task_bin, tmp_path, "3.0.0", form="named")
    assert done.returncode == 2
    assert calls == []


def test_an_inherited_version_does_not_replace_the_one_on_the_command_line(task_bin, tmp_path):
    done, calls = release(task_bin, tmp_path, "2.19.3", inherited="3.0.0")
    assert done.returncode == 0, done.stderr
    assert calls == [
        "workflow run publish-lint.yml --ref v2.19.3 -f dry-run=false -f target=pypi"
    ]


def test_a_version_with_an_apostrophe_is_refused_and_shown_whole(task_bin, tmp_path):
    done, calls = release(task_bin, tmp_path, "3.0.0'; echo x")
    assert done.returncode == 2
    assert "got 3.0.0'; echo x" in done.stderr
    assert calls == []
