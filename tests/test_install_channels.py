"""What each install channel verifies today (policies.md section 1.2.1, threat-model K17 to K19).

The rows that are still pending have a strict expected failure here, so the change that
meets the requirement must also remove its marker. Most proofs run the workflow logic or
the Action step and check the outcome; a docstring marked "Structural" checks the text of
a step instead.
"""

from __future__ import annotations

import copy
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.workflow_expr import evaluate, render, run_jobs

ROOT = Path(__file__).resolve().parents[1]
SIGN = ROOT / ".github" / "workflows" / "release-sign.yml"
PYPI = ROOT / ".github" / "workflows" / "publish-pypi.yml"
ACTION = ROOT / "action.yml"
DIST = ROOT / "dist-workspace.toml"


def load(path: Path) -> dict[str, Any]:
    return yaml.safe_load(path.read_text())


def steps(job: dict[str, Any]) -> list[dict[str, Any]]:
    return job["steps"]


def downloads(job: dict[str, Any]) -> list[dict[str, Any]]:
    return [
        s["with"]
        for s in steps(job)
        if s.get("uses", "").startswith("actions/download-artifact@")
    ]


def test_the_release_builds_the_formula_and_no_shell_installer():
    """3.0.0 ships no shell installer (owner decision, 2026-12-31); K16 is retired."""
    dist = tomllib.loads(DIST.read_text())["dist"]
    assert dist["installers"] == ["homebrew"]


# release-sign.yml is dist's publish job: `sign` signs every artifact of the run, `homebrew`
# verifies the signatures and opens the tap pull request. dist's `announce` waits for both.
PLANNED = ["slopvac.rb", "slopvac-x86_64-unknown-linux-gnu.tar.gz"]
PLAN: dict[str, object] = {
    "announcement_tag": "v3.0.0",
    "announcement_is_prerelease": False,
    "releases": [{"artifacts": PLANNED}],
}


def plan_context(plan: dict[str, object] | None = None) -> dict[str, object]:
    return {"inputs.plan": json.dumps(PLAN if plan is None else plan)}


def run_step(
    step: dict[str, Any],
    cwd: Path,
    context: dict[str, object],
    environ: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """Run one `run` step as Actions would, its `env` rendered from ``context``.

    ``environ`` stands for the runner's own variables, such as RUNNER_TEMP.
    """
    env = {key: render(str(value), context) for key, value in step.get("env", {}).items()}
    return subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=cwd,
        env={"PATH": os.environ["PATH"], **(environ or {}), **env},
        capture_output=True,
        text=True,
        check=False,
    )


def sign_step(name: str) -> dict[str, Any]:
    return next(s for s in steps(load(SIGN)["jobs"]["sign"]) if s.get("name") == name)


def test_the_release_signs_every_dist_artifact_but_the_per_build_manifests():
    """Structural: the sign job signs the directory that holds every `artifacts-*` file."""
    job = load(SIGN)["jobs"]["sign"]
    assert {"pattern": "artifacts-*", "path": "artifacts", "merge-multiple": True} in downloads(job)
    assert "release_signing.py sign artifacts" in sign_step("Sign the release artifacts")["run"]


def stage_artifacts(tmp_path: Path, names: list[str]) -> Path:
    artifacts = tmp_path / "artifacts"
    artifacts.mkdir()
    for name in names:
        (artifacts / name).write_text(name)
    return artifacts


def test_the_sign_job_drops_the_per_build_manifests_and_accepts_a_complete_build(tmp_path):
    artifacts = stage_artifacts(tmp_path, [*PLANNED, "global-dist-manifest.json", "dist-manifest.json"])
    done = run_step(sign_step("Require every planned artifact"), tmp_path, plan_context())
    assert done.returncode == 0, done.stdout + done.stderr
    assert sorted(p.name for p in artifacts.iterdir()) == sorted([*PLANNED, "dist-manifest.json"])


def test_a_missing_artifact_stops_the_release_before_it_is_signed(tmp_path):
    stage_artifacts(tmp_path, PLANNED[1:])
    done = run_step(sign_step("Require every planned artifact"), tmp_path, plan_context())
    assert done.returncode != 0
    assert "planned artifact slopvac.rb was not built" in done.stdout


@pytest.mark.parametrize(
    ("tag", "accepted"),
    [("v3.0.0", True), ("v3.0.0-rc.1", False), ("rc/v3.0.0-rc.1", False), ("v3.0.0$(id)", False)],
)
def test_the_sign_job_signs_only_a_stable_tag(tag, accepted):
    """publish-prereleases keeps dist from skipping the job, so a prerelease fails here."""
    done = run_step(sign_step("Require a stable release tag"), ROOT, plan_context({**PLAN, "announcement_tag": tag}))
    assert (done.returncode == 0) is accepted, done.stdout + done.stderr


def test_dist_never_skips_the_sign_job_for_a_prerelease():
    """Structural: dist skips a publish job for a prerelease unless publish-prereleases is set."""
    dist = tomllib.loads(DIST.read_text())["dist"]
    assert dist["publish-prereleases"] is True
    assert "./release-sign" in dist["publish-jobs"]


# --- The release publishes only signed bytes ------------------------------------------

