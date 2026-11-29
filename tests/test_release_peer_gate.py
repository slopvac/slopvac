"""`release_provenance.py check-peer-gate`: a stable tag publishes only when the other
release workflow's gate job passed too.

The check reads the Actions API through the script's `Runner` seam, so these tests use
a fake API. It fails closed: it passes only when every matching push run of the peer
workflow, at this commit and from this repository, ran a gate job that concluded
`success`. Every other answer, including no answer, fails.
"""

from __future__ import annotations

import importlib.util
import json
import re
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance_peer", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
prov = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = prov
SPEC.loader.exec_module(prov)

REPO = "o/r"
TAG = "v3.0.0"
SHA = "a" * 40
PEER = "release.yml"
# The gate job's own name, from release-gate.yml. In a run's job list a reusable call
# shows as "<caller job name> / <job name>", and the caller name differs per workflow.
GATE_JOB = "Release gate (command items)"
MINUTE = 60


class Clock:
    """A clock that only moves when the check sleeps."""

    def __init__(self, on_sleep=None) -> None:
        self.now = 0.0
        self.sleeps: list[float] = []
        self.on_sleep = on_sleep

    def monotonic(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)
        self.now += seconds
        if self.on_sleep:
            self.on_sleep(len(self.sleeps))


class FakeActions:
    """A fake `gh api` for the two read endpoints the check may use.

    It returns every run it holds for a workflow whatever the query says, so the
    check must filter by itself. It records each call.
    """

    def __init__(self, runs=(), jobs=None, error: Exception | None = None) -> None:
        self.runs: list[dict] = list(runs)
        self.jobs: dict[int, list[dict]] = dict(jobs or {})
        self.earlier: dict[int, list[list[dict]]] = {}
        self.error = error
        self.calls: list[list[str]] = []
        self.job_reads: list[int] = []

    def __call__(self, argv):
        self.calls.append(list(argv))
        assert argv[0] == "gh" and argv[1] == "api" and len(argv) == 3, argv
        url = argv[2]
        assert url.startswith(f"repos/{REPO}/actions/"), url
        if self.error is not None:
            raise self.error
        runs = re.fullmatch(
            r"repos/[^/]+/[^/]+/actions/workflows/(?P<wf>[^/?]+)/runs\?(?P<q>.*)", url
        )
        if runs:
            assert runs["wf"] == PEER, url
            query = dict(part.split("=") for part in runs["q"].split("&"))
            page, per_page = int(query["page"]), int(query["per_page"])
            batch = self.runs[(page - 1) * per_page : page * per_page]
            return json.dumps({"workflow_runs": batch})
        jobs = re.fullmatch(
            r"repos/[^/]+/[^/]+/actions/runs/(?P<id>\d+)/jobs\?(?P<q>.*)", url
        )
        assert jobs, url
        run_id = int(jobs["id"])
        query = dict(part.split("=") for part in jobs["q"].split("&"))
        page, per_page = int(query["page"]), int(query["per_page"])
        if page == 1:
            self.job_reads.append(run_id)
        latest = self.jobs.get(run_id, [])
        # The API's default is the latest attempt only; `filter=all` adds the earlier ones.
        if query.get("filter", "latest") == "all":
            listed = [j for attempt in self.earlier.get(run_id, []) for j in attempt]
            listed += latest
        else:
            listed = latest
        return json.dumps({"jobs": listed[(page - 1) * per_page : page * per_page]})


def run(run_id: int = 101, **overrides) -> dict:
    base = {
        "id": run_id,
        "event": "push",
        "head_sha": SHA,
        "head_branch": TAG,
        "path": f".github/workflows/{PEER}",
        "status": "completed",
        "conclusion": "success",
        "head_repository": {"full_name": REPO},
    }
    return {**base, **overrides}


def gate(conclusion: str | None = "success", status: str = "completed", **o) -> dict:
    return {
        "name": f"release-gate / {GATE_JOB}",
        "status": status,
        "conclusion": conclusion,
        **o,
    }


def check(api, clock: Clock | None = None, **kwargs) -> Clock:
    clock = clock or Clock()
    prov.check_peer_gate(
        kwargs.pop("tag", TAG),
        kwargs.pop("repo", REPO),
        kwargs.pop("sha", SHA),
        kwargs.pop("workflow", PEER),
        api,
        sleep=clock.sleep,
        clock=clock.monotonic,
        **kwargs,
    )
    return clock


# --- pass ---------------------------------------------------------------------------


