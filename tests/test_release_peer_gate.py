"""`release_provenance.py check-peer-gate`: a stable tag publishes only when the other
release workflow's gate job passed for the same tag push.

The check reads the Actions API through the script's `Runner` seam, so these tests use
a fake API. It fails closed: it passes only when every peer run created in this push's
window (this run's own creation time minus a small skew) ran a gate job that concluded
`success`. Older runs are ignored, passed or failed. Every other answer, including no
answer and an answer that cannot be trusted as complete, fails.
"""

from __future__ import annotations

import importlib.util
import json
import re
import sys
from collections.abc import Callable
from datetime import UTC, datetime, timedelta
from pathlib import Path

import pytest

from tests.test_release_gate_workflow import load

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
OWN_RUN_ID = "555"
OWN_START = datetime(2026, 11, 29, 3, 0, 0, tzinfo=UTC)
OWN_WORKFLOW = "publish-pypi.yml"
WINDOW = prov.PEER_WINDOW_SECONDS
BASE_OWN = {
    "head_sha": SHA,
    "event": "push",
    "path": f".github/workflows/{OWN_WORKFLOW}",
}
# The gate job's own name, from release-gate.yml. In a run's job list a reusable call
# shows as "<caller job name> / <job name>", and the caller name differs per workflow.
GATE_JOB = "Release gate (command items)"
# The axe job of a11y.yml, reached through release-gate.yml's `a11y` job, so a run lists
# it as "<caller job name> / HTML report accessibility / <this name>".
AXE_JOB = "axe-core on the HTML report"
# The TypeScript SDK referee job of ts-sdk-referee.yml, reached through release-gate.yml's
# `ts-sdk-referee` job.
REFEREE_JOB = "Referee the TypeScript examples"
MINUTE = 60
PER_PAGE = prov.PER_PAGE


def iso(moment: datetime) -> str:
    return moment.strftime("%Y-%m-%dT%H:%M:%SZ")


class Clock:
    """A clock that only moves when the check sleeps or a test advances it."""

    def __init__(self, on_sleep=None) -> None:
        self.now = 0.0
        self.sleeps: list[float] = []
        self.on_sleep = on_sleep

    def monotonic(self) -> float:
        return self.now

    def advance(self, seconds: float) -> None:
        self.now += seconds

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)
        self.now += seconds
        if self.on_sleep:
            self.on_sleep(len(self.sleeps))


class FakeActions:
    """A fake `gh api` for the three read endpoints the check may use.

    It returns every run it holds for a workflow whatever the query says, so the check
    must filter by itself. It pages like the API and reports `total_count`. It records
    each call and the timeout the check gave it.
    """

    def __init__(self, runs=(), jobs=None, error: Exception | None = None) -> None:
        self.runs: list[dict] = list(runs)
        self.jobs: dict[int, list[dict]] = dict(jobs or {})
        self.own: dict[int, dict] = {
            int(OWN_RUN_ID): {
                **BASE_OWN,
                "id": int(OWN_RUN_ID),
                "created_at": iso(OWN_START),
            }
        }
        # The push runs of this run's own workflow, as the API lists them.
        self.own_runs: list[dict] = [own_run()]
        self.earlier: dict[int, list[list[dict]]] = {}
        self.error = error
        self.total_runs: int | None = None
        self.extra_run_fields: dict = {}
        self.on_call: Callable[[str], None] | None = None
        self.calls: list[list[str]] = []
        self.timeouts: list[float | None] = []
        self.job_reads: list[int] = []
        # Every run's job list also gets this axe job at read time, so a test about the
        # gate job alone stays about it. Set it to None to leave the job out.
        self.axe: dict | None = axe_job()
        # The same for the TypeScript SDK referee job.
        self.referee: dict | None = referee_job()

    def __call__(self, argv, timeout=None):
        self.calls.append(list(argv))
        self.timeouts.append(timeout)
        assert argv[0] == "gh" and argv[1] == "api" and len(argv) == 3, argv
        assert timeout is not None and timeout > 0, timeout
        url = argv[2]
        assert url.startswith(f"repos/{REPO}/actions/"), url
        if self.on_call:
            self.on_call(url)
        if self.error is not None:
            raise self.error
        own = re.fullmatch(r"repos/[^/]+/[^/]+/actions/runs/(?P<id>\d+)", url)
        if own:
            record = self.own.get(int(own["id"]))
            if record is None:
                raise RuntimeError("HTTP 404")
            return json.dumps(record)
        runs = re.fullmatch(
            r"repos/[^/]+/[^/]+/actions/workflows/(?P<wf>[^/?]+)/runs\?(?P<q>.*)", url
        )
        if runs:
            assert runs["wf"] in (PEER, OWN_WORKFLOW), url
            source = self.runs if runs["wf"] == PEER else self.own_runs
            query = dict(part.split("=") for part in runs["q"].split("&"))
            page, per_page = int(query["page"]), int(query["per_page"])
            total = len(source)
            if self.total_runs is not None and runs["wf"] == PEER:
                total = self.total_runs
            body = {
                "total_count": total,
                "workflow_runs": source[(page - 1) * per_page : page * per_page],
                **self.extra_run_fields,
            }
            return json.dumps(body)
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
        if latest:
            latest = [*latest, *(job for job in (self.axe, self.referee) if job is not None)]
        # The API's default is the latest attempt only; `filter=all` adds the earlier ones.
        if query.get("filter", "latest") == "all":
            listed = [j for attempt in self.earlier.get(run_id, []) for j in attempt]
            listed += latest
        else:
            listed = latest
        listed = [{"id": n, **job} for n, job in enumerate(listed, start=1)]
        return json.dumps(
            {
                "total_count": len(listed),
                "jobs": listed[(page - 1) * per_page : page * per_page],
            }
        )


