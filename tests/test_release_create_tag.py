"""The stable tag job of release-sign.yml (scripts/release/create_tag.py).

The job creates refs/tags/vX.Y.Z at the release commit only after every earlier job of the run
passed, accepts a rerun on the same commit, and fails when the tag points elsewhere. The GitHub
API is a fake that records each call and the token it ran with.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from collections.abc import Sequence
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release" / "create_tag.py"
SPEC = importlib.util.spec_from_file_location("create_tag", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
create_tag = importlib.util.module_from_spec(SPEC)
sys.modules["create_tag"] = create_tag
SPEC.loader.exec_module(create_tag)

REPO = "slopvac/slopvac"
TAG = "v3.0.0"
SHA = "a" * 40
OTHER = "b" * 40
JOBS_URL = f"repos/{REPO}/actions/runs/7/attempts/2/jobs"


def job(name: str, conclusion: str | None, status: str = "completed") -> dict:
    return {"name": name, "status": status, "conclusion": conclusion}


PASSED = [
    job("plan", "success"),
    job("custom-release-verified / Fetch the verified build / fetch", "success"),
    job("custom-release-verified / Hand the verified archives to dist", "success"),
    job("build-global-artifacts", "success"),
    job("host", "success"),
    job("custom-release-sign / Sign the release artifacts", "success"),
    job("custom-release-sign / Open the formula pull request on the tap", "success"),
    job("custom-release-sign / Create the release tag", None, status="in_progress"),
]


class FakeGitHub:
    """Answers the calls create_tag makes; ``tag`` is the ref object, or None for no tag."""

    def __init__(self, jobs=PASSED, tag=None, annotated=None, refuse_create=False):
        self.jobs = list(jobs)
        self.tag = tag
        self.annotated = annotated or {}
        self.refuse_create = refuse_create
        self.calls: list[tuple[tuple[str, ...], str | None]] = []

    def __call__(self, argv: Sequence[str], token: str | None) -> str:
        self.calls.append((tuple(argv), token))
        url = next(a for a in argv if a.startswith("repos/"))
        if url.startswith(JOBS_URL):
            return json.dumps({"total_count": len(self.jobs), "jobs": self.jobs})
        if url == f"repos/{REPO}/git/matching-refs/tags/{TAG}":
            refs = [{"ref": f"refs/tags/{TAG}0", "object": {"type": "commit", "sha": OTHER}}]
            if self.tag is not None:
                refs.append({"ref": f"refs/tags/{TAG}", "object": self.tag})
            return json.dumps(refs)
        if url.startswith(f"repos/{REPO}/git/tags/"):
            return json.dumps({"object": self.annotated[url.rsplit("/", 1)[1]]})
        if url == f"repos/{REPO}/git/refs" and "POST" in argv:
            if self.refuse_create:
                raise RuntimeError("gh api failed: Reference already exists")
            assert f"ref=refs/tags/{TAG}" in argv and f"sha={SHA}" in argv
            self.tag = {"type": "commit", "sha": SHA}
            return "{}"
        raise AssertionError(f"unexpected call {argv}")

    def posts(self) -> list[tuple[tuple[str, ...], str | None]]:
        return [call for call in self.calls if "POST" in call[0]]


def run(fake: FakeGitHub, tag: str = TAG, sha: str = SHA) -> None:
    create_tag.create_tag(tag, sha, repo=REPO, run_id="7", attempt="2", run=fake)


def test_a_missing_tag_is_created_at_the_release_commit_with_the_app_token():
    fake = FakeGitHub()
    run(fake)
    assert [token for _, token in fake.posts()] == ["TAG_TOKEN"]
    assert fake.tag == {"type": "commit", "sha": SHA}
    # Only the write runs with the App token; the reads use the workflow token.
    assert {token for argv, token in fake.calls if "POST" not in argv} == {None}


def test_a_tag_already_at_the_release_commit_passes_without_a_write():
    fake = FakeGitHub(tag={"type": "commit", "sha": SHA})
    run(fake)
    assert fake.posts() == []


def test_an_annotated_tag_is_peeled_to_its_commit():
    fake = FakeGitHub(tag={"type": "tag", "sha": "c" * 40}, annotated={"c" * 40: {"type": "commit", "sha": SHA}})
    run(fake)
    assert fake.posts() == []


def test_a_tag_at_another_commit_fails_without_a_write():
    fake = FakeGitHub(tag={"type": "commit", "sha": OTHER})
    with pytest.raises(ValueError, match=f"{TAG} exists at {OTHER}"):
        run(fake)
    assert fake.posts() == []


@pytest.mark.parametrize("conclusion", ["failure", "cancelled", "timed_out", "action_required", "neutral", None])
def test_an_earlier_job_that_did_not_pass_stops_the_tag(conclusion):
    fake = FakeGitHub(jobs=[*PASSED, job("custom-release-after / later", conclusion)])
    with pytest.raises(ValueError, match="custom-release-after"):
        run(fake)
    assert fake.posts() == []
    assert not any("matching-refs" in " ".join(argv) for argv, _ in fake.calls)


def test_a_short_job_list_fails_closed():
    fake = FakeGitHub()
    real = fake.__call__

    def short(argv, token):
        out = real(argv, token)
        if any(a.startswith(JOBS_URL) for a in argv):
            data = json.loads(out)
            data["total_count"] += 1
            return json.dumps(data)
        return out

    with pytest.raises(ValueError, match="total_count"):
        create_tag.create_tag(TAG, SHA, repo=REPO, run_id="7", attempt="2", run=short)
    assert fake.posts() == []


def test_a_create_that_races_a_tag_at_the_same_commit_passes():
    fake = FakeGitHub(refuse_create=True)
    original = fake.__call__

    def racing(argv, token):
        if "POST" in argv:
            fake.tag = {"type": "commit", "sha": SHA}
        return original(argv, token)

    create_tag.create_tag(TAG, SHA, repo=REPO, run_id="7", attempt="2", run=racing)


def test_a_create_that_races_a_tag_at_another_commit_fails():
    fake = FakeGitHub(refuse_create=True)
    original = fake.__call__

    def racing(argv, token):
        if "POST" in argv:
            fake.tag = {"type": "commit", "sha": OTHER}
        return original(argv, token)

    with pytest.raises(ValueError, match=f"{TAG} exists at {OTHER}"):
        create_tag.create_tag(TAG, SHA, repo=REPO, run_id="7", attempt="2", run=racing)


def test_a_failed_create_with_no_tag_afterwards_fails():
    fake = FakeGitHub(refuse_create=True)
    with pytest.raises(ValueError, match="could not create"):
        run(fake)


@pytest.mark.parametrize(
    ("tag", "sha"),
    [("v3.0.0-rc.1", SHA), ("rc/v3.0.0-rc.1", SHA), ("v03.0.0", SHA), (TAG, "abc"), (TAG, SHA.upper())],
)
def test_only_a_stable_tag_and_a_full_commit_sha_are_accepted(tag, sha):
    fake = FakeGitHub()
    with pytest.raises(ValueError):
        run(fake, tag=tag, sha=sha)
    assert fake.calls == []


def test_main_exits_1_with_the_reason(monkeypatch, capsys):
    fake = FakeGitHub(tag={"type": "commit", "sha": OTHER})
    monkeypatch.setattr(create_tag, "gh", fake)
    argv = [TAG, SHA, "--repo", REPO, "--run-id", "7", "--run-attempt", "2"]
    assert create_tag.main(argv) == 1
    assert OTHER in capsys.readouterr().err
    fake = FakeGitHub()
    monkeypatch.setattr(create_tag, "gh", fake)
    assert create_tag.main(argv) == 0


@pytest.mark.parametrize("name", sorted(create_tag.REQUIRED_JOBS))
@pytest.mark.parametrize("state", ["missing", "skipped", "in_progress"])
def test_a_required_job_that_did_not_succeed_stops_the_tag(name, state):
    """host accepts a skipped test or build job, so the tag needs each prerequisite's success."""
    jobs = [j for j in PASSED if j["name"] != name]
    if state != "missing":
        jobs.append(job(name, "skipped" if state == "skipped" else None, status="completed" if state == "skipped" else state))
    fake = FakeGitHub(jobs=jobs)
    with pytest.raises(ValueError, match="did not succeed"):
        run(fake)
    assert fake.posts() == []


