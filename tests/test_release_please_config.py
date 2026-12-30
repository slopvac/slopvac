from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Callable
from pathlib import Path

import pytest

from tests.ci_plan_runner import WHOLE, run_plan_outputs
from tests.workflow_expr import render
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
provenance = importlib.util.module_from_spec(SPEC)
sys.modules.setdefault(SPEC.name, provenance)
SPEC.loader.exec_module(provenance)

_GUARDS_SPEC = importlib.util.spec_from_file_location(
    "check_release_guards", ROOT / "scripts" / "ci" / "check_release_guards.py"
)
assert _GUARDS_SPEC is not None and _GUARDS_SPEC.loader is not None
guards = importlib.util.module_from_spec(_GUARDS_SPEC)
sys.modules.setdefault(_GUARDS_SPEC.name, guards)
_GUARDS_SPEC.loader.exec_module(guards)

CONFIG = json.loads((ROOT / "release-please-config.json").read_text(encoding="utf-8"))
MANIFEST = json.loads(
    (ROOT / ".release-please-manifest.json").read_text(encoding="utf-8")
)
ROOT_PACKAGE = CONFIG["packages"]["."]
PLUGIN_PATHS = [path for path in CONFIG["packages"] if path != "."]


def _setting(package: dict, key: str, default=None):
    """A package setting, falling back to the top level as release-please does."""
    return package.get(key, CONFIG.get(key, default))


def _tag(package: dict, version: str) -> str:
    """The tag release-please 17 cuts for ``version`` (TagName.toString)."""
    v = "v" if _setting(package, "include-v-in-tag", True) else ""
    component = package.get("component")
    if component and _setting(package, "include-component-in-tag", True):
        return f"{component}{_setting(package, 'tag-separator', '-')}{v}{version}"
    return f"{v}{version}"


def resting_state_applies(environ: dict[str, str]) -> bool:
    """Whether the run checks the manifest's resting state: every run but a release-please pull
    request from this repository, which `SLOPVAC_RELEASE_PR` names (test.yml's `test-tools` job
    sets it from the planner's one classification, scripts/ci/ci_plan.py `release_pr`)."""
    return environ.get("SLOPVAC_RELEASE_PR", "") != "true"


@pytest.mark.skipif(
    not resting_state_applies(dict(os.environ)),
    reason="a release-please pull request moves the version; release-guards.yml judges it",
)
def test_the_manifest_holds_the_resting_version_of_the_release_mode():
    # In candidate mode the prerelease strategy bumps X.Y.Z-rc.N to X.Y.Z-rc.N+1, and a stable
    # version here would restart the count at rc.1 and reuse a published PyPI version. The
    # required tooling lane runs this on pull requests and on the merge queue.
    assert guards.check_resting_version(MANIFEST, guards.RELEASE_MODE) == []


TEST_YML = load("test.yml")
# One case per row: the release mode, the event name, the head branch, the head repository,
# and whether the resting-state check refuses a stable manifest in that run. In candidate mode
# only a release-please pull request from this repository skips it; in stable mode a stable
# manifest is the resting state, so the promotion's merge queue entries pass.
RESTING_EVENTS = {
    "candidate mode, fork named like a release PR": ("candidate", "pull_request", "release-please--test", "someone/slopvac", True),
    "candidate mode, merge queue": ("candidate", "merge_group", "", "", True),
    "candidate mode, feature branch": ("candidate", "pull_request", "feat/x", "slopvac/slopvac", True),
    "candidate mode, release PR": ("candidate", "pull_request", "release-please--branches--main", "slopvac/slopvac", False),
    "stable mode, merge queue": ("stable", "merge_group", "", "", False),
    "stable mode, feature branch": ("stable", "pull_request", "feat/x", "slopvac/slopvac", False),
    "stable mode, fork named like a release PR": ("stable", "pull_request", "release-please--test", "someone/slopvac", False),
}  # fmt: skip


@pytest.mark.parametrize(
    ("mode", "event", "head_ref", "head_repo", "refuses"),
    list(RESTING_EVENTS.values()),
    ids=list(RESTING_EVENTS),
)
def test_the_tooling_lane_refuses_a_stable_manifest_at_rest_only_in_candidate_mode(
    mode, event, head_ref, head_repo, refuses
):
    # An otherwise-valid RC-to-stable proposal: release-guards' next-version check passes it.
    stable = {".": "3.0.0"}
    assert guards.check_release_version({".": "3.0.0-rc.13"}, stable) == []
    context = {
        "github.event_name": event,
        "github.head_ref": head_ref,
        "github.event.pull_request.head.repo.full_name": head_repo or None,
        "github.repository": "slopvac/slopvac",
    }
    (plan_step,) = [s for s in TEST_YML["jobs"]["changes"]["steps"] if s.get("id") == "plan"]
    env = {key: render(plan_step["env"][key], context) for key in ("HEAD_REF", "HEAD_REPO", "REPO")}
    env |= {"EVENT_NAME": event, "FORCE_ALL": str(event != "pull_request").lower()}
    written, printed = run_plan_outputs({**env, **WHOLE} if event != "pull_request" else env)
    assert written is not None, printed
    job = TEST_YML["jobs"]["test-tools"]
    lane_env = {
        "SLOPVAC_RELEASE_PR": render(
            job["env"]["SLOPVAC_RELEASE_PR"],
            {"needs.changes.outputs.release-pr": written["release-pr"]},
        )
    }
    red = resting_state_applies(lane_env) and guards.check_resting_version(stable, mode) != []
    assert red is refuses


