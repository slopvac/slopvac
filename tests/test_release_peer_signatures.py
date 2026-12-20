"""`check-peer-gate --job-suffix`: `release.yml` publishes a stable release only after
`publish-pypi.yml` attached the wheel signatures to it.

The release is immutable once published, so a signature that arrives later is refused.
The wait reuses the peer-gate machinery (same runs, window and timeout), with one named
job in place of the gate and axe jobs. These tests reuse the fake API of
`test_release_peer_gate.py`.
"""

from __future__ import annotations

import pytest

from tests.test_release_peer_gate import (
    ARGV,
    Clock,
    FakeActions,
    check,
    gate,
    prov,
    run,
)

SIGNATURES_JOB = "Attach the stable wheel signatures"


def signatures(conclusion: str | None = "success", status: str = "completed") -> dict:
    return {"name": SIGNATURES_JOB, "status": status, "conclusion": conclusion}


def wait(api, clock: Clock | None = None, **kwargs) -> Clock:
    return check(api, clock, job_suffix=SIGNATURES_JOB, **kwargs)


def test_the_wait_passes_when_the_signatures_job_succeeded():
    api = FakeActions([run()], {101: [signatures()]})
    wait(api)
    assert api.job_reads == [101]


def test_the_wait_ignores_the_gate_jobs_it_does_not_name():
    api = FakeActions([run()], {101: [gate("failure"), signatures()]})
    wait(api)


def test_a_missing_peer_run_fails_after_the_wait():
    api = FakeActions([], {})
    with pytest.raises(ValueError, match="did not appear"):
        wait(api)


def test_a_finished_run_without_the_signatures_job_fails():
    api = FakeActions([run()], {101: [gate()]})
    with pytest.raises(ValueError, match="has no .*Attach the stable wheel signatures"):
        wait(api)


@pytest.mark.parametrize("conclusion", ["failure", "cancelled", "timed_out"])
def test_a_failed_signatures_job_fails(conclusion):
    api = FakeActions([run()], {101: [signatures(conclusion)]})
    with pytest.raises(ValueError, match="did not succeed"):
        wait(api)


def test_a_skipped_signatures_job_fails():
    api = FakeActions([run()], {101: [signatures("skipped")]})
    with pytest.raises(ValueError, match="did not succeed"):
        wait(api)


def test_a_signatures_job_still_running_is_waited_for():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [signatures(None, "in_progress")]

    def finish(polls: int) -> None:
        if polls == 2:
            api.jobs[101] = [signatures()]

    clock = wait(api, Clock(finish))
    assert len(clock.sleeps) == 2


def test_a_signatures_job_that_never_finishes_times_out():
    api = FakeActions([run(status="in_progress", conclusion=None)])
    api.jobs[101] = [signatures(None, "in_progress")]
    with pytest.raises(ValueError, match="did not finish within 60 seconds"):
        wait(api, wait_seconds=60)


def test_two_signature_jobs_in_one_run_fail():
    api = FakeActions([run()], {101: [signatures(), signatures()]})
    with pytest.raises(ValueError, match="2 .* jobs"):
        wait(api)


def test_an_empty_suffix_is_refused():
    with pytest.raises(ValueError, match="suffix"):
        check(FakeActions([run()], {101: [signatures()]}), job_suffix=" ")


def test_the_command_passes_the_suffix_on(monkeypatch, capsys):
    seen = []
    monkeypatch.setattr(prov, "check_peer_gate", lambda *a, **k: seen.append(k))
    assert prov.main([*ARGV, "--job-suffix", SIGNATURES_JOB]) == 0
    assert seen == [{"job_suffix": SIGNATURES_JOB}]
    assert SIGNATURES_JOB in capsys.readouterr().out
