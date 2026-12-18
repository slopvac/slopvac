"""Artifact validation of job `comment` in reviewdog.yml (scripts/ci/fetch_reviewdog_artifacts.py)."""

from __future__ import annotations

import io
import sys
import time
import zipfile
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_PATH = ROOT / ".github" / "workflows" / "reviewdog.yml"
WORKFLOW = yaml.safe_load(WORKFLOW_PATH.read_text())
SCRIPT = "scripts/ci/fetch_reviewdog_artifacts.py"


def zip_bytes(members: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        for name, data in members.items():
            zf.writestr(name, data)
    return buf.getvalue()


def art(art_id: int, name: str, size: int = 100, expired: bool = False) -> dict:
    return {"id": art_id, "name": name, "size": size, "expired": expired}


@pytest.fixture
def fetch_mod():
    from scripts.ci import fetch_reviewdog_artifacts as mod

    return mod


def run_process(mod, tmp_path: Path, artifacts: list[dict], payloads: dict[int, bytes]):
    findings = tmp_path / f"findings{len(list(tmp_path.iterdir()))}"
    findings.mkdir()
    listing = {"total": len(artifacts), "artifacts": artifacts}
    taken = mod.process(listing, tmp_path, findings, 1_000_000, lambda i: payloads[i])
    return taken, findings


PROSE = zip_bytes({"pr-number": b"7", "findings.sarif": b"{}"})
SHELL = zip_bytes({"pr-number": b"7", "findings.checkstyle": b"<x/>"})
GOOD = {"reviewdog-prose": PROSE, "reviewdog-shellcheck": SHELL, "slopvac-findings": b""}


def test_unknown_artifacts_are_ignored_and_known_ones_processed(fetch_mod, tmp_path):
    arts = [
        art(1, "junit-linux-x64"),
        art(2, "reviewdog-prose"),
        art(3, "slopvac-codeclimate"),
        art(4, "reviewdog-shellcheck"),
        art(5, "slopvac-findings"),
    ]
    taken, findings = run_process(fetch_mod, tmp_path, arts, {2: PROSE, 4: SHELL})
    assert taken == ["reviewdog-prose", "reviewdog-shellcheck"]
    assert (findings / "reviewdog-prose" / "findings.sarif").read_bytes() == b"{}"
    assert (findings / "reviewdog-shellcheck" / "pr-number").read_bytes() == b"7"
    assert not (findings / "junit-linux-x64").exists()


@pytest.mark.parametrize(
    "name", ["reviewdog-prose", "reviewdog-shellcheck", "slopvac-findings"]
)
def test_a_duplicate_known_name_is_refused(fetch_mod, tmp_path, name):
    arts = [art(1, name), art(2, name)]
    with pytest.raises(fetch_mod.Rejected, match="duplicate"):
        run_process(fetch_mod, tmp_path, arts, {1: GOOD[name], 2: GOOD[name]})


def test_a_duplicate_unknown_name_is_not_an_error(fetch_mod, tmp_path):
    taken, _ = run_process(fetch_mod, tmp_path, [art(1, "junit"), art(2, "junit")], {})
    assert taken == []


def test_known_artifacts_stay_untrusted(fetch_mod, tmp_path):
    evil = zip_bytes({"pr-number": b"7", "../escape": b"x"})
    with pytest.raises(fetch_mod.Rejected, match="unexpected entries"):
        run_process(fetch_mod, tmp_path, [art(1, "reviewdog-prose")], {1: evil})
    with pytest.raises(fetch_mod.Rejected, match="size"):
        run_process(fetch_mod, tmp_path, [art(1, "reviewdog-shellcheck", size=0)], {})


def test_the_workflow_runs_the_script_and_inlines_no_python():
    comment = WORKFLOW["jobs"]["comment"]
    runs = [s.get("run", "") for s in comment["steps"]]
    assert any(SCRIPT in r for r in runs)
    assert not any("python3 - <<" in r for r in runs)
    assert comment["permissions"]["contents"] == "read"
    assert any(
        "actions/checkout" in s.get("uses", "") and SCRIPT in s["with"]["sparse-checkout"]
        for s in comment["steps"]
    )


def test_no_job_hides_failure():
    """Invariant, not a regression test: main already fails the run on a failed job."""
    for name, job in WORKFLOW["jobs"].items():
        assert "continue-on-error" not in job, name
        for step in job["steps"]:
            assert "continue-on-error" not in step, (name, step.get("name"))


def test_a_download_stops_reading_past_the_cap(fetch_mod):
    import io

    class Counting(io.BytesIO):
        reads = 0

        def read(self, n: int | None = -1) -> bytes:
            Counting.reads += 1
            return super().read(n)

    stream = Counting(b"x" * (65536 * 10))
    with pytest.raises(fetch_mod.Rejected, match="exceeds 100000 bytes"):
        fetch_mod.read_capped(stream, 100_000)
    assert Counting.reads == 2  # stops at the chunk that crosses the cap


def test_a_download_under_the_cap_is_read_whole(fetch_mod):
    import io

    assert fetch_mod.read_capped(io.BytesIO(b"abc"), 3) == b"abc"


def child(code: str) -> list[str]:
    return [sys.executable, "-c", code]


def test_a_stalled_download_is_killed_at_the_deadline(fetch_mod):
    stall = child(
        "import sys, time; sys.stdout.write('x'); sys.stdout.flush(); time.sleep(60)"
    )
    start = time.monotonic()
    with pytest.raises(fetch_mod.Rejected, match="timed out"):
        fetch_mod.download("o/r", 1, 1000, timeout=0.5, argv=stall)
    assert time.monotonic() - start < 10


def test_an_oversized_download_is_killed_before_it_is_read(fetch_mod):
    flood = child(
        "import sys, time; sys.stdout.write('x' * 5000); sys.stdout.flush(); time.sleep(60)"
    )
    with pytest.raises(fetch_mod.Rejected, match="exceeds 1000 bytes"):
        fetch_mod.download("o/r", 1, 1000, timeout=30, argv=flood)


def test_a_failed_download_is_refused(fetch_mod):
    with pytest.raises(fetch_mod.Rejected, match="download failed"):
        fetch_mod.download(
            "o/r", 1, 1000, argv=child("import sys; sys.stdout.write('x'); sys.exit(1)")
        )


def test_a_good_download_returns_its_bytes(fetch_mod):
    assert (
        fetch_mod.download(
            "o/r", 1, 1000, argv=child("import sys; sys.stdout.write('abc')")
        )
        == b"abc"
    )