def run(run_id: int = 101, **overrides) -> dict:
    base = {
        "id": run_id,
        "event": "push",
        "head_sha": SHA,
        "head_branch": TAG,
        "path": f".github/workflows/{PEER}",
        "status": "completed",
        "conclusion": "success",
        "created_at": iso(OWN_START + timedelta(seconds=5)),
        "head_repository": {"full_name": REPO},
    }
    return {**base, **overrides}


def own_run(run_id: int = int(OWN_RUN_ID), **overrides) -> dict:
    """A push run of this run's own workflow (publish-pypi.yml)."""
    base = {
        "id": run_id,
        "event": "push",
        "head_sha": SHA,
        "head_branch": TAG,
        "path": f".github/workflows/{OWN_WORKFLOW}",
        "status": "in_progress",
        "conclusion": None,
        "created_at": iso(OWN_START),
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


def axe_job(conclusion: str | None = "success", status: str = "completed", **o) -> dict:
    return {
        "name": f"release-gate / HTML report accessibility / {AXE_JOB}",
        "status": status,
        "conclusion": conclusion,
        **o,
    }


def referee_job(
    conclusion: str | None = "success", status: str = "completed", **o
) -> dict:
    return {
        "name": f"release-gate / TypeScript SDK referee / {REFEREE_JOB}",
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
        kwargs.pop("own_workflow", OWN_WORKFLOW),
        kwargs.pop("run_id", OWN_RUN_ID),
        api,
        sleep=clock.sleep,
        clock=clock.monotonic,
        **kwargs,
    )
    return clock


def other_jobs(count: int = PER_PAGE) -> list[dict]:
    return [
        {"name": f"build {n}", "status": "completed", "conclusion": "success"}
        for n in range(count)
    ]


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


def test_a_gate_job_on_a_later_page_of_jobs_is_found():
    api = FakeActions([run()], {101: [*other_jobs(), gate()]})
    check(api)


def test_a_failed_gate_job_on_a_later_page_of_jobs_still_blocks():
    api = FakeActions([run()], {101: [*other_jobs(), gate("failure")]})
    with pytest.raises(ValueError, match="did not succeed"):
        check(api)


def test_a_peer_run_on_a_later_page_of_runs_is_found():
    strays = [run(1000 + n, head_sha="b" * 40) for n in range(PER_PAGE)]
    api = FakeActions([*strays, run()], {101: [gate()]})
    check(api)


def test_a_successful_rerun_of_a_failed_gate_passes():
    api = FakeActions([run()], {101: [gate("success")]})
    api.earlier[101] = [[gate("failure")]]
    check(api)


def test_a_gate_job_still_running_is_waited_for():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]

    def finish(polls: int) -> None:
        if polls == 2:
            api.jobs[101] = [gate("success")]

    clock = check(api, Clock(finish))
    assert len(clock.sleeps) == 2