RELEASE = ROOT / ".github" / "workflows" / "release.yml"
# What each job of the run uploads under `artifacts-*`, by the names dist gives them: the
# hand-over of the queue's archives, dist's global build and `host`'s run manifest.
UPLOADS = {
    "artifacts-build-local-verified": [
        "slopvac-x86_64-unknown-linux-gnu.tar.gz",
        "slopvac-x86_64-unknown-linux-gnu.tar.gz.sha256",
        "x86_64-unknown-linux-gnu-dist-manifest.json",
    ],
    "artifacts-build-global": [
        "slopvac.rb",
        "sha256.sum",
        "slopvac.cdx.xml",
        "global-dist-manifest.json",
    ],
    "artifacts-dist-manifest": ["dist-manifest.json"],
}


def _minisign() -> str:
    found = shutil.which("minisign")
    if found is None:
        # CI installs the pinned binary, so a missing one is a broken install, not a skip.
        if os.environ.get("CI"):
            pytest.fail("minisign is not installed")
        pytest.skip("minisign is not installed (mise install provides it)")
    return found


def release_key(tmp_path: Path) -> tuple[Path, str]:
    """A throwaway release key in place of keys/slopvac-release.pub; returns it and the secret."""
    keys = tmp_path / "keys"
    keys.mkdir()
    pub, sec = keys / "slopvac-release.pub", tmp_path / "release.key"
    _ = subprocess.run(
        [_minisign(), "-G", "-W", "-f", "-p", str(pub), "-s", str(sec)],
        check=True,
        capture_output=True,
        stdin=subprocess.DEVNULL,
    )
    return pub, sec.read_text()


# The wheels of the merge queue's release build (`verified-run`), which PyPI receives.
WHEELS = [
    "slopvac-3.0.0-py3-none-manylinux_2_35_x86_64.whl",
    "slopvac-3.0.0-py3-none-macosx_11_0_arm64.whl",
]


def _staged(tmp_path: Path, file: str) -> Path:
    """One upload's bytes, the same for every job that downloads it."""
    source = tmp_path / "uploads" / file
    if not source.exists():
        source.parent.mkdir(exist_ok=True)
        _ = source.write_text(f"bytes of {file}\n")
    return source


def job_dir(
    tmp_path: Path, name: str, uploads: dict[str, list[str]], *, verified: bool = False
) -> Path:
    """A job's checkout after it downloaded `artifacts-*` with merge-multiple into artifacts/,
    and with ``verified``, the `verified-run` artifact into verified/.

    The signing script is copied, not linked, so it reads the throwaway key beside it.
    """
    root = tmp_path / name
    (root / "scripts").mkdir(parents=True)
    _ = shutil.copy(ROOT / "scripts" / "release_signing.py", root / "scripts")
    _ = shutil.copytree(tmp_path / "keys", root / "keys")
    (root / "artifacts").mkdir()
    for upload in uploads.values():
        for file in upload:
            _ = shutil.copy(_staged(tmp_path, file), root / "artifacts" / file)
    if verified:
        wheels = root / "verified" / "release-dist" / "wheels"
        wheels.mkdir(parents=True)
        for wheel in WHEELS:
            _ = shutil.copy(_staged(tmp_path, wheel), wheels / wheel)
    return root


def signed_run(tmp_path: Path) -> dict[str, list[str]]:
    """Run the sign job's steps over the run's uploads; return the uploads with its signatures."""
    _, secret = release_key(tmp_path)
    root = job_dir(tmp_path, "sign", UPLOADS, verified=True)
    context = {**plan_context(), "secrets.MINISIGN_SECRET_KEY": secret}
    steps_run = ("Require every planned artifact", "Collect the verified wheels", "Sign the release artifacts")
    for name in steps_run:
        done = run_step(sign_step(name), root, context, {"RUNNER_TEMP": str(tmp_path)})
        assert done.returncode == 0, done.stdout + done.stderr
    signatures = sorted(p.name for p in (root / "artifacts").glob("*.minisig"))
    for name in signatures:
        _ = shutil.copy(root / "artifacts" / name, tmp_path / "uploads" / name)
    return {**UPLOADS, "artifacts-minisign": signatures}


@pytest.fixture(scope="module")
def signed_release(tmp_path_factory: pytest.TempPathFactory) -> tuple[Path, dict[str, list[str]]]:
    """One run of the sign job, shared by the tests below: its key, uploads and signatures."""
    base = tmp_path_factory.mktemp("signed-release")
    return base, signed_run(base)


@pytest.fixture
def release_run(signed_release: tuple[Path, dict[str, list[str]]], tmp_path: Path) -> dict[str, list[str]]:
    """The shared sign job run, copied into this test's directory, where the test may change it."""
    base, uploads = signed_release
    for name in ("keys", "uploads"):
        _ = shutil.copytree(base / name, tmp_path / name)
    return copy.deepcopy(uploads)


def announced(tmp_path: Path, uploads: dict[str, list[str]]) -> Path:
    """Run announce's own selection; return the directory whose files `gh release create` uploads."""
    announce = load(RELEASE)["jobs"]["announce"]
    by_name = {s.get("name"): s for s in steps(announce)}
    assert by_name["Download GitHub Artifacts"]["with"]["pattern"] == "artifacts-*"
    assert by_name["Create GitHub Release"]["run"].rstrip().endswith(" artifacts/*")
    root = job_dir(tmp_path, "announce", uploads)
    done = run_step(by_name["Cleanup"], root, {})
    assert done.returncode == 0, done.stderr
    return root / "artifacts"