def test_the_required_job_names_are_the_names_the_workflows_give():
    """The run's job names come from release.yml, release-verified.yml and release-sign.yml."""
    from tests.workflow_files import load

    release = load("release.yml")["jobs"]
    verified = load("release-verified.yml")["jobs"]
    sign = load("release-sign.yml")["jobs"]
    names = {*(job_id for job_id, j in release.items() if "name" not in j and "uses" not in j)}
    names |= {f"custom-release-verified / {j['name']}" for j in verified.values() if "uses" not in j}
    names |= {f"custom-release-verified / {j['name']} / fetch" for j in verified.values() if "uses" in j}
    names |= {f"custom-release-sign / {j['name']}" for j in sign.values()}
    assert create_tag.REQUIRED_JOBS <= names
    assert sign["tag"]["name"] == create_tag.TAG_JOB
    # The tag needs every other job of release-sign.yml, the tap's signature check among them, to
    # succeed in the attempt the tag job runs in.
    assert {
        f"custom-release-sign / {j['name']}" for k, j in sign.items() if k != "tag"
    } <= create_tag.REQUIRED_JOBS
    (tag_env,) = [s["env"] for s in sign["tag"]["steps"] if "RUN_ATTEMPT" in s.get("env", {})]
    assert tag_env["RUN_ATTEMPT"] == "${{ github.run_attempt }}"
