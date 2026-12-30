#!/usr/bin/env python3
"""Release tags and the provenance gate for stable releases.

A candidate is an ``rc/vX.Y.Z-rc.N`` tag cut on demand. A stable ``vX.Y.Z`` tag
may publish only when a passed candidate for the same version tested the tree
being promoted: the same tree, or one that differs only in the changelog and in
the files release-please versions, where each changed line swaps the
candidate's version for ``X.Y.Z``. Both publish from publish-pypi.yml. A stable tag
runs no heavy tier and inherits the candidate's: the passed run must list a successful
``heavy / heavy-gate`` and ``Heavy tier suites`` job (CANDIDATE_JOBS).

Subcommands:
  parse-tag TAG
      print the Cargo and PyPI versions for a candidate or stable tag, whether
      it is stable, and ``active=true`` when publish-pypi.yml handles it (a
      candidate, or a stable tag of major 3 or later)
  manifest-tag [--manifest PATH]
      print ``tag=`` and the tag that release-please gives the root package's version
      in the manifest: ``rc/vX.Y.Z-rc.N`` for a candidate, ``vX.Y.Z`` for a stable
      version; exit 1 when the manifest has neither
  check-stable TAG --repo OWNER/NAME --sha SHA
      exit 0 when TAG points at SHA (the commit the workflow runs on) and a
      passed candidate tested that tree, up to the version swap described above,
      with its heavy tier and suite check successful, not skipped
  verify-tag TAG SHA
      exit 0 when TAG on the remote still resolves to SHA; run it right before
      publishing, so a tag moved after the check cannot be released
  check-dist DIR --version VERSION [--project NAME] [--sdist] [--wheels N]
                 [--wheel-targets-from WORKFLOW]
      exit 0 when DIR holds exactly the files an upload of NAME VERSION may
      carry: no extras, each file named for NAME and VERSION, and the project
      name and version inside each file's own metadata equal to them. Run it in
      an upload job, after the download and before the upload
  check-peer-gate TAG --repo OWNER/NAME --sha SHA --workflow FILE --own-workflow FILE
                  --run-id ID
      exit 0 when the other release workflow (--workflow) ran its release gate, axe and
      TypeScript SDK referee jobs for this same tag push and each concluded success. This run (ID, of --own-workflow) and
      the peer run must each be the only push run of their workflow for this tag and
      commit within 10 minutes of the anchor, which is this run's creation time. A
      manual dispatch anchors on the push run of --own-workflow, and needs exactly one
      such push run in the whole history. Both workflows' runs are listed again on
      every poll and once more right before accepting. Waits for the peer run and its
      job, and fails closed on anything else: two pushes, no such run, a job that did
      not succeed, a token that cannot read runs, an answer that is incomplete, or a
      wait that runs out. Read-only
  check-draft TAG --repo OWNER/NAME [--app-slug SLUG]
      exit 0 when the release for TAG is unpublished and was created by
      github-actions[bot] or SLUG[bot] (release-please); read-only
  route-tag TAG
      print ``gated=true`` for vX.Y.Z of major 3 or later (the dist pipeline) and
      ``gated=false`` for earlier majors (publish the release-please draft only);
      exit 1 for any other tag, so a bad tag never skips the gate
  route-plugin TAG [--root DIR]
      for a first-party plugin tag ``plugin-<name>-vX.Y.Z``, check that
      ``plugins/<name>/slopvac-plugin.toml`` under DIR has the id ``<name>`` and
      the version ``X.Y.Z``, and print ``name=``, ``version=``, ``kind=``,
      ``environment=`` (the signing environment of the kind) and ``slopvac_api=``
      lines for ``$GITHUB_OUTPUT``; exit 1 for anything else
"""

from __future__ import annotations

import argparse
import decimal
import email.parser
import json
import re
import subprocess
import sys
import tarfile
import time
import tomllib
import zipfile
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any

# The repo's one escaper for text in the job log ships next to this script. Tests load this
# file by path, so add its directory, as scripts/action_v3.py does.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_escape import escape_workflow_data

# SemVer forbids leading zeros in every numeric field, and \d would also accept
# non-ASCII digits, so each field is spelled out.
_NUM = r"(?:0|[1-9][0-9]*)"
_BASE = rf"{_NUM}\.{_NUM}\.{_NUM}"
_RC_TAG = re.compile(rf"rc/v(?P<base>{_BASE})-rc\.(?P<n>[1-9][0-9]*)")
_STABLE_TAG = re.compile(rf"v(?P<base>{_BASE})")
# Tags of the slopvac-plugin SDK, published by publish-plugin-sdk.yml.
_SDK_TAG = re.compile(rf"slopvac-plugin-v{_BASE}")
# A first-party plugin tag, as release-please makes it from the component
# plugin-<name> (scripts/sync_release_please_crates.py). The name rule is the one
# that script and scripts/release_ruleset.py use; a plugin id must also start with
# a letter and must not be `core` (plugins.md, section 9).
_PLUGIN_TAG = re.compile(
    rf"plugin-(?P<name>[a-z0-9]+(?:-[a-z0-9]+)*)-v(?P<version>{_BASE})"
)
PLUGINS_DIR = "plugins"
PLUGIN_MANIFEST = "slopvac-plugin.toml"
# The signing environment of each plugin kind. A code plugin runs on the user's
# machine, so its environment may require more approvals than a data plugin's.
PLUGIN_ENVIRONMENTS = {"data": "plugins-signing", "code": "plugins-signing-code"}
_STABLE_VERSION = re.compile(rf"(?P<major>{_NUM})\.{_NUM}\.{_NUM}")
_PRE_VERSION = re.compile(rf"(?P<major>{_NUM})\.{_NUM}\.{_NUM}(?:a|b|rc)[0-9]+")
CANDIDATE_WORKFLOW = "publish-pypi.yml"
# Releases from this major version on need a passed candidate. 2.x candidates are
# untagged branch builds, so they cannot satisfy a candidate-tag gate.
GATED_FROM_MAJOR = 3
PER_PAGE = 100
MAX_PAGES = 10

# The peer release-gate check waits up to two hours. The gate job's own timeout is 90
# minutes, so a peer run that started at the same time has finished by then.
PEER_WAIT_SECONDS = 120 * 60
PEER_POLL_SECONDS = 60
# Both workflows start from one tag push, so their runs are created within seconds of
# each other, a little longer when the queue is slow. A run counts as part of this push
# only when it was created within this many seconds of the anchor, on either side.
# Inside that window the check needs exactly one push run of each workflow. The runs
# API gives no push identity that both workflows share, so two pushes of one tag and
# commit that are closer together than the window cannot be told apart, and the check
# refuses them. Ten minutes covers a slow queue. Runs outside the window are ignored,
# passed or failed.
PEER_WINDOW_SECONDS = 600
_RUN_ID = re.compile(r"[0-9]+")
# A reusable call lists its job as "<caller job name> / <job name>", and the callers
# name their job differently, so the check matches the end of the name.
GATE_JOB_SUFFIX = "/ Release gate (command items)"
# The axe job of a11y.yml, listed as "<caller> / HTML report accessibility / <name>".
AXE_JOB_SUFFIX = "/ axe-core on the HTML report"
# The referee job of ts-sdk-referee.yml, listed as "<caller> / TypeScript SDK referee / <name>".
REFEREE_JOB_SUFFIX = "/ Referee the TypeScript examples"
# The jobs `check-peer-gate` waits for by default, as (name suffix, label) pairs: every job of
# the peer's release-gate.yml call, so a release that waits for its peer signs and hosts
# nothing before the peer's TypeScript SDK referee passed on the same tag push.
PEER_GATE_JOBS = (
    (GATE_JOB_SUFFIX, "release gate"),
    (AXE_JOB_SUFFIX, "axe"),
    (REFEREE_JOB_SUFFIX, "TypeScript SDK referee"),
)
_WORKFLOW_FILE = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]*\.ya?ml")

