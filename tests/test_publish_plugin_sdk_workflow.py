"""Structure of publish-plugin-sdk.yml, the PyPI publisher of the slopvac-plugin SDK."""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-plugin-sdk.yml"


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _triggers(workflow: dict) -> dict:
    # PyYAML reads the bare key `on` as True.
    return workflow.get("on") or workflow[True]


def _step(job: dict, name: str) -> dict:
    return next(s for s in job["steps"] if s.get("name") == name)


def test_only_sdk_tags_and_manual_runs_start_it(workflow: dict) -> None:
    triggers = _triggers(workflow)
    assert set(triggers) == {"push", "workflow_dispatch"}
    assert triggers["push"] == {"tags": ["slopvac-plugin-v*"]}
    assert triggers["workflow_dispatch"]["inputs"]["dry-run"]["default"] is True


def test_only_the_publish_job_gets_an_oidc_token(workflow: dict) -> None:
    assert workflow["permissions"] == {}
    jobs = workflow["jobs"]
    assert jobs["build"]["permissions"] == {"contents": "read"}
    assert jobs["pypi"]["permissions"] == {"id-token": "write"}
    assert "environment" not in jobs["build"]


def test_the_upload_waits_for_the_pypi_environment(workflow: dict) -> None:
    pypi = workflow["jobs"]["pypi"]
    assert pypi["environment"]["name"] == "pypi"
    assert pypi["needs"] == ["build", "collect"]
    assert pypi["if"] == "${{ needs.build.outputs.publish == 'true' }}"
    publish = _step(pypi, "Publish")
    assert publish["uses"].startswith("pypa/gh-action-pypi-publish@")
    assert "--project slopvac_plugin" in _step(pypi, "Check the distributions")["run"]


def _resolve(
    tmp_path: Path, workflow: dict, tag: str, declared: str
) -> subprocess.CompletedProcess:
    """Run the version step against a pyproject that declares ``declared``."""
    package = tmp_path / "packages" / "slopvac-plugin"
    package.mkdir(parents=True, exist_ok=True)
    (package / "pyproject.toml").write_text(
        f'[project]\nname = "slopvac-plugin"\nversion = "{declared}"\n', encoding="utf-8"
    )
    output = tmp_path / "out"
    output.write_text("", encoding="utf-8")
    script = _step(workflow["jobs"]["build"], "Resolve the version")["run"]
    return subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={
            "TAG": tag,
            "GITHUB_OUTPUT": str(output),
            # The runner's python3 is 3.14; use the interpreter running the tests.
            "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
        },
        capture_output=True,
        text=True,
        check=False,
    )


def test_a_tag_that_names_the_declared_version_resolves(
    tmp_path: Path, workflow: dict
) -> None:
    done = _resolve(tmp_path, workflow, "slopvac-plugin-v0.2.0", "0.2.0")
    assert done.returncode == 0, done.stderr
    assert (tmp_path / "out").read_text(encoding="utf-8") == "version=0.2.0\n"


@pytest.mark.parametrize(
    ("tag", "message"),
    [
        ("slopvac-plugin-v0.3.0", "but pyproject.toml has 0.2.0"),
        ("v0.2.0", "not an SDK tag"),
        ("slopvac-plugin-v0.2.0-rc.1", "not an SDK tag"),
        ("slopvac-plugin-v02.0.0", "not an SDK tag"),
        ("plugin-terms-v0.2.0", "not an SDK tag"),
    ],
)
def test_other_tags_are_refused(
    tmp_path: Path, workflow: dict, tag: str, message: str
) -> None:
    done = _resolve(tmp_path, workflow, tag, "0.2.0")
    assert done.returncode == 1
    assert message in done.stderr


def test_publishing_needs_a_commit_on_main(workflow: dict) -> None:
    build = workflow["jobs"]["build"]
    gate = _step(build, "Require the commit to be on main")
    assert gate["if"] == "${{ steps.mode.outputs.publish == 'true' }}"
    assert "origin/main" in gate["run"]
    # The wheels build only after the gate, from the commit the gate checked.
    wheels = workflow["jobs"]["wheels"]
    assert wheels["needs"] == "build"
    assert wheels["uses"] == "./.github/workflows/wheels.yml"
    assert wheels["with"] == {"package": "plugin-sdk", "ref": BUILD_REF}


