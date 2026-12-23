from __future__ import annotations

import hashlib
import importlib.util
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import value as expression_value

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release_smoke.py"
SPEC = importlib.util.spec_from_file_location("release_smoke", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
smoke = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = smoke
SPEC.loader.exec_module(smoke)


@pytest.mark.parametrize(
    ("tag", "version", "stable", "dist"),
    [
        ("v3.0.0", "3.0.0", True, True),
        ("v10.20.30", "10.20.30", True, True),
        ("v3.0.0-rc.2", "3.0.0-rc.2", False, True),
        ("v2.19.0", "2.19.0", True, False),
    ],
)
def test_valid_tags_yield_version_stability_and_dist(tag, version, stable, dist):
    assert smoke.parse_tag(tag) == smoke.ReleaseTag(version, stable, dist)


@pytest.mark.parametrize(
    ("tag", "latest", "expected"),
    [
        ("v3.1.0", "v3.1.0", True),
        ("v3.0.0", "v3.1.0", False),
        ("v3.2.0-rc.1", "v3.2.0-rc.1", False),
        ("v3.1.0", "", False),
    ],
)
def test_homebrew_applies_only_to_the_latest_stable_release(tag, latest, expected):
    assert smoke.is_latest(tag, latest) is expected


def test_the_command_prints_the_workflow_outputs(capsys):
    assert smoke.main(["parse-tag", "v3.1.0", "--latest-tag", "v3.1.0"]) == 0
    assert capsys.readouterr().out.splitlines() == [
        "version=3.1.0",
        "stable=true",
        "dist=true",
        "latest=true",
    ]


def test_the_dist_cutoff_matches_the_release_workflow_routing():
    spec = importlib.util.spec_from_file_location(
        "release_provenance_cutoff", ROOT / "scripts" / "release_provenance.py"
    )
    assert spec is not None and spec.loader is not None
    prov = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = prov
    spec.loader.exec_module(prov)
    assert smoke.DIST_FROM_MAJOR == prov.GATED_FROM_MAJOR


@pytest.mark.parametrize(
    "tag",
    [
        "3.0.0",
        "v3.0",
        "v3.0.0-rc.0",
        "v3.0.0-rc.01",
        "v03.0.0",
        "v3.00.0",
        "v3.0.00",
        "v3.0.0-beta.1",
        "rc/v3.0.0-rc.1",
        "v3.0.0$(id)",
        "v3.0.0`id`",
        "v3.0.0\nx",
        "v3.0.0 ",
        "",
    ],
)
def test_malformed_tags_are_rejected(tag):
    with pytest.raises(ValueError, match="not a release tag"):
        smoke.parse_tag(tag)


@pytest.mark.parametrize(
    ("tag", "output"),
    [
        ("v3.0.0", "slopvac 3.0.0\n"),
        ("v3.0.0", "slopvac 3.0.0\r\n"),
        ("v3.0.0-rc.1", "slopvac 3.0.0-rc.1"),
    ],
)
def test_the_version_output_must_match_the_tag(tag, output):
    smoke.expect_version(tag, output)


@pytest.mark.parametrize(
    "output",
    [
        "slopvac 2.9.1",
        "slopvac 3.0.0-rc.1",
        "slopvac 3.0.01",
        "3.0.0",
        "slopvac, version 3.0.0",
    ],
)
def test_a_different_version_output_fails(output):
    with pytest.raises(ValueError, match="expected 'slopvac 3.0.0'"):
        smoke.expect_version("v3.0.0", output)


# sha256("abc"), a published test vector.
ABC_DIGEST = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"


@pytest.fixture
def archive(tmp_path):
    path = tmp_path / "slopvac-x.tar.gz"
    path.write_bytes(b"abc")
    return path


@pytest.mark.parametrize(
    "line",
    [
        f"{ABC_DIGEST}  slopvac-x.tar.gz\n",
        f"{ABC_DIGEST.upper()} *slopvac-x.tar.gz\n",
        ABC_DIGEST,
    ],
)
def test_a_matching_checksum_passes(archive, tmp_path, line):
    (tmp_path / "sum").write_text(line)
    smoke.verify_sha256(archive, tmp_path / "sum")


def test_a_wrong_checksum_fails(archive, tmp_path):
    (tmp_path / "sum").write_text(hashlib.sha256(b"tampered").hexdigest() + "  x\n")
    with pytest.raises(ValueError, match="does not match"):
        smoke.verify_sha256(archive, tmp_path / "sum")


@pytest.mark.parametrize("content", ["", "not-a-digest  x\n", "abc123\n"])
def test_a_checksum_file_without_a_digest_fails(archive, tmp_path, content):
    (tmp_path / "sum").write_text(content)
    with pytest.raises(ValueError, match="no sha256 digest"):
        smoke.verify_sha256(archive, tmp_path / "sum")


def test_the_smoke_workflow_passes_the_tag_only_through_the_environment():
    text = (ROOT / ".github" / "workflows" / "release-smoke.yml").read_text(
        encoding="utf-8"
    )
    workflow = yaml.safe_load(text)
    assert workflow["permissions"] == {"contents": "read"}
    for job in workflow["jobs"].values():
        for step in job.get("steps", []):
            script = step.get("run", "")
            assert "${{" not in script, script


def _workflow() -> dict:
    text = (ROOT / ".github" / "workflows" / "release-smoke.yml").read_text(
        encoding="utf-8"
    )
    return yaml.safe_load(text)


def test_there_is_no_release_published_trigger():
    # PyYAML reads the bare `on` key as boolean True.
    assert set(_workflow()[True]) == {"workflow_run", "workflow_dispatch"}


def test_it_follows_the_release_workflow_on_success_for_tag_pushes_only():
    workflow = _workflow()
    assert workflow[True]["workflow_run"]["workflows"] == ["Release"]
    condition = workflow["jobs"]["resolve"]["if"]
    assert "workflow_run.conclusion == 'success'" in condition
    assert "workflow_run.event == 'push'" in condition


def test_install_routes_wait_for_dist_builds_and_brew_for_the_latest_release():
    jobs = _workflow()["jobs"]
    for name in ("archive", "shell-installer", "homebrew"):
        assert "needs.resolve.outputs.dist == 'true'" in jobs[name]["if"], name
    assert "needs.resolve.outputs.latest == 'true'" in jobs["homebrew"]["if"]


def test_every_installer_run_uses_the_bytes_whose_signature_was_verified():
    jobs = _workflow()["jobs"]
    signature = jobs["installer-signature"]
    runs = [step.get("run", "") for step in signature["steps"]]
    verify = next(i for i, run in enumerate(runs) if "release_signing.py verify" in run)
    assert "sha256" in signature["outputs"]
    assert "slopvac-installer.sh.minisig" in next(
        r for r in runs if "gh release download" in r
    )
    assert any("install_minisign.sh" in run for run in runs[:verify])

    job = jobs["shell-installer"]
    assert "installer-signature" in job["needs"]
    assert "needs.installer-signature.outputs.sha256" in job["env"]["INSTALLER_SHA256"]
    runs = [step.get("run", "") for step in job["steps"]]
    pinned = next(i for i, run in enumerate(runs) if "verify-sha256" in run)
    installs = [
        i for i, run in enumerate(runs) if "slopvac-installer.sh" in run and i != pinned
    ]
    first_run = min(i for i in installs if "gh release download" not in runs[i])
    assert pinned < first_run
    assert any("release_smoke.py check-installer" in run for run in runs)
    assert "slopvac-*.tar.gz" in next(r for r in runs if "gh release download" in r)
    assert {"macos-15", "ubuntu-24.04"} <= set(job["strategy"]["matrix"]["os"])


INTEL_MACOS = ("macos-13", "macos-15-intel", "macos-15-large", "macos-12")


def _is_intel_macos(os_label: str) -> bool:
    return any(label in str(os_label) for label in INTEL_MACOS)


def _matrix_rows(workflow: dict, jobs=None) -> list[tuple[str, dict]]:
    rows = []
    for name, job in workflow["jobs"].items():
        if jobs is not None and name not in jobs:
            continue
        matrix = job.get("strategy", {}).get("matrix", {})
        rows += [(name, row) for row in matrix.get("include", [])]
        rows += [(name, {"os": os}) for os in matrix.get("os", [])]
    return rows


def _load(name: str) -> dict:
    path = ROOT / ".github" / "workflows" / name
    return yaml.safe_load(path.read_text(encoding="utf-8"))


# The wheel jobs of wheels.yml: the CLI's and the plugin SDK's. Both split their matrix by
# event the same way, and both build the same targets.
WHEEL_JOBS = ["build", "plugin-sdk"]


def wheel_rows(event: str, job: str = "build") -> list[dict]:
    """The rows of wheels.yml job `job`'s matrix that `event` runs."""
    include = _load("wheels.yml")["jobs"][job]["strategy"]["matrix"]["include"]
    rows = expression_value(include, {"github.event_name": event})
    assert isinstance(rows, list), rows
    return rows


FULL_WHEEL_TARGETS = {
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
}


@pytest.mark.parametrize("job", WHEEL_JOBS)
def test_a_pull_request_builds_only_the_linux_wheels(job):
    # macOS runners are slow to get; a pull request builds no macOS wheel, the Intel one
    # included, and so never tests one.
    rows = wheel_rows("pull_request", job)
    assert {row["target"] for row in rows} == {
        t for t in FULL_WHEEL_TARGETS if t.endswith(("-linux-gnu", "-linux-musl"))
    }
    assert not [row for row in rows if not row["os"].startswith("ubuntu-")]


@pytest.mark.parametrize("job", WHEEL_JOBS)
@pytest.mark.parametrize("event", ["push", "schedule", "workflow_dispatch"])
def test_a_release_the_schedule_and_a_dispatch_build_every_wheel(event, job):
    # A release candidate or release calls wheels.yml from its push run (workflow_call
    # keeps the caller's event name).
    rows = wheel_rows(event, job)
    assert sorted(row["target"] for row in rows) == sorted(FULL_WHEEL_TARGETS)
    triggers = _load("wheels.yml")[True]  # YAML reads a bare `on` as true
    assert set(triggers) == {"workflow_call", "workflow_dispatch", "schedule", "pull_request"}


def test_no_test_matrix_runs_on_an_intel_macos_runner():
    # Heavy tier and release smoke: every row is a test row.
    for name in ("heavy.yml", "release-smoke.yml"):
        rows = _matrix_rows(_load(name))
        assert rows, name
        for job, row in rows:
            assert not _is_intel_macos(row.get("os", "")), (name, job, row)
            assert not _is_intel_macos(row.get("runner", "")), (name, job, row)
    # Wheels: Intel is built, so it may stay, but its smoke test must not run.
    wheels = _load("wheels.yml")
    smoke = next(
        step
        for step in wheels["jobs"]["build"]["steps"]
        if "uvx" in step.get("run", "")
    )
    for job in WHEEL_JOBS:
        for row in wheel_rows("schedule", job):
            if _is_intel_macos(row["os"]):
                # The CLI wheel's smoke is a flag; the SDK wheel's names where it runs.
                assert row.get("smoke") in (False, "none"), (job, row)
                assert row["target"] == "x86_64-apple-darwin"
            # By target too, so a move of the Intel row to another runner keeps it untested.
            if row["target"] == "x86_64-apple-darwin":
                assert row.get("smoke") in (False, "none"), (job, row)
    assert "matrix.target != 'x86_64-apple-darwin'" in smoke["if"]
    sdk_smokes = [
        step["if"]
        for step in wheels["jobs"]["plugin-sdk"]["steps"]
        if "plugin-sdk-smoke.sh" in step.get("run", "")
    ]
    assert sdk_smokes == [
        "${{ matrix.smoke == 'native' }}",
        "${{ matrix.smoke == 'alpine' }}",
    ]
