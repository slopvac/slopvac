"""Hand the merge queue's tested archives to cargo-dist's release run, so it builds none.

The ``verified`` job of ``release-verified.yml`` fetches the ``release-dist`` artifact that the
release PR's merge-queue entry built and tested for this commit (``release-build.yml``). With
``build-local-artifacts = false`` dist builds no archive itself, and this script stages the
fetched archives in the layout of dist's own ``build-local-artifacts`` job, which the global
build (the Homebrew formula, ``sha256.sum``) and ``host`` read::

    python3 scripts/release/verified_archives.py PLAN_JSON RELEASE_DIST OUT_DIR

``PLAN_JSON`` is dist's plan manifest. ``RELEASE_DIST`` holds ``archives/`` (each archive and its
``.sha256``) and ``dist-manifests/`` (the ``<target>-dist-manifest.json`` that the queue's
``dist build`` printed). Every archive the plan lists must be there, and nothing else. Each
archive's sha256 must match its ``.sha256`` file and the checksum in its target's manifest, and
each manifest must name the plan's release, version and tag. On success ``OUT_DIR`` holds the
archives, their checksums and the manifests, flat, and the exit status is 0. Otherwise nothing is
staged, the reasons go to stderr and the exit status is 1.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

# dist's plan or build manifest, as parsed JSON.
Manifest = dict[str, Any]


@dataclass(frozen=True)
class Archive:
    name: str
    checksum: str
    target: str


def _manifest_name(target: str) -> str:
    return f"{target}-dist-manifest.json"


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def _releases(manifest: Manifest) -> list[tuple[str, str]]:
    return sorted(
        (r.get("app_name"), r.get("app_version")) for r in manifest.get("releases", [])
    )


def planned_archives(plan: Manifest) -> list[Archive]:
    """The archives of the plan's releases: one per target, each with its checksum file."""
    listed = {
        name
        for release in plan.get("releases", [])
        for name in release.get("artifacts", [])
    }
    archives = []
    for name in sorted(listed):
        artifact = plan.get("artifacts", {}).get(name, {})
        if artifact.get("kind") != "executable-zip":
            continue
        targets = artifact.get("target_triples") or []
        if len(targets) != 1 or not artifact.get("checksum"):
            raise ValueError(
                f"planned archive {name} names no single target and checksum"
            )
        archives.append(Archive(name, artifact["checksum"], targets[0]))
    if not archives:
        raise ValueError("the plan lists no archive")
    return archives


def _check_archive(archive: Archive, archives_dir: Path) -> tuple[list[str], str | None]:
    path, checksum = archives_dir / archive.name, archives_dir / archive.checksum
    if not path.is_file() or not checksum.is_file():
        return [
            f"{archive.name} or {archive.checksum} is not in the verified build"
        ], None
    actual = _sha256(path)
    listed = checksum.read_text(encoding="utf-8").split()
    if not listed or listed[0] != actual:
        return [f"{archive.checksum} does not match the sha256 of {archive.name}"], actual
    return [], actual


def _check_manifest(
    archive: Archive, digest: str | None, manifests_dir: Path, plan: Manifest
) -> list[str]:
    path = manifests_dir / _manifest_name(archive.target)
    try:
        manifest = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as err:
        return [f"{path.name} cannot be read: {err}"]
    problems = []
    if _releases(manifest) != _releases(plan):
        problems.append(
            f"{path.name} releases {_releases(manifest)}, the plan {_releases(plan)}"
        )
    if manifest.get("announcement_tag") != plan.get("announcement_tag"):
        problems.append(
            f"{path.name} was built for tag {manifest.get('announcement_tag')!r}, "
            f"the plan releases {plan.get('announcement_tag')!r}"
        )
    built = (
        manifest.get("artifacts", {})
        .get(archive.name, {})
        .get("checksums", {})
        .get("sha256")
    )
    if digest is not None and built != digest:
        problems.append(f"{path.name} records another sha256 for {archive.name}")
    return problems


def check(plan: Manifest, release_dist: Path) -> list[str]:
    """Why the verified build cannot stand in for dist's local builds; empty when it can."""
    try:
        archives = planned_archives(plan)
    except ValueError as err:
        return [str(err)]
    archives_dir, manifests_dir = (
        release_dist / "archives",
        release_dist / "dist-manifests",
    )
    problems: list[str] = []
    for archive in archives:
        found, digest = _check_archive(archive, archives_dir)
        problems += found + _check_manifest(archive, digest, manifests_dir, plan)
    expected_archives = {name for a in archives for name in (a.name, a.checksum)}
    expected_manifests = {_manifest_name(a.target) for a in archives}
    for folder, expected in (
        (archives_dir, expected_archives),
        (manifests_dir, expected_manifests),
    ):
        extra = sorted(p.name for p in folder.glob("*") if p.name not in expected)
        if extra:
            problems.append(
                f"{folder.name}/ holds files the plan does not list: {', '.join(extra)}"
            )
    return problems


def stage(plan: Manifest, release_dist: Path, out: Path) -> list[Path]:
    """Copy the planned archives, checksums and manifests into ``out``, flat."""
    out.mkdir(parents=True, exist_ok=True)
    staged = []
    for archive in planned_archives(plan):
        for source in (
            release_dist / "archives" / archive.name,
            release_dist / "archives" / archive.checksum,
            release_dist / "dist-manifests" / _manifest_name(archive.target),
        ):
            staged.append(Path(shutil.copy2(source, out / source.name)))
    return staged


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Stage the verified archives for dist.")
    parser.add_argument("plan", type=Path, help="dist's plan manifest (JSON)")
    parser.add_argument(
        "release_dist", type=Path, help="the fetched release-dist directory"
    )
    parser.add_argument("out", type=Path, help="where to stage the files")
    args = parser.parse_args(argv)
    try:
        plan = json.loads(args.plan.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as err:
        print(f"error: the plan cannot be read: {err}", file=sys.stderr)
        return 1
    problems = check(plan, args.release_dist)
    if problems:
        for problem in problems:
            print(f"error: {problem}", file=sys.stderr)
        return 1
    for path in stage(plan, args.release_dist, args.out):
        print(path.name)
    return 0


if __name__ == "__main__":
    sys.exit(main())