def test_every_distribution_is_smoke_tested_before_it_is_collected(
    workflow: dict,
) -> None:
    wheels = yaml.safe_load(
        (ROOT / ".github" / "workflows" / "wheels.yml").read_text(encoding="utf-8")
    )["jobs"]
    for job in ("plugin-sdk", "plugin-sdk-sdist"):
        runs = " ".join(str(s.get("run", "")) for s in wheels[job]["steps"])
        assert "scripts/ci/plugin-sdk-smoke.sh" in runs, job
    assert workflow["jobs"]["collect"]["needs"] == ["build", "wheels"]


def test_release_please_tags_the_sdk_as_this_workflow_expects() -> None:
    config = json.loads((ROOT / "release-please-config.json").read_text(encoding="utf-8"))
    manifest = json.loads(
        (ROOT / ".release-please-manifest.json").read_text(encoding="utf-8")
    )
    package = config["packages"]["packages/slopvac-plugin"]
    assert package["component"] == "slopvac-plugin"
    assert package["include-component-in-tag"] is True
    assert package["release-type"] == "python"
    assert "packages/slopvac-plugin" in config["packages"]["."]["exclude-paths"]
    assert "packages/slopvac-plugin" in manifest


# A tag name can move while the upload waits for approval; the commit cannot.
BUILD_REF = (
    "${{ (github.event_name == 'push' || !inputs.dry-run) && github.sha || inputs.tag }}"
)


def _checkouts(job: dict) -> list[dict]:
    return [
        s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/checkout@")
    ]


def test_the_publish_job_checks_out_the_event_commit(workflow: dict) -> None:
    (checkout,) = _checkouts(workflow["jobs"]["pypi"])
    assert checkout["with"]["ref"] == "${{ github.sha }}"


def test_the_build_checks_out_the_event_commit_whenever_it_may_publish(
    workflow: dict,
) -> None:
    # Only a dry run, which never reaches the pypi job, may check out a tag by name.
    (checkout,) = _checkouts(workflow["jobs"]["build"])
    assert checkout["with"]["ref"] == BUILD_REF


def test_no_checkout_on_the_publishing_path_uses_a_ref_name(workflow: dict) -> None:
    names = ("github.ref_name", "github.ref }}", "github.ref ||", "github.ref)")
    for job in ("build", "pypi"):
        for checkout in _checkouts(workflow["jobs"][job]):
            ref = checkout["with"]["ref"]
            assert not any(name in ref for name in names), (job, ref)
            assert "github.sha" in ref, (job, ref)


def test_the_tag_must_still_point_at_the_commit_right_before_upload(
    workflow: dict,
) -> None:
    steps = workflow["jobs"]["pypi"]["steps"]
    names = [s.get("name") for s in steps]
    verify = _step(
        workflow["jobs"]["pypi"], "Require the tag to still point at the built commit"
    )
    assert verify["env"] == {
        "TAG": "${{ inputs.tag || github.ref_name }}",
        "SHA": "${{ github.sha }}",
    }
    assert (
        verify["run"] == 'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'
    )
    assert names.index(verify["name"]) == names.index("Publish") - 1


def test_the_release_is_published_only_after_the_pypi_upload(workflow: dict) -> None:
    release = workflow["jobs"]["release"]
    assert "pypi" in release["needs"]
    assert release["if"] == "${{ needs.build.outputs.publish == 'true' }}"
    assert release["permissions"] == {"contents": "read"}


SDK_TAG = "slopvac-plugin-v1.2.3"
BUILT = "0123456789abcdef0123456789abcdef01234567"
MOVED = "fedcba9876543210fedcba9876543210fedcba98"

FAKE_GH = """#!/usr/bin/env bash
printf 'gh %s\\n' "$*" >> "$FAKE_LOG"
case "$1 $2" in
  "api repos/o/r/releases") cat "$FAKE_RELEASE" ;;
  "release upload" | "release edit") ;;
  *) exit 3 ;;
esac
"""

# Answers `git ls-remote` with the next line of $FAKE_TAG_SHAS, then keeps the last.
FAKE_GIT = """#!/usr/bin/env bash
printf 'git %s\\n' "$*" >> "$FAKE_LOG"
n=$(( $(cat "$FAKE_COUNT" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$FAKE_COUNT"
sha=$(sed -n "${n}p" "$FAKE_TAG_SHAS")
[[ -n "$sha" ]] || sha=$(tail -n 1 "$FAKE_TAG_SHAS")
printf '%s\\trefs/tags/%s\\n' "$sha" "$TAG"
"""


