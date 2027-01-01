"""release.yml, cargo-dist's generated release workflow, on the outcomes that matter.

The file is `dist generate` output and CI keeps it equal to that (`dist generate --check`).
These tests run its job conditions with the simulator of tests/workflow_expr.py: what a dry
run runs, and that a failed fetch of the verified build or a failed signature leaves no tag and no
release. The run builds and tests no archive: release-verified.yml hands it the archives that the
release PR's merge-queue entry built and tested for this commit. The `tag` job of
release-sign.yml creates the tag after the signatures and the tap pull request, and `announce`
creates the release on it, so "no release" means `announce` does not run.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path
from typing import Any

import pytest

from tests.ci_plan_runner import WHOLE, run_plan
from tests.workflow_expr import evaluate, render, run_jobs
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
JOBS: dict[str, Any] = load("release.yml")["jobs"]
VERIFIED = "custom-release-verified"
BUILDS = {"build-global-artifacts"}
PUBLISHES = {"host", "custom-release-sign", "announce", "custom-release-after"}


def plan(tag: str, *, prerelease: bool = False) -> dict[str, dict[str, object]]:
    """The plan job's outputs for a dispatch with `tag`, with the fields release.yml reads."""
    manifest = {
        "announcement_tag": "" if tag == "dry-run" else tag,
        "announcement_is_prerelease": prerelease,
        "publish_prereleases": True,
        "ci": {
            "github": {
                "pr_run_mode": "skip",
                "artifacts_matrix": {
                    "include": [{"targets": ["x86_64-unknown-linux-gnu"]}]
                },
            }
        },
    }
    publishing = "false" if tag == "dry-run" else "true"
    return {"plan": {"val": json.dumps(manifest), "publishing": publishing}}


def ran(tag: str, fail: frozenset[str] = frozenset(), **kwargs: bool) -> set[str]:
    return run_jobs(JOBS, {"inputs.tag": tag}, plan(tag, **kwargs), fail=fail)


def assert_blocks(failed: str, blocked: set[str]) -> None:
    """The jobs in ``blocked`` run for a stable tag, and none of them runs once ``failed`` fails."""
    assert blocked <= ran("v3.0.0"), "the proof expects a clean run to run them"
    assert blocked.isdisjoint(ran("v3.0.0", fail=frozenset({failed}))), failed


def test_a_dry_run_fetches_the_verified_build_and_publishes_nothing():
    jobs = ran("dry-run")
    assert {"plan", VERIFIED, *BUILDS} <= jobs
    assert PUBLISHES.isdisjoint(jobs)


def test_the_dist_run_builds_no_archive_of_its_own():
    """Build and test once: dist's local build job is off, and the global build (the formula and
    sha256.sum) waits for the hand-over of the merge queue's archives."""
    assert "build-local-artifacts" not in JOBS
    assert VERIFIED in JOBS["build-global-artifacts"]["needs"]
    assert_blocks(VERIFIED, {"build-global-artifacts"})


def test_a_failed_fetch_of_the_verified_build_creates_no_tag_and_no_release():
    assert_blocks(VERIFIED, PUBLISHES)


def test_host_never_runs_after_a_skipped_fetch():
    """dist's `host` and `announce` accept a skipped local-artifacts job, and a skipped fetch
    would skip the sign job too, which `announce` also accepts. So the fetch must run whenever
    `host` can: both conditions read the plan's `publishing`, for a stable tag, a prerelease and
    a dry run alike."""
    for tag, prerelease in (("v3.0.0", False), ("v3.0.0-rc.1", True), ("dry-run", False)):
        jobs = ran(tag, prerelease=prerelease)
        assert "host" not in jobs or VERIFIED in jobs, tag


def test_a_failed_build_creates_no_tag_and_no_release():
    for build in BUILDS:
        assert_blocks(build, PUBLISHES)


def test_a_failed_sign_job_creates_no_tag_and_no_release():
    assert_blocks("custom-release-sign", {"announce", "custom-release-after"})


def test_dist_runs_the_sign_job_for_a_prerelease_too():
    """With `publish-prereleases`, a prerelease cannot skip the sign job and announce unsigned."""
    assert "custom-release-sign" in ran("v3.0.0-rc.1", prerelease=True)


SIGN_JOBS: dict[str, Any] = load("release-sign.yml")["jobs"]


def test_the_tag_comes_after_the_signatures_and_the_tap_pull_request():
    """The tag job runs last in release-sign.yml, so a failed signature or tap job leaves no tag."""
    assert "tag" in run_jobs(SIGN_JOBS, {}, {})
    for job in ("sign", "homebrew"):
        assert "tag" not in run_jobs(SIGN_JOBS, {}, {}, fail=frozenset({job})), job