def tap_verification(tmp_path: Path, uploads: dict[str, list[str]]) -> subprocess.CompletedProcess[str]:
    """Run the tap job's signature check, the last gate before the tag, over ``uploads``."""
    root = job_dir(tmp_path, "homebrew", uploads, verified=True)
    step = next(s for s in _tap_steps() if s.get("name") == VERIFY_STEP)
    return run_step(step, root, {}, {"RUNNER_TEMP": str(tmp_path)})


def minisign_verifies(pub: Path, file: Path, signature: Path) -> bool:
    check = subprocess.run(
        [_minisign(), "-V", "-q", "-p", str(pub), "-m", str(file), "-x", str(signature)],
        capture_output=True,
        check=False,
    )
    return check.returncode == 0


def test_every_file_the_release_publishes_carries_a_valid_signature(tmp_path, release_run):
    """K17, K18: `announce` uploads every `artifacts-*` file but the per-build manifests, so
    `sign` must sign exactly that set, the run manifest `host` uploads included, and add the
    signature of every wheel PyPI will receive. The release carries no wheel."""
    uploads = release_run
    assert tap_verification(tmp_path, uploads).returncode == 0
    published = announced(tmp_path, uploads)
    names = {p.name for p in published.iterdir()}
    assert "dist-manifest.json" in names
    assert not set(WHEELS) & names
    payloads = sorted(n for n in names if not n.endswith(".minisig"))
    wheel_signatures = {f"{w}.minisig" for w in WHEELS}
    assert {f"{n}.minisig" for n in payloads} | wheel_signatures == names - set(payloads)
    pub = tmp_path / "keys" / "slopvac-release.pub"
    for name in payloads:
        assert minisign_verifies(pub, published / name, published / f"{name}.minisig"), name
    for wheel in WHEELS:
        signature = published / f"{wheel}.minisig"
        assert minisign_verifies(pub, tmp_path / "uploads" / wheel, signature), wheel


def test_a_rerun_of_every_job_checks_the_signatures_again_before_the_tag(
    tmp_path, release_run
):
    """The documented retry reruns every job (docs/release/distribution.md). In that attempt the
    tap job's check fails over a set without `artifacts-minisign`, and the tag job requires that
    check to succeed in the same attempt, so `announce` never runs. An `announce` rerun alone
    skips both and would publish the set unsigned: threat-model R29, a residual risk."""
    unsigned = {k: v for k, v in release_run.items() if k != "artifacts-minisign"}
    assert tap_verification(tmp_path, unsigned).returncode != 0
    assert "dist-manifest.json" in {p.name for p in announced(tmp_path, unsigned).iterdir()}
    sign = yaml.safe_load(SIGN.read_text(encoding="utf-8"))["jobs"]
    tag_env = next(s["env"] for s in sign["tag"]["steps"] if "RUN_ATTEMPT" in s.get("env", {}))
    assert tag_env["RUN_ATTEMPT"] == "${{ github.run_attempt }}"
    required = ROOT / "scripts" / "release" / "create_tag.py"
    tap_job = f"custom-release-sign / {sign[TAP_JOB]['name']}"
    assert f'"{tap_job}"' in required.read_text(encoding="utf-8")


def test_an_unsigned_run_manifest_stops_before_the_tag(tmp_path, release_run):
    """The tap job checks the set `announce` publishes, not a set it chose itself."""
    release_run["artifacts-minisign"].remove("dist-manifest.json.minisig")
    assert tap_verification(tmp_path, release_run).returncode != 0


# --- K17: the tap waits for a verification that ran and passed ------------------------

STATUS_FUNCTION = re.compile(r"\b(?:always|cancelled|success|failure)\(\)")
VERIFY_STEP = "Verify the signatures against the committed key"
TAP_JOB = "homebrew"
PUBLISH_STEP = "Open the formula pull request on the tap"


def job_steps_run(job: dict[str, Any], fail: frozenset[str]) -> tuple[str, set[str]]:
    """Run a job's step conditions as Actions does; return its result and the steps that ran.

    A step with no status function in its `if` gets an implicit `success()`. A step
    named in ``fail`` fails; with `continue-on-error` its failure does not fail the job.
    """
    status, passed = "success", set()
    for step in steps(job):
        name = step.get("name") or step.get("uses", "")
        condition = str(step.get("if", "success()")).strip()
        if not STATUS_FUNCTION.search(condition):
            bare = condition.removeprefix("${{").removesuffix("}}")
            condition = f"success() && ({bare})"
        if not evaluate(condition, {}, status=status):
            continue
        if name in fail:
            if str(step.get("continue-on-error", False)).lower() != "true":
                status = "failure"
        else:
            passed.add(name)
    return status, passed


