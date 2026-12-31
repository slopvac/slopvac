"""The hand-over of the merge queue's archives to cargo-dist (scripts/release/verified_archives.py).

A stable release publishes the archives that the release PR's merge-queue entry built and tested,
never a rebuild. The script checks the fetched `release-dist` against dist's plan and stages it in
the layout of dist's own local build job. Every case runs on files in a temporary directory.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import sys
from pathlib import Path

import pytest

SCRIPT = (
    Path(__file__).resolve().parents[1] / "scripts" / "release" / "verified_archives.py"
)
SPEC = importlib.util.spec_from_file_location("verified_archives", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
verified_archives = importlib.util.module_from_spec(SPEC)
sys.modules["verified_archives"] = verified_archives
SPEC.loader.exec_module(verified_archives)

TAG = "v3.0.0"
TARGETS = ("aarch64-apple-darwin", "x86_64-unknown-linux-gnu")


def _archive(target: str) -> str:
    return f"slopvac-{target}.tar.gz"


def _plan(tag: str = TAG) -> dict:
    artifacts: dict[str, dict[str, object]] = {
        "source.tar.gz": {"kind": "source-tarball", "checksum": "source.tar.gz.sha256"},
        "slopvac.rb": {"kind": "installer"},
    }
    for target in TARGETS:
        artifacts[_archive(target)] = {
            "kind": "executable-zip",
            "target_triples": [target],
            "checksum": f"{_archive(target)}.sha256",
        }
    return {
        "announcement_tag": tag,
        "releases": [
            {
                "app_name": "slopvac",
                "app_version": tag.removeprefix("v"),
                "artifacts": sorted(artifacts)
                + [f"{_archive(t)}.sha256" for t in TARGETS],
            }
        ],
        "artifacts": artifacts,
    }


def _release_dist(root: Path, tag: str = TAG) -> Path:
    """A `release-dist` as release-build.yml keeps it: archives/ and dist-manifests/."""
    archives, manifests = root / "archives", root / "dist-manifests"
    archives.mkdir(parents=True)
    manifests.mkdir()
    for target in TARGETS:
        name = _archive(target)
        body = f"archive for {target}".encode()
        digest = hashlib.sha256(body).hexdigest()
        (archives / name).write_bytes(body)
        (archives / f"{name}.sha256").write_text(f"{digest} *{name}\n", encoding="utf-8")
        manifest = {
            "announcement_tag": tag,
            "releases": [
                {
                    "app_name": "slopvac",
                    "app_version": tag.removeprefix("v"),
                    "artifacts": [name],
                }
            ],
            "artifacts": {
                name: {"kind": "executable-zip", "checksums": {"sha256": digest}}
            },
        }
        (manifests / f"{target}-dist-manifest.json").write_text(
            json.dumps(manifest), encoding="utf-8"
        )
    return root


def _run(tmp_path: Path, plan: dict, release_dist: Path) -> tuple[int, Path]:
    plan_file = tmp_path / "plan.json"
    plan_file.write_text(json.dumps(plan), encoding="utf-8")
    out = tmp_path / "out"
    return verified_archives.main([str(plan_file), str(release_dist), str(out)]), out


def _staged(out: Path) -> set[str]:
    return {p.name for p in out.iterdir()} if out.exists() else set()


def test_the_planned_archives_are_staged_flat_with_their_checksums_and_manifests(
    tmp_path,
):
    release_dist = _release_dist(tmp_path / "release-dist")
    code, out = _run(tmp_path, _plan(), release_dist)
    assert code == 0
    assert _staged(out) == {
        name
        for target in TARGETS
        for name in (
            _archive(target),
            f"{_archive(target)}.sha256",
            f"{target}-dist-manifest.json",
        )
    }
    for target in TARGETS:
        staged = (out / _archive(target)).read_bytes()
        assert staged == (release_dist / "archives" / _archive(target)).read_bytes()


def _break_missing_archive(root: Path) -> None:
    (root / "archives" / _archive(TARGETS[0])).unlink()


def _break_checksum_file(root: Path) -> None:
    (root / "archives" / f"{_archive(TARGETS[0])}.sha256").write_text(
        "0" * 64, encoding="utf-8"
    )


def _break_archive_bytes(root: Path) -> None:
    # The archive and its .sha256 agree, but the queue's manifest recorded other bytes.
    path = root / "archives" / _archive(TARGETS[0])
    path.write_bytes(b"other bytes")
    digest = hashlib.sha256(b"other bytes").hexdigest()
    (root / "archives" / f"{path.name}.sha256").write_text(digest, encoding="utf-8")


def _break_missing_manifest(root: Path) -> None:
    (root / "dist-manifests" / f"{TARGETS[1]}-dist-manifest.json").unlink()


def _break_unplanned_file(root: Path) -> None:
    (root / "archives" / "slopvac-riscv64gc-unknown-linux-gnu.tar.gz").write_bytes(b"x")


@pytest.mark.parametrize(
    "breakage",
    [
        _break_missing_archive,
        _break_checksum_file,
        _break_archive_bytes,
        _break_missing_manifest,
        _break_unplanned_file,
    ],
)
def test_a_verified_build_that_does_not_match_the_plan_stages_nothing(tmp_path, breakage):
    release_dist = _release_dist(tmp_path / "release-dist")
    breakage(release_dist)
    code, out = _run(tmp_path, _plan(), release_dist)
    assert code == 1
    assert _staged(out) == set()


def test_archives_built_for_another_version_stage_nothing(tmp_path):
    release_dist = _release_dist(tmp_path / "release-dist", tag="v3.0.0-rc.16")
    code, out = _run(tmp_path, _plan(TAG), release_dist)
    assert code == 1
    assert _staged(out) == set()


def test_a_plan_without_archives_stages_nothing(tmp_path):
    plan = _plan()
    plan["artifacts"] = {
        k: v for k, v in plan["artifacts"].items() if v["kind"] != "executable-zip"
    }
    code, out = _run(tmp_path, plan, _release_dist(tmp_path / "release-dist"))
    assert code == 1
    assert _staged(out) == set()