Runner = Callable[[Sequence[str]], str]


@dataclass(frozen=True)
class Candidate:
    cargo_version: str
    pypi_version: str


@dataclass(frozen=True)
class ReleaseTag:
    cargo_version: str
    pypi_version: str
    stable: bool
    active: bool


def tag_kind(tag: str) -> str | None:
    """Return ``"rc"`` for an ``rc/vX.Y.Z-rc.N`` tag, ``"stable"`` for a ``vX.Y.Z``
    tag, and None for any other text. The whole string must match.
    """
    if _RC_TAG.fullmatch(tag):
        return "rc"
    if _STABLE_TAG.fullmatch(tag):
        return "stable"
    return None


def parse_candidate_tag(tag: str) -> Candidate:
    match = _RC_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a candidate tag (expected rc/vX.Y.Z-rc.N): {tag}")
    base, n = match["base"], match["n"]
    return Candidate(cargo_version=f"{base}-rc.{n}", pypi_version=f"{base}rc{n}")


def parse_release_tag(tag: str) -> ReleaseTag:
    """Parse a candidate or a stable tag of the single 3.x PyPI publisher.

    ``active`` is false for a stable tag below major 3: those releases do not
    publish binary wheels, so publish-pypi.yml does nothing for them.
    """
    stable = _STABLE_TAG.fullmatch(tag)
    if stable is None:
        candidate = parse_candidate_tag(tag)
        return ReleaseTag(
            candidate.cargo_version, candidate.pypi_version, stable=False, active=True
        )
    base = stable["base"]
    return ReleaseTag(base, base, stable=True, active=requires_gate(base))


def manifest_tag(manifest: Path) -> str:
    """The tag of the root package's version in a release-please manifest.

    The merge queue's release build (release-build.yml) runs before the tag exists, on the
    commit that release-please then tags: ``rc/vX.Y.Z-rc.N`` for a candidate (component
    ``rc``, tag separator ``/``), ``vX.Y.Z`` for a stable version.
    """
    versions = json.loads(manifest.read_text(encoding="utf-8"))
    version = versions.get(".") if isinstance(versions, dict) else None
    if not isinstance(version, str) or not version:
        raise ValueError(f"{manifest} has no version for the root package")
    tag = f"v{version}" if _STABLE_VERSION.fullmatch(version) else f"rc/v{version}"
    parse_release_tag(tag)
    return tag


def requires_gate(version: str) -> bool:
    """True for a stable X.Y.Z version of major 3 or later.

    A prerelease (``3.0.0rc1``) is a candidate itself and is never gated.
    """
    match = _STABLE_VERSION.fullmatch(version)
    if match is not None:
        return int(match["major"]) >= GATED_FROM_MAJOR
    if _PRE_VERSION.fullmatch(version):
        return False
    raise ValueError(f"not a version: {version}")


def route_tag(tag: str) -> bool:
    """True when the dist pipeline and its provenance gate apply to ``tag``."""
    match = _STABLE_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    return requires_gate(match["base"])


@dataclass(frozen=True)
class PluginRoute:
    name: str
    version: str
    kind: str
    environment: str
    slopvac_api: int


def route_plugin(tag: str, root: Path) -> PluginRoute:
    """Check a plugin tag against the manifest of its directory under ``root``."""
    match = _PLUGIN_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a plugin tag (expected plugin-<name>-vX.Y.Z): {tag}")
    name, version = match["name"], match["version"]
    if not name[0].isalpha() or name == "core":
        raise ValueError(f"{tag}: {name!r} is not a first-party plugin id")
    directory = root / PLUGINS_DIR / name
    rel = f"{PLUGINS_DIR}/{name}/{PLUGIN_MANIFEST}"
    # A link could point the release at files outside the plugin's own directory.
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError(f"{tag}: {PLUGINS_DIR}/{name}/ is not a directory")
    manifest_path = directory / PLUGIN_MANIFEST
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"{tag}: {rel} is missing")
    try:
        manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        raise ValueError(f"{rel} does not parse: {err}") from err
    if manifest.get("id") != name:
        raise ValueError(
            f"{rel}: id {manifest.get('id')!r} does not match the tag name {name!r}"
        )
    if manifest.get("version") != version:
        raise ValueError(
            f"tag {tag} names {version}, but {rel} has {manifest.get('version')!r}"
        )
    kind = manifest.get("kind")
    if not isinstance(kind, str) or kind not in PLUGIN_ENVIRONMENTS:
        raise ValueError(f"{rel}: kind {kind!r} is not data or code")
    api = manifest.get("slopvac_api")
    # bool is an int in Python; TOML `true` is not an API version.
    if isinstance(api, bool) or not isinstance(api, int) or api < 1:
        raise ValueError(f"{rel}: slopvac_api {api!r} is not a positive integer")
    return PluginRoute(name, version, kind, PLUGIN_ENVIRONMENTS[kind], api)


PROJECT = "slopvac"
MAX_METADATA_BYTES = 1 << 20
_DIST_INFO_METADATA = re.compile(r"[^/]+\.dist-info/METADATA")
_WHEEL_TAGS = r"[A-Za-z0-9_.]+-[A-Za-z0-9_.]+-[A-Za-z0-9_.]+"