def test_the_check_passes_when_the_peer_gate_job_succeeded():
    api = FakeActions([run()], {101: [gate()]})
    check(api)
    assert api.job_reads == [101]


@pytest.mark.parametrize("caller_name", ["release-gate", "Release gate"])
def test_the_gate_job_is_found_under_either_callers_name(caller_name):
    job = {"name": f"{caller_name} / {GATE_JOB}", "status": "completed"}
    api = FakeActions([run()], {101: [{**job, "conclusion": "success"}]})
    check(api)


def test_other_jobs_of_the_peer_run_do_not_matter():
    other = {"name": "plan", "status": "completed", "conclusion": "failure"}
    api = FakeActions([run()], {101: [other, gate()]})
    check(api)


def other_jobs(count: int = 100) -> list[dict]:
    return [
        {"name": f"build {n}", "status": "completed", "conclusion": "success"}
        for n in range(count)
    ]


def test_a_gate_job_on_a_later_page_of_jobs_is_found():
    api = FakeActions([run()], {101: [*other_jobs(), gate()]})
    check(api)


def test_a_failed_gate_job_on_a_later_page_of_jobs_still_blocks():
    api = FakeActions([run()], {101: [*other_jobs(), gate("failure")]})
    with pytest.raises(ValueError, match="did not succeed"):
        check(api)


def test_a_successful_rerun_of_a_failed_gate_passes():
    api = FakeActions([run()], {101: [gate("success")]})
    api.earlier[101] = [[gate("failure")]]
    check(api)


def test_only_the_latest_attempt_is_read():
    api = FakeActions([run()], {101: [gate("success")]})
    api.earlier[101] = [[gate("failure")]]
    check(api)
    assert not any("filter=all" in argv[2] for argv in api.calls)


def test_a_gate_job_still_running_is_waited_for():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]

    def finish(polls: int) -> None:
        if polls == 2:
            api.jobs[101] = [gate("success")]

    clock = check(api, Clock(finish))
    assert len(clock.sleeps) == 2


def test_a_peer_run_that_appears_late_is_waited_for():
    api = FakeActions([], {101: [gate()]})

    def appear(polls: int) -> None:
        if polls == 3:
            api.runs.append(run())

    clock = check(api, Clock(appear))
    assert len(clock.sleeps) == 3


# --- fail closed --------------------------------------------------------------------


@pytest.mark.parametrize(
    "conclusion", ["failure", "cancelled", "skipped", "timed_out", "neutral", None]
)
def test_a_gate_job_that_did_not_succeed_blocks_at_once(conclusion):
    api = FakeActions([run()], {101: [gate(conclusion)]})
    clock = Clock()
    with pytest.raises(ValueError, match="did not succeed"):
        check(api, clock)
    assert clock.sleeps == []


@pytest.mark.parametrize(
    "name",
    [
        "plan",
        GATE_JOB,
        f"release-gate / {GATE_JOB} (extra)",
        f"release-gate {GATE_JOB}",
        f"release-gate / other / {GATE_JOB.lower()}",
    ],
)
def test_a_peer_run_without_the_gate_job_blocks(name):
    job = {"name": name, "status": "completed", "conclusion": "success"}
    api = FakeActions([run()], {101: [job]})
    with pytest.raises(ValueError, match="no release gate job"):
        check(api)


def test_a_peer_run_with_two_gate_jobs_blocks():
    api = FakeActions([run()], {101: [gate(), gate(name=f"other / {GATE_JOB}")]})
    with pytest.raises(ValueError, match="exactly one release gate job"):
        check(api)


def test_a_gate_job_that_never_finishes_blocks_when_the_wait_ends():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    with pytest.raises(ValueError, match="did not finish"):
        check(api)


@pytest.mark.parametrize(
    "stray",
    [
        run(event="workflow_dispatch"),
        run(event="pull_request"),
        run(head_sha="b" * 40),
        run(head_branch="main"),
        run(path=".github/workflows/publish-pypi.yml"),
        run(head_repository={"full_name": "fork/r"}),
        run(head_repository=None),
        run(head_repository={"full_name": "O/R"}),
    ],
    ids=[
        "dispatch",
        "pull-request",
        "other-commit",
        "other-ref",
        "other-workflow",
        "fork",
        "no-repository",
        "other-case",
    ],
)
def test_a_run_that_is_not_this_tag_push_run_never_counts(stray):
    # Its gate job succeeded, so the check could only pass by trusting it.
    api = FakeActions([stray], {101: [gate()]})
    with pytest.raises(ValueError, match="did not appear"):
        check(api)
    assert api.job_reads == []