def test_the_tag_is_written_with_the_app_token_at_the_release_commit():
    """Structural: the v* creation ruleset admits only the release App, and announce's
    GITHUB_TOKEN cannot create the tag, so the tag job mints the App token for the write."""
    steps = {s.get("name"): s for s in SIGN_JOBS["tag"]["steps"]}
    mint = steps["Mint the release token"]
    assert mint["uses"].startswith("actions/create-github-app-token@")
    assert mint["with"]["permission-contents"] == "write"
    env = steps["Create the tag at the release commit"]["env"]
    assert env["TAG_TOKEN"] == "${{ steps.release-token.outputs.token }}"
    assert env["RELEASE_SHA"] == "${{ github.sha }}"
    assert env["GH_TOKEN"] == "${{ github.token }}"


RULESET_STEP = "Require an immutable tag ruleset"

# A `gh` stand-in for `gh api PATH`: it prints $FAKE_LIST for the ruleset list and
# $FAKE_DETAIL for a ruleset, and exits with $FAKE_STATUS (an API error) when that is set.
FAKE_RULESET_GH = """#!/usr/bin/env bash
set -euo pipefail
if [ -n "${FAKE_STATUS:-}" ]; then
  echo "gh: HTTP 403" >&2
  exit "$FAKE_STATUS"
fi
path="${*: -1}"
case "$path" in
  repos/*/rulesets\\?*) printf '%s' "$FAKE_LIST" ;;
  repos/*/rulesets/*) printf '%s' "$FAKE_DETAIL" ;;
  *) exit 2 ;;
esac
"""


def run_ruleset_step(tmp_path: Path, **fake: str) -> subprocess.CompletedProcess[str]:
    """Run the tag job's ruleset step for a v3.0.0 plan against the committed pin file."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    _ = (bin_dir / "gh").write_text(FAKE_RULESET_GH)
    (bin_dir / "gh").chmod(0o755)
    step = next(s for s in SIGN_JOBS["tag"]["steps"] if s.get("name") == RULESET_STEP)
    manifest = plan("v3.0.0")["plan"]["val"]
    env = {
        key: render(value, {"inputs.plan": manifest, "steps.ruleset-token.outputs.token": "t"})
        for key, value in step["env"].items()
    }
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=ROOT,
        env={
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "GITHUB_REPOSITORY": "slopvac/slopvac",
            **fake,
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )


def pinned_release_ruleset() -> dict[str, object]:
    """The pinned v* immutability ruleset as the release App's ruleset read token sees it."""
    pins = json.loads((ROOT / "scripts/release_ruleset_pins.json").read_text())
    rid, entry = next(iter(pins["rulesets"].items()))
    return {
        "id": int(rid),
        "target": "tag",
        "enforcement": "active",
        "updated_at": entry["updated_at"],
        "current_user_can_bypass": "never",
        "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}},
        "rules": [{"type": "update"}, {"type": "deletion"}, {"type": "non_fast_forward"}],
    }


def test_the_tag_ruleset_step_passes_for_the_plan_tag_under_the_pinned_ruleset(tmp_path):
    ruleset = pinned_release_ruleset()
    done = run_ruleset_step(
        tmp_path,
        FAKE_LIST=json.dumps([{"id": ruleset["id"]}]),
        FAKE_DETAIL=json.dumps(ruleset),
    )
    assert done.returncode == 0, done.stderr


@pytest.mark.parametrize(
    "fake",
    [
        pytest.param({"FAKE_STATUS": "1"}, id="api-error"),
        pytest.param({"FAKE_LIST": "[]", "FAKE_DETAIL": "{}"}, id="no-ruleset-visible"),
        pytest.param({"FAKE_LIST": "not json", "FAKE_DETAIL": "{}"}, id="unreadable-list"),
    ],
)
def test_the_tag_ruleset_step_fails_closed(tmp_path, fake):
    """An API error, a token that sees no ruleset, or an unreadable answer stops the tag job."""
    done = run_ruleset_step(tmp_path, **fake)
    assert done.returncode != 0
    assert "error:" in done.stderr

def test_the_app_made_stable_tag_starts_no_publish_pypi_run():
    """An App token's tag push starts workflows. release-after.yml dispatches the one stable
    PyPI run after announce, so publish-pypi.yml must not also start on the push of vX.Y.Z."""
    assert load("publish-pypi.yml")["on"]["push"]["tags"] == ["rc/v*"]


