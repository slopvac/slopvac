"""scripts/ci/check_release_docs_base.py passes only a binary that links the published docs."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_release_docs_base.py"
GOOD = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"


def _fake_binary(tmp_path: Path, stdout: str, exit_code: int = 0) -> Path:
    binary = tmp_path / "slopvac"
    binary.write_text(
        "#!/usr/bin/env python3\n"
        "import sys\n"
        "assert sys.argv[1:] == ['explain', 'core:ai-residue.chat-leakage', '--format', 'json']\n"
        f"sys.stdout.write({stdout!r})\n"
        f"sys.exit({exit_code})\n"
    )
    binary.chmod(0o755)
    return binary


def _check(binary: Path) -> int:
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(binary)],
        capture_output=True,
        text=True,
        check=False,
    ).returncode


@pytest.mark.parametrize(
    ("stdout", "exit_code", "expected"),
    [
        (f'{{"url": "{GOOD}"}}', 0, 0),
        ('{"url": "https://example.com/v3/rules/ai-residue/chat-leakage/"}', 0, 1),
        (f'{{"url": "{GOOD}x"}}', 0, 1),
        ("{}", 0, 1),
        ('{"url": null}', 0, 1),
        ("[]", 0, 2),
        ("not json", 0, 2),
        (f'{{"url": "{GOOD}"}}', 3, 2),
    ],
)
def test_only_the_exact_published_address_passes(tmp_path, stdout, exit_code, expected):
    assert _check(_fake_binary(tmp_path, stdout, exit_code)) == expected


def test_a_missing_binary_is_incomplete(tmp_path):
    assert _check(tmp_path / "absent") == 2


def test_the_binary_runs_outside_the_caller_s_project(tmp_path):
    """The release build calls the check from the checkout root, whose slopvac.toml names a plugin
    that a clean runner does not trust; read there, `explain` fails before it reports the link."""
    project = tmp_path / "checkout"
    project.mkdir()
    (project / "slopvac.toml").write_text("")
    binary = tmp_path / "slopvac"
    binary.write_text(
        "#!/usr/bin/env python3\n"
        "import json, pathlib, sys\n"
        "cwd = pathlib.Path.cwd()\n"
        "if any((d / 'slopvac.toml').exists() for d in (cwd, *cwd.parents)):\n"
        "    sys.exit(2)\n"
        f"print(json.dumps({{'url': {GOOD!r}}}))\n"
    )
    binary.chmod(0o755)
    done = subprocess.run(
        [sys.executable, str(SCRIPT), str(binary)],
        cwd=project,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stdout + done.stderr