def test_a_run_listed_before_its_gate_job_exists_is_waited_for():
    api = FakeActions([run(status="in_progress", conclusion=None)], {101: []})

    def list_the_gate(polls: int) -> None:
        if polls == 2:
            api.jobs[101] = [gate("success")]

    clock = check(api, Clock(list_the_gate))
    assert len(clock.sleeps) == 2


def test_a_peer_run_that_appears_late_is_waited_for():
    api = FakeActions([], {101: [gate()]})

    def appear(polls: int) -> None:
        if polls == 3:
            api.runs.append(run())

    clock = check(api, Clock(appear))
    assert len(clock.sleeps) == 3


# --- the window: this push, not an older one ----------------------------------------


def test_an_older_green_run_alone_never_passes():
    old = run(created_at=iso(OWN_START - timedelta(days=2)))
    api = FakeActions([old], {101: [gate()]})
    with pytest.raises(ValueError, match="did not appear"):
        check(api)
    assert api.job_reads == []


def test_an_older_failed_run_does_not_block_a_new_green_run():
    old = run(101, created_at=iso(OWN_START - timedelta(days=2)))
    new = run(102)
    api = FakeActions([old, new], {101: [gate("failure")], 102: [gate()]})
    assert outcome(api) == "passed"
    assert api.job_reads == [102]


@pytest.mark.parametrize("offset", [-WINDOW, WINDOW], ids=["before", "after"])
def test_a_run_created_exactly_at_the_edge_of_the_window_counts(offset):
    edge = run(created_at=iso(OWN_START + timedelta(seconds=offset)))
    check(FakeActions([edge], {101: [gate()]}))


def test_a_run_created_a_second_before_the_window_does_not_count():
    early = run(created_at=iso(OWN_START - timedelta(seconds=WINDOW + 1)))
    api = FakeActions([early], {101: [gate()]})
    with pytest.raises(ValueError, match="did not appear"):
        check(api)


def test_a_run_created_after_the_window_does_not_count():
    late = run(created_at=iso(OWN_START + timedelta(minutes=11)))
    api = FakeActions([late], {101: [gate()]})
    with pytest.raises(ValueError, match="did not appear"):
        check(api)


def test_a_peer_run_created_nine_minutes_after_the_anchor_counts():
    late = run(created_at=iso(OWN_START + timedelta(minutes=9)))
    check(FakeActions([late], {101: [gate()]}))


def outcome(api, clock: Clock | None = None, **kwargs) -> str:
    """ "passed", or the reason the check refused, so a wrong refusal fails an assert."""
    try:
        check(api, clock, **kwargs)
    except ValueError as err:
        return str(err)
    return "passed"


def test_a_rerun_of_this_run_keeps_the_window_it_was_created_in():
    """A rerun keeps the run id and `created_at`; only `run_attempt` and
    `run_started_at` change. The check must bind to `created_at`, so the peer run that
    started with this push still counts hours into the rerun.
    """
    api = FakeActions([run()], {101: [gate("success")]})
    api.earlier[101] = [[gate("failure")]]
    api.own[int(OWN_RUN_ID)] = {
        **api.own[int(OWN_RUN_ID)],
        "run_attempt": 2,
        "run_started_at": iso(OWN_START + timedelta(hours=3)),
    }
    assert outcome(api) == "passed"


# --- two pushes of one tag and commit are refused -----------------------------------


def two_pushes(workflow: str, first: int, second: int) -> str:
    return (
        f"two push runs of {TAG} at {SHA} within 10 minutes ({workflow}): runs "
        f"{first} and {second}; the tag rulesets should prevent this, and this check "
        "cannot pass while both runs exist"
    )


OWN_TWO = two_pushes(OWN_WORKFLOW, 555, 556)
PEER_TWO = two_pushes(PEER, 101, 102)


def test_two_peer_runs_in_the_window_are_refused():
    api = FakeActions([run(101), run(102)], {101: [gate()], 102: [gate()]})
    assert outcome(api) == PEER_TWO