def verification_gates_the_tap(jobs: dict[str, Any]) -> None:
    """Fail unless the tap pull request opens only after the verification step ran and passed."""
    tap = jobs[TAP_JOB]
    status_call = STATUS_FUNCTION.search(str(tap.get("if", "")))
    assert not status_call, f"the tap job's `if` has a status function, {status_call and status_call.group(0)}"
    _, passed = job_steps_run(tap, frozenset())
    assert PUBLISH_STEP in passed, "the proof expects the tap to publish after a clean run"
    assert VERIFY_STEP in passed, "the tap published without the verification step"
    _, passed = job_steps_run(tap, frozenset({VERIFY_STEP}))
    assert PUBLISH_STEP not in passed, "the tap published after the verification step failed"


def test_a_failed_or_skipped_verification_blocks_the_tap():
    """K17: the tap pull request opens only after every signature verified."""
    verification_gates_the_tap(load(SIGN)["jobs"])


def test_a_failed_sign_job_blocks_the_tap():
    jobs = load(SIGN)["jobs"]
    ran = run_jobs({name: {"needs": job.get("needs", [])} for name, job in jobs.items()}, {}, {}, fail=frozenset({"sign"}))
    assert TAP_JOB not in ran


@pytest.mark.parametrize(
    "condition",
    ["${{ !cancelled() }}", "always()", "success()", "failure()", "${{ cancelled() }}"],
)
def test_the_gate_check_rejects_a_tap_condition_with_a_status_function(condition):
    jobs = copy.deepcopy(load(SIGN)["jobs"])
    jobs[TAP_JOB]["if"] = condition
    with pytest.raises(AssertionError, match="status function"):
        verification_gates_the_tap(jobs)


@pytest.mark.parametrize(
    "change",
    [{"if": "false"}, {"continue-on-error": "true"}],
    ids=["skipped", "continue-on-error"],
)
def test_the_gate_check_catches_a_verification_that_cannot_block(change):
    jobs = copy.deepcopy(load(SIGN)["jobs"])
    next(s for s in steps(jobs[TAP_JOB]) if s.get("name") == VERIFY_STEP).update(change)
    with pytest.raises(AssertionError, match="the tap published"):
        verification_gates_the_tap(jobs)


# --- K17: the tap receives the signed formula bytes -----------------------------------

PUBLISH_HOMEBREW = "sjors-agentic/ci-workflows/actions/publish-homebrew@"
DOWNLOAD_ARTIFACT = "actions/download-artifact@"
CHECKOUT = "actions/checkout@"
# The gate tests above prove these; the bytes tests stage the files they verify.
VERIFIED_BY_THE_GATE = {"Install minisign", VERIFY_STEP}
ARCHIVE = "slopvac-x86_64-unknown-linux-gnu.tar.gz"
SIGNED_FORMULA = (
    b'class Slopvac < Formula\n  desc "Prose linter"\n'
    b'  version "3.0.0"\n'
    b'  url "https://github.com/slopvac/slopvac/releases/download/v3.0.0/' + ARCHIVE.encode() + b'"\n'
    b'  sha256 "' + b"ab" * 32 + b'"\n'
    b'  def install\n    bin.install "slopvac"\n  end\nend\n'
)


class StepFailed(Exception):
    pass


def stage_dist(tmp_path: Path, formula: bytes | None) -> None:
    dist = tmp_path / "artifacts"
    dist.mkdir()
    if formula is not None:
        (dist / "slopvac.rb").write_bytes(formula)
    (dist / f"{ARCHIVE}.sha256").write_text(f"{'ab' * 32}  {ARCHIVE}\n")


def formula_at_publish(tmp_path: Path, job_steps: list[dict[str, Any]], formula: bytes | None) -> bytes:
    """Run the tap job up to publish-homebrew; return the formula bytes that step reads.

    The fixture puts the signed formula and an archive checksum where the artifact
    download puts them, then runs every `run` step in order. publish-homebrew is the
    render boundary: its `formula-file` is read there. Any other action than the checkout,
    which runs before the download, could change the formula, so it fails the run. A
    formula of None leaves the file out, as a download that did not carry it would.
    """
    stage_dist(tmp_path, formula)
    for step in job_steps:
        uses = step.get("uses", "")
        if uses.startswith((DOWNLOAD_ARTIFACT, CHECKOUT)) or step.get("name") in VERIFIED_BY_THE_GATE:
            continue
        if uses.startswith(PUBLISH_HOMEBREW):
            return (tmp_path / step["with"]["formula-file"]).read_bytes()
        assert not uses, f"an unexpected action may change the formula: {uses}"
        if run_step(step, tmp_path, plan_context()).returncode != 0:
            raise StepFailed(step.get("name", ""))
    raise AssertionError("the job has no publish-homebrew step")


def _tap_steps() -> list[dict[str, Any]]:
    return copy.deepcopy(steps(load(SIGN)["jobs"][TAP_JOB]))


def _publish_index(job_steps: list[dict[str, Any]]) -> int:
    return next(
        i for i, s in enumerate(job_steps) if s.get("uses", "").startswith(PUBLISH_HOMEBREW)
    )


def test_the_checkout_comes_before_the_download():
    """Structural: the one action the bytes test lets through cannot touch the formula."""
    uses = [s.get("uses", "") for s in _tap_steps()]
    checkout = next(i for i, u in enumerate(uses) if u.startswith(CHECKOUT))
    download = next(i for i, u in enumerate(uses) if u.startswith(DOWNLOAD_ARTIFACT))
    assert checkout < download


