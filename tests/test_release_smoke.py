from __future__ import annotations

import hashlib
import importlib.util
import re
import shlex
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate, render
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


def test_install_routes_wait_for_dist_builds():
    jobs = _workflow()["jobs"]
    for name in ("archive", "shell-installer"):
        assert "needs.resolve.outputs.dist == 'true'" in jobs[name]["if"], name


def _brew_steps(workflow: dict) -> list[tuple[str, dict]]:
    return [
        (name, step)
        for name, job in workflow["jobs"].items()
        for step in job.get("steps", [])
        if re.search(r"\bbrew\b", step.get("run", ""))
    ]


# The release ends with the tap pull request open, not merged, so release completion must
# not check the tap: it would see the previous version.
def test_release_completion_runs_no_homebrew_check():
    assert _brew_steps(_workflow()) == []


def _homebrew_workflow() -> dict:
    return _load("release-smoke-homebrew.yml")


def test_the_homebrew_check_starts_on_the_tap_merge_event_or_by_dispatch_with_a_tag():
    triggers = _homebrew_workflow()[True]
    assert set(triggers) == {"repository_dispatch", "workflow_dispatch"}
    assert triggers["repository_dispatch"] == {"types": ["homebrew-tap-merged"]}
    assert triggers["workflow_dispatch"]["inputs"]["tag"]["required"] is True


def test_the_homebrew_check_installs_the_dispatched_tag_once_for_the_latest_stable_release():
    workflow = _homebrew_workflow()
    assert workflow["permissions"] == {"contents": "read"}
    jobs = workflow["jobs"]
    tag_expression = jobs["resolve"]["steps"][1]["env"]["RELEASE_TAG"]
    manual = {"inputs.tag": "v3.0.0", "github.event.client_payload.tag": ""}
    tap = {"inputs.tag": "", "github.event.client_payload.tag": "v3.0.1"}
    assert render(tag_expression, manual) == "v3.0.0"
    assert render(tag_expression, tap) == "v3.0.1"
    job = jobs["homebrew"]
    assert job["needs"] == "resolve"
    assert job["if"] == (
        "needs.resolve.outputs.dist == 'true' && needs.resolve.outputs.latest == 'true'"
    )
    assert job["env"] == {"TAG": "${{ needs.resolve.outputs.tag }}"}
    ((_, step),) = _brew_steps(workflow)
    assert step["run"].splitlines() == [
        "set -euo pipefail",
        "brew update",
        "brew install slopvac/tap/slopvac",
        'python3 scripts/release_smoke.py expect-version "$TAG" "$(slopvac --version)"',
    ]
    for each in jobs.values():
        for s in each.get("steps", []):
            assert "${{" not in s.get("run", ""), s


def _runbook_dispatches(text: str) -> list[tuple[str, str | None, dict[str, str]]]:
    """Every `gh workflow run <file> [--ref REF] -f key=value` command in the fenced
    blocks of `text`, as (file, ref, fields)."""
    found = []
    for block in re.findall(r"^\s*```sh\n(.*?)^\s*```", text, flags=re.S | re.M):
        for line in block.splitlines():
            words = shlex.split(line)
            if words[:3] != ["gh", "workflow", "run"]:
                continue
            flags, values = words[4::2], words[5::2]
            assert len(flags) == len(values), line
            assert set(flags) <= {"-f", "--ref"} and flags.count("--ref") <= 1, line
            ref = next((v for f, v in zip(flags, values) if f == "--ref"), None)
            fields = dict(v.split("=", 1) for f, v in zip(flags, values) if f == "-f")
            assert len(fields) == flags.count("-f"), line
            found.append((words[3], ref, fields))
    return found


def test_the_runbook_dispatches_each_check_by_its_file_and_input():
    text = (ROOT / "docs" / "release" / "candidates.md").read_text(encoding="utf-8")
    found = _runbook_dispatches(text)
    # One dispatch per check: a runbook that runs a check twice is a mistake.
    assert sorted(name for name, _, _ in found) == [
        "release-candidate-smoke.yml",
        "release-smoke-homebrew.yml",
    ]
    dispatches = {name: fields for name, _, fields in found}
    # The candidate smoke test trusts the scripts and the key of the ref it runs on.
    assert {name: ref for name, ref, _ in found}["release-candidate-smoke.yml"] == "main"
    for name, fields in dispatches.items():
        assert (ROOT / ".github" / "workflows" / name).is_file()
        inputs = _load(name)[True]["workflow_dispatch"]["inputs"]
        required = {key for key, spec in inputs.items() if spec.get("required")}
        assert required <= set(fields) <= set(inputs)
    assert dispatches["release-smoke-homebrew.yml"]["tag"] == "vX.Y.Z"
    assert dispatches["release-candidate-smoke.yml"]["tag"] == "rc/vX.Y.Z-rc.N"