def test_a_second_run_of_this_workflow_in_the_window_is_refused():
    second = own_run(556, created_at=iso(OWN_START + timedelta(seconds=30)))
    api = FakeActions([run()], {101: [gate()]})
    api.own_runs = [own_run(), second]
    assert outcome(api) == OWN_TWO


def test_an_old_green_peer_run_with_a_second_own_run_in_the_window_is_refused():
    # The tag was pushed twice a minute apart. The first push's peer gate passed.
    old_peer = run(created_at=iso(OWN_START - timedelta(seconds=60)))
    second = own_run(556, created_at=iso(OWN_START - timedelta(seconds=60)))
    api = FakeActions([old_peer], {101: [gate()]})
    api.own_runs = [own_run(), second]
    assert outcome(api) == OWN_TWO


def test_a_second_own_run_outside_the_window_is_ignored():
    earlier = own_run(556, created_at=iso(OWN_START - timedelta(hours=2)))
    api = FakeActions([run()], {101: [gate()]})
    api.own_runs = [earlier, own_run()]
    assert outcome(api) == "passed"


def test_this_run_must_be_among_the_push_runs_of_its_workflow():
    api = FakeActions([run()], {101: [gate()]})
    api.own_runs = [own_run(999)]
    with pytest.raises(ValueError, match="not among the push runs"):
        check(api)


def test_a_second_own_run_that_appears_during_the_wait_is_refused():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]

    def push_again(polls: int) -> None:
        if polls == 2:
            api.own_runs.append(
                own_run(556, created_at=iso(OWN_START + timedelta(seconds=90)))
            )
            api.jobs[101] = [gate("success")]

    assert outcome(api, Clock(push_again)) == OWN_TWO


def test_a_second_peer_run_that_appears_during_the_wait_is_refused():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]

    def push_again(polls: int) -> None:
        if polls == 2:
            api.runs.append(run(102, created_at=iso(OWN_START + timedelta(seconds=90))))
            api.jobs[101] = [gate("success")]
            api.jobs[102] = [gate("success")]

    assert outcome(api, Clock(push_again)) == PEER_TWO


def test_a_second_own_run_that_appears_only_at_the_last_read_is_refused():
    """The runs are listed on every poll, so a run that shows up after the last poll but
    before the check accepts is caught only by the read right before accepting. The
    second run appears when the gate job is read, which happens after the last poll."""
    api = FakeActions([run()], {101: [gate()]})

    def push_again(url: str) -> None:
        if "/jobs" in url and len(api.own_runs) == 1:
            api.own_runs.append(
                own_run(556, created_at=iso(OWN_START + timedelta(seconds=90)))
            )

    api.on_call = push_again
    assert outcome(api) == OWN_TWO


def test_a_second_peer_run_that_appears_only_at_the_last_read_is_refused():
    api = FakeActions([run()], {101: [gate()], 102: [gate()]})

    def push_again(url: str) -> None:
        if "/jobs" in url and len(api.runs) == 1:
            api.runs.append(run(102, created_at=iso(OWN_START + timedelta(seconds=90))))

    api.on_call = push_again
    assert outcome(api) == PEER_TWO


def test_a_peer_run_that_changes_at_the_last_read_tells_the_maintainer_to_rerun_the_job():
    """A rerun keeps the run id and creation time, so rerunning the provenance job is the
    advice that works."""
    api = FakeActions([run()], {101: [gate()], 102: [gate()]})

    def swap(url: str) -> None:
        if "/jobs" in url and api.runs[0]["id"] == 101:
            api.runs = [run(102)]

    api.on_call = swap
    assert outcome(api) == (
        f"the push runs of {PEER} for {TAG} at {SHA} changed while the check ran; "
        f"rerun the provenance job of {OWN_WORKFLOW}"
    )


# --- a manual dispatch anchors on the push it publishes ------------------------------


def dispatch(api: FakeActions, push_runs: list[dict], hours: float = 1) -> None:
    api.own[int(OWN_RUN_ID)] = {
        **BASE_OWN,
        "id": int(OWN_RUN_ID),
        "event": "workflow_dispatch",
        "created_at": iso(OWN_START + timedelta(hours=hours)),
    }
    api.own_runs = push_runs


def test_a_dispatch_an_hour_after_the_push_passes_on_that_pushs_peer_gate():
    api = FakeActions([run()], {101: [gate()]})
    dispatch(api, [own_run(600)])
    assert outcome(api) == "passed"


