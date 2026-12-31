"""The release-PR check of release-stable.yml (scripts/release/require_release_pr.py).

A push to main releases only when its commit is the merge commit of exactly one merged
release-please PR: opened by the release App, head branch ``release-please--*`` in this repository, base ``main``, label
``autorelease: pending``. Anything else fails closed before the job creates the release branch
or dispatches release.yml. The GitHub API is a fake that answers the one read; a stub ``gh`` on
PATH covers the command line.
"""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
import textwrap
from collections.abc import Iterable, Sequence
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release" / "require_release_pr.py"
SPEC = importlib.util.spec_from_file_location("require_release_pr", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
require_release_pr = importlib.util.module_from_spec(SPEC)
sys.modules["require_release_pr"] = require_release_pr
SPEC.loader.exec_module(require_release_pr)

REPO = "slopvac/slopvac"
SHA = "a" * 40
OTHER = "b" * 40
BOT = "release-app[bot]"
PULLS_URL = f"repos/{REPO}/commits/{SHA}/pulls?per_page=100"
POSIX_ONLY = pytest.mark.skipif(os.name != "posix", reason="uses a POSIX stub gh")


def pr(
    number: int = 1900,
    *,
    author: str | None = BOT,
    head: str = "release-please--branches--main",
    head_repo: str | None = REPO,
    base: str = "main",
    labels: Sequence[str] = ("autorelease: pending",),
    merge_commit_sha: str = SHA,
    merged_at: str | None = "2027-01-02T03:04:05Z",
) -> dict[str, object]:
    return {
        "number": number,
        "state": "closed",
        "merged_at": merged_at,
        "merge_commit_sha": merge_commit_sha,
        "user": None if author is None else {"login": author},
        "head": {"ref": head, "repo": None if head_repo is None else {"full_name": head_repo}},
        "base": {"ref": base},
        "labels": [{"name": name} for name in labels],
    }


class FakeGitHub:
    """Answers the pulls-of-a-commit read with ``answer`` (raw text or PRs), or raises ``error``."""

    def __init__(self, answer: str | Iterable[dict[str, object]] = (), error: str | None = None):
        self.answer = answer
        self.error = error
        self.calls: list[tuple[str, ...]] = []

    def __call__(self, argv: Sequence[str]) -> str:
        self.calls.append(tuple(argv))
        assert tuple(argv) == ("gh", "api", PULLS_URL), argv
        if self.error is not None:
            raise RuntimeError(self.error)
        return self.answer if isinstance(self.answer, str) else json.dumps(list(self.answer))


def check(fake: FakeGitHub) -> int:
    return require_release_pr.require_release_pr(SHA, repo=REPO, bot=BOT, run=fake)


def test_the_one_merged_release_pr_of_the_push_passes():
    fake = FakeGitHub([pr()])
    assert check(fake) == 1900
    assert fake.calls == [("gh", "api", PULLS_URL)]


def test_a_pr_of_another_commit_or_an_unmerged_pr_does_not_count():
    fake = FakeGitHub(
        [pr(7, merge_commit_sha=OTHER), pr(8, merged_at=None), pr(1900)]
    )
    assert check(fake) == 1900


def test_a_push_without_a_merged_pr_fails_closed():
    fake = FakeGitHub([pr(7, merge_commit_sha=OTHER), pr(8, merged_at=None)])
    with pytest.raises(ValueError, match="expected one merged pull request .* found none"):
        check(fake)


def test_two_merged_release_prs_for_the_push_fail_closed():
    fake = FakeGitHub([pr(1900), pr(1901)])
    with pytest.raises(ValueError, match=r"found #1900, #1901"):
        check(fake)


@pytest.mark.parametrize(
    ("change", "reason"),
    [
        ({"author": "maintainer"}, r"author 'maintainer' is not 'release-app\[bot\]'"),
        ({"author": "github-actions[bot]"}, "author 'github-actions"),
        ({"author": None}, "author None"),
        ({"head": "feat/bump-manifest"}, "head branch 'feat/bump-manifest'"),
        ({"head": "xrelease-please--branches--main"}, "head branch"),
        ({"head_repo": "fork/slopvac"}, "head repository 'fork/slopvac'"),
        ({"head_repo": None}, "head repository None"),
        ({"base": "release/3.x"}, "base branch 'release/3.x'"),
        ({"labels": ()}, "no 'autorelease: pending' label"),
        ({"labels": ("autorelease: tagged",)}, "no 'autorelease: pending' label"),
    ],
)
def test_a_merged_pr_that_is_not_the_release_pr_fails_closed(change, reason):
    fake = FakeGitHub([pr(**change)])
    with pytest.raises(ValueError, match=rf"#1900 is not a release-please release PR: .*{reason}"):
        check(fake)


def test_an_api_error_fails_closed():
    fake = FakeGitHub(error="gh api failed: HTTP 502")
    with pytest.raises(RuntimeError, match="HTTP 502"):
        check(fake)


@pytest.mark.parametrize(
    "answer",
    ["not json", json.dumps({"message": "Not Found"}), json.dumps(["#1900"])],
)
def test_a_malformed_answer_fails_closed(answer):
    with pytest.raises(ValueError):
        check(FakeGitHub(answer))


def test_a_full_page_fails_closed_instead_of_guessing():
    fake = FakeGitHub([pr(n, merge_commit_sha=OTHER) for n in range(100)])
    with pytest.raises(ValueError, match="refusing to guess"):
        check(fake)


@pytest.mark.parametrize(
    ("sha", "repo"),
    [("A" * 40, REPO), (SHA[:12], REPO), (SHA, "slopvac"), (SHA, "slopvac/slopvac/x")],
)
def test_only_a_full_commit_sha_and_an_owner_repo_are_accepted(sha, repo):
    fake = FakeGitHub([pr()])
    with pytest.raises(ValueError):
        require_release_pr.require_release_pr(sha, repo=repo, bot=BOT, run=fake)
    assert fake.calls == []


# A stand-in for gh: prints $STUB_GH_OUT for `gh api <url>` when the URL matches, exits
# $STUB_GH_EXIT otherwise, and records each call.
STUB_GH = textwrap.dedent(
    """\
    #!/usr/bin/env python3
    import os, sys
    with open(os.environ["STUB_GH_LOG"], "a") as log:
        log.write(" ".join(sys.argv[1:]) + "\\n")
    code = int(os.environ.get("STUB_GH_EXIT", "0"))
    if code:
        print("HTTP 502: Bad Gateway", file=sys.stderr)
        sys.exit(code)
    print(os.environ["STUB_GH_OUT"])
    """
)


def run_cli(tmp_path: Path, answer: list[dict[str, object]], exit_code: int = 0):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    stub = bin_dir / "gh"
    stub.write_text(STUB_GH, encoding="utf-8")
    stub.chmod(0o755)
    log = tmp_path / "gh.log"
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "STUB_GH_LOG": str(log),
        "STUB_GH_OUT": json.dumps(answer),
        "STUB_GH_EXIT": str(exit_code),
    }
    done = subprocess.run(
        [sys.executable, str(SCRIPT), SHA, "--repo", REPO, "--bot", BOT],
        capture_output=True,
        text=True,
        check=False,
        env=env,
        timeout=60,
    )
    return done, log.read_text().splitlines()


@POSIX_ONLY
def test_the_command_line_exits_0_and_names_the_release_pr(tmp_path):
    done, calls = run_cli(tmp_path, [pr()])
    assert done.returncode == 0, done.stderr
    assert "#1900" in done.stdout
    assert calls == [f"api {PULLS_URL}"]


@POSIX_ONLY
def test_the_command_line_exits_1_when_gh_fails(tmp_path):
    done, calls = run_cli(tmp_path, [pr()], exit_code=1)
    assert done.returncode == 1
    assert "HTTP 502" in done.stderr
    assert calls == [f"api {PULLS_URL}"]


@POSIX_ONLY
def test_the_command_line_exits_1_when_the_push_is_no_release_pr_merge(tmp_path):
    done, _ = run_cli(tmp_path, [pr(head="feat/bump-manifest")])
    assert done.returncode == 1
    assert "is not a release-please release PR" in done.stderr