VERIFIED_JOBS: dict[str, Any] = load("release-verified.yml")["jobs"]


def test_the_hand_over_waits_for_the_verified_fetch():
    """No fetched build, no archives for dist: the hand-over job needs the fetch to succeed."""
    assert {"verified", "archives"} <= run_jobs(VERIFIED_JOBS, {}, {})
    assert "archives" not in run_jobs(VERIFIED_JOBS, {}, {}, fail=frozenset({"verified"}))


def test_the_verified_build_is_the_merge_queue_release_build_of_this_commit():
    """The fetch reads test.yml's merge_group run for the commit the dist run releases."""
    fetch = VERIFIED_JOBS["verified"]
    assert fetch["uses"].startswith(
        "sjors-agentic/ci-workflows/.github/workflows/release-verified-run.yml@"
    )
    assert fetch["with"] == {"workflow": "test.yml", "name": "release-dist"}


# --- The relabel picks the release PR of the released commit ----------------------------

AFTER_JOBS: dict[str, Any] = load("release-after.yml")["jobs"]
RELABEL_STEP = "Relabel the merged release PR"
# A `gh` stand-in: `pr list` prints $FAKE_PRS through its --jq filter, as gh does, and
# `pr edit` records its arguments.
FAKE_GH = """#!/usr/bin/env bash
set -euo pipefail
if [ "$1 $2" = "pr list" ]; then
  jq_filter=.
  while [ $# -gt 0 ]; do
    if [ "$1" = --jq ]; then jq_filter="$2"; fi
    shift
  done
  jq -r "$jq_filter" <<<"$FAKE_PRS"
elif [ "$1 $2" = "pr edit" ]; then
  printf '%s\n' "$*" >> "$EDITS"
else
  exit 2
fi
"""


def relabel(tmp_path: Path, prs: list[dict[str, object]], sha: str) -> tuple[int, list[str]]:
    """Run the relabel step for the run of ``sha``; return its exit status and the PR edits."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    _ = (bin_dir / "gh").write_text(FAKE_GH)
    (bin_dir / "gh").chmod(0o755)
    edits = tmp_path / "edits"
    step = next(s for s in AFTER_JOBS["tagged"]["steps"] if s.get("name") == RELABEL_STEP)
    env = {key: render(value, {"github.sha": sha}) for key, value in step["env"].items()}
    done = subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        env={
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "GITHUB_REPOSITORY": "slopvac/slopvac",
            "GITHUB_SHA": sha,
            "FAKE_PRS": json.dumps(prs),
            "EDITS": str(edits),
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )
    return done.returncode, edits.read_text().splitlines() if edits.exists() else []


def pending(number: int, sha: str) -> dict[str, object]:
    return {"number": number, "mergeCommit": {"oid": sha}}


def test_the_relabel_marks_the_release_pr_whose_merge_was_released(tmp_path):
    """A merged release PR from an earlier failed release can still be pending; only the PR
    whose merge commit this run released is marked tagged."""
    status, edits = relabel(tmp_path, [pending(7, "a" * 40), pending(9, "b" * 40)], "b" * 40)
    assert status == 0
    assert [e.split()[2] for e in edits] == ["9"]


def test_the_relabel_touches_no_pr_for_a_commit_no_release_pr_merged(tmp_path):
    status, edits = relabel(tmp_path, [pending(9, "b" * 40)], "c" * 40)
    assert status != 0
    assert edits == []


# --- The run releases the commit that moved the version, and no later one --------------

BUMP_STEP = "Require the commit that moved the version to the tag"
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "t@example.invalid",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "t@example.invalid",
}


def git(repo: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(repo), *args],
        env={"PATH": os.environ["PATH"], **GIT_ENV},
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.strip()


@pytest.fixture
def history(tmp_path: Path) -> tuple[Path, dict[str, str]]:
    """main after a release PR: the last candidate, the merge that moved the root package to
    3.0.0, then a later merge that keeps 3.0.0."""
    repo = tmp_path / "repo"
    repo.mkdir()
    _ = git(repo, "init", "-q", "-b", "main")
    script = repo / "scripts" / "release" / "require_release_pr.py"
    script.parent.mkdir(parents=True)
    _ = script.write_bytes((ROOT / "scripts" / "release" / "require_release_pr.py").read_bytes())
    commits: dict[str, str] = {}
    for name, version in (("rc", "3.0.0-rc.16"), ("bump", "3.0.0"), ("later", "3.0.0")):
        manifest = {".": version, "packages/slopvac-plugin": "0.2.1"}
        _ = (repo / ".release-please-manifest.json").write_text(json.dumps(manifest))
        _ = (repo / "README.md").write_text(name)
        _ = git(repo, "add", "-A")
        _ = git(repo, "commit", "-q", "-m", name)
        commits[name] = git(repo, "rev-parse", "HEAD")
    return repo, commits


def bump_check(
    repo: Path, sha: str, tag: str, ref: str = "refs/heads/release-verify/v3.0.0"
) -> subprocess.CompletedProcess[str]:
    """Run the hand-over's commit check at ``sha`` for a dispatch on ``ref`` with ``tag``, as
    dist plans it."""
    _ = git(repo, "checkout", "-q", "--detach", sha)
    step = next(
        s for s in VERIFIED_JOBS["archives"]["steps"] if s.get("name") == BUMP_STEP
    )
    # A dry run plans the version in Cargo.toml, so its plan still names a tag.
    announced = "v3.0.0" if tag == "dry-run" else tag
    context = {
        "inputs.plan": json.dumps({"announcement_tag": announced}),
        "github.event.inputs.tag": tag,
        "github.ref": ref,
    }
    env = {key: render(value, context) for key, value in step["env"].items()}
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=repo,
        env={"PATH": os.environ["PATH"], **GIT_ENV, **env},
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_run_releases_the_merge_that_moved_the_version(history):
    repo, commits = history
    done = bump_check(repo, commits["bump"], "v3.0.0")
    assert done.returncode == 0, done.stdout + done.stderr


def test_a_later_merge_of_the_same_version_is_never_released(history):
    """A merge after the release PR's holds the same version and may have its own queue build;
    the hand-over refuses it on any ref, so host, the tap pull request, the tag, the release and
    the relabel never run for it."""
    repo, commits = history
    for ref in ("refs/heads/release-verify/v3.0.0", "refs/heads/main"):
        done = bump_check(repo, commits["later"], "v3.0.0", ref)
        assert done.returncode != 0, ref
    assert commits["later"] in bump_check(repo, commits["later"], "v3.0.0").stdout
    assert_blocks(VERIFIED, PUBLISHES)


def test_a_release_dispatched_on_main_is_refused(history):
    """Only the release branch binds the run to the merge commit: a dispatch on main releases
    nothing, even while main's head is that commit."""
    repo, commits = history
    done = bump_check(repo, commits["bump"], "v3.0.0", "refs/heads/main")
    assert done.returncode != 0
    assert "release-verify/v3.0.0" in done.stdout


