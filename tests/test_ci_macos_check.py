"""The Rust macOS cross-check: a pull request type-checks both macOS targets on Linux.

On #838 a pull request passed every PR-time gate, then failed the merge queue's macos-x64
leg: rustix's RawMode is u16 on macOS and u32 on Linux. Pull requests test linux-x64 only,
so this job runs `cargo check` for the darwin targets from a Linux runner, with zig as the
C compiler for the build scripts.
"""

from __future__ import annotations

import os
import re
import shlex
import stat
import subprocess

import pytest

from tests.test_ci_routing import (
    ALWAYS,
    GATE_NEEDS,
    JOBS,
    ROOT,
    evaluate,
    in_class,
    ok,
    run_gate,
)

JOB = "rust-macos-check"
TARGETS = {"x86_64-apple-darwin", "aarch64-apple-darwin"}
INSTALLER = ROOT / "scripts" / "install_zig.sh"


def step(name: str) -> dict:
    (found,) = [s for s in JOBS[JOB]["steps"] if s.get("name") == name]
    return found


def check_command() -> list[str]:
    return shlex.split(step("Check")["run"].replace("\\\n", " "), comments=True)


def test_the_job_runs_on_linux_with_the_rust_routing():
    job = JOBS[JOB]
    assert job["runs-on"].startswith("ubuntu-")
    assert job["needs"] == "changes"
    assert job["if"] == JOBS["rust-msrv"]["if"]


@pytest.mark.parametrize(
    ("outputs", "event", "expected"),
    [
        ({"rust"}, "pull_request", True),
        (set(), "pull_request", False),
        ({"code", "docs"}, "pull_request", False),
        ({"force_all"}, "merge_group", True),
        ({"force_all"}, "push", True),
    ],
)
def test_the_job_runs_when_rust_changed_or_everything_runs(outputs, event, expected):
    assert evaluate(JOBS[JOB]["if"], outputs, event) is expected


def test_a_change_to_the_zig_installer_selects_the_job():
    assert in_class("rust", "scripts/install_zig.sh")


def test_the_check_covers_both_macos_targets_and_every_target_kind():
    command = check_command()
    assert command[:2] == ["cargo", "check"]
    targets = {command[i + 1] for i, arg in enumerate(command) if arg == "--target"}
    assert targets == TARGETS
    assert {"--all-targets", "--locked", "$RUST_AFFECTED"} <= set(command)
    assert step("Check")["env"]["RUST_AFFECTED"] == (
        "${{ needs.changes.outputs.rust_affected }}"
    )


def test_the_job_adds_the_targets_and_installs_zig():
    added = set(shlex.split(step("Add the macOS targets")["run"])[3:])
    assert added == TARGETS
    assert step("Install zig as the macOS C compiler")["run"] == (
        "bash scripts/install_zig.sh"
    )


def test_the_job_has_its_own_cache_key():
    keys = {
        s.get("with", {}).get("key")
        for name, job in JOBS.items()
        if name != JOB
        for s in job.get("steps", [])
        if s.get("uses", "").startswith("Swatinem/rust-cache@")
    }
    key = step("Cache cargo artifacts")["with"]["key"]
    assert key == "macos-cross"
    assert key not in keys


def test_the_gate_waits_for_the_job():
    assert JOB in GATE_NEEDS


def test_the_gate_fails_a_rust_pull_request_whose_cross_check_failed():
    results = ok("rust-static", "rust", "rust-msrv", JOB, "rust-supply-chain")
    assert run_gate({"rust"}, results).returncode == 0
    proc = run_gate({"rust"}, {**results, JOB: "failure"})
    assert proc.returncode == 1
    assert f"{JOB}: got failure, expected success" in proc.stdout


def test_the_gate_fails_a_queue_run_that_skipped_the_cross_check():
    everything = ok(*(set(GATE_NEEDS) - ALWAYS))
    proc = run_gate({"force_all"}, {**everything, JOB: "skipped"}, event="merge_group")
    assert proc.returncode == 1
    assert f"{JOB}: got skipped, expected success" in proc.stdout


def test_the_gate_expects_the_job_skipped_without_rust_changes():
    proc = run_gate(set(), ok(JOB))
    assert proc.returncode == 1
    assert f"{JOB}: got success, expected skipped" in proc.stdout


# --- The zig installer -------------------------------------------------------

FAKE_CURL = """#!/usr/bin/env bash
while [[ $# -gt 0 ]]; do
	if [[ "$1" == -o ]]; then
		printf 'not the zig tarball' > "$2"
	fi
	shift
done
"""


def test_the_installer_pins_a_digest_for_each_linux_runner():
    text = INSTALLER.read_text()
    assert re.search(r"^VERSION=\d+\.\d+\.\d+$", text, re.MULTILINE)
    digests = re.findall(r"^\s*sha256=([0-9a-f]{64})$", text, re.MULTILINE)
    assert len(set(digests)) == 2


def test_the_installer_refuses_a_tarball_with_the_wrong_digest(tmp_path):
    fakebin = tmp_path / "bin"
    fakebin.mkdir()
    for name, body in {
        "curl": FAKE_CURL,
        "uname": '#!/bin/sh\ncase "$1" in -s) echo Linux ;; *) echo x86_64 ;; esac\n',
    }.items():
        path = fakebin / name
        path.write_text(body)
        path.chmod(path.stat().st_mode | stat.S_IEXEC)
    runner = tmp_path / "runner"
    runner.mkdir()
    github_env = tmp_path / "github_env"
    github_env.write_text("")
    proc = subprocess.run(
        ["bash", str(INSTALLER)],
        env={
            **os.environ,
            "PATH": f"{fakebin}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(runner),
            "GITHUB_ENV": str(github_env),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode != 0
    assert github_env.read_text() == ""
    (dest,) = runner.iterdir()
    assert [p.name for p in dest.iterdir()] == ["zig.tar.xz"]