def test_the_candidate_tag_keeps_the_rc_prefix():
    # publish-pypi.yml, the candidate-signing environment, the rc/v* ruleset and
    # the provenance gate all match rc/vX.Y.Z-rc.N.
    tag = _tag(ROOT_PACKAGE, "3.0.0-rc.4")
    assert tag == "rc/v3.0.0-rc.4"
    assert provenance.tag_kind(tag) == "rc"
    candidate = provenance.parse_candidate_tag(tag)
    assert (candidate.cargo_version, candidate.pypi_version) == ("3.0.0-rc.4", "3.0.0rc4")


# release-please's Generic updater rewrites the version on each marker line and
# keeps whatever precedes it, a literal `v` included.
_MARKER = "x-release-please-version"
_SEMVER = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?")


def _generic_bump(text: str, version: str) -> str:
    """release-please's Generic updater: a marker line, or a start/end block, takes the version."""
    out: list[str] = []
    in_block = False
    for line in text.splitlines(keepends=True):
        if "x-release-please-start-version" in line:
            in_block = True
        elif "x-release-please-end" in line:
            in_block = False
        elif in_block or _MARKER in line:
            line = _SEMVER.sub(version, line)
        out.append(line)
    return "".join(out)


def _promote_section() -> str:
    text = (ROOT / "docs" / "release" / "candidates.md").read_text(encoding="utf-8")
    return text.split("## Promote to stable", 1)[1].split("\n## ", 1)[0]


def test_the_promotion_doc_flips_the_release_mode_both_ways():
    # The going-stable pull request sets the guard's mode to stable; the next cycle sets it
    # back only after its first candidate lands, so no pull request rests on a stable manifest
    # in candidate mode.
    section = _promote_section()
    assert guards.RELEASE_MODE in guards.RELEASE_MODES
    for mode in guards.RELEASE_MODES:
        assert f'`RELEASE_MODE = "{mode}"`' in section, mode


def test_plugin_tags_are_unchanged():
    assert PLUGIN_PATHS
    for path in PLUGIN_PATHS:
        package = CONFIG["packages"][path]
        tag = _tag(package, "0.2.0")
        assert tag == f"{package['component']}-v0.2.0", path
        assert provenance.tag_kind(tag) is None, path
        assert path in ROOT_PACKAGE["exclude-paths"], path


# release-please rewrites a lockfile entry through the toml extra-file
# `$.package[?(@.name.value=='NAME')].version`, writing Version.toString().
_LOCK_ENTRY = re.compile(r"\$\.package\[\?\(@\.name\.value=='([^']+)'\)\]\.version")


def _repo_path(package_path: str, file: str) -> str:
    """Where release-please's addPath puts an extra-file of ``package_path``."""
    if package_path == "." or file.startswith("/"):
        return file.lstrip("/")
    return f"{package_path}/{file}"


def _bump_lock_entry(text: str, name: str, version: str) -> str:
    entry = re.compile(
        rf'(\[\[package\]\]\nname = "{re.escape(name)}"\nversion = ")[^"]*(")'
    )
    bumped, count = entry.subn(rf"\g<1>{version}\g<2>", text)
    assert count == 1, name
    return bumped


def _bumps(package_path: str, version: str) -> dict[str, Callable[[str], str]]:
    """The rewrite of each file a release PR of ``package_path`` changes."""
    package = CONFIG["packages"][package_path]
    bumps: dict[str, Callable[[str], str]] = {}
    if package["release-type"] == "python":
        # The python strategy's PyProjectToml updater sets project.version.
        bumps[_repo_path(package_path, "pyproject.toml")] = lambda text: re.sub(
            r'(?m)^version = "[^"]*"', f'version = "{version}"', text, count=1
        )
    for entry in package.get("extra-files", []):
        if isinstance(entry, str):
            bumps[_repo_path(package_path, entry)] = lambda text: _generic_bump(
                text, version
            )
            continue
        if entry["type"] == "generic":
            bumps[_repo_path(package_path, entry["path"])] = lambda text: _generic_bump(
                text, version
            )
            continue
        match = _LOCK_ENTRY.fullmatch(entry["jsonpath"])
        if entry["type"] == "toml" and match:
            path = _repo_path(package_path, entry["path"])
            previous = bumps.get(path, lambda text: text)
            bumps[path] = lambda text, name=match[1], previous=previous: (
                _bump_lock_entry(previous(text), name, version)
            )
    return bumps


def _uv_workspace_files() -> set[str]:
    pyproject = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    members = pyproject["tool"]["uv"]["workspace"]["members"]
    return {"pyproject.toml", "uv.lock", *(f"{m}/pyproject.toml" for m in members)}


@pytest.mark.skipif(shutil.which("uv") is None, reason="needs uv")
@pytest.mark.parametrize(
    ("package_path", "version"),
    [(".", "3.0.0-rc.9"), ("packages/slopvac-plugin", "0.2.0")],
)
def test_a_release_pr_keeps_uv_lock_in_step(tmp_path, package_path, version):
    # release-gate.yml runs `uv run --locked`, which refuses a lockfile whose
    # editable workspace versions differ from the members' pyproject.toml.
    bumps = _bumps(package_path, version)
    for name in _uv_workspace_files() | set(bumps):
        target = tmp_path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        text = (ROOT / name).read_text(encoding="utf-8")
        target.write_text(bumps.get(name, lambda t: t)(text), encoding="utf-8")
    done = subprocess.run(
        ["uv", "lock", "--check", "--offline", "--directory", str(tmp_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr


