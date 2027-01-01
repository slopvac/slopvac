"""The release-tag gate of the docs deploy (``scripts/docs/release_tag.py``)."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import release_tag

# A candidate version: the site links the tag of the release it leads to.
VERSION = "3.1.0-rc.2"


@pytest.fixture
def checkout(tmp_path: Path) -> Path:
    root = tmp_path / "checkout"
    root.mkdir()
    (root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{VERSION}"\n')
    return root


@pytest.fixture
def output(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    path = tmp_path / "github-output"
    path.write_text("")
    monkeypatch.setenv("GITHUB_OUTPUT", str(path))
    # The user's git config (hooks, signing) must not reach the fixture repository.
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "/dev/null")
    monkeypatch.setenv("GIT_CONFIG_NOSYSTEM", "1")
    return path


def remote_with_tags(tmp_path: Path, *tags: str) -> Path:
    remote = tmp_path / "remote"
    git = ["git", "-C", str(remote), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    subprocess.run(["git", "init", "-q", str(remote)], check=True)
    subprocess.run([*git, "commit", "-q", "--allow-empty", "-m", "release"], check=True)
    for tag in tags:
        subprocess.run([*git, "tag", tag], check=True)
    return remote


def run(checkout: Path, remote: Path) -> int:
    return release_tag.main(["--remote", str(remote), "--root", str(checkout)])


def test_the_site_links_the_tag_of_the_release_a_candidate_leads_to(checkout: Path) -> None:
    assert release_tag.release_tag(checkout) == "v3.1.0"


def test_the_deploy_runs_when_the_release_tag_is_on_the_remote(
    tmp_path: Path, checkout: Path, output: Path
) -> None:
    remote = remote_with_tags(tmp_path, "v3.1.0")
    assert run(checkout, remote) == 0
    assert output.read_text() == "deploy=true\n"


def test_the_deploy_is_skipped_with_a_notice_until_the_release_tag_exists(
    tmp_path: Path, checkout: Path, output: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    # The candidate's own tag does not count: the site links the release tag.
    remote = remote_with_tags(tmp_path, "v3.1.0-rc.2", "v3.0.0")
    assert run(checkout, remote) == 0
    assert output.read_text() == "deploy=false\n"
    assert capsys.readouterr().out.startswith("::notice::")


def test_an_unreadable_remote_fails_instead_of_skipping(
    tmp_path: Path, checkout: Path, output: Path
) -> None:
    assert run(checkout, tmp_path / "missing") == 1
    assert output.read_text() == ""