def test_a_tag_the_merge_did_not_move_to_is_refused(history):
    repo, commits = history
    branch = "refs/heads/release-verify/v3.0.1"
    assert bump_check(repo, commits["bump"], "v3.0.1", branch).returncode != 0


def test_a_dry_run_hands_over_any_commit(history):
    repo, commits = history
    done = bump_check(repo, commits["later"], "dry-run", "refs/heads/main")
    assert done.returncode == 0, done.stdout + done.stderr


def test_the_hand_over_checks_out_the_parent_commit_too():
    """Structural: the check reads the version at the parent, which a depth-1 checkout lacks."""
    checkout = VERIFIED_JOBS["archives"]["steps"][0]
    assert checkout["uses"].startswith("actions/checkout@")
    assert checkout["with"]["fetch-depth"] == "2"
    names = [s.get("name") for s in VERIFIED_JOBS["archives"]["steps"]]
    assert names.index(BUMP_STEP) < names.index("Attest build provenance")


# --- The dispatch binds the release to the merge commit, through main moving on -----------

STABLE_WORKFLOW: dict[str, Any] = load("release-stable.yml")
STABLE_RELEASE: dict[str, Any] = STABLE_WORKFLOW["jobs"]["stable-release"]
# A `gh` stand-in over a branch store: one `<branch> <sha>` line per branch in $BRANCHES. It reads,
# creates and deletes a branch ref through `gh api`, as GitHub's git refs API does (a missing
# ref is a 404, a non-zero exit; a prefix lists its matching refs), records each DELETE in
# $DELETES and each `gh workflow run` in $DISPATCHES. A read of the pull requests of a commit
# prints $PULLS/<sha>, or `[]` when no pull request merged as that commit. A line of $FAULTS
# injects a fault: `read` fails every read, `delete-response` deletes the branch and then fails
# as a lost response would.
REFS_GH = """#!/usr/bin/env bash
set -euo pipefail
touch "$BRANCHES" "$FAULTS"
fault() { grep -qx "$1" "$FAULTS"; }
if [ "$1" = api ] && [ "$2" = --method ]; then
  method="$3" url="$4"
  shift 4
  if [ "$method" = POST ]; then
    ref="" sha=""
    while [ $# -gt 0 ]; do
      case "$2" in ref=*) ref="${2#ref=}" ;; sha=*) sha="${2#sha=}" ;; esac
      shift 2
    done
    branch="${ref#refs/heads/}"
    if grep -q "^$branch " "$BRANCHES"; then exit 1; fi
    printf '%s %s\n' "$branch" "$sha" >> "$BRANCHES"
  elif [ "$method" = DELETE ]; then
    printf '%s\n' "$url" >> "$DELETES"
    branch="${url#*/git/refs/heads/}"
    grep -q "^$branch " "$BRANCHES" || exit 1
    grep -v "^$branch " "$BRANCHES" > "$BRANCHES.new" || true
    mv "$BRANCHES.new" "$BRANCHES"
    if fault delete-response; then exit 1; fi
  else
    exit 2
  fi
elif [ "$1" = api ] && [ $# -eq 2 ]; then
  if fault read; then exit 1; fi
  case "$2" in
    */commits/*/pulls[?]*)
      sha="${2#*/commits/}" sha="${sha%%/pulls*}"
      if [ -f "$PULLS/$sha" ]; then cat "$PULLS/$sha"; else echo '[]'; fi
      ;;
    *) exit 2 ;;
  esac
elif [ "$1" = api ] && [ "$3" = --jq ]; then
  if fault read; then exit 1; fi
  case "$2" in
    */git/matching-refs/heads/*)
      prefix="${2#*/git/matching-refs/heads/}"
      while read -r branch sha; do
        if [ "${branch#"$prefix"}" != "$branch" ]; then
          printf '{"ref":"refs/heads/%s","object":{"sha":"%s"}}\n' "$branch" "$sha"
        fi
      done < "$BRANCHES" | jq -s . | jq -r "$4"
      ;;
    */git/ref/heads/*)
      branch="${2#*/git/ref/heads/}"
      line="$(grep "^$branch " "$BRANCHES")" || exit 1
      printf '%s\n' "${line#* }"
      ;;
    *) exit 2 ;;
  esac
elif [ "$1 $2" = "workflow run" ]; then
  printf '%s\n' "$*" >> "$DISPATCHES"
else
  exit 2
fi
"""


