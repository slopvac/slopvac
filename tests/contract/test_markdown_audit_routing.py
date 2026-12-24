"""The Markdown audit accepts the repository's own config, resolved by the real binary.

The audit checks `--explain-config` output for every authored document
(`scripts/ci/markdown_audit_reports.py`). These tests feed it the real output for the head
config: `README.md`, an agent-instructions file and a reference page, and then run the whole
audit step against the real binary in an empty state directory. They need the built binary,
so they belong to the contracts lane.
"""

from __future__ import annotations

import copy
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests"))
import markdown_audit_harness as harness  # noqa: E402

_spec = importlib.util.spec_from_file_location(
    "markdown_audit_reports", ROOT / "scripts" / "ci" / "markdown_audit_reports.py"
)
assert _spec and _spec.loader
audit = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(audit)

PIN = (ROOT / ".slopvac" / "ci-trust.txt").read_text(encoding="utf-8").strip()
DOCUMENTS = ["README.md", "AGENTS.md", "docs/reference/cli.md"]


def _env(state: Path, trust: str | None) -> dict[str, str]:
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(state),
        "XDG_DATA_HOME": str(state / "data"),
        "XDG_STATE_HOME": str(state / "state"),
        "XDG_CONFIG_HOME": str(state / "config"),
        "XDG_CACHE_HOME": str(state / "cache"),
        "SLOPVAC_NO_UPDATE_CHECK": "1",
        "SLOPVAC_OFFLINE": "1",
    }
    if trust is not None:
        env["SLOPVAC_TRUST"] = trust
    return env


@pytest.fixture(scope="module")
def explained(slopvac_binary, tmp_path_factory):  # noqa: F811
    done = subprocess.run(
        [str(slopvac_binary), "lint", "--explain-config", "--format", "json", *DOCUMENTS],
        cwd=ROOT, env=_env(tmp_path_factory.mktemp("state"), PIN),
        capture_output=True, text=True, timeout=120, check=False,
    )
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def _problems(document: dict) -> list[str]:
    paths = [r["path"] for r in document["inputs"]]
    import tomllib

    styles = tomllib.loads((ROOT / "slopvac.toml").read_text(encoding="utf-8")).get("styles")
    return audit.routing_problems(document["inputs"], paths, styles)


def test_the_audit_accepts_the_real_routing_of_the_repository_config(explained):
    assert [r["path"] for r in explained["inputs"]] == DOCUMENTS
    assert audit.routing_shape_problems(explained) == []
    assert _problems(explained) == []


@pytest.mark.parametrize(("path", "wrong"), [("README.md", "strict"), ("AGENTS.md", "normal"),
                                              ("docs/reference/cli.md", "normal")])
def test_the_audit_still_rejects_a_wrong_profile_in_the_real_output(explained, path, wrong):
    document = copy.deepcopy(explained)
    next(r for r in document["inputs"] if r["path"] == path)["profile"] = wrong
    assert _problems(document) == [
        "routing: 1 document(s) do not resolve to the profile of their genre"
    ]


def _real_audit(root: Path, binary: Path, trust_file: bool) -> subprocess.CompletedProcess:
    """The audit step of the composite action, with the real binary and the head config."""
    extra = {
        "slopvac.toml": (ROOT / "slopvac.toml").read_text(encoding="utf-8"),
        ".slopvac/plugins.lock": (ROOT / ".slopvac" / "plugins.lock").read_text(encoding="utf-8"),
        ".slopvac/terms.toml": (ROOT / ".slopvac" / "terms.toml").read_text(encoding="utf-8"),
        "AGENTS.md": "# Agents\n\nRun the tests before you commit.\n",
        "docs/reference/cli.md": "# CLI\n\nThe command lints files.\n",
    }
    if trust_file:
        extra[".slopvac/ci-trust.txt"] = PIN + "\n"
    repo = harness.make_repo(root, extra, drop=() if trust_file else (".slopvac/ci-trust.txt",))
    shutil.copytree(ROOT / "plugins" / "terms", repo / "plugins" / "terms", symlinks=True)
    subprocess.run(["git", "add", "-A"], cwd=repo, check=True)
    subprocess.run(
        ["git", "-c", "user.email=a@b.c", "-c", "user.name=t", "commit", "-q", "-m", "y"],
        cwd=repo, check=True,
    )
    (root / "tmp").mkdir()
    (root / "runner-temp").mkdir()
    (root / "bin" / "slopvac").unlink()
    (root / "bin" / "slopvac").symlink_to(binary.resolve())
    env = {
        **_env(root / "state", None),
        "PATH": f"{root / 'bin'}{os.pathsep}{os.environ.get('PATH', '')}",
        "TMPDIR": str(root / "tmp"),
        "RUNNER_TEMP": str(root / "runner-temp"),
        "SLOPVAC_BIN": str(root / "bin" / "slopvac"),
        "GITHUB_STEP_SUMMARY": str(root / "summary.md"),
        "HOME": str(root / "state"),
    }
    import textwrap

    return subprocess.run(
        ["bash", "-c", textwrap.dedent(harness.audit_script())],
        cwd=repo, env=env, capture_output=True, text=True, timeout=600, check=False,
    )


def test_the_audit_completes_every_scan_with_the_pin_in_an_empty_state_directory(
    slopvac_binary, tmp_path  # noqa: F811
):
    done = _real_audit(tmp_path, slopvac_binary, trust_file=True)
    assert done.returncode == 0, done.stdout
    for scan in ("configured", "all-files", "authored", "routing"):
        assert f"COMMAND {scan} EXIT 0" in done.stdout, done.stdout
    assert "plugin-untrusted" not in done.stdout


def test_the_audit_fails_explicitly_without_the_pin(slopvac_binary, tmp_path):  # noqa: F811
    done = _real_audit(tmp_path, slopvac_binary, trust_file=False)
    assert done.returncode == 2
    assert "COMMAND" not in done.stdout
    assert "the terms trust pin is missing or malformed" in done.stdout