def _publish(workflow: dict, tmp_path: Path, release: str, tag_shas: list[str]):
    """Run the publish step's shell with a fake `gh`, `git` and `sleep` on PATH.

    `release` is what the releases lookup prints: `true` for a draft, `false` for a
    published release, empty for none. Returns the exit code and the `gh` writes made.
    """
    step = _step(workflow["jobs"]["release"], "Publish the draft release")
    bin_dir, work = tmp_path / "bin", tmp_path / "work"
    bin_dir.mkdir()
    (work / "dist").mkdir(parents=True)
    (work / "dist" / "slopvac_plugin-1.2.3.tar.gz").write_bytes(b"sdist")
    (work / "scripts").symlink_to(ROOT / "scripts")
    for name, body in (("gh", FAKE_GH), ("git", FAKE_GIT), ("sleep", "#!/bin/sh\n")):
        (bin_dir / name).write_text(body, encoding="utf-8")
        (bin_dir / name).chmod(0o755)
    (tmp_path / "release").write_text(release, encoding="utf-8")
    (tmp_path / "shas").write_text("\n".join(tag_shas) + "\n", encoding="utf-8")
    log = tmp_path / "log"
    log.touch()
    env = {
        # The system python3 may lack tomllib; use the interpreter running the tests.
        "PATH": f"{bin_dir}:{Path(sys.executable).parent}:/usr/bin:/bin",
        "FAKE_LOG": str(log),
        "FAKE_RELEASE": str(tmp_path / "release"),
        "FAKE_TAG_SHAS": str(tmp_path / "shas"),
        "FAKE_COUNT": str(tmp_path / "count"),
        "GITHUB_REPOSITORY": "o/r",
        "GH_TOKEN": "t",
        "TAG": SDK_TAG,
        "SHA": BUILT,
    }
    done = subprocess.run(
        ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step["run"]],
        cwd=work,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    writes = [
        line.split()[1:3]
        for line in log.read_text(encoding="utf-8").splitlines()
        if line.startswith("gh release ")
    ]
    return done.returncode, writes


UPLOAD, PUBLISH = ["release", "upload"], ["release", "edit"]


@pytest.mark.parametrize(
    ("release", "tag_shas", "code", "writes"),
    [
        ("true\n", [BUILT], 0, [UPLOAD, PUBLISH]),
        ("false\n", [BUILT], 0, []),
        ("", [BUILT], 1, []),
        ("true\n", [MOVED], 1, []),
        ("true\n", [BUILT, MOVED], 1, [UPLOAD]),
    ],
    ids=[
        "draft",
        "published",
        "absent",
        "tag-moved-after-pypi",
        "tag-moved-after-upload",
    ],
)
def test_the_release_is_written_only_while_the_tag_is_on_the_built_commit(
    workflow: dict, tmp_path: Path, release, tag_shas, code, writes
) -> None:
    assert _publish(workflow, tmp_path, release, tag_shas) == (code, writes)


def test_the_published_draft_carries_the_checksums_and_is_not_latest(
    workflow: dict, tmp_path: Path
) -> None:
    assert _publish(workflow, tmp_path, "true\n", [BUILT]) == (0, [UPLOAD, PUBLISH])
    sums = (tmp_path / "work" / "dist" / "SHA256SUMS").read_text(encoding="utf-8")
    assert sums.split() == [
        hashlib.sha256(b"sdist").hexdigest(),
        "slopvac_plugin-1.2.3.tar.gz",
    ]
    log = (tmp_path / "log").read_text(encoding="utf-8").splitlines()
    upload = next(line.split() for line in log if line.startswith("gh release upload "))
    assert upload[3:] == [
        SDK_TAG,
        "--repo",
        "o/r",
        "--clobber",
        "dist/SHA256SUMS",
        "dist/slopvac_plugin-1.2.3.tar.gz",
    ]
    edit = next(line.split() for line in log if line.startswith("gh release edit "))
    assert edit[3:] == [SDK_TAG, "--repo", "o/r", "--draft=false", "--latest=false"]