def test_a_dispatch_is_never_counted_as_a_push():
    api = FakeActions([run()], {101: [gate()]})
    dispatch(api, [own_run(600), own_run(555, event="workflow_dispatch")])
    assert outcome(api) == "passed"


def test_a_dispatch_without_a_push_run_is_refused():
    api = FakeActions([run()], {101: [gate()]})
    dispatch(api, [])
    with pytest.raises(ValueError, match="to anchor this dispatch"):
        check(api)


PUSHED_TWICE = r"was pushed more than once; rerun the push run of publish-pypi.yml"


@pytest.mark.parametrize(
    "seconds_apart", [60, 3 * 24 * 3600], ids=["in-the-window", "days-apart"]
)
def test_a_dispatch_with_two_push_runs_in_history_is_refused(seconds_apart):
    api = FakeActions([run()], {101: [gate()]})
    older = own_run(600, created_at=iso(OWN_START - timedelta(seconds=seconds_apart)))
    dispatch(api, [older, own_run(601)])
    with pytest.raises(ValueError, match=PUSHED_TWICE):
        check(api)
    assert api.job_reads == []


def test_a_dispatch_is_refused_when_a_second_push_run_appears_while_it_waits():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    dispatch(api, [own_run(600)])

    def push_again(polls: int) -> None:
        if polls == 2:
            api.own_runs.append(
                own_run(601, created_at=iso(OWN_START + timedelta(days=1)))
            )
            api.jobs[101] = [gate("success")]

    with pytest.raises(ValueError, match=PUSHED_TWICE):
        check(api, Clock(push_again))


# --- a dispatch stays pinned to the push run it first anchored on ---------------------

PINNED = r"push run of publish-pypi.yml .* changed or is gone"


def test_a_dispatch_whose_anchor_push_run_stays_the_same_is_accepted():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    dispatch(api, [own_run(600)])

    def finish(polls: int) -> None:
        if polls == 2:
            api.jobs[101] = [gate("success")]

    clock = Clock(finish)
    assert outcome(api, clock) == "passed"
    assert len(clock.sleeps) == 2


def test_a_dispatch_is_refused_when_its_anchor_push_run_is_replaced_between_polls():
    # The count stays at one, and the replacing run has the same creation time, so only
    # the id tells the two runs apart.
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    dispatch(api, [own_run(600)])

    def replace(polls: int) -> None:
        if polls == 2:
            api.own_runs = [own_run(601)]
            api.jobs[101] = [gate("success")]

    with pytest.raises(ValueError, match=PINNED):
        check(api, Clock(replace))


def test_a_dispatch_is_refused_when_its_anchor_push_run_disappears_between_polls():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    dispatch(api, [own_run(600)])

    def delete(polls: int) -> None:
        if polls == 2:
            api.own_runs = []
            api.jobs[101] = [gate("success")]

    with pytest.raises(ValueError, match=PINNED):
        check(api, Clock(delete))


def test_a_dispatch_is_refused_when_its_anchor_push_run_is_replaced_at_the_last_read():
    api = FakeActions([run()], {101: [gate()]})
    dispatch(api, [own_run(600)])

    def replace(url: str) -> None:
        if "/jobs" in url:
            api.own_runs = [own_run(601)]

    api.on_call = replace
    assert re.search(PINNED, outcome(api))


@pytest.mark.parametrize("event", ["schedule", "pull_request", "release", None])
def test_a_run_started_by_another_event_is_refused(event):
    api = FakeActions([run()], {101: [gate()]})
    api.own[int(OWN_RUN_ID)] = {**api.own[int(OWN_RUN_ID)], "event": event}
    with pytest.raises(ValueError, match="started by"):
        check(api)


def test_a_run_of_another_workflow_is_refused():
    api = FakeActions([run()], {101: [gate()]})
    api.own[int(OWN_RUN_ID)] = {
        **api.own[int(OWN_RUN_ID)],
        "path": ".github/workflows/other.yml",
    }
    with pytest.raises(ValueError, match="not a run of"):
        check(api)


