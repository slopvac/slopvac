"""Structure of publish-plugin-sdk.yml, the PyPI publisher of the slopvac-plugin SDK."""

from __future__ import annotations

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


def _resolve(tmp_path: Path, workflow: dict, tag: str, declared: str) -> subprocess.CompletedProcess:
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


def test_a_tag_that_names_the_declared_version_resolves(tmp_path: Path, workflow: dict) -> None:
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
def test_other_tags_are_refused(tmp_path: Path, workflow: dict, tag: str, message: str) -> None:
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


def test_every_distribution_is_smoke_tested_before_it_is_collected(workflow: dict) -> None:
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
BUILD_REF = "${{ (github.event_name == 'push' || !inputs.dry-run) && github.sha || inputs.tag }}"


def _checkouts(job: dict) -> list[dict]:
    return [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/checkout@")]


def test_the_publish_job_checks_out_the_event_commit(workflow: dict) -> None:
    (checkout,) = _checkouts(workflow["jobs"]["pypi"])
    assert checkout["with"]["ref"] == "${{ github.sha }}"


def test_the_build_checks_out_the_event_commit_whenever_it_may_publish(workflow: dict) -> None:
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


def test_the_tag_must_still_point_at_the_commit_right_before_upload(workflow: dict) -> None:
    steps = workflow["jobs"]["pypi"]["steps"]
    names = [s.get("name") for s in steps]
    verify = _step(workflow["jobs"]["pypi"], "Require the tag to still point at the built commit")
    assert verify["env"] == {
        "TAG": "${{ inputs.tag || github.ref_name }}",
        "SHA": "${{ github.sha }}",
    }
    assert verify["run"] == 'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'
    assert names.index(verify["name"]) == names.index("Publish") - 1


def test_the_release_is_published_only_after_the_pypi_upload(workflow: dict) -> None:
    release = workflow["jobs"]["release"]
    assert "pypi" in release["needs"]
    assert release["if"] == "${{ needs.build.outputs.publish == 'true' }}"
    assert release["permissions"] == {"contents": "read"}


def test_the_assets_go_on_the_draft_before_it_is_published(workflow: dict) -> None:
    run = _step(workflow["jobs"]["release"], "Publish the draft release")["run"]
    assert run.index("gh release upload") < run.index("--draft=false")
    assert "sha256sum" in run
    assert "--latest=false" in run
