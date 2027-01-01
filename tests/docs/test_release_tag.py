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
# The file a merge after the release adds, which the release tag does not have.
LATER_EXAMPLE = "examples/later.md"


@pytest.fixture(autouse=True)
def isolated_git(monkeypatch: pytest.MonkeyPatch) -> None:
    # The user's git config (hooks, signing) must not reach the fixture repositories.
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "/dev/null")
    monkeypatch.setenv("GIT_CONFIG_NOSYSTEM", "1")


@pytest.fixture
def output(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    path = tmp_path / "github-output"
    path.write_text("")
    monkeypatch.setenv("GITHUB_OUTPUT", str(path))
    return path


def git(repo: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return done.stdout.strip()


def commit(repo: Path, version: str, *files: str) -> str:
    """Commit a workspace at ``version`` with ``files`` added; return the commit."""
    (repo / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
    for name in files:
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        (repo / name).write_text(name)
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", version)
    return git(repo, "rev-parse", "HEAD")


def new_remote(tmp_path: Path) -> Path:
    remote = tmp_path / "remote"
    subprocess.run(["git", "init", "-q", "-b", "main", str(remote)], check=True)
    return remote


def check_out(tmp_path: Path, remote: Path, ref: str) -> Path:
    """Clone ``remote`` and check out ``ref``, as actions/checkout does for the build."""
    root = tmp_path / "checkout"
    subprocess.run(["git", "clone", "-q", str(remote), str(root)], check=True)
    git(root, "checkout", "-q", "--detach", ref)
    return root


def head(root: Path) -> str:
    return git(root, "rev-parse", "HEAD")


def run(root: Path, remote: Path, *, built: str | None = None, tag: str | None = None) -> int:
    args = ["--remote", str(remote), "--root", str(root), "--built", built or head(root)]
    return release_tag.main([*args, *(["--tag", tag] if tag else [])])


@pytest.fixture
def candidate(tmp_path: Path) -> Path:
    """The remote with main at a commit of the candidate version."""
    remote = new_remote(tmp_path)
    commit(remote, VERSION)
    return remote


def test_the_site_links_the_tag_of_the_release_a_candidate_leads_to(
    tmp_path: Path, candidate: Path
) -> None:
    assert release_tag.release_tag(check_out(tmp_path, candidate, "main")) == "v3.1.0"


def test_the_deploy_of_main_runs_at_the_stable_version_when_its_tag_is_on_the_remote(
    tmp_path: Path, output: Path
) -> None:
    remote = new_remote(tmp_path)
    commit(remote, "3.1.0")
    git(remote, "tag", "v3.1.0")
    commit(remote, "3.1.0", LATER_EXAMPLE)
    assert run(check_out(tmp_path, remote, "main"), remote) == 0
    assert output.read_text() == "deploy=true\n"


def test_a_candidate_tree_of_main_is_not_deployed_over_its_release(
    tmp_path: Path, candidate: Path, output: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    # A re-run of a deploy from before the release: the release tag exists, and the tree
    # at the candidate is older than the one the release published.
    git(candidate, "tag", "v3.1.0")
    assert run(check_out(tmp_path, candidate, "main"), candidate) == 0
    assert output.read_text() == "deploy=false\n"
    assert "candidate tree is older than the release" in capsys.readouterr().out


def test_the_deploy_is_skipped_with_a_notice_until_the_release_tag_exists(
    tmp_path: Path, candidate: Path, output: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    # The candidate's own tag does not count: the site links the release tag.
    git(candidate, "tag", "rc/v3.1.0-rc.2")
    git(candidate, "tag", "v3.0.0")
    assert run(check_out(tmp_path, candidate, "main"), candidate) == 0
    assert output.read_text() == "deploy=false\n"
    assert capsys.readouterr().out.startswith("::notice::")


def test_an_unreadable_remote_fails_instead_of_skipping(
    tmp_path: Path, candidate: Path, output: Path
) -> None:
    root = check_out(tmp_path, candidate, "main")
    assert run(root, tmp_path / "missing") == 1
    assert output.read_text() == ""


@pytest.fixture
def released(tmp_path: Path) -> tuple[Path, str]:
    """The remote with ``v3.0.0`` announced, as an annotated tag, at its release commit."""
    remote = new_remote(tmp_path)
    release = commit(remote, "3.0.0")
    git(remote, "tag", "-a", "-m", "v3.0.0", "v3.0.0")
    return remote, release


# main moves on while the release publishes: a merge of the same version adds a file the
# tag lacks, and the version bump leads to a release whose tag does not exist yet.
MAIN_MOVES_ON = {
    "same-version merge": ("3.0.0", LATER_EXAMPLE),
    "version bump": ("3.0.1",),
}


@pytest.mark.parametrize("later", MAIN_MOVES_ON.values(), ids=MAIN_MOVES_ON.keys())
def test_the_post_release_deploy_publishes_the_tagged_commit_while_main_moves_on(
    tmp_path: Path, released: tuple[Path, str], later: tuple[str, ...], output: Path
) -> None:
    remote, release = released
    commit(remote, *later)
    root = check_out(tmp_path, remote, "refs/tags/v3.0.0")
    assert run(root, remote, tag="v3.0.0") == 0
    assert output.read_text() == "deploy=true\n"
    assert head(root) == release
    # The build at this checkout links the announced tag, and no file main added since.
    assert release_tag.release_tag(root) == "v3.0.0"
    assert not (root / LATER_EXAMPLE).exists()


@pytest.mark.parametrize("later", MAIN_MOVES_ON.values(), ids=MAIN_MOVES_ON.keys())
def test_the_post_release_deploy_refuses_a_checkout_of_main(
    tmp_path: Path,
    released: tuple[Path, str],
    later: tuple[str, ...],
    output: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    remote, _ = released
    commit(remote, *later)
    assert run(check_out(tmp_path, remote, "main"), remote, tag="v3.0.0") == 1
    assert output.read_text() == ""
    assert "::error::" in capsys.readouterr().err


@pytest.mark.parametrize("tag", [None, "v3.0.0"], ids=["main", "release tag"])
def test_a_site_built_from_another_commit_is_not_deployed(
    tmp_path: Path,
    released: tuple[Path, str],
    tag: str | None,
    output: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    remote, release = released
    later = commit(remote, "3.0.0", LATER_EXAMPLE)
    root = check_out(tmp_path, remote, release)
    assert run(root, remote, built=later, tag=tag) == 1
    assert output.read_text() == ""
    assert later in capsys.readouterr().err


def test_a_candidate_tag_is_never_deployed(
    tmp_path: Path, output: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    remote = new_remote(tmp_path)
    commit(remote, "3.0.0-rc.1")
    git(remote, "tag", "rc/v3.0.0-rc.1")
    root = check_out(tmp_path, remote, "refs/tags/rc/v3.0.0-rc.1")
    assert run(root, remote, tag="rc/v3.0.0-rc.1") == 1
    assert output.read_text() == ""
    assert "not a stable tag" in capsys.readouterr().err


def test_a_dispatched_tag_that_is_not_on_the_remote_fails_instead_of_skipping(
    tmp_path: Path,
    released: tuple[Path, str],
    output: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    remote, release = released
    root = check_out(tmp_path, remote, release)
    git(remote, "tag", "-d", "v3.0.0")
    assert run(root, remote, tag="v3.0.0") == 1
    assert output.read_text() == ""
    assert "v3.0.0 is not on" in capsys.readouterr().err


def test_a_release_tag_on_a_commit_of_another_version_is_refused(
    tmp_path: Path, output: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    remote = new_remote(tmp_path)
    commit(remote, "3.0.0-rc.1")
    git(remote, "tag", "v3.0.0")
    root = check_out(tmp_path, remote, "refs/tags/v3.0.0")
    assert run(root, remote, tag="v3.0.0") == 1
    assert output.read_text() == ""
    assert '"3.0.0-rc.1", not "3.0.0"' in capsys.readouterr().err