@pytest.fixture
def github(tmp_path: Path) -> dict[str, Path]:
    """The branch store, the merged pull requests, the fault list and the call logs behind the
    `gh` stand-in."""
    bin_dir = tmp_path / "gh-bin"
    bin_dir.mkdir()
    _ = (bin_dir / "gh").write_text(REFS_GH)
    (bin_dir / "gh").chmod(0o755)
    pulls = tmp_path / "pulls"
    pulls.mkdir()
    return {
        "bin": bin_dir,
        "pulls": pulls,
        "branches": tmp_path / "branches",
        "faults": tmp_path / "faults",
        "deletes": tmp_path / "deletes",
        "dispatches": tmp_path / "dispatches",
    }


def run_steps(
    steps: list[dict[str, Any]],
    context: dict[str, object],
    github: dict[str, Path],
    cwd: Path,
) -> subprocess.CompletedProcess[str] | None:
    """Run the `run` steps whose `if` holds, in order, with ``context`` and each step's outputs;
    return the failed step's process, or None when all succeeded. A `uses` step is skipped."""
    output = cwd.parent / "github-output"
    for step in steps:
        if "run" not in step:
            continue
        if "if" in step and not evaluate(str(step["if"]), context):
            continue
        _ = output.write_text("")
        env = {
            key: render(str(value), context) for key, value in step.get("env", {}).items()
        }
        done = subprocess.run(
            ["bash", "-e", "-c", step["run"]],
            cwd=cwd,
            env={
                "PATH": f"{github['bin']}:{os.environ['PATH']}",
                **GIT_ENV,
                "GITHUB_REPOSITORY": "slopvac/slopvac",
                "GITHUB_OUTPUT": str(output),
                "BRANCHES": str(github["branches"]),
                "FAULTS": str(github["faults"]),
                "DELETES": str(github["deletes"]),
                "DISPATCHES": str(github["dispatches"]),
                "PULLS": str(github["pulls"]),
                **env,
            },
            capture_output=True,
            text=True,
            check=False,
        )
        if done.returncode != 0:
            return done
        for line in output.read_text().splitlines():
            key, _, value = line.partition("=")
            context[f"steps.{step['id']}.outputs.{key}"] = value
    return None


RELEASE_APP_SLUG = "release-app"