@pytest.mark.parametrize("created", [None, "", "yesterday", "2026-11-29T03:00:00"])
def test_a_peer_run_without_a_readable_start_time_blocks(created):
    api = FakeActions([run(created_at=created)], {101: [gate()]})
    with pytest.raises(ValueError, match="start time"):
        check(api)


@pytest.mark.parametrize(
    "own",
    [
        {},
        {**BASE_OWN},
        {**BASE_OWN, "created_at": "yesterday"},
        {**BASE_OWN, "created_at": 20261129},
        {**BASE_OWN, "head_sha": "b" * 40, "created_at": iso(OWN_START)},
    ],
    ids=["empty", "no-start", "bad-start", "number", "other-commit"],
)
def test_a_run_whose_own_record_cannot_be_trusted_blocks_at_once(own):
    api = FakeActions([run()], {101: [gate()]})
    api.own[int(OWN_RUN_ID)] = own
    clock = Clock()
    with pytest.raises(ValueError, match="cannot read"):
        check(api, clock)
    assert clock.sleeps == [] and api.job_reads == []


@pytest.mark.parametrize("run_id", ["", "12a", "../1", "-1", " 5", "5\n6"])
def test_the_own_run_id_must_be_digits(run_id):
    api = FakeActions([run()], {101: [gate()]})
    with pytest.raises(ValueError, match="digits"):
        check(api, run_id=run_id)
    assert api.calls == []


def test_an_unknown_own_run_blocks():
    api = FakeActions([run()], {101: [gate()]})
    with pytest.raises(ValueError, match="cannot read this run"):
        check(api, run_id="999")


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
def test_a_finished_peer_run_without_the_gate_job_blocks(name):
    job = {"name": name, "status": "completed", "conclusion": "success"}
    api = FakeActions([run()], {101: [job]})
    with pytest.raises(ValueError, match="no release gate job"):
        check(api)


def test_the_axe_job_names_are_the_ones_the_check_looks_for():
    caller = load("release-gate.yml")["jobs"]["a11y"]
    assert caller["uses"] == "./.github/workflows/a11y.yml"
    axe = load("a11y.yml")["jobs"]["a11y"]
    assert f"x / {caller['name']} / {axe['name']}".endswith(prov.AXE_JOB_SUFFIX)


@pytest.mark.parametrize("conclusion", ["failure", "cancelled", "skipped", None])
def test_a_failed_peer_axe_job_blocks_even_when_the_gate_job_succeeded(conclusion):
    api = FakeActions([run()], {101: [gate()]})
    api.axe = axe_job(conclusion)
    clock = Clock()
    with pytest.raises(ValueError, match="axe.*did not succeed"):
        check(api, clock)
    assert clock.sleeps == []


def test_a_finished_peer_run_without_the_axe_job_blocks():
    api = FakeActions([run()], {101: [gate()]})
    api.axe = None
    with pytest.raises(ValueError, match="no axe job"):
        check(api)


def test_a_peer_axe_job_still_running_is_waited_for():
    api = FakeActions([run()], {101: [gate()]})
    api.axe = axe_job(None, "in_progress")

    def finish(polls: int) -> None:
        api.axe = axe_job()

    clock = Clock(on_sleep=finish)
    check(api, clock)
    assert len(clock.sleeps) == 1


def test_the_referee_job_names_are_the_ones_the_check_looks_for():
    caller = load("release-gate.yml")["jobs"]["ts-sdk-referee"]
    assert caller["uses"] == "./.github/workflows/ts-sdk-referee.yml"
    (referee,) = load("ts-sdk-referee.yml")["jobs"].values()
    name = f"x / {caller['name']} / {referee['name']}"
    assert name.endswith(prov.REFEREE_JOB_SUFFIX)


def test_a_call_that_skips_the_referee_waits_for_the_peers_referee_instead():
    # release.yml names publish-pypi.yml as its peer, so its call skips the referee; its
    # `peer-gate` job then runs the check with its default job set, which holds the peer's
    # referee job.
    jobs = load("release-gate.yml")["jobs"]
    assert "inputs.peer-workflow" in jobs["ts-sdk-referee"]["if"]
    assert jobs["peer-gate"]["if"] == "inputs.peer-workflow != ''"
    (wait,) = [s for s in jobs["peer-gate"]["steps"] if "check-peer-gate" in s.get("run", "")]
    assert "--job-suffix" not in wait["run"]
    (referee,) = load("ts-sdk-referee.yml")["jobs"].values()
    listed = f"release-gate / {jobs['ts-sdk-referee']['name']} / {referee['name']}"
    assert [s for s, _ in prov.PEER_GATE_JOBS if listed.endswith(s)] == [prov.REFEREE_JOB_SUFFIX]