def test_the_tap_receives_the_signed_formula_bytes(tmp_path):
    """K17: publish-homebrew reads the formula with the bytes the release signed."""
    job = load(SIGN)["jobs"][TAP_JOB]
    # The formula comes from dist's artifacts; the verified build goes elsewhere.
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "artifacts", "merge-multiple": True},
        {"name": "verified-run", "path": "verified"},
    ]
    publish = _tap_steps()[_publish_index(_tap_steps())]
    assert publish["with"]["kind"] == "formula"
    assert "template" not in publish["with"]
    assert formula_at_publish(tmp_path, _tap_steps(), SIGNED_FORMULA) == SIGNED_FORMULA
    # The action reads the checksums the job collected, not its own default path.
    assert (tmp_path / publish["with"]["checksums"]).read_text() == f"{'ab' * 32}  {ARCHIVE}\n"


def test_a_formula_with_carriage_returns_is_refused_before_publish_homebrew(tmp_path):
    """publish-homebrew reads the formula as text and writes LF, so CRLF would change it."""
    crlf = SIGNED_FORMULA.replace(b"\n", b"\r\n")
    with pytest.raises(StepFailed, match="Refuse a formula publish-homebrew would rewrite"):
        formula_at_publish(tmp_path, _tap_steps(), crlf)


def test_a_missing_formula_stops_the_tap_job_before_publish_homebrew(tmp_path):
    with pytest.raises(StepFailed, match="Refuse a formula publish-homebrew would rewrite"):
        formula_at_publish(tmp_path, _tap_steps(), None)


# The pinned action itself. Its checkout is not vendored: point CIWF_ACTIONS_CHECKOUT at a
# clone of sjors-agentic/ci-workflows at the pinned commit, which these tests verify. The
# composite's render step runs in dry-run, which needs no token and no network.
CHECKOUT_ENV = "CIWF_ACTIONS_CHECKOUT"
# CI sets this beside the checkout, so a missing checkout fails the tests instead of skipping them.
REQUIRE_ENV = "SLOPVAC_REQUIRE_CIWF_CHECKOUT"
RENDER_STEP = "publish-homebrew / render"
TAG = "v3.0.0"


def pinned_checkout(publish: dict[str, Any]) -> Path:
    raw = os.environ.get(CHECKOUT_ENV)
    if not raw and os.environ.get(REQUIRE_ENV):
        pytest.fail(f"{CHECKOUT_ENV} is not set and {REQUIRE_ENV} is: CI must check the action out")
    if not raw:
        pytest.skip(f"{CHECKOUT_ENV} is not set; the pinned action is not checked out")
    root = Path(raw)
    head = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True, text=True, check=True
    ).stdout.strip()
    assert head == publish["uses"].rsplit("@", 1)[1], "the checkout is not the pinned commit"
    return root


def stage_for_action(tmp_path: Path, formula: bytes | None) -> None:
    """The files the job's earlier steps leave for the action."""
    stage_dist(tmp_path, formula)
    (tmp_path / "artifacts" / "SHA256SUMS").write_text(f"{'ab' * 32}  {ARCHIVE}\n")


def run_pinned_render(tmp_path: Path, publish: dict[str, Any], checkout: Path):
    """Run the pinned action's `render` step as a dry-run on a hosted Linux runner."""
    action_dir = checkout / PUBLISH_HOMEBREW.split("@")[0].split("ci-workflows/", 1)[1]
    action = yaml.safe_load((action_dir / "action.yml").read_text(encoding="utf-8"))
    (step,) = [s for s in action["runs"]["steps"] if s["name"] == RENDER_STEP]
    context: dict[str, object] = {
        f"inputs.{name}": spec.get("default", "") for name, spec in action["inputs"].items()
    }
    given = {name: render(str(value), plan_context()) for name, value in publish["with"].items()}
    assert given["tag"] == TAG
    context.update({f"inputs.{name}": value for name, value in given.items()})
    context["inputs.dry-run"] = "true"
    context.update(
        {
            "runner.environment": "github-hosted",
            "runner.os": "Linux",
            "github.action_path": str(action_dir),
        }
    )
    out = tmp_path / "rendered"
    env = {
        "PATH": os.environ["PATH"],
        "HOME": os.environ.get("HOME", str(tmp_path)),
        "CIWF_OUT_DIR": str(out),
        "GITHUB_OUTPUT": str(tmp_path / "github-output"),
        **{key: render(value, context) for key, value in step["env"].items()},
    }
    done = subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    return done, out / "Formula" / f"{given['name']}.rb"


def test_the_pinned_action_renders_the_signed_formula_bytes(tmp_path):
    publish = _tap_steps()[_publish_index(_tap_steps())]
    checkout = pinned_checkout(publish)
    formula_at_publish(tmp_path, _tap_steps(), SIGNED_FORMULA)
    done, rendered = run_pinned_render(tmp_path, publish, checkout)
    assert done.returncode == 0, done.stderr
    assert rendered.read_bytes() == SIGNED_FORMULA