def stable_release(repo: Path, sha: str, github: dict[str, Path]):
    """Run the stable-release job for the push of ``sha`` to main."""
    _ = git(repo, "checkout", "-q", "--detach", sha)
    context: dict[str, object] = {
        "github.event_name": "push",
        "github.ref": "refs/heads/main",
        "github.sha": sha,
        # The token mint is a `uses` step, which run_steps skips; this is the output it sets.
        "steps.app-token.outputs.app-slug": RELEASE_APP_SLUG,
    }
    assert evaluate(str(STABLE_RELEASE["if"]), context)
    return run_steps(STABLE_RELEASE["steps"], context, github, repo)


def lines(path: Path) -> list[str]:
    return path.read_text().splitlines() if path.exists() else []


def merged_pr(
    github: dict[str, Path],
    sha: str,
    head: str = "release-please--branches--main",
    author: str = f"{RELEASE_APP_SLUG}[bot]",
):
    """Record a pull request by ``author`` with head branch ``head`` in this repository, merged
    into main as ``sha`` and labelled `autorelease: pending`, as release-please leaves its
    release PR."""
    pr = {
        "number": 1900,
        "user": {"login": author},
        "merged_at": "2027-01-02T03:04:05Z",
        "merge_commit_sha": sha,
        "head": {"ref": head, "repo": {"full_name": "slopvac/slopvac"}},
        "base": {"ref": "main"},
        "labels": [{"name": "autorelease: pending"}],
    }
    _ = (github["pulls"] / sha).write_text(json.dumps([pr]))


def test_a_stable_bump_dispatches_release_on_a_branch_at_its_merge_commit(
    history, github
):
    repo, commits = history
    merged_pr(github, commits["bump"])
    assert stable_release(repo, commits["bump"], github) is None
    assert lines(github["branches"]) == [f"release-verify/v3.0.0 {commits['bump']}"]
    (dispatch,) = lines(github["dispatches"])
    assert "--ref release-verify/v3.0.0 -f tag=v3.0.0" in dispatch


def test_a_candidate_or_an_unchanged_version_dispatches_nothing(history, github):
    repo, commits = history
    for name in ("rc", "later"):
        assert stable_release(repo, commits[name], github) is None, name
    assert lines(github["branches"]) == []
    assert lines(github["dispatches"]) == []


def test_main_moving_on_releases_and_retries_the_bump_and_never_tags_the_later_merge(
    history, github
):
    """The lead's regression: bump A, then the same-version merge B, with main at B when the
    release runs. The dispatch, its rerun and the run on the branch all release A's verified
    build; B dispatches nothing and its own run is refused."""
    repo, commits = history
    a, b = commits["bump"], commits["later"]
    merged_pr(github, a)
    assert stable_release(repo, a, github) is None
    # B lands before the dispatched run starts: main is at B, the branch still at A.
    assert stable_release(repo, b, github) is None
    # A rerun of A's push job finds its branch at A and dispatches the same run again.
    assert stable_release(repo, a, github) is None
    assert lines(github["branches"]) == [f"release-verify/v3.0.0 {a}"]
    dispatches = lines(github["dispatches"])
    assert len(dispatches) == 2
    assert all("--ref release-verify/v3.0.0 -f tag=v3.0.0" in d for d in dispatches)
    # A run dispatched on the branch runs at the branch's commit, A, and so does any rerun of
    # it. Its verified fetch reads that commit's queue build, and the tag goes to that commit.
    (released,) = [line.split()[1] for line in lines(github["branches"])]
    done = bump_check(repo, released, "v3.0.0")
    assert done.returncode == 0, done.stdout + done.stderr
    assert "sha" not in VERIFIED_JOBS["verified"]["with"], (
        "the fetch must read github.sha"
    )
    tag_step = next(
        s for s in SIGN_JOBS["tag"]["steps"] if "RELEASE_SHA" in s.get("env", {})
    )
    assert tag_step["env"]["RELEASE_SHA"] == "${{ github.sha }}"
    # B never becomes the release: on main or on a branch moved to it, the hand-over refuses it.
    for ref in ("refs/heads/main", "refs/heads/release-verify/v3.0.0"):
        assert bump_check(repo, b, "v3.0.0", ref).returncode != 0, ref


def test_a_release_branch_at_another_commit_stops_the_dispatch(history, github):
    repo, commits = history
    merged_pr(github, commits["bump"])
    _ = github["branches"].write_text(f"release-verify/v3.0.0 {commits['later']}\n")
    done = stable_release(repo, commits["bump"], github)
    assert done is not None
    assert "not at the release commit" in done.stdout
    assert lines(github["dispatches"]) == []


@pytest.mark.parametrize(
    "not_the_release_pr",
    [None, {"head": "feat/bump-the-manifest"}, {"author": "maintainer"}],
    ids=["no-pr", "other-head", "human-author"],
)
def test_a_bump_that_no_release_pr_merged_creates_no_branch_and_dispatches_nothing(
    history, github, not_the_release_pr
):
    """A push that moves the root package to X.Y.Z without being the merge of a release PR the
    release App opened fails before the branch and the dispatch."""
    repo, commits = history
    if not_the_release_pr is not None:
        merged_pr(github, commits["bump"], **not_the_release_pr)
    done = stable_release(repo, commits["bump"], github)
    assert done is not None
    assert "require_release_pr:" in done.stderr
    assert lines(github["branches"]) == []
    assert lines(github["dispatches"]) == []


def pushes_that_run(workflow: dict[str, Any], job: dict[str, Any], pushes: list[str]) -> list[str]:
    """The pushes whose run of ``job`` starts when they queue behind an earlier run that holds
    the job's concurrency group. GitHub keeps one pending run per group and a newer one replaces
    it, even with `cancel-in-progress: false`, so a grouped job runs only the last push."""
    if "concurrency" in workflow or "concurrency" in job:
        return pushes[-1:]
    return pushes


def test_a_later_push_queued_behind_the_bump_leaves_the_bump_dispatch(history, github):
    """An earlier run is open; bump A queues, then the same-version merge B. B dispatches
    nothing, so A's own run must start: the dispatch sits in no concurrency group, while
    release-please keeps its own."""
    repo, commits = history
    a, b = commits["bump"], commits["later"]
    merged_pr(github, a)
    for sha in pushes_that_run(STABLE_WORKFLOW, STABLE_RELEASE, [a, b]):
        assert stable_release(repo, sha, github) is None
    assert lines(github["branches"]) == [f"release-verify/v3.0.0 {a}"]
    (dispatch,) = lines(github["dispatches"])
    assert "--ref release-verify/v3.0.0 -f tag=v3.0.0" in dispatch
    assert STABLE_WORKFLOW["on"] == {"push": {"branches": ["main"]}}
    assert load("release-please.yml")["concurrency"] == {
        "group": "${{ github.workflow }}",
        "cancel-in-progress": "false",
    }


def docs_deploy_dispatches(github, tmp_path, *, prerelease: bool) -> list[str]:
    tag = "rc/v3.0.0-rc.1" if prerelease else "v3.0.0"
    context: dict[str, object] = {
        "inputs.plan": json.dumps(
            {"announcement_tag": tag, "announcement_is_prerelease": prerelease}
        ),
        "github.token": "token",
    }
    assert run_steps(AFTER_JOBS["smoke"]["steps"], context, github, tmp_path) is None
    return [line for line in lines(github["dispatches"]) if "docs-deploy.yml" in line]


def test_the_docs_deploy_is_dispatched_with_the_announced_stable_tag(github, tmp_path):
    """The run on main builds the tagged commit (scripts/docs/release_tag.py), not main."""
    assert docs_deploy_dispatches(github, tmp_path, prerelease=False) == [
        "workflow run docs-deploy.yml --repo slopvac/slopvac --ref main -f tag=v3.0.0"
    ]


def test_a_candidate_dispatches_no_docs_deploy(github, tmp_path):
    assert docs_deploy_dispatches(github, tmp_path, prerelease=True) == []


BRANCH_JOB = AFTER_JOBS["branch"]


def delete_branch(github: dict[str, Path], ref: str, sha: str, tmp_path: Path):
    context: dict[str, object] = {
        "inputs.plan": json.dumps({"announcement_tag": "v3.0.0"}),
        "github.ref": ref,
        "github.sha": sha,
    }
    return run_steps(BRANCH_JOB["steps"], context, github, tmp_path)


def test_the_branch_is_deleted_after_every_other_post_announce_job(github, tmp_path):
    assert set(BRANCH_JOB["needs"]) == {"tagged", "pypi", "smoke"}
    _ = github["branches"].write_text(f"release-verify/v3.0.0 {'a' * 40}\n")
    assert (
        delete_branch(github, "refs/heads/release-verify/v3.0.0", "a" * 40, tmp_path)
        is None
    )
    assert lines(github["branches"]) == []


