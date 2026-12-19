"""The Rust macOS cross-check: a pull request type-checks both macOS targets on Linux.

On #838 a pull request passed every PR-time gate, then failed the merge queue's macos-x64
leg: rustix's RawMode is u16 on macOS and u32 on Linux. Pull requests test linux-x64 only,
so this job runs `cargo check` for the darwin targets from a Linux runner, with zig as the
C compiler for the build scripts.
"""

from __future__ import annotations

import io
import os
import re
import shlex
import stat
import subprocess
import tarfile
from pathlib import Path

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
ZIG_PUBKEY = "RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U"


def step(name: str) -> dict:
    (found,) = [s for s in JOBS[JOB]["steps"] if s.get("name") == name]
    return found


def check_command() -> list[str]:
    return shlex.split(step("Check")["run"].replace("\\\n", " "), comments=True)


def test_the_job_runs_on_linux_with_the_rust_routing():
    job = JOBS[JOB]
    runs_on = " ".join(job["runs-on"].split())
    output = "needs.select-rust-macos-check.outputs.runs-on"
    assert runs_on.endswith(f"|| fromJSON({output} || '\"ubuntu-latest\"') }}}}")
    assert job["needs"] == ["changes", "queue-trust", "select-rust-macos-check"]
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

# A stand-in for `curl`: writes the prepared archive, or the prepared .minisig, to `-o FILE`.
FAKE_CURL = """#!/usr/bin/env bash
out=""
url=""
while [[ $# -gt 0 ]]; do
	case "$1" in
	-o) out="$2"; shift ;;
	https://*) url="$1" ;;
	esac
	shift
done
case "$url" in
*.minisig) cp "$FAKE_SIG" "$out" ;;
*) cp "$FAKE_ARCHIVE" "$out" ;;
esac
"""

ARCHIVE_ROOT = "zig-x86_64-linux-0.17.1"


def fake_archive(path: Path) -> None:
    """A real tar.xz with the layout of the zig release, so only the checks can stop it."""
    zig = b"#!/bin/sh\necho 0.17.1\n"
    with tarfile.open(path, "w:xz") as tar:
        info = tarfile.TarInfo(f"{ARCHIVE_ROOT}/zig")
        info.size = len(zig)
        info.mode = 0o755
        tar.addfile(info, io.BytesIO(zig))


def run_installer(tmp_path: Path, *, sha256_ok: bool, signature_ok: bool):
    """Run install_zig.sh against fake downloads.

    The fake archive cannot match the pinned digest, so `sha256_ok` swaps in a
    `sha256sum` that accepts it; `signature_ok` picks a `minisign` that accepts or
    rejects the signature.
    """
    fakebin = tmp_path / "bin"
    fakebin.mkdir()
    stubs = {
        "curl": FAKE_CURL,
        "uname": '#!/bin/sh\ncase "$1" in -s) echo Linux ;; *) echo x86_64 ;; esac\n',
        "minisign": f"#!/bin/sh\nexit {0 if signature_ok else 1}\n",
    }
    if sha256_ok:
        stubs["sha256sum"] = "#!/bin/sh\ncat >/dev/null\nexit 0\n"
    for name, body in stubs.items():
        path = fakebin / name
        path.write_text(body)
        path.chmod(path.stat().st_mode | stat.S_IEXEC)
    archive = tmp_path / "archive.tar.xz"
    fake_archive(archive)
    signature = tmp_path / "archive.minisig"
    signature.write_text("untrusted comment: fake\n")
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
            "FAKE_ARCHIVE": str(archive),
            "FAKE_SIG": str(signature),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    (dest,) = runner.iterdir()
    return proc, dest, github_env.read_text()


def test_the_installer_pins_a_digest_for_each_linux_runner():
    text = INSTALLER.read_text()
    assert re.search(r"^VERSION=\d+\.\d+\.\d+$", text, re.MULTILINE)
    digests = re.findall(r"^\s*sha256=([0-9a-f]{64})$", text, re.MULTILINE)
    assert len(set(digests)) == 2


def test_the_installer_commits_the_zig_release_key():
    # The key published on https://ziglang.org/download/; it must never be fetched.
    assert re.search(
        f"^ZIG_PUBKEY={re.escape(ZIG_PUBKEY)}$", INSTALLER.read_text(), re.MULTILINE
    )


def test_the_job_installs_the_pinned_minisign_before_zig():
    names = [s.get("name") for s in JOBS[JOB]["steps"]]
    assert step("Install minisign")["run"] == "bash scripts/install_minisign.sh"
    assert names.index("Install minisign") < names.index(
        "Install zig as the macOS C compiler"
    )


def test_the_installer_extracts_an_archive_that_passes_both_checks(tmp_path):
    # The control case: the fake archive is extractable, so the failures below come
    # from the checks and not from tar.
    proc, dest, github_env = run_installer(tmp_path, sha256_ok=True, signature_ok=True)
    assert proc.returncode == 0, proc.stderr
    assert (dest / ARCHIVE_ROOT / "zig").is_file()
    assert "CC_x86_64_apple_darwin=" in github_env


@pytest.mark.parametrize(
    ("sha256_ok", "signature_ok", "message"),
    [
        (False, True, "zig sha256 check failed"),
        (True, False, "zig minisign signature check failed"),
    ],
    ids=["wrong-digest", "bad-signature"],
)
def test_the_installer_refuses_an_archive_that_fails_a_check(
    tmp_path, sha256_ok, signature_ok, message
):
    proc, dest, github_env = run_installer(
        tmp_path, sha256_ok=sha256_ok, signature_ok=signature_ok
    )
    assert proc.returncode != 0
    assert message in proc.stderr
    assert not (dest / ARCHIVE_ROOT).exists()
    assert github_env == ""