def test_the_pinned_action_rewrites_a_formula_with_carriage_returns(tmp_path):
    """The control for the refusal step: the action would publish other bytes."""
    publish = _tap_steps()[_publish_index(_tap_steps())]
    checkout = pinned_checkout(publish)
    crlf = SIGNED_FORMULA.replace(b"\n", b"\r\n")
    stage_for_action(tmp_path, crlf)
    done, rendered = run_pinned_render(tmp_path, publish, checkout)
    assert done.returncode == 0, done.stderr
    assert rendered.read_bytes() == SIGNED_FORMULA != crlf


@pytest.mark.parametrize(
    ("formula", "reason"),
    [(None, "cannot read formula-file"), (b"", "has no url line")],
    ids=["missing", "empty"],
)
def test_the_pinned_action_refuses_a_missing_or_empty_formula_before_publication(
    tmp_path, formula, reason
):
    publish = _tap_steps()[_publish_index(_tap_steps())]
    checkout = pinned_checkout(publish)
    stage_for_action(tmp_path, formula)
    done, rendered = run_pinned_render(tmp_path, publish, checkout)
    assert done.returncode != 0
    assert reason in done.stdout
    assert not rendered.exists()
    assert not (tmp_path / "github-output").exists(), "a failed render must set no outputs"


def test_the_formula_check_catches_a_script_that_rewrites_the_formula(tmp_path):
    """A rewrite through a path variable, not a known command, changes the bytes."""
    job_steps = _tap_steps()
    job_steps.insert(
        _publish_index(job_steps),
        {
            "name": "Tidy",
            "env": {"FORMULA": "artifacts/slopvac.rb"},
            "run": f'{sys.executable} -c "import os, pathlib; '
            "p = pathlib.Path(os.environ['FORMULA']); "
            "p.write_bytes(p.read_bytes().replace(b'  ', b'\\t'))\"",
        },
    )
    assert formula_at_publish(tmp_path, job_steps, SIGNED_FORMULA) != SIGNED_FORMULA


def test_the_formula_check_rejects_an_action_between_download_and_publish(tmp_path):
    job_steps = _tap_steps()
    job_steps.insert(_publish_index(job_steps), {"uses": "example/tidy@v1"})
    with pytest.raises(AssertionError, match="unexpected action"):
        formula_at_publish(tmp_path, job_steps, SIGNED_FORMULA)


# --- K18: the PyPI wheels are signed, and a failed signature blocks the upload -------


def pypi_outputs(stable: bool) -> dict[str, dict[str, str]]:
    flag = "true" if stable else "false"
    version = "3.0.0" if stable else "3.0.0rc2"
    return {
        "validate": {
            "cargo-version": version,
            "pypi-version": version,
            "stable": flag,
            "active": "true",
            "publish": "true",
        }
    }


def test_candidate_wheels_are_signed_before_the_pypi_upload():
    jobs = load(PYPI)["jobs"]
    # The files the merge queue built and checked for this commit (release-build.yml).
    assert downloads(jobs["sign"])[0]["name"] == "verified-run"
    ran = run_jobs(jobs, {}, pypi_outputs(stable=False))
    assert {"sign", "publish"} <= ran
    failed = run_jobs(jobs, {}, pypi_outputs(stable=False), fail=frozenset({"sign"}))
    assert "publish" not in failed


# A stable release is immutable once `announce` publishes it, so PyPI cannot wait for a signature
# upload after it. release-sign.yml signs the wheels before `announce`; the stable PyPI run only
# checks that the published release carries a valid signature of every wheel it uploads.
RELEASE_SIGNATURES = "release-signatures"
RELEASE_SIGNATURES_STEP = "Require the release's signature of every wheel"
# A stand-in for gh on a published, immutable release. It serves `release view` and
# `release download` from $FAKE_ASSETS, and refuses and records every other call: GitHub
# refuses each write to an immutable release once it is published.
FAKE_RELEASE_GH = r"""#!/usr/bin/env bash
set -euo pipefail
if [ "$1 $2" = "release view" ]; then
  printf '%s\n' "$FAKE_DRAFT"
elif [ "$1 $2" = "release download" ]; then
  pattern= dir=.
  while [ $# -gt 0 ]; do
    case "$1" in
      --pattern) pattern="$2"; shift ;;
      --dir) dir="$2"; shift ;;
    esac
    shift
  done
  found=0
  for asset in "$FAKE_ASSETS"/$pattern; do
    [ -e "$asset" ] || continue
    cp "$asset" "$dir/"
    found=1
  done
  [ "$found" -eq 1 ] || { echo "no assets match the file pattern" >&2; exit 1; }
else
  printf '%s\n' "$*" >> "$WRITES"
  echo "HTTP 422: Cannot modify an immutable release" >&2
  exit 1
fi
"""


def pypi_signature_check(
    tmp_path: Path, assets: Path, *, draft: str = "false"
) -> tuple[subprocess.CompletedProcess[str], list[str]]:
    """Run the stable PyPI run's signature check against a release that holds ``assets``."""
    root = job_dir(tmp_path, "pypi", {}, verified=True)
    bin_dir = tmp_path / "pypi-bin"
    bin_dir.mkdir()
    _ = (bin_dir / "gh").write_text(FAKE_RELEASE_GH)
    (bin_dir / "gh").chmod(0o755)
    writes = tmp_path / "writes"
    job = load(PYPI)["jobs"][RELEASE_SIGNATURES]
    step = next(s for s in steps(job) if s.get("name") == RELEASE_SIGNATURES_STEP)
    context: dict[str, object] = {"github.ref_name": "v3.0.0", "github.token": "token"}
    environ = {
        "PATH": f"{bin_dir}:{os.environ['PATH']}",
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_REPOSITORY": "slopvac/slopvac",
        "FAKE_ASSETS": str(assets),
        "FAKE_DRAFT": draft,
        "WRITES": str(writes),
    }
    done = run_step(step, root, context, environ)
    return done, writes.read_text().splitlines() if writes.exists() else []