def test_a_missing_peer_run_blocks_only_after_the_wait_cap():
    api = FakeActions([])
    clock = Clock()
    with pytest.raises(ValueError, match="did not appear"):
        check(api, clock)
    # Above the gate job's 90-minute timeout, and about two hours.
    assert 90 * MINUTE < clock.now <= 130 * MINUTE
    assert all(s > 0 for s in clock.sleeps)


@pytest.mark.parametrize(
    "error",
    [RuntimeError("HTTP 403: Resource not accessible"), RuntimeError("HTTP 404")],
)
def test_a_token_that_cannot_read_runs_blocks_at_once(error):
    clock = Clock()
    with pytest.raises(ValueError, match="cannot read"):
        check(FakeActions([run()], {101: [gate()]}, error=error), clock)
    assert clock.sleeps == []


def test_a_token_that_cannot_read_jobs_blocks_at_once():
    api = FakeActions([run()], {101: [gate()]})

    def deny_jobs(argv):
        if "/jobs" in argv[2]:
            raise RuntimeError("HTTP 403")
        return api(argv)

    clock = Clock()
    with pytest.raises(ValueError, match="cannot read"):
        prov.check_peer_gate(
            TAG, REPO, SHA, PEER, deny_jobs, sleep=clock.sleep, clock=clock.monotonic
        )
    assert clock.sleeps == []


def test_an_answer_that_is_not_json_blocks():
    with pytest.raises(ValueError, match="cannot read"):
        prov.check_peer_gate(
            TAG, REPO, SHA, PEER, lambda argv: "<html>", sleep=lambda s: None
        )


def test_every_matching_run_must_have_a_passed_gate():
    api = FakeActions([run(101), run(102)], {101: [gate()], 102: [gate("failure")]})
    with pytest.raises(ValueError, match="did not succeed"):
        check(api)


@pytest.mark.parametrize(
    "tag", ["rc/v3.0.0-rc.1", "v3.0", "v03.0.0", "main", "v3.0.0-rc.1"]
)
def test_only_a_stable_tag_is_checked(tag):
    api = FakeActions([run()], {101: [gate()]})
    with pytest.raises(ValueError, match="not a stable tag"):
        check(api, tag=tag)
    assert api.calls == []


@pytest.mark.parametrize(
    "workflow",
    ["", "../x.yml", "release.yml/runs", "release.yml?x=1", "a b.yml", "release"],
)
def test_the_peer_workflow_must_be_a_plain_workflow_file_name(workflow):
    api = FakeActions()
    with pytest.raises(ValueError, match="workflow"):
        check(api, workflow=workflow)
    assert api.calls == []


def test_the_check_only_reads():
    api = FakeActions([run()], {101: [gate()]})
    check(api)
    assert api.calls
    for argv in api.calls:
        assert argv[:2] == ["gh", "api"]
        assert len(argv) == 3  # no -X, -f or --method


# --- the command --------------------------------------------------------------------


def test_the_command_passes_its_arguments_to_the_check(monkeypatch):
    seen = []
    monkeypatch.setattr(prov, "check_peer_gate", lambda *a, **k: seen.append(a))
    argv = ["check-peer-gate", TAG, "--repo", REPO, "--sha", SHA, "--workflow", PEER]
    assert prov.main(argv) == 0
    assert seen == [(TAG, REPO, SHA, PEER)]


def test_the_command_exits_one_and_names_the_reason_when_the_check_fails(
    monkeypatch, capsys
):
    def refuse(*args, **kwargs):
        raise ValueError("the peer release gate did not succeed")

    monkeypatch.setattr(prov, "check_peer_gate", refuse)
    argv = ["check-peer-gate", TAG, "--repo", REPO, "--sha", SHA, "--workflow", PEER]
    assert prov.main(argv) == 1
    assert "did not succeed" in capsys.readouterr().err


@pytest.mark.parametrize("missing", ["--repo", "--sha", "--workflow"])
def test_the_command_requires_repo_sha_and_workflow(missing):
    args = {"--repo": REPO, "--sha": SHA, "--workflow": PEER}
    del args[missing]
    argv = ["check-peer-gate", TAG, *(x for kv in args.items() for x in kv)]
    with pytest.raises(SystemExit) as exit_info:
        prov.main(argv)
    assert exit_info.value.code == 2