def _resolve_outputs(tmp_path: Path, tag: str, latest_release: str) -> dict[str, str]:
    """Run the resolve job's tag step with `gh` stubbed to report `latest_release`.

    Returns the job outputs as a downstream job reads them: each declared output
    expression is evaluated against what the step wrote to $GITHUB_OUTPUT.
    """
    resolve = _homebrew_workflow()["jobs"]["resolve"]
    (step,) = [s for s in resolve["steps"] if s.get("id") == "tag"]
    stub = tmp_path / "bin" / "gh"
    stub.parent.mkdir()
    stub.write_text('#!/bin/sh\necho "$STUB_LATEST"\n', encoding="utf-8")
    stub.chmod(0o755)
    github_output = tmp_path / "github-output"
    github_output.touch()
    env = {
        "PATH": f"{stub.parent}:/usr/bin:/bin",
        "GITHUB_OUTPUT": str(github_output),
        "STUB_LATEST": latest_release,
        **{k: render(v, {"inputs.tag": tag, "github.repository": "o/r", "github.token": "t"})
           for k, v in step["env"].items()},
    }
    done = subprocess.run(
        ["bash", "-c", step["run"]], cwd=ROOT, env=env, capture_output=True, text=True, check=False
    )
    assert done.returncode == 0, done.stderr
    written = dict(line.split("=", 1) for line in github_output.read_text().splitlines())
    return {
        name: render(expr, {f"steps.tag.outputs.{k}": v for k, v in written.items()})
        for name, expr in resolve["outputs"].items()
    }


def _homebrew_job_runs(outputs: dict[str, str]) -> bool:
    context = {f"needs.resolve.outputs.{k}": v for k, v in outputs.items()}
    return evaluate(_homebrew_workflow()["jobs"]["homebrew"]["if"], context)


def test_the_resolver_hands_the_homebrew_job_the_latest_stable_tag(tmp_path):
    outputs = _resolve_outputs(tmp_path, "v3.0.0", "v3.0.0")
    assert outputs == {"tag": "v3.0.0", "dist": "true", "latest": "true"}
    assert _homebrew_job_runs(outputs)


def test_the_resolver_skips_homebrew_for_a_tag_that_is_not_the_latest_release(tmp_path):
    outputs = _resolve_outputs(tmp_path, "v3.0.0", "v3.1.0")
    assert outputs == {"tag": "v3.0.0", "dist": "true", "latest": "false"}
    assert not _homebrew_job_runs(outputs)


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
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
}


@pytest.mark.parametrize("job", WHEEL_JOBS)
def test_a_pull_request_builds_one_glibc_wheel_per_package(job):
    # A pull request builds the x86_64 glibc wheel only: no macOS, no arm64, no musl.
    rows = wheel_rows("pull_request", job)
    assert [row["target"] for row in rows] == ["x86_64-unknown-linux-gnu"]
    assert [row["os"] for row in rows] == ["ubuntu-24.04"]


def test_a_pull_request_skips_the_sdk_sdist():
    condition = _load("wheels.yml")["jobs"]["plugin-sdk-sdist"]["if"]
    assert "github.event_name != 'pull_request'" in condition


@pytest.mark.parametrize("job", WHEEL_JOBS)
@pytest.mark.parametrize("event", ["push", "schedule", "workflow_dispatch"])
def test_a_release_the_schedule_and_a_dispatch_build_every_wheel(event, job):
    # A release candidate or release calls wheels.yml from its push run (workflow_call
    # keeps the caller's event name).
    rows = wheel_rows(event, job)
    assert sorted(row["target"] for row in rows) == sorted(FULL_WHEEL_TARGETS)
    triggers = _load("wheels.yml")[True]  # YAML reads a bare `on` as true
    assert set(triggers) == {"workflow_call", "workflow_dispatch", "schedule", "pull_request"}


def test_no_workflow_or_script_names_the_intel_macos_target():
    # Intel macOS is dropped from every build, test and release target (owner, 2026-12-23).
    tracked = subprocess.run(
        ["git", "ls-files", ".github", "scripts", "dist-workspace.toml"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stdout.split()  # fmt: skip
    files = [ROOT / name for name in tracked if (ROOT / name).is_file()]
    assert files
    # Intel runner labels (macos-13, macos-<n>-intel, macos-<n>-large) and the Rust triple.
    intel = re.compile(r"x86_64-apple-darwin|macos-13\b|macos-\d+-(?:intel|large)\b")
    named = [
        str(f.relative_to(ROOT))
        for f in files
        if intel.search(f.read_text(encoding="utf-8", errors="replace"))
    ]
    assert not named


def test_the_sdk_wheel_smoke_steps_run_by_matrix_smoke():
    wheels = _load("wheels.yml")
    sdk_smokes = [
        step["if"]
        for step in wheels["jobs"]["plugin-sdk"]["steps"]
        if "plugin-sdk-smoke.sh" in step.get("run", "")
    ]
    assert sdk_smokes == [
        "${{ matrix.smoke == 'native' }}",
        "${{ matrix.smoke == 'alpine' }}",
    ]