def _normalise(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _metadata_problems(text: bytes, what: str, project: str, version: str) -> list[str]:
    fields = email.parser.BytesParser().parsebytes(text, headersonly=True)
    problems = []
    if _normalise(fields.get("Name", "")) != _normalise(project):
        problems.append(f"{what}: project is {fields.get('Name')!r}, not {project!r}")
    if fields.get("Version") != version:
        problems.append(
            f"{what}: version is {fields.get('Version')!r}, not {version!r}"
        )
    return problems


def _read_capped(member) -> bytes:
    if member is None:
        raise ValueError("metadata is not a file")
    with member:
        data = member.read(MAX_METADATA_BYTES + 1)
    if len(data) > MAX_METADATA_BYTES:
        raise ValueError(f"metadata is larger than {MAX_METADATA_BYTES} bytes")
    return data


def _wheel_problems(path: Path, project: str, version: str) -> list[str]:
    try:
        with zipfile.ZipFile(path) as wheel:
            found = [n for n in wheel.namelist() if _DIST_INFO_METADATA.fullmatch(n)]
            if len(found) != 1:
                return [
                    f"{path.name}: expected one dist-info/METADATA, found {len(found)}"
                ]
            data = _read_capped(wheel.open(found[0]))
    except (zipfile.BadZipFile, ValueError, OSError) as err:
        return [f"{path.name}: unreadable wheel: {err}"]
    return _metadata_problems(data, path.name, project, version)


def _sdist_problems(path: Path, project: str, version: str) -> list[str]:
    try:
        with tarfile.open(path, "r:gz") as sdist:
            data = _read_capped(sdist.extractfile(f"{project}-{version}/PKG-INFO"))
    except (tarfile.TarError, KeyError, ValueError, OSError) as err:
        return [f"{path.name}: unreadable sdist: {err}"]
    return _metadata_problems(data, path.name, project, version)


# One matrix row per line of the `include` list, as JSON: `{"os":...,"target":"T",...}`.
_TARGET_LINE = re.compile(r'^\s+\{[^\n]*?"target":"([^"\s]+)"', re.MULTILINE)


def wheel_targets(workflow: Path) -> list[str]:
    """Return the build targets of a wheels workflow's full matrix, in order.

    The matrix lists one JSON row per line; a pull request builds only some of them, but
    a release builds every row, so every row counts here. The CLI and the plugin SDK jobs
    list the same targets, so each target counts once.
    """
    found = list(dict.fromkeys(_TARGET_LINE.findall(workflow.read_text(encoding="utf-8"))))
    if not found:
        raise ValueError(f"no build targets in {workflow}")
    return found


def _tag_target(platform_tag: str) -> str | None:
    """Map one wheel platform tag to the Rust target that builds it."""
    arch = next(
        (
            rust
            for suffix, rust in (
                ("_x86_64", "x86_64"),
                ("_arm64", "aarch64"),
                ("_aarch64", "aarch64"),
            )
            if platform_tag.endswith(suffix)
        ),
        None,
    )
    if arch is None:
        return None
    if platform_tag.startswith("macosx_"):
        return f"{arch}-apple-darwin"
    if platform_tag.startswith("manylinux"):
        return f"{arch}-unknown-linux-gnu"
    if platform_tag.startswith("musllinux_"):
        return f"{arch}-unknown-linux-musl"
    return None


def _wheel_target(name: str) -> str | None:
    """Return the one target all of a wheel's platform tags name, else None."""
    platform = name.removesuffix(".whl").rsplit("-", 1)[-1]
    targets = {_tag_target(tag) for tag in platform.split(".")}
    return targets.pop() if len(targets) == 1 else None


def _target_problems(wheel_files: list[Path], targets: Sequence[str]) -> list[str]:
    problems: list[str] = []
    seen: dict[str, int] = {}
    for path in wheel_files:
        target = _wheel_target(path.name)
        if target is None or target not in targets:
            problems.append(
                f"{path.name}: unexpected wheel, not built for a listed target"
            )
        else:
            seen[target] = seen.get(target, 0) + 1
    for target in targets:
        if target not in seen:
            problems.append(f"missing wheel for {target}")
        elif seen[target] > 1:
            problems.append(f"two wheels for {target}")
    return problems


def check_dist(
    directory: Path,
    version: str,
    *,
    project: str = PROJECT,
    sdist: bool = False,
    wheels: int | None = None,
    targets: Sequence[str] | None = None,
) -> None:
    """Fail unless ``directory`` holds exactly the files an upload may carry.

    File names alone prove nothing, since a build backend can write any file next
    to the expected ones. Each file's own metadata must name ``project`` and
    ``version``. Expect one sdist when ``sdist`` is set and none otherwise, and
    ``wheels`` wheels (at least one when ``wheels`` is None). When ``targets`` is
    given, the wheels must be exactly one per listed Rust target, judged by each
    wheel's platform tag, so a right count of wrong wheels fails.
    """
    if not (_STABLE_VERSION.fullmatch(version) or _PRE_VERSION.fullmatch(version)):
        raise ValueError(f"not a version: {version}")
    if not directory.is_dir():
        raise ValueError(f"no distribution directory: {directory}")
    wheel_name = re.compile(
        rf"{re.escape(project)}-{re.escape(version)}-{_WHEEL_TAGS}\.whl"
    )
    sdist_name = f"{project}-{version}.tar.gz"
    problems: list[str] = []
    wheel_files: list[Path] = []
    sdist_files: list[Path] = []
    for entry in sorted(directory.iterdir()):
        if entry.is_symlink() or not entry.is_file():
            problems.append(f"{entry.name}: not a regular file")
        elif wheel_name.fullmatch(entry.name):
            wheel_files.append(entry)
        elif entry.name == sdist_name:
            sdist_files.append(entry)
        else:
            problems.append(f"{entry.name}: unexpected file for {project} {version}")
    if sdist != bool(sdist_files):
        problems.append(
            f"expected {'one sdist' if sdist else 'no sdist'}, found {len(sdist_files)}"
        )
    if wheels is None and not wheel_files:
        problems.append("no wheels found")
    if wheels is not None and len(wheel_files) != wheels:
        problems.append(f"expected {wheels} wheels, found {len(wheel_files)}")
    if targets is not None:
        problems += _target_problems(wheel_files, targets)
    for path in wheel_files:
        problems += _wheel_problems(path, project, version)
    for path in sdist_files:
        problems += _sdist_problems(path, project, version)
    if problems:
        raise ValueError("; ".join(problems))


def run_command(argv: Sequence[str], timeout: float | None = None) -> str:
    """Run ``argv`` and return its output; ``timeout`` (seconds) turns a hang into an error.

    The output is decoded as strict UTF-8 with no newline translation, so a
    git blob keeps its CRLF and CR line endings. Output that is not UTF-8
    raises UnicodeDecodeError.
    """
    try:
        done = subprocess.run(argv, capture_output=True, check=False, timeout=timeout)
    except subprocess.TimeoutExpired as err:
        raise RuntimeError(
            f"{' '.join(argv)} timed out after {timeout} seconds"
        ) from err
    if done.returncode != 0:
        stderr = done.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{' '.join(argv)} failed: {stderr}")
    return done.stdout.decode("utf-8")


def _run_proves(run: dict, candidate: str, sha: str) -> bool:
    """A run proves a candidate only when it is that tag's push run at that commit."""
    return (
        run.get("conclusion") == "success"
        and run.get("status") == "completed"
        and run.get("event") == "push"
        and run.get("head_sha") == sha
        and run.get("head_branch") == candidate
        and run.get("path") == f".github/workflows/{CANDIDATE_WORKFLOW}"
    )


# The jobs of the proving candidate run that must each be listed once in the attempt the run list
# reported and have concluded success. A stable tag runs no heavy tier of its own: it inherits the
# candidate's. `heavy / heavy-gate` is heavy.yml's gate (scope full, every shipped target),
# called from publish-pypi.yml's job `heavy`; "Heavy tier suites" is that workflow's check
# that each Rust suite the release gate once ran passed a test there. A run concludes success
# with a skipped job, so the run's own conclusion does not show either.
CANDIDATE_JOBS = ("heavy / heavy-gate", "Heavy tier suites")


def _inherited_job_problems(
    run: dict[str, Any], candidate: str, sha: str, repo: str, runner: Runner
) -> list[str]:
    """Why ``run`` lacks a successful job of each name in CANDIDATE_JOBS; empty when not.

    The jobs come from the attempt the run list reported, not from `filter=latest`, which
    would follow a rerun that started after that list was read. The run is read again after
    its jobs, and the jobs count only while that attempt is still its current one, completed
    with success (``_run_proves``). Raises ``ValueError`` when the run's job list cannot be
    read in full.
    """
    run_id, attempt = run.get("id"), run.get("run_attempt")
    if type(run_id) is not int:
        raise ValueError(f"cannot read a candidate run: its id is {run_id!r}")
    if type(attempt) is not int:
        raise ValueError(f"cannot read candidate run {run_id}: its run_attempt is {attempt!r}")
    def read(argv: Sequence[str], timeout: float | None = None) -> str:
        return runner(argv)

    budget = _Budget(lambda: 0.0, float("inf"))
    jobs = _read_pages(
        read,
        f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs",
        "jobs",
        f"the jobs of run {run_id} attempt {attempt}",
        budget,
    )
    problems: list[str] = []
    for name in CANDIDATE_JOBS:
        found = [job for job in jobs if job.get("name") == name]
        if len(found) != 1:
            problems.append(f"run {run_id}: {name} is listed {len(found)} times, not once")
        elif found[0].get("conclusion") != "success":
            problems.append(
                f"run {run_id}: {name} concluded {found[0].get('conclusion')}, not success"
            )
    current = _get(read, f"repos/{repo}/actions/runs/{run_id}", f"run {run_id}", budget)
    if not (
        isinstance(current, dict)
        and type(current.get("run_attempt")) is int
        and current["run_attempt"] == attempt
        and _run_proves(current, candidate, sha)
    ):
        problems.append(
            f"run {run_id}: attempt {attempt} is no longer its current completed, "
            "successful attempt"
        )
    return problems


def _candidate_run_problems(candidate: str, sha: str, repo: str, runner: Runner) -> list[str]:
    """Why no run of the candidate workflow proves ``candidate`` at ``sha``; empty when one does.

    A run proves it when it is that tag's successful push run (``_run_proves``) and it lists a
    successful job of each name in CANDIDATE_JOBS.
    """
    passed = [
        run for run in _candidate_runs(repo, sha, runner) if _run_proves(run, candidate, sha)
    ]
    if not passed:
        return [f"{candidate}: no successful {CANDIDATE_WORKFLOW} run of that tag at {sha}"]
    inherited = [_inherited_job_problems(run, candidate, sha, repo, runner) for run in passed]
    if any(not found for found in inherited):
        return []
    return [f"{candidate}: {found}" for found in inherited[0]]


def _collect_pages(fetch_page: Callable[[int], list], what: str) -> list:
    """Every item of a paged list: ``fetch_page(n)`` returns page ``n``, a short page ends it.

    Each caller validates its own pages and raises its own errors.
    """
    items: list = []
    for page in range(1, MAX_PAGES + 1):
        batch = fetch_page(page)
        items.extend(batch)
        if len(batch) < PER_PAGE:
            return items
    raise ValueError(f"more than {MAX_PAGES * PER_PAGE} {what}; refusing to guess")


def _candidate_runs(repo: str, sha: str, runner: Runner) -> list[dict]:
    """Every completed push run of the candidate workflow at ``sha``, page by page."""

    def fetch(page: int) -> list:
        data = json.loads(
            runner(
                [
                    "gh",
                    "api",
                    (
                        f"repos/{repo}/actions/workflows/{CANDIDATE_WORKFLOW}/runs"
                        f"?head_sha={sha}&event=push&status=completed"
                        f"&per_page={PER_PAGE}&page={page}"
                    ),
                ]
            )
        )
        return data.get("workflow_runs", [])

    return _collect_pages(fetch, f"candidate runs at {sha}")


RELEASE_PLEASE_CONFIG = "release-please-config.json"
RELEASE_PLEASE_MANIFEST = ".release-please-manifest.json"
# The root package's changelog. The gate never takes this path from the config
# it checks, so a config cannot exempt itself or another file.
CHANGELOG = "CHANGELOG.md"
# The file each release type versions besides the extra files.
_RELEASE_TYPE_FILES = {"simple": ("version.txt",)}
_REGULAR_MODES = frozenset({"100644", "100755"})


def _strict_json(text: str) -> Any:
    """Parse ``text`` as JSON, rejecting ``NaN``, ``Infinity`` and ``-Infinity``."""

    def reject(constant: str) -> object:
        raise ValueError(f"{constant} is not JSON")

    # Decimal keeps ``1e400`` and ``1e401`` apart; float makes both infinity.
    return json.loads(text, parse_constant=reject, parse_float=decimal.Decimal)


def _release_files(text: str) -> frozenset[str]:
    """The files release-please versions for the root package, from its config text.

    Those are the root package's ``extra-files``, the release-please manifest,
    and the release type's own version file.
    """
    try:
        config = _strict_json(text)
        root = config["packages"]["."]
        paths = {RELEASE_PLEASE_MANIFEST}
        release_type = root.get("release-type", config.get("release-type"))
        paths.update(_RELEASE_TYPE_FILES.get(release_type, ()))
        for entry in root.get("extra-files", []):
            path = entry if isinstance(entry, str) else entry["path"]
            if not isinstance(path, str):
                raise TypeError(f"extra file path {path!r}")
            paths.add(path)
    except (ValueError, KeyError, TypeError, AttributeError) as err:
        raise ValueError(f"cannot read {RELEASE_PLEASE_CONFIG}: {err}") from err
    return frozenset(paths)


# A character that continues a version token: a SemVer identifier character,
# or the dot, dash or plus that joins identifiers.
_VERSION_CHARS = "0-9A-Za-z.+_!-"


def _version_swap(base: str, n: str) -> Callable[[str], str]:
    """Replace each spelling of the candidate version ``base`` rc ``n`` with ``base``.

    The spellings are SemVer ``X.Y.Z-rc.N`` and PEP 440 ``X.Y.ZrcN`` or
    ``X.Y.Z-rcN``. Only a whole version token is replaced: a token character
    before it, other than a lone ``v`` prefix, or after it, other than a dot
    that ends the token, means a longer version, which stays as it is.
    """
    spelled = re.compile(
        rf"(?:(?<![{_VERSION_CHARS}])|(?<=(?<![{_VERSION_CHARS}])v))"
        rf"{re.escape(base)}(?:-rc\.|rc|-rc){n}"
        rf"(?![0-9A-Za-z_+-]|\.[{_VERSION_CHARS}])"
    )
    return lambda line: spelled.sub(base, line)


def _swap_problem(old: str, new: str, swap: Callable[[str], str]) -> str | None:
    """Why ``new`` is not ``old`` with the version swapped, or None when it is."""
    old_lines = old.splitlines(keepends=True)
    new_lines = new.splitlines(keepends=True)
    if len(old_lines) != len(new_lines):
        return "lines added or removed"
    for number, (before, after) in enumerate(
        zip(old_lines, new_lines, strict=True), start=1
    ):
        if before != after and swap(before) != after:
            return f"line {number} changes more than the version"
    return None


def _text_blob(blob: str, runner: Runner) -> str | None:
    """The text of ``blob``, line endings kept, or None when it is binary or not UTF-8."""
    try:
        content = runner(["git", "cat-file", "blob", blob])
    except UnicodeDecodeError:
        return None
    return None if "\0" in content else content


README = "README.md"
# The root package keys the going-stable pull request removes or changes.
_CANDIDATE_KEYS = ("component", "tag-separator", "include-component-in-tag")


def _pin_swap(base: str) -> Callable[[str], str]:
    """Replace the pre-commit pin ``rev: vA.B.C # x-release-please-version``.

    Only the line that carries the release marker counts, so another hook's
    ``rev:`` line is never a pin. The swap writes ``rev: v`` ``base``.

    Candidates leave the README pin at the last stable release, and the stable
    release moves it to ``base``. A longer version stays as it is.
    """
    pin = re.compile(
        rf"^(\s*(?:-\s+)?rev: v){_BASE}(?![0-9A-Za-z.+_!-])"
        r"(?P<rest>\s+#\s*x-release-please-version\s*)$"
    )
    return lambda line: pin.sub(lambda found: found[1] + base + found["rest"], line)


def _json_differences(old: object, new: object, where: str = "") -> list[str]:
    """The key paths at which the JSON values ``old`` and ``new`` differ.

    Values of different JSON types differ, so ``false`` is not ``0``. A list
    whose length changed differs as a whole.
    """
    if isinstance(old, dict) and isinstance(new, dict):
        found: list[str] = []
        for key in sorted(old.keys() | new.keys()):
            path = f"{where}[{json.dumps(key)}]"
            if key in old and key in new:
                found.extend(_json_differences(old[key], new[key], path))
            else:
                found.append(path)
        return found
    if isinstance(old, list) and isinstance(new, list) and len(old) == len(new):
        return [
            path
            for index, (before, after) in enumerate(zip(old, new, strict=True))
            for path in _json_differences(before, after, f"{where}[{index}]")
        ]
    if type(old) is type(new) and old == new:
        return []
    return [where or "the whole file"]


def _gains_only_readme(old: list, new: list) -> bool:
    """Whether ``new`` is ``old`` in order with only README.md entries added."""
    kept = 0
    for entry in new:
        if kept < len(old) and not _json_differences(old[kept], entry):
            kept += 1
        elif (entry.get("path") if isinstance(entry, dict) else entry) != README:
            return False
    return kept == len(old)


def _drop_going_stable(old: dict, new: dict) -> None:
    """Remove from root packages ``old`` and ``new`` what going stable changes.

    That is ``prerelease`` from true to false or removed, the candidate tag
    keys removed or changed, and README.md entries added to ``extra-files``.
    The ``extra-files`` key may appear only with README.md entries in it, and
    never goes away.
    """
    if old.get("prerelease") is True and new.get("prerelease", False) is False:
        del old["prerelease"]
        new.pop("prerelease", None)
    for key in _CANDIDATE_KEYS:
        if key in old:
            del old[key]
            new.pop(key, None)
    if "extra-files" not in new:
        return
    new_files = new["extra-files"]
    if "extra-files" in old:
        old_files = old["extra-files"]
    elif new_files:
        old_files = []
    else:
        return
    if (
        isinstance(old_files, list)
        and isinstance(new_files, list)
        and _gains_only_readme(old_files, new_files)
    ):
        old.pop("extra-files", None)
        del new["extra-files"]


def _line_swap(
    path: str,
    versioned: frozenset[str],
    swap: Callable[[str], str],
    pin: Callable[[str], str],
) -> Callable[[str], str]:
    """How a line of ``path`` may change: the version swap, the README pin, or both."""
    if path != README:
        return swap
    if path not in versioned:
        return pin
    return lambda line: pin(swap(line))


def _config_problem(old_text: str, new_text: str) -> str | None:
    """Why the stable release config is not the candidate's gone stable, or None."""
    try:
        old = _strict_json(old_text)
        new = _strict_json(new_text)
        old_root = old["packages"]["."]
        new_root = new["packages"]["."]
        if not isinstance(old_root, dict) or not isinstance(new_root, dict):
            raise TypeError("the root package is not an object")
    except (ValueError, KeyError, TypeError) as err:
        return f"cannot read: {err}"
    _drop_going_stable(old_root, new_root)
    differences = _json_differences(old, new)
    if differences:
        return f"changes {', '.join(differences)} beyond going stable"
    return None


def _promotion_problems(
    candidate_tree: str,
    stable_tree: str,
    base: str,
    n: str,
    runner: Runner,
) -> list[str]:
    """Why the stable tree is not the candidate tree with only its version promoted.

    An empty list means each differing path is the text changelog, the release
    config gone stable, or a file release-please versions whose differing lines
    change only ``base`` rc ``n`` to ``base``. In README.md a line may also move
    its ``rev: vA.B.C`` pin to ``base``. An added, removed, renamed, binary or
    mode-changed path is a problem. Raises RuntimeError on a git error and
    ValueError on a bad stable config.
    """
    versioned = _release_files(
        runner(["git", "cat-file", "blob", f"{stable_tree}:{RELEASE_PLEASE_CONFIG}"])
    )
    raw = runner(
        ["git", "diff-tree", "-r", "--no-renames", "-z", candidate_tree, stable_tree]
    )
    fields = raw.split("\0")
    if fields[-1] != "" or len(fields) % 2 != 1:
        raise RuntimeError(f"cannot parse git diff-tree output: {raw[:200]!r}")
    swap = _version_swap(base, n)
    pin = _pin_swap(base)
    problems: list[str] = []
    for meta, path in zip(fields[0:-1:2], fields[1:-1:2], strict=True):
        parts = meta.lstrip(":").split(" ")
        if not meta.startswith(":") or len(parts) != 5:
            raise RuntimeError(f"cannot parse git diff-tree entry: {meta!r}")
        old_mode, new_mode, old_blob, new_blob, status = parts
        if status != "M":
            problems.append(f"{path}: added, removed or renamed")
        elif old_mode != new_mode or old_mode not in _REGULAR_MODES:
            problems.append(f"{path}: mode changed or not a regular file")
        elif path not in versioned and path not in (
            RELEASE_PLEASE_CONFIG,
            README,
            CHANGELOG,
        ):
            problems.append(f"{path}: not a version-bearing file")
        else:
            old = _text_blob(old_blob, runner)
            new = _text_blob(new_blob, runner)
            if old is None or new is None:
                problem = "binary"
            elif path == CHANGELOG:
                problem = None
            elif path == RELEASE_PLEASE_CONFIG:
                problem = _config_problem(old, new)
            else:
                problem = _swap_problem(
                    old, new, _line_swap(path, versioned, swap, pin)
                )
            if problem:
                problems.append(f"{path}: {problem}")
    return problems


def check_stable(
    tag: str, repo: str, event_sha: str, runner: Runner = run_command
) -> str:
    """Return the candidate tag that proves ``tag``, or raise ``ValueError``.

    ``event_sha`` is the commit the release workflow runs on. The tag must still
    point at it, so a tag moved after the event cannot borrow this check.
    """
    match = _STABLE_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    base = match["base"]
    stable_commit = runner(["git", "rev-parse", f"{tag}^{{commit}}"]).strip()
    if stable_commit != event_sha:
        raise ValueError(
            f"{tag} points at {stable_commit}, not the workflow commit {event_sha}"
        )
    stable_tree = runner(["git", "rev-parse", f"{tag}^{{tree}}"]).strip()
    refs = runner(["git", "tag", "--list", f"rc/v{base}-rc.*"]).split()
    candidates = [(t, m) for t in refs if (m := _RC_TAG.fullmatch(t)) is not None]
    if not candidates:
        raise ValueError(f"no candidate tag rc/v{base}-rc.N exists")
    # Newest candidate first, so the message names the closest miss.
    candidates.sort(key=lambda found: int(found[1]["n"]), reverse=True)
    problems: list[str] = []
    for candidate, parsed in candidates:
        if parsed["base"] != base:
            problems.append(f"{candidate}: not a candidate for {base}")
            continue
        tree = runner(["git", "rev-parse", f"{candidate}^{{tree}}"]).strip()
        if tree != stable_tree:
            try:
                diff = _promotion_problems(tree, stable_tree, base, parsed["n"], runner)
            except RuntimeError as err:
                # A git error is no verdict on this candidate, so an older
                # candidate must not pass in its place.
                raise ValueError(
                    f"{candidate}: cannot compare the trees with {tag}: {err}"
                ) from err
            except ValueError as err:
                diff = [f"cannot compare the trees: {err}"]
            if diff:
                problems.append(
                    f"{candidate}: tree differs from {tag} beyond the version: "
                    + ", ".join(diff)
                )
                continue
        sha = runner(["git", "rev-parse", f"{candidate}^{{commit}}"]).strip()
        unproven = _candidate_run_problems(candidate, sha, repo, runner)
        if not unproven:
            return candidate
        problems.extend(unproven)
    raise ValueError(
        "no passed candidate matches the stable tag: " + "; ".join(problems)
    )


def remote_tag_commit(tag: str, runner: Runner = run_command) -> str:
    """The commit ``tag`` resolves to on the remote, peeled for annotated tags."""
    ref = f"refs/tags/{tag}"
    lines = runner(["git", "ls-remote", "--tags", "origin", ref, f"{ref}^{{}}"])
    found: dict[str, str] = {}
    for line in lines.splitlines():
        sha, _, name = line.partition("\t")
        found[name.strip()] = sha.strip()
    resolved = found.get(f"{ref}^{{}}") or found.get(ref)
    if not resolved:
        raise ValueError(f"{tag} does not exist on the remote")
    return resolved


def verify_tag(tag: str, sha: str, runner: Runner = run_command) -> None:
    """Fail unless the remote tag still points at ``sha``."""
    if not any(p.fullmatch(tag) for p in (_STABLE_TAG, _SDK_TAG, _PLUGIN_TAG)):
        raise ValueError(
            "not a stable tag (expected vX.Y.Z, slopvac-plugin-vX.Y.Z or"
            f" plugin-<name>-vX.Y.Z): {tag}"
        )
    current = remote_tag_commit(tag, runner)
    if current != sha:
        raise ValueError(f"{tag} moved to {current}; the release was built from {sha}")


class _Budget:
    """The seconds left of the peer check's wait, read from an injectable clock."""

    def __init__(self, clock: Callable[[], float], seconds: float) -> None:
        self._clock = clock
        self.seconds = seconds
        self._deadline = clock() + seconds

    def left(self) -> float:
        return self._deadline - self._clock()


def _get(runner: Callable[..., str], url: str, what: str, budget: _Budget) -> object:
    """One read-only Actions API call, bounded by what is left of the wait."""
    left = budget.left()
    if left <= 0:
        raise ValueError(
            f"the peer release gate did not finish within {int(budget.seconds)} "
            f"seconds (reading {what})"
        )
    try:
        return json.loads(runner(["gh", "api", url], timeout=left))
    except (RuntimeError, json.JSONDecodeError) as err:
        raise ValueError(f"cannot read {what}: {err}") from err


def _parse_time(value: object, what: str) -> datetime:
    try:
        parsed = datetime.fromisoformat(str(value))
    except ValueError as err:
        raise ValueError(f"cannot read the start time of {what}") from err
    if not isinstance(value, str) or parsed.tzinfo is None:
        raise ValueError(f"cannot read the start time of {what}")
    return parsed


def _read_pages(
    runner: Callable[..., str], url: str, key: str, what: str, budget: _Budget
) -> list[dict]:
    """Every item under ``key`` of a paged Actions API list, checked against its total.

    A failed call, an error body, a list that does not match ``total_count`` and a
    missing or repeated ``id`` all mean the answer cannot be trusted, and the caller must
    not pass.
    """
    total: int | None = None

    def fetch(page: int) -> list:
        nonlocal total
        sep = "&" if "?" in url else "?"
        data = _get(runner, f"{url}{sep}per_page={PER_PAGE}&page={page}", what, budget)
        if not isinstance(data, dict) or {"message", "error", "errors"} & data.keys():
            raise ValueError(f"cannot read {what}: the answer is an error")
        count = data.get("total_count")
        if type(count) is not int or count < 0 or total not in (None, count):
            raise ValueError(f"cannot read {what}: bad total_count")
        total = count
        batch = data.get(key)
        if not isinstance(batch, list) or not all(isinstance(i, dict) for i in batch):
            raise ValueError(f"cannot read {what}: unexpected answer")
        return batch

    items = _collect_pages(fetch, what)
    if len(items) != total:
        raise ValueError(
            f"cannot read {what}: {len(items)} listed but total_count is {total}"
        )
    ids = [item.get("id") for item in items]
    if any(type(i) is not int for i in ids) or len(set(ids)) != len(ids):
        raise ValueError(f"cannot read {what}: an id is missing or repeated")
    return items


def _is_tag_push_run(run: dict, repo: str, tag: str, sha: str, workflow: str) -> bool:
    """A run counts only as this tag's push run of ``workflow`` in this repository."""
    head = run.get("head_repository")
    return (
        isinstance(head, dict)
        and head.get("full_name") == repo
        and run.get("event") == "push"
        and run.get("head_sha") == sha
        and run.get("head_branch") == tag
        and run.get("path") == f".github/workflows/{workflow}"
    )


def _created(run: dict, what: str) -> datetime:
    return _parse_time(run.get("created_at"), what)


def _push_runs(
    repo: str,
    tag: str,
    sha: str,
    workflow: str,
    runner: Callable[..., str],
    budget: _Budget,
) -> list[dict]:
    """Every push run of ``workflow`` for this tag and commit in this repository."""
    runs = _read_pages(
        runner,
        f"repos/{repo}/actions/workflows/{workflow}/runs?head_sha={sha}&event=push",
        "workflow_runs",
        f"the runs of {workflow}",
        budget,
    )
    return [run for run in runs if _is_tag_push_run(run, repo, tag, sha, workflow)]


def _in_window(runs: list[dict], anchor: datetime, window: float) -> list[dict]:
    return [
        run
        for run in runs
        if abs((_created(run, f"run {run['id']}") - anchor).total_seconds()) <= window
    ]


def _two_pushes(
    tag: str, sha: str, workflow: str, window: float, runs: list[dict]
) -> ValueError:
    """Two push runs of one stable tag mean a tag ruleset was off or something else went
    wrong. A maintainer has to look into it, so the text gives no way to clear it."""
    ids = sorted(run["id"] for run in runs)
    named = ", ".join(str(i) for i in ids[:-1]) + f" and {ids[-1]}"
    return ValueError(
        f"two push runs of {tag} at {sha} within {int(window // 60)} minutes "
        f"({workflow}): runs {named}; the tag rulesets should prevent this, and this "
        "check cannot pass while both runs exist"
    )


def _peer_job_state(run: dict, jobs: list[dict], suffix: str, label: str) -> bool:
    """True when the run's one job ending in ``suffix`` succeeded, False while it can
    still change. Raises ``ValueError`` when it did not succeed or is not exactly one.
    """
    run_id = run["id"]
    found = [j for j in jobs if str(j.get("name", "")).endswith(suffix)]
    if len(found) > 1:
        raise ValueError(
            f"run {run_id} has {len(found)} {label} jobs, not exactly one {label} job"
        )
    if not found:
        # A run that has not finished may not have listed the job yet.
        if run.get("status") == "completed":
            raise ValueError(f"run {run_id} has no {label} job")
        return False
    job = found[0]
    if job.get("status") != "completed":
        return False
    if job.get("conclusion") != "success":
        raise ValueError(
            f"the {label} job of run {run_id} did not succeed "
            f"(concluded {job.get('conclusion')})"
        )
    return True


def _peer_gate_state(
    run: dict,
    repo: str,
    runner: Callable[..., str],
    budget: _Budget,
    wanted: Sequence[tuple[str, str]] = PEER_GATE_JOBS,
) -> bool:
    """True when each wanted job of the run (the gate, axe and referee jobs by default)
    succeeded, False while any can still change.

    Raises ``ValueError`` when one did not succeed or cannot be told apart.
    """
    run_id = run["id"]
    jobs = _read_pages(
        runner,
        f"repos/{repo}/actions/runs/{run_id}/jobs?filter=latest",
        "jobs",
        f"the jobs of run {run_id}",
        budget,
    )
    # Both are read before either result decides, so a failure is never hidden by a
    # sibling that is still running.
    states = [_peer_job_state(run, jobs, suffix, label) for suffix, label in wanted]
    return all(states)


def _anchor(
    repo: str,
    tag: str,
    sha: str,
    own_workflow: str,
    run_id: str,
    runner: Callable[..., str],
    budget: _Budget,
) -> tuple[str, datetime, int | None]:
    """This run's event, the time the check measures from, and the pinned push run.

    A push run anchors on its own creation time, which a rerun keeps. A manual dispatch
    is created later than the push it publishes, so it anchors on the one push run of its
    own workflow for this tag and commit, and the check pins that run's id, which is
    ``None`` for a push run. Any other event is refused.
    """
    own = _get(runner, f"repos/{repo}/actions/runs/{run_id}", "this run", budget)
    if not isinstance(own, dict) or own.get("head_sha") != sha:
        raise ValueError(f"cannot read this run: it is not a run at {sha}")
    if own.get("path") != f".github/workflows/{own_workflow}":
        raise ValueError(f"cannot read this run: it is not a run of {own_workflow}")
    event = own.get("event")
    if event == "push":
        return event, _created(own, "this run"), None
    if event == "workflow_dispatch":
        pushes = _push_runs(repo, tag, sha, own_workflow, runner, budget)
        _require_one_push_in_history(pushes, tag, sha, own_workflow)
        return (
            event,
            _created(pushes[0], f"run {pushes[0]['id']}"),
            pushes[0]["id"],
        )
    raise ValueError(
        f"cannot read this run: it was started by {event!r}, not a push or a dispatch"
    )


def _require_one_push_in_history(
    pushes: list[dict], tag: str, sha: str, own_workflow: str
) -> None:
    """A dispatch needs exactly one push run of its workflow, whenever it ran.

    The check cannot tell which of two push runs belongs to the tag as it stands now, so
    it refuses and sends the maintainer back to the push run.
    """
    if not pushes:
        raise ValueError(
            f"no push run of {own_workflow} for {tag} at {sha} to anchor this dispatch"
        )
    if len(pushes) > 1:
        raise ValueError(
            f"{tag} at {sha} was pushed more than once; rerun the push run of "
            f"{own_workflow} instead of dispatching"
        )


def _window_peers(
    repo: str,
    tag: str,
    sha: str,
    workflow: str,
    own_workflow: str,
    run_id: str,
    event: str,
    anchor: datetime,
    pin: int | None,
    window: float,
    runner: Callable[..., str],
    budget: _Budget,
) -> list[dict]:
    """The peer push runs in the window, after a fresh read of both workflows' runs.

    Fails unless this push is the only push run of its own workflow, and fails when two
    peer push runs sit in the window. A dispatch must still find the one push run it
    anchored on, by id. Every call lists both workflows again.
    """
    pushes = _push_runs(repo, tag, sha, own_workflow, runner, budget)
    if event == "workflow_dispatch":
        if len(pushes) > 1:
            _require_one_push_in_history(pushes, tag, sha, own_workflow)
        if [run["id"] for run in pushes] != [pin]:
            raise ValueError(
                f"the push run of {own_workflow} that this dispatch measures from "
                "changed or is gone; rerun the push run instead of dispatching"
            )
    else:
        near = _in_window(pushes, anchor, window)
        if len(near) > 1:
            raise _two_pushes(tag, sha, own_workflow, window, near)
        if int(run_id) not in {run["id"] for run in near}:
            raise ValueError(
                f"cannot read this run: it is not among the push runs of {own_workflow}"
            )
    peers = _in_window(
        _push_runs(repo, tag, sha, workflow, runner, budget), anchor, window
    )
    if len(peers) > 1:
        raise _two_pushes(tag, sha, workflow, window, peers)
    return peers


def check_peer_gate(
    tag: str,
    repo: str,
    sha: str,
    workflow: str,
    own_workflow: str,
    run_id: str,
    runner: Callable[..., str] = run_command,
    *,
    sleep: Callable[[float], None] = time.sleep,
    clock: Callable[[], float] = time.monotonic,
    wait_seconds: float = PEER_WAIT_SECONDS,
    poll_seconds: float = PEER_POLL_SECONDS,
    window_seconds: float = PEER_WINDOW_SECONDS,
    job_suffix: str | None = None,
) -> None:
    """Fail unless the peer workflow's release gate, axe and referee jobs succeeded for this
    tag push.

    This run (``run_id`` of ``own_workflow``) and the peer run must each be the only push
    run of their workflow for ``tag`` at ``sha`` in ``repo`` within ``window_seconds`` of
    the anchor, so an older or a second push cannot approve this one. A manual dispatch
    needs exactly one push run of its workflow in the whole history. Runs outside the
    window are ignored, passed or failed. Both workflows' runs are listed again on every
    poll, and once more right before the check accepts. The check waits for the peer run
    and its gate job, and refuses when its wait runs out, also when a result arrives
    after that.

    With ``job_suffix`` the check waits for the one job whose name ends in that suffix
    instead of the gate, axe and referee jobs, under the same runs, window and wait.
    """
    if _STABLE_TAG.fullmatch(tag) is None:
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    if job_suffix is not None and not job_suffix.strip():
        raise ValueError("the job suffix must not be empty")
    wanted = PEER_GATE_JOBS if job_suffix is None else ((job_suffix, job_suffix),)
    for name in (workflow, own_workflow):
        if _WORKFLOW_FILE.fullmatch(name) is None:
            raise ValueError(
                f"the workflow must be a plain workflow file name: {name!r}"
            )
    if _RUN_ID.fullmatch(run_id) is None:
        raise ValueError(f"the run id must be digits: {run_id!r}")
    budget = _Budget(clock, wait_seconds)
    event, anchor, pin = _anchor(repo, tag, sha, own_workflow, run_id, runner, budget)

    def window_peers() -> list[dict]:
        return _window_peers(
            repo,
            tag,
            sha,
            workflow,
            own_workflow,
            run_id,
            event,
            anchor,
            pin,
            window_seconds,
            runner,
            budget,
        )

    while True:
        runs = window_peers()
        states = [_peer_gate_state(run, repo, runner, budget, wanted) for run in runs]
        if runs and all(states):
            # The last read before accepting: a second push that appeared while the
            # gate ran must still be refused, and the run that passed must be the one.
            final = window_peers()
            if [run["id"] for run in final] != [run["id"] for run in runs]:
                raise ValueError(
                    f"the push runs of {workflow} for {tag} at {sha} changed while the "
                    f"check ran; rerun the provenance job of {own_workflow}"
                )
            if budget.left() >= 0:
                return
        if budget.left() > 0:
            sleep(min(poll_seconds, budget.left()))
        if budget.left() <= 0:
            if runs:
                raise ValueError(
                    f"the {wanted[0][1]} of {workflow} did not finish within "
                    f"{int(wait_seconds)} seconds"
                )
            raise ValueError(
                f"the push run of {workflow} for {tag} at {sha} did not appear "
                f"within {int(wait_seconds)} seconds"
            )


def check_draft(
    tag: str, repo: str, app_slug: str = "", runner: Runner = run_command
) -> None:
    """Fail unless ``tag``'s release exists, is unpublished, and a release bot made it."""
    if _STABLE_TAG.fullmatch(tag) is None:
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    release = json.loads(
        runner(
            ["gh", "release", "view", tag, "--repo", repo, "--json", "isDraft,author"]
        )
    )
    if release.get("isDraft") is not True:
        raise ValueError(f"the release for {tag} is already published")
    allowed = {"github-actions[bot]"}
    if app_slug:
        allowed.add(f"{app_slug}[bot]")
    login = (release.get("author") or {}).get("login")
    if login not in allowed:
        raise ValueError(
            f"the release for {tag} was created by {login!r}, not by {sorted(allowed)}"
        )


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter
    )
    sub = parser.add_subparsers(dest="command", required=True)
    parse = sub.add_parser("parse-tag")
    parse.add_argument("tag")
    manifest = sub.add_parser("manifest-tag")
    manifest.add_argument(
        "--manifest", type=Path, default=Path(".release-please-manifest.json")
    )
    check = sub.add_parser("check-stable")
    check.add_argument("tag")
    check.add_argument("--repo", required=True, help="owner/name")
    check.add_argument("--sha", required=True, help="commit the workflow runs on")
    verify = sub.add_parser("verify-tag")
    verify.add_argument("tag")
    verify.add_argument("sha")
    dist = sub.add_parser("check-dist")
    dist.add_argument("directory", type=Path)
    dist.add_argument("--version", required=True)
    dist.add_argument("--project", default=PROJECT)
    dist.add_argument("--sdist", action="store_true")
    dist.add_argument("--wheels", type=int, default=None)
    dist.add_argument(
        "--wheel-targets-from",
        type=Path,
        default=None,
        help="wheels workflow whose build matrix lists the expected targets",
    )
    peer = sub.add_parser("check-peer-gate")
    peer.add_argument("tag")
    peer.add_argument("--repo", required=True, help="owner/name")
    peer.add_argument("--sha", required=True, help="commit the workflow runs on")
    peer.add_argument(
        "--workflow", required=True, help="the other release workflow file"
    )
    peer.add_argument(
        "--own-workflow", required=True, help="the workflow file this run is of"
    )
    peer.add_argument("--run-id", required=True, help="id of this workflow run")
    peer.add_argument(
        "--job-suffix",
        default=None,
        help="wait for the one job ending in this name instead of the gate, axe and referee jobs",
    )
    draft = sub.add_parser("check-draft")
    draft.add_argument("tag")
    draft.add_argument("--repo", required=True, help="owner/name")
    draft.add_argument("--app-slug", default="")
    route = sub.add_parser("route-tag")
    route.add_argument("tag")
    plugin = sub.add_parser("route-plugin")
    plugin.add_argument("tag")
    plugin.add_argument("--root", type=Path, default=Path("."))
    args = parser.parse_args(argv)
    try:
        if args.command == "parse-tag":
            release = parse_release_tag(args.tag)
            print(f"cargo={release.cargo_version}")
            print(f"pypi={release.pypi_version}")
            print(f"stable={'true' if release.stable else 'false'}")
            print(f"active={'true' if release.active else 'false'}")
        elif args.command == "manifest-tag":
            print(f"tag={manifest_tag(args.manifest)}")
        elif args.command == "check-stable":
            print(f"candidate={check_stable(args.tag, args.repo, args.sha)}")
        elif args.command == "verify-tag":
            verify_tag(args.tag, args.sha)
        elif args.command == "check-dist":
            check_dist(
                args.directory,
                args.version,
                project=args.project,
                sdist=args.sdist,
                wheels=args.wheels,
                targets=(
                    wheel_targets(args.wheel_targets_from)
                    if args.wheel_targets_from
                    else None
                ),
            )
        elif args.command == "check-peer-gate":
            check_peer_gate(
                args.tag,
                args.repo,
                args.sha,
                args.workflow,
                args.own_workflow,
                args.run_id,
                job_suffix=args.job_suffix,
            )
            what = "release gate" if args.job_suffix is None else args.job_suffix
            print(f"peer {what} passed: {args.workflow}")
        elif args.command == "check-draft":
            check_draft(args.tag, args.repo, args.app_slug)
        elif args.command == "route-tag":
            print(f"gated={'true' if route_tag(args.tag) else 'false'}")
        elif args.command == "route-plugin":
            routed = route_plugin(args.tag, args.root)
            print(f"name={routed.name}")
            print(f"version={routed.version}")
            print(f"kind={routed.kind}")
            print(f"environment={routed.environment}")
            print(f"slopvac_api={routed.slopvac_api}")
    except (ValueError, RuntimeError) as err:
        # A message can hold a tag or other input. The escape keeps the runner from reading
        # a workflow command in it.
        print(f"error: {escape_workflow_data(str(err))}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
