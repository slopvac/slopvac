from __future__ import annotations

import hashlib
import importlib.util
import re
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import render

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


def _homebrew_workflow() -> dict:
    return _load("release-smoke-homebrew.yml")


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


def test_the_resolver_hands_the_homebrew_job_the_latest_stable_tag(tmp_path):
    outputs = _resolve_outputs(tmp_path, "v3.0.0", "v3.0.0")
    assert outputs == {"tag": "v3.0.0", "dist": "true", "latest": "true"}


def test_the_resolver_skips_homebrew_for_a_tag_that_is_not_the_latest_release(tmp_path):
    outputs = _resolve_outputs(tmp_path, "v3.0.0", "v3.1.0")
    assert outputs == {"tag": "v3.0.0", "dist": "true", "latest": "false"}


def _load(name: str) -> dict:
    path = ROOT / ".github" / "workflows" / name
    return yaml.safe_load(path.read_text(encoding="utf-8"))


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
