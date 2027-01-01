"""The merge queue's release build (release-build.yml): it reads what heavy.yml writes, its
packaged-binary step, run here on fake archives, applies the release product checks, and the
terminal `verdict` passes only when every other job succeeded and the release files were kept."""

from __future__ import annotations

import importlib.util
import io
import json
import os
import subprocess
import sys
import tarfile
from pathlib import Path
from typing import Any

import pytest

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
_SUITES_SPEC = importlib.util.spec_from_file_location(
    "heavy_suites", ROOT / "scripts" / "ci" / "heavy_suites.py"
)
assert _SUITES_SPEC is not None and _SUITES_SPEC.loader is not None
heavy_suites = importlib.util.module_from_spec(_SUITES_SPEC)
sys.modules[_SUITES_SPEC.name] = heavy_suites
_SUITES_SPEC.loader.exec_module(heavy_suites)


def test_the_suite_check_reads_the_heavy_tier_s_linux_x64_reports():
    # heavy.yml names each leg's JUnit artifact `junit-<leg>[-<part>of<parts>]`; the whole
    # suite runs on linux-x64 in every scope, split in two partitions.
    job = load("release-build.yml")["jobs"]["heavy-suites"]
    assert job["needs"] == "heavy"
    heavy = load("heavy.yml")
    rows = heavy["jobs"]["rust"]["strategy"]["matrix"]["include"]
    linux = [f"junit-linux-x64-{r['part']}of{r['parts']}" for r in rows if r["name"] == "linux-x64"]
    downloads = [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/download-artifact@")]
    assert sorted(s["with"]["name"] for s in downloads) == sorted(linux) == [
        "junit-linux-x64-1of2",
        "junit-linux-x64-2of2",
    ]
    assert {s["with"]["path"] for s in downloads} == {f"junit/{name}" for name in linux}
    # The script requires a report of each profile from each downloaded partition.
    assert list(heavy_suites.PARTITIONS) == linux
    (upload,) = [
        s
        for s in heavy["jobs"]["rust"]["steps"]
        if str(s.get("uses", "")).startswith("actions/upload-artifact@")
    ]
    assert upload["with"]["path"].split() == [
        f"target/nextest/{profile}/junit.xml" for profile in heavy_suites.PROFILES
    ]
    (check,) = [s for s in job["steps"] if "heavy_suites.py" in s.get("run", "")]
    assert check["run"] == "python3 scripts/ci/heavy_suites.py junit"
    assert "if" not in check


JOBS = load("release-build.yml")["jobs"]
OTHER_JOBS = sorted(set(JOBS) - {"verdict"})
# The `needs` context: each job's result and outputs.
Needs = dict[str, dict[str, Any]]


def passing_needs() -> Needs:
    """The `needs` context of a release build whose every job succeeded."""
    needs: Needs = {name: {"result": "success", "outputs": {}} for name in OTHER_JOBS}
    needs["release-gate"]["outputs"] = {"passed": "true"}
    needs["release-dist"]["outputs"] = {"artifact-id": "5"}
    return needs


def verdict(needs: Needs) -> int:
    """The exit code of the verdict's check for `needs`."""
    (step,) = JOBS["verdict"]["steps"]
    assert step["env"] == {"NEEDS": "${{ toJSON(needs) }}"}
    env = {"PATH": os.environ["PATH"], "NEEDS": json.dumps(needs)}
    return subprocess.run(["bash", "-c", step["run"]], env=env, check=False).returncode


def test_the_verdict_passes_a_release_build_whose_every_job_succeeded():
    assert verdict(passing_needs()) == 0


@pytest.mark.parametrize("job", OTHER_JOBS)
@pytest.mark.parametrize("result", ["skipped", "failure", "cancelled"])
def test_the_verdict_fails_when_any_job_did_not_succeed(job, result):
    # A candidate's skipped `archives` included: a stable version builds them too.
    needs = passing_needs()
    needs[job]["result"] = result
    assert verdict(needs) == 1


@pytest.mark.parametrize(
    ("job", "output"),
    [
        # A job inside release-gate.yml (axe, the TypeScript SDK referee) skipped: its call still
        # reports success, but the gate's own verdict did not pass.
        ("release-gate", "passed"),
        # release-dist succeeded without uploading the one artifact the tag reads.
        ("release-dist", "artifact-id"),
    ],
)
def test_the_verdict_fails_without_the_evidence_a_successful_call_does_not_give(job, output):
    needs = passing_needs()
    del needs[job]["outputs"][output]
    assert verdict(needs) == 1


def test_the_linux_archives_build_on_dist_s_own_runner_image():
    """A stable release ships these archives instead of a build of dist's own local job, so they
    keep that job's glibc floor: dist 0.34 builds every Linux target on Ubuntu 22.04 (glibc 2.35).
    A build on a newer image links newer glibc symbols and stops running on older systems."""
    legs = load("release-build.yml")["jobs"]["archives"]["strategy"]["matrix"]["include"]
    linux = {leg["target"]: leg["os"] for leg in legs if "linux" in leg["target"]}
    assert linux == {
        "x86_64-unknown-linux-gnu": "ubuntu-22.04",
        "aarch64-unknown-linux-gnu": "ubuntu-22.04-arm",
        "x86_64-unknown-linux-musl": "ubuntu-22.04",
    }


TARGET = "x86_64-unknown-linux-gnu"
OTHER_TARGET = "aarch64-apple-darwin"
PUBLISHED_RULE_URL = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"


def _packaged_binary_check() -> dict[str, Any]:
    """The one `archives` step that runs both product checks on the packaged binary."""
    steps = JOBS["archives"]["steps"]
    (step,) = [
        s
        for s in steps
        if "check_release_test_seams.py" in s.get("run", "")
        or "check_release_docs_base.py" in s.get("run", "")
    ]
    return step


def _fake_slopvac(url: str = PUBLISHED_RULE_URL, *, seam: bool = False, exit_code: int = 0) -> str:
    """A stand-in binary: it answers `explain <rule> --format json` with `url`."""
    return (
        "#!/usr/bin/env python3\n"
        + ("# SLOPVAC_TEST_SETUP_HOOK\n" if seam else "")
        + "import json, sys\n"
        + "assert sys.argv[1:] == ['explain', 'core:ai-residue.chat-leakage', '--format', 'json']\n"
        + f"print(json.dumps({{'url': {url!r}}}))\n"
        + f"sys.exit({exit_code})\n"
    )


#: The notices that the release checkout commits, which every archive must ship as is.
NOTICES = {"THIRD-PARTY-NOTICES": (ROOT / "crates/slopvac/THIRD-PARTY-NOTICES").read_text()}


def _pack(
    distrib: Path, target: str, members: dict[str, str], *, notices_member: str = ""
) -> Path:
    """Write `slopvac-<target>.tar.gz` as dist lays it out: every member under one top directory.
    ``notices_member`` adds THIRD-PARTY-NOTICES after them as a `hardlink` to a copy of the
    committed notices, or as a `duplicate` of a wrong file whose second member is the good one."""
    stage = distrib.parent / f"stage-{target}" / f"slopvac-{target}"
    stage.mkdir(parents=True)
    for name, text in members.items():
        path = stage / name
        path.write_text(text)
        path.chmod(0o755)
    archive = distrib / f"slopvac-{target}.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(stage, arcname=stage.name)
        good = NOTICES["THIRD-PARTY-NOTICES"].encode()
        notices = f"{stage.name}/THIRD-PARTY-NOTICES"
        if notices_member == "hardlink":
            _add_member(tar, f"{stage.name}/copy", good)
            link = tarfile.TarInfo(notices)
            link.type = tarfile.LNKTYPE
            link.linkname = f"{stage.name}/copy"
            tar.addfile(link)
        elif notices_member == "duplicate":
            _add_member(tar, notices, b"MIT only.\n")
            _add_member(tar, notices, good)
    return archive


def _add_member(tar: tarfile.TarFile, name: str, data: bytes) -> None:
    info = tarfile.TarInfo(name)
    info.size = len(data)
    info.mode = 0o644
    tar.addfile(info, io.BytesIO(data))


def _run_packaged_binary_check(tmp_path: Path) -> subprocess.CompletedProcess[str]:
    """Run the step as GitHub runs a `shell: bash` step, in a tree with the real check scripts."""
    (tmp_path / "scripts").symlink_to(ROOT / "scripts")
    (tmp_path / "runner").mkdir()
    env = {"PATH": os.environ["PATH"], "RUNNER_TEMP": str(tmp_path / "runner")}
    return subprocess.run(
        ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", _packaged_binary_check()["run"]],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.fixture
def distrib(tmp_path: Path) -> Path:
    path = tmp_path / "target" / "distrib"
    path.mkdir(parents=True)
    return path


def test_the_packaged_binary_check_passes_the_binary_in_a_good_archive(tmp_path, distrib):
    """No test seam (check_release_test_seams.py) and rule links to the published docs
    (check_release_docs_base.py), both on the binary inside the archive."""
    _pack(distrib, TARGET, {"slopvac": _fake_slopvac(), "README.md": "slopvac\n"} | NOTICES)
    done = _run_packaged_binary_check(tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr
    seams, docs = [line for line in done.stdout.splitlines() if f"slopvac-{TARGET}/slopvac" in line]
    assert seams.endswith(": no test seam")
    assert docs.endswith(f": core:ai-residue.chat-leakage links to {PUBLISHED_RULE_URL}")


@pytest.mark.parametrize(
    "archives",
    [
        pytest.param({}, id="no-archive"),
        pytest.param({"README.md": "slopvac\n"} | NOTICES, id="no-binary"),
        pytest.param({"slopvac": _fake_slopvac(seam=True)} | NOTICES, id="test-seam"),
        pytest.param({"slopvac": _fake_slopvac("https://example.com/")} | NOTICES, id="other-docs"),
        pytest.param({"slopvac": _fake_slopvac(exit_code=3)} | NOTICES, id="binary-fails"),
        pytest.param({"slopvac": _fake_slopvac()}, id="no-notices"),
        pytest.param(
            {"slopvac": _fake_slopvac(), "THIRD-PARTY-NOTICES": "The model is CC BY-SA 4.0.\n"},
            id="model-licence-only-notices",
        ),
    ],
)
def test_the_packaged_binary_check_fails_closed(tmp_path, distrib, archives):
    if archives:
        _pack(distrib, TARGET, archives)
    assert _run_packaged_binary_check(tmp_path).returncode != 0


@pytest.mark.parametrize("notices_member", ["hardlink", "duplicate"])
def test_notices_that_extract_well_but_are_not_one_regular_member_fail(
    tmp_path, distrib, notices_member
):
    _pack(distrib, TARGET, {"slopvac": _fake_slopvac()}, notices_member=notices_member)
    done = _run_packaged_binary_check(tmp_path)
    assert done.returncode != 0
    assert "THIRD-PARTY-NOTICES" in done.stdout


def test_one_bad_archive_among_good_ones_fails_the_check(tmp_path, distrib):
    _pack(distrib, TARGET, {"slopvac": _fake_slopvac()} | NOTICES)
    _pack(distrib, OTHER_TARGET, {"slopvac": _fake_slopvac(seam=True)} | NOTICES)
    assert _run_packaged_binary_check(tmp_path).returncode != 0