def test_a_branch_that_moved_off_the_released_commit_is_kept(github, tmp_path):
    _ = github["branches"].write_text(f"release-verify/v3.0.0 {'b' * 40}\n")
    done = delete_branch(github, "refs/heads/release-verify/v3.0.0", "a" * 40, tmp_path)
    assert done is not None
    assert lines(github["branches"]) == [f"release-verify/v3.0.0 {'b' * 40}"]


def test_a_rerun_after_a_lost_delete_response_succeeds_without_another_delete(
    github, tmp_path
):
    """The documented retry reruns the failed job; a branch already gone is a done cleanup."""
    _ = github["branches"].write_text(f"release-verify/v3.0.0 {'a' * 40}\n")
    _ = github["faults"].write_text("delete-response\n")
    ref = "refs/heads/release-verify/v3.0.0"
    assert delete_branch(github, ref, "a" * 40, tmp_path) is not None
    assert lines(github["branches"]) == []
    _ = github["faults"].write_text("")
    assert delete_branch(github, ref, "a" * 40, tmp_path) is None
    assert len(lines(github["deletes"])) == 1


def test_a_failed_branch_read_fails_the_cleanup_without_a_delete(github, tmp_path):
    _ = github["branches"].write_text(f"release-verify/v3.0.0 {'a' * 40}\n")
    _ = github["faults"].write_text("read\n")
    done = delete_branch(github, "refs/heads/release-verify/v3.0.0", "a" * 40, tmp_path)
    assert done is not None
    assert lines(github["deletes"]) == []


def test_a_branch_whose_name_extends_the_release_branch_is_not_taken_for_it(github, tmp_path):
    """A prefix lookup lists `release-verify/v3.0.0-x` too; only the exact ref counts."""
    _ = github["branches"].write_text(f"release-verify/v3.0.0-x {'a' * 40}\n")
    assert (
        delete_branch(github, "refs/heads/release-verify/v3.0.0", "a" * 40, tmp_path)
        is None
    )
    assert lines(github["deletes"]) == []
    assert lines(github["branches"]) == [f"release-verify/v3.0.0-x {'a' * 40}"]


# --- Every ready pull request and queue entry runs `dist plan`, and ci-gate needs it -------

TEST_JOBS: dict[str, Any] = load("test.yml")["jobs"]
DIST_PLAN_ACTION = "sjors-agentic/ci-workflows/actions/dist-plan@"


def dist_plan_runs(event: str, *, draft: bool = False) -> bool:
    """Whether the `dist-plan` job runs for ``event``, after `changes` ran or skipped."""
    context: dict[str, object] = {
        "github.event_name": event,
        "github.event.action": "synchronize",
        "github.event.pull_request.draft": draft,
    }
    jobs = {name: TEST_JOBS[name] for name in ("changes", "dist-plan")}
    return "dist-plan" in run_jobs(jobs, context, {})


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_every_ready_pull_request_and_queue_entry_runs_dist_plan(event):
    """The owner's rule: `dist plan` checks dist's config whatever the change touched. The plan
    selects the job, so ci-gate fails when it fails, is cancelled or skips."""
    assert dist_plan_runs(event)
    plan, printed = run_plan({"EVENT_NAME": event, **WHOLE})
    assert plan is not None, printed
    assert plan["dist-plan"] is True
    assert "dist-plan" in TEST_JOBS["ci-gate"]["needs"]


def test_a_draft_runs_no_dist_plan_and_a_dispatch_plans_none():
    assert not dist_plan_runs("pull_request", draft=True)
    assert not dist_plan_runs("workflow_dispatch")
    plan, printed = run_plan({"EVENT_NAME": "workflow_dispatch", **WHOLE})
    assert plan is not None, printed
    assert plan["dist-plan"] is False


def test_dist_plan_installs_the_pinned_dist_once():
    """The action is given the digest scripts/install_cargo_dist.sh pins, and checks the version
    against dist-workspace.toml itself; no other job of test.yml installs dist."""
    (action,) = [
        s
        for s in TEST_JOBS["dist-plan"]["steps"]
        if s.get("uses", "").startswith(DIST_PLAN_ACTION)
    ]
    installer = (ROOT / "scripts" / "install_cargo_dist.sh").read_text(encoding="utf-8")
    assert (
        f"x86_64-unknown-linux-gnu) sha256={action['with']['dist-sha256']} ;;"
        in installer
    )
    assert action["with"].get("check-generated", "true") == "true"
    runs = [
        str(step.get("run", ""))
        for name, job in TEST_JOBS.items()
        for step in job.get("steps", [])
        if name != "dist-plan"
    ]
    assert not [
        r
        for r in runs
        if "install_cargo_dist.sh" in r or re.search(r"\bdist (plan|generate)\b", r)
    ]