def test_stable_pypi_upload_reads_the_wheel_signatures_the_release_published(tmp_path, release_run):
    """K18: the release carries the wheel signatures from `announce`, and the stable PyPI run
    verifies every wheel it uploads against them, writing nothing to the release."""
    published = announced(tmp_path, release_run)
    done, writes = pypi_signature_check(tmp_path, published)
    assert done.returncode == 0, done.stdout + done.stderr
    assert writes == []


def test_a_release_without_a_wheel_s_signature_stops_the_pypi_upload(tmp_path, release_run):
    published = announced(tmp_path, release_run)
    (published / f"{WHEELS[0]}.minisig").unlink()
    done, writes = pypi_signature_check(tmp_path, published)
    assert done.returncode != 0
    assert writes == []


def test_a_draft_release_stops_the_pypi_upload(tmp_path, release_run):
    published = announced(tmp_path, release_run)
    done, _ = pypi_signature_check(tmp_path, published, draft="true")
    assert done.returncode != 0


def test_stable_wheels_reach_pypi_only_after_the_signature_check():
    jobs = load(PYPI)["jobs"]
    ran = run_jobs(jobs, {}, pypi_outputs(stable=True))
    assert {RELEASE_SIGNATURES, "publish"} <= ran, ran
    assert "sign" not in ran, "the candidate signer must not run for a stable tag"
    failed = run_jobs(jobs, {}, pypi_outputs(stable=True), fail=frozenset({RELEASE_SIGNATURES}))
    assert "publish" not in failed, "a missing signature must block the stable upload"
    assert downloads(jobs[RELEASE_SIGNATURES])[0]["name"] == "verified-run"


def test_candidate_runs_skip_the_stable_signature_check():
    jobs = load(PYPI)["jobs"]
    ran = run_jobs(jobs, {}, pypi_outputs(stable=False))
    assert RELEASE_SIGNATURES not in ran


# --- K19: the Action installs one exact, hash-checked slopvac -------------------------

# `uv tool install` options of each uv version the Action may pin, from that version's
# `uv tool install --help`. A uv bump in action.yml fails the proof until its row is
# added, so the stand-in below never accepts an option the pinned uv rejects.
UV_TOOL_INSTALL_OPTIONS = {
    "0.14.0": {
        "value": (
            "-w --with --with-requirements --with-editable --with-executables-from "
            "-c --constraints --overrides --excludes -b --build-constraints "
            "--python-platform --torch-backend --index --default-index -i --index-url "
            "--extra-index-url -f --find-links --index-strategy --keyring-provider "
            "-P --upgrade-package --upgrade-group --resolution --prerelease "
            "--prerelease-package --fork-strategy --exclude-newer "
            "--exclude-newer-package --no-sources-package --reinstall-package "
            "--link-mode -C --config-setting --config-settings-package --tls-ca-store "
            "--no-build-isolation-package --no-build-package --no-binary-package "
            "--cache-dir --refresh-package -p --python --color --allow-insecure-host "
            "--directory --project --config-file"
        ).split(),
        "flag": (
            "-e --editable --force --lfs --no-index -U --upgrade --no-sources "
            "--reinstall --compile-bytecode --no-build-isolation --no-build "
            "--no-binary --require-build-hashes --no-require-build-hashes -n "
            "--no-cache --refresh --managed-python --no-managed-python "
            "--no-python-downloads -q --quiet -v --verbose --system-certs --offline "
            "--no-progress --no-config"
        ).split(),
    }
}


def pinned_uv() -> str:
    """The uv version that action.yml installs."""
    (step,) = [
        s
        for s in load(ACTION)["runs"]["steps"]
        if s.get("uses", "").startswith("astral-sh/setup-uv@")
    ]
    return str(step["with"]["version"])


