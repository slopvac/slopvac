"""The publish decision of publish-crates.yml and its protected-job shape (bead slopvac-8l4.9.216.5)."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate as evaluate_expr
from tests.workflow_expr import run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-crates.yml"
GATE = ROOT / "scripts" / "ci" / "crates_publish_gate.py"
SETUP = ROOT / "docs" / "release" / "maintainer-setup.md"
VERSION = "3.0.0-rc.10"


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


@pytest.fixture(scope="module")
def gate():
    spec = importlib.util.spec_from_file_location("crates_publish_gate", GATE)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _publishable_crates() -> set[str]:
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    default = workspace["workspace"]["package"]["publish"]
    found = set()
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        package = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]
        publish = package.get("publish", {})
        if publish == {"workspace": True}:
            publish = default
        if publish is not False:
            found.add(package["name"])
    return found


def test_only_slopvac_plugin_joins_the_publishable_crates() -> None:
    # frontmatter-spans was already publishable and has its own pipeline.
    assert _publishable_crates() == {"slopvac-plugin", "frontmatter-spans"}


def test_the_crate_ships_the_root_license_text() -> None:
    root = (ROOT / "LICENSE").read_bytes()
    assert (ROOT / "crates" / "slopvac-plugin" / "LICENSE").read_bytes() == root


# --- the publish decision -------------------------------------------------------------


def _decide(gate, **kw) -> bool:
    args = {
        "event": "workflow_dispatch",
        "dry_run": "false",
        "ref_type": "tag",
        "ref_name": f"rc/v{VERSION}",
        "version": VERSION,
        "on_main": lambda: True,
    }
    return gate.decide(**{**args, **kw})


def test_a_canonical_tag_for_the_exact_version_on_main_may_publish(gate) -> None:
    assert _decide(gate) is True
    assert _decide(gate, ref_name="v3.0.0", version="3.0.0") is True


@pytest.mark.parametrize(
    "overrides",
    [
        {"event": "pull_request"},
        {"dry_run": "true"},
        {"event": "pull_request", "dry_run": ""},
    ],
)
def test_pull_requests_and_dry_runs_never_publish(gate, overrides) -> None:
    assert _decide(gate, **overrides) is False


@pytest.mark.parametrize(
    "overrides",
    [
        pytest.param({"ref_type": "branch", "ref_name": "main"}, id="branch"),
        pytest.param({"ref_name": f"v{VERSION}"}, id="bare-v-tag-for-a-prerelease"),
        pytest.param({"ref_name": "rc/v3.0.0-rc.9"}, id="other-rc-number"),
        pytest.param({"ref_name": "rc/v3.0.0"}, id="rc-prefix-on-stable-version"),
        pytest.param({"ref_name": "v3.0.0"}, id="stable-tag-for-a-prerelease"),
        pytest.param({"ref_name": "slopvac-plugin-v3.0.0"}, id="sdk-tag"),
        pytest.param({"ref_name": f"rc/v{VERSION}\n"}, id="trailing-newline"),
        pytest.param({"on_main": lambda: False}, id="commit-not-on-main"),
    ],
)
def test_a_publishing_run_that_breaks_a_rule_is_refused(gate, overrides) -> None:
    with pytest.raises(gate.GateError):
        _decide(gate, **overrides)


def test_a_stable_tag_needs_the_stable_version(gate) -> None:
    with pytest.raises(gate.GateError):
        _decide(gate, ref_name="v3.0.0", version=VERSION)
    with pytest.raises(gate.GateError):
        _decide(gate, ref_name="v3.0.1", version="3.0.0")


def test_the_ancestry_check_reads_origin_main(gate, tmp_path: Path) -> None:
    def git(*args: str) -> None:
        subprocess.run(
            [
                "git",
                "-C",
                str(tmp_path),
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                *args,
            ],
            check=True,
            capture_output=True,
        )

    git("init", "-q")
    git("commit", "-q", "--allow-empty", "-m", "one")
    assert gate.head_is_on_main(tmp_path) is False  # no origin/main yet
    git("update-ref", "refs/remotes/origin/main", "HEAD")
    assert gate.head_is_on_main(tmp_path) is True
    git("commit", "-q", "--allow-empty", "-m", "two")
    assert gate.head_is_on_main(tmp_path) is False  # HEAD is ahead of main


# --- the workflow wires the decision and the protected job ----------------------------


def test_the_workflow_runs_on_prs_and_manual_dispatch_only(workflow: dict) -> None:
    triggers = workflow.get("on") or workflow[True]
    assert set(triggers) == {"pull_request", "workflow_dispatch"}
    paths = triggers["pull_request"]["paths"]
    for needed in (
        "crates/slopvac-plugin/**",
        "rust-toolchain.toml",
        "scripts/ci/install-rust-toolchain.sh",
        "scripts/ci/crates_publish_gate.py",
        "scripts/release_provenance.py",
    ):
        assert needed in paths
    inputs = triggers["workflow_dispatch"]["inputs"]
    assert inputs["dry-run"]["default"] is True
    assert inputs["bootstrap-token"]["default"] is False


def test_only_the_protected_job_gets_an_oidc_token(workflow: dict) -> None:
    assert workflow["permissions"] == {}
    for name, job in workflow["jobs"].items():
        expected = {"contents": "read"}
        if name == "publish":
            expected["id-token"] = "write"
        assert job["permissions"] == expected, name


def test_the_protected_job_is_gated_and_authenticates_by_trusted_publishing(
    workflow: dict,
) -> None:
    jobs = workflow["jobs"]
    assert jobs["publish"]["environment"]["name"] == "crates-io"
    assert "environment" not in jobs["dry-run"]
    assert jobs["publish"]["needs"] == "dry-run"
    auth = [
        s
        for s in jobs["publish"]["steps"]
        if "crates-io-auth-action" in s.get("uses", "")
    ]
    assert len(auth) == 1
    owner_action, _, pin = auth[0]["uses"].partition("@")
    assert owner_action == "rust-lang/crates-io-auth-action"
    assert len(pin) == 40 and set(pin) <= set("0123456789abcdef")


CARGO_PUBLISH = "cargo publish --locked -p slopvac-plugin"


def _publish_steps_that_run(workflow: dict, bootstrap: bool) -> list[dict]:
    context = {"inputs.bootstrap-token": bootstrap}
    return [
        step
        for step in workflow["jobs"]["publish"]["steps"]
        if "if" not in step or evaluate_expr(str(step["if"]), context)
    ]


@pytest.mark.parametrize("bootstrap", [False, True])
def test_exactly_one_credential_path_publishes(workflow: dict, bootstrap: bool) -> None:
    ran = _publish_steps_that_run(workflow, bootstrap)
    publishing = [s for s in ran if s.get("run", "").startswith("cargo publish")]
    assert [s["run"] for s in publishing] == [CARGO_PUBLISH]
    token = publishing[0]["env"]["CARGO_REGISTRY_TOKEN"]
    auth_ran = any("crates-io-auth-action" in s.get("uses", "") for s in ran)
    if bootstrap:
        # Only the first publish reads the environment secret, and it skips the OIDC exchange.
        assert token == "${{ secrets.CARGO_REGISTRY_TOKEN }}"
        assert not auth_ran
    else:
        auth_id = next(s["id"] for s in ran if "crates-io-auth-action" in s.get("uses", ""))
        assert token == f"${{{{ steps.{auth_id}.outputs.token }}}}"
        assert "secrets." not in str(ran)


def test_the_repository_secret_reaches_only_the_bootstrap_step(workflow: dict) -> None:
    with_secret = [
        (name, step["name"], step.get("if", ""))
        for name, job in workflow["jobs"].items()
        for step in job["steps"]
        if "secrets." in str(step)
    ]
    assert with_secret == [
        (
            "publish",
            "Publish with the bootstrap token",
            "${{ inputs.bootstrap-token }}",
        )
    ]


def test_the_dry_run_job_packages_with_the_exact_cargo_command(workflow: dict) -> None:
    commands = [s.get("run", "") for s in workflow["jobs"]["dry-run"]["steps"]]
    assert "cargo publish --dry-run --locked -p slopvac-plugin" in commands
    assert not [c for c in commands if c.startswith("cargo publish") and "--dry-run" not in c]


def test_each_job_checks_out_the_event_commit_without_credentials(workflow: dict) -> None:
    for name, job in workflow["jobs"].items():
        checkouts = [
            s
            for s in job["steps"]
            if str(s.get("uses", "")).startswith("actions/checkout@")
        ]
        assert len(checkouts) == 1, name
        assert checkouts[0]["with"]["ref"] == "${{ github.sha }}", name
        assert checkouts[0]["with"]["persist-credentials"] is False, name


def _gate_output(workflow: dict, tmp_path: Path, **env: str) -> dict[str, str]:
    """Run the real gate script as the `mode` step does and read its step output."""
    step = next(s for s in workflow["jobs"]["dry-run"]["steps"] if s.get("id") == "mode")
    assert step["run"] == "python3 scripts/ci/crates_publish_gate.py"
    out = tmp_path / "out"
    out.write_text("")
    subprocess.run(
        [sys.executable, str(GATE)],
        check=True,
        capture_output=True,
        cwd=ROOT,
        env={"PATH": os.environ["PATH"], "GITHUB_OUTPUT": str(out), **env},
    )
    return dict(line.split("=", 1) for line in out.read_text().splitlines())


def test_the_publish_job_runs_only_when_the_gate_output_says_so(
    workflow: dict, tmp_path: Path
) -> None:
    jobs = workflow["jobs"]
    assert jobs["dry-run"]["outputs"]["publish"] == "${{ steps.mode.outputs.publish }}"
    # A dispatch on an rc tag with dry-run on: the real gate says false, so the job is skipped.
    refused = _gate_output(
        workflow,
        tmp_path,
        EVENT="workflow_dispatch",
        DRY_RUN="true",
        REF_TYPE="tag",
        REF_NAME=f"rc/v{VERSION}",
        VERSION=VERSION,
    )
    assert refused == {"publish": "false"}
    context = {"github.event_name": "workflow_dispatch"}
    assert run_jobs(jobs, context, {"dry-run": refused}) == {"dry-run"}
    assert run_jobs(jobs, context, {"dry-run": {"publish": "true"}}) == {
        "dry-run",
        "publish",
    }


def test_the_setup_guide_lists_the_owner_steps_in_order() -> None:
    text = SETUP.read_text(encoding="utf-8")
    section = text.split("## The `crates-io` environment", 1)[1].split("\n## ", 1)[0]
    markers = [
        "Create the `crates-io` environment",
        "required reviewer",
        "administrators to bypass",
        "Prevent self-review on:",
        "Prevent self-review off (the configured choice)",
        "`rc/v*` and `v*`",
        "trusted publisher",
        "bootstrap token",
        "Revoke",
    ]
    positions = [section.lower().find(m.lower()) for m in markers]
    assert all(p >= 0 for p in positions), positions
    assert positions == sorted(positions)