@pytest.mark.parametrize("conclusion", ["failure", "cancelled", "skipped", None])
def test_a_failed_peer_referee_blocks_even_when_the_gate_and_axe_succeeded(conclusion):
    # Release.yml signs and hosts the dist only after this check, so a referee that did not
    # succeed on the same tag push stops both before they start.
    api = FakeActions([run()], {101: [gate()]})
    api.referee = referee_job(conclusion)
    clock = Clock()
    with pytest.raises(ValueError, match="TypeScript SDK referee.*did not succeed"):
        check(api, clock)
    assert clock.sleeps == []


def test_a_finished_peer_run_without_the_referee_job_blocks():
    api = FakeActions([run()], {101: [gate()]})
    api.referee = None
    with pytest.raises(ValueError, match="no TypeScript SDK referee job"):
        check(api)


def test_a_peer_referee_still_running_is_waited_for():
    api = FakeActions([run()], {101: [gate()]})
    api.referee = referee_job(None, "in_progress")

    def finish(polls: int) -> None:
        api.referee = referee_job()

    clock = Clock(on_sleep=finish)
    check(api, clock)
    assert len(clock.sleeps) == 1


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


def test_a_success_that_arrives_after_the_wait_cap_is_refused():
    api = FakeActions([run()], {101: [gate()]})
    clock = Clock()
    # Reading the jobs takes longer than the whole wait.
    api.on_call = lambda url: clock.advance(61) if "/jobs" in url else None
    with pytest.raises(ValueError, match="did not finish"):
        check(api, clock, wait_seconds=60)


def test_a_final_read_that_runs_past_the_wait_cap_is_refused_as_late():
    """The poll that saw the gate pass is inside the budget. The last read before the
    check accepts starts inside it too, and its own call moves the clock past the cap.
    No later call would notice, so the check itself must refuse."""
    api = FakeActions([run()], {101: [gate()]})
    clock = Clock()
    peer_lists: list[str] = []

    def slow_final_read(url: str) -> None:
        if f"/workflows/{PEER}/runs" in url:
            peer_lists.append(url)
            # The poll read the list once, so the second read is the final one.
            if len(peer_lists) == 2:
                clock.advance(61)

    api.on_call = slow_final_read
    assert outcome(api, clock, wait_seconds=60) == (
        f"the release gate of {PEER} did not finish within 60 seconds"
    )
    assert len(peer_lists) == 2


def test_every_call_carries_a_timeout_that_shrinks_with_the_wait():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [gate(None, "in_progress")]
    clock = Clock()
    with pytest.raises(ValueError, match="did not finish"):
        check(api, clock, wait_seconds=300)
    timeouts = [t for t in api.timeouts if t is not None]
    assert len(timeouts) == len(api.timeouts)
    assert timeouts[0] <= 300
    assert all(0 < t <= 300 for t in timeouts)
    assert timeouts == sorted(timeouts, reverse=True)
    assert timeouts[-1] < timeouts[0]


@pytest.mark.parametrize(
    "error",
    [RuntimeError("HTTP 403: Resource not accessible"), RuntimeError("HTTP 404")],
)
def test_a_token_that_cannot_read_runs_blocks_at_once(error):
    clock = Clock()
    with pytest.raises(ValueError, match="cannot read"):
        check(FakeActions([run()], {101: [gate()]}, error=error), clock)
    assert clock.sleeps == []


def test_a_call_that_times_out_blocks():
    api = FakeActions([run()], {101: [gate()]})
    api.on_call = lambda url: (_ for _ in ()).throw(RuntimeError("timed out after 5"))
    with pytest.raises(ValueError, match="cannot read"):
        check(api)