# A stand-in for `uv tool install` that applies uv's hash rules to what it is asked
# for. It refuses an option that the pinned uv does not accept, records the slopvac
# request, then serves a wheel whose sha256 is $FAKE_WHEEL_SHA256: a request that
# names hashes fails unless one matches.
FAKE_UV = r"""#!{python}
import json, os, re, shlex, sys
from pathlib import Path

VALUE = set({value})
FLAG = set({flag})
FILES = {{"--with-requirements", "-c", "--constraints", "--overrides"}}
args = sys.argv[1:]
assert args[:2] == ["tool", "install"], args
specs, i = [], 2
while i < len(args):
    arg = args[i]
    name, eq, value = arg.partition("=")
    if arg.startswith("-"):
        if name in VALUE:
            if not eq:
                i += 1
                value = args[i]
        elif name in FLAG and not eq:
            value = None
        else:
            sys.exit(f"error: unexpected argument '{{arg}}' found")
        if name in FILES:
            text = Path(value).read_text().replace("\\\n", " ")
            specs += [line.split("#", 1)[0] for line in text.splitlines()]
        elif name in ("-w", "--with"):
            specs.append(value)
    else:
        specs.append(arg)
    i += 1
version, exact, hashes = None, False, []
for spec in specs:
    words = shlex.split(spec, comments=False)
    if not words or not re.match(r"slopvac\b", words[0], re.I):
        continue
    pin = re.fullmatch(r"slopvac\s*===?\s*([0-9][0-9A-Za-z.+!-]*)", words[0], re.I)
    if pin:
        version, exact = pin.group(1), True
    hashes += [w.split(":", 1)[1] for w in words[1:] if w.startswith("--hash=sha256:")]
Path(os.environ["FAKE_UV_LOG"]).write_text(
    json.dumps({{"version": version, "exact": exact, "hashes": hashes}}))
served = os.environ["FAKE_WHEEL_SHA256"]
if hashes and served not in hashes:
    sys.exit("hash mismatch for slopvac")
"""


def fake_uv() -> str:
    options = UV_TOOL_INSTALL_OPTIONS.get(pinned_uv())
    assert options, f"add the `uv tool install` options of uv {pinned_uv()}"
    return FAKE_UV.format(
        python=sys.executable, value=options["value"], flag=options["flag"]
    )


def install_step() -> dict[str, Any]:
    """The Action step that installs slopvac, found by what it does."""
    found = [
        s
        for s in load(ACTION)["runs"]["steps"]
        if "uv tool install" in s.get("run", "") or s.get("name") == "Install slopvac"
    ]
    assert len(found) == 1, [s.get("name") for s in found]
    return found[0]


def run_install(
    tmp_path: Path, version: str, served: str
) -> tuple[subprocess.CompletedProcess[str], dict | None]:
    step = install_step()
    context = {
        "inputs.version": version,
        "inputs.binary": "",
        "runner.temp": str(tmp_path),
        "github.action_path": str(ROOT),
    }
    assert evaluate(str(step.get("if", "true")), context)
    bin_dir = tmp_path / "fake-bin"
    bin_dir.mkdir(exist_ok=True)
    uv = bin_dir / "uv"
    uv.write_text(fake_uv())
    uv.chmod(0o755)
    log = tmp_path / "uv.json"
    log.unlink(missing_ok=True)
    env = {k: render(str(v), context) for k, v in step.get("env", {}).items()}
    done = subprocess.run(
        [step.get("shell", "bash"), "-c", render(step["run"], context)],
        cwd=tmp_path,
        env={
            **os.environ,
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "GITHUB_ACTION_PATH": str(ROOT),
            "FAKE_UV_LOG": str(log),
            "FAKE_WHEEL_SHA256": served,
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )
    return done, json.loads(log.read_text()) if log.exists() else None


def test_the_uv_stand_in_refuses_what_the_pinned_uv_refuses(tmp_path):
    """The stand-in accepts only the options of the uv that action.yml pins."""
    uv = tmp_path / "uv"
    uv.write_text(fake_uv())
    uv.chmod(0o755)
    log = tmp_path / "uv.json"
    env = {**os.environ, "FAKE_UV_LOG": str(log), "FAKE_WHEEL_SHA256": "0" * 64}
    refused = subprocess.run(
        [str(uv), "tool", "install", "--require-hashes", "slopvac==3.0.0"],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert refused.returncode != 0 and "--require-hashes" in refused.stderr
    assert not log.exists()
    accepted = subprocess.run(
        [str(uv), "tool", "install", "--quiet", "slopvac==3.0.0"],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert accepted.returncode == 0, accepted.stderr
    assert json.loads(log.read_text())["version"] == "3.0.0"


@pytest.mark.xfail(
    strict=True,
    raises=AssertionError,
    reason="pending slopvac-8l4.13.135: an explicit `version` is an exact pin but takes no "
    "hash. An empty version resolves the latest stable release and pins its wheel hashes "
    "(tests/test_action_install.py)",
)
@pytest.mark.parametrize("version", ["3.0.0"], ids=["explicit"])
def test_the_action_installs_only_an_exact_hash_checked_slopvac(tmp_path, version):
    """K19: an explicit version is one exact pin, and a wheel that does not match its hash is refused.

    This is a structural check: the fake `uv` enforces the `--hash` values it reads from
    a requirements file, and uv 0.13.4 (`resolve_names`) drops that metadata
    for `--with-requirements` entries. So the test shows what the Action requests, not
    that the pinned uv rejects the wrong wheel. The enforcement proof against the pinned
    verifier belongs to slopvac-8l4.13.135.
    """
    tampered = hashlib.sha256(b"a tampered wheel").hexdigest()
    done, request = run_install(tmp_path, version, served=tampered)
    assert request is not None, f"uv refused the Action's request: {done.stderr}"
    assert request["exact"], f"the install is not pinned to one version: {request}"
    assert request["version"] == version, request
    assert request["hashes"], f"the install takes no wheel hash: {request}"
    assert done.returncode != 0, "a wheel with the wrong hash was installed"
    done, _ = run_install(tmp_path, version, served=request["hashes"][0])
    assert done.returncode == 0, f"the wheel with the pinned hash failed: {done.stderr}"