def test_a_token_that_cannot_read_jobs_blocks_at_once():
    api = FakeActions([run()], {101: [gate()]})

    def deny_jobs(argv, timeout=None):
        if "/jobs" in argv[2]:
            raise RuntimeError("HTTP 403")
        return api(argv, timeout)

    clock = Clock()
    prov_args = (TAG, REPO, SHA, PEER, OWN_WORKFLOW, OWN_RUN_ID, deny_jobs)
    with pytest.raises(ValueError, match="cannot read"):
        prov.check_peer_gate(*prov_args, sleep=clock.sleep, clock=clock.monotonic)
    assert clock.sleeps == []


def test_an_answer_that_is_not_json_blocks():
    with pytest.raises(ValueError, match="cannot read"):
        prov.check_peer_gate(
            TAG,
            REPO,
            SHA,
            PEER,
            OWN_WORKFLOW,
            OWN_RUN_ID,
            lambda argv, timeout=None: "<html>",
            sleep=lambda s: None,
        )


# --- a list that is not complete ----------------------------------------------------


def test_a_runs_page_shorter_than_its_total_blocks():
    api = FakeActions([run()], {101: [gate()]})
    api.total_runs = 5
    with pytest.raises(ValueError, match="total_count"):
        check(api)


def test_a_jobs_list_shorter_than_its_total_blocks():
    api = FakeActions([run()], {101: [gate()]})
    original = api.__call__

    def short(argv, timeout=None):
        text = original(argv, timeout)
        if "/jobs" not in argv[2]:
            return text
        body = json.loads(text)
        body["total_count"] = len(body["jobs"]) + 1
        return json.dumps(body)

    clock = Clock()
    with pytest.raises(ValueError, match="total_count"):
        prov.check_peer_gate(
            TAG,
            REPO,
            SHA,
            PEER,
            OWN_WORKFLOW,
            OWN_RUN_ID,
            short,
            sleep=clock.sleep,
            clock=clock.monotonic,
        )


def test_a_repeated_run_id_blocks():
    api = FakeActions([run(101), run(101)], {101: [gate()]})
    with pytest.raises(ValueError, match="repeated"):
        check(api)


def test_a_body_with_an_error_field_blocks_even_when_it_holds_the_list():
    api = FakeActions([run()], {101: [gate()]})
    api.extra_run_fields = {"message": "Server Error"}
    with pytest.raises(ValueError, match="error"):
        check(api)


def test_a_body_without_a_total_blocks():
    api = FakeActions([run()], {101: [gate()]})
    original = api.__call__

    def no_total(argv, timeout=None):
        text = original(argv, timeout)
        body = json.loads(text)
        body.pop("total_count", None)
        return json.dumps(body)

    clock = Clock()
    with pytest.raises(ValueError, match="total_count"):
        prov.check_peer_gate(
            TAG,
            REPO,
            SHA,
            PEER,
            OWN_WORKFLOW,
            OWN_RUN_ID,
            no_total,
            sleep=clock.sleep,
            clock=clock.monotonic,
        )


# --- arguments and reads ------------------------------------------------------------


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

ARGV = [
    "check-peer-gate",
    TAG,
    "--repo",
    REPO,
    "--sha",
    SHA,
    "--workflow",
    PEER,
    "--own-workflow",
    OWN_WORKFLOW,
    "--run-id",
    OWN_RUN_ID,
]


def test_the_command_passes_its_arguments_to_the_check(monkeypatch):
    seen = []
    monkeypatch.setattr(prov, "check_peer_gate", lambda *a, **k: seen.append(a))
    assert prov.main(ARGV) == 0
    assert seen == [(TAG, REPO, SHA, PEER, OWN_WORKFLOW, OWN_RUN_ID)]


def test_the_command_exits_one_and_names_the_reason_when_the_check_fails(
    monkeypatch, capsys
):
    def refuse(*args, **kwargs):
        raise ValueError("the peer release gate did not succeed")

    monkeypatch.setattr(prov, "check_peer_gate", refuse)
    assert prov.main(ARGV) == 1
    assert "did not succeed" in capsys.readouterr().err


@pytest.mark.parametrize(
    "missing", ["--repo", "--sha", "--workflow", "--own-workflow", "--run-id"]
)
def test_the_command_requires_every_option(missing):
    argv = list(ARGV)
    at = argv.index(missing)
    del argv[at : at + 2]
    with pytest.raises(SystemExit) as exit_info:
        prov.main(argv)
    assert exit_info.value.code == 2
