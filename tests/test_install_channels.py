"""What each install channel verifies today (policies.md section 1.2.1, threat-model K16 to K19).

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
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate, render, run_jobs

ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / ".github" / "workflows" / "release.yml"
GENERATED = ROOT / "tests" / "fixtures" / "release.generated.yml"
PYPI = ROOT / ".github" / "workflows" / "publish-pypi.yml"
ACTION = ROOT / "action.yml"
DIST = ROOT / "dist-workspace.toml"


def load(path: Path) -> dict:
    return yaml.safe_load(path.read_text())


def steps(job: dict) -> list[dict]:
    return job["steps"]


def downloads(job: dict) -> list[dict]:
    return [
        s["with"]
        for s in steps(job)
        if s.get("uses", "").startswith("actions/download-artifact@")
    ]


def test_the_release_builds_a_shell_installer_and_a_formula():
    dist = tomllib.loads(DIST.read_text())["dist"]
    assert set(dist["installers"]) == {"shell", "homebrew"}


def test_the_release_signs_every_dist_artifact_but_the_manifests():
    """Structural: the installer and the formula are dist artifacts, so both get a signature."""
    job = load(RELEASE)["jobs"]["sign"]
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "artifacts", "merge-multiple": True}
    ]
    cleanup = next(s for s in steps(job) if s.get("name") == "Cleanup")["run"]
    removed = [
        line.split()[2:]
        for line in cleanup.splitlines()
        if line.strip().startswith("rm ")
    ]
    assert removed == [
        ["artifacts/*-dist-manifest.json"],
        ["artifacts/dist-manifest.json"],
    ]
    sign = next(s for s in steps(job) if s.get("name") == "Sign the release artifacts")
    assert "release_signing.py sign artifacts" in sign["run"]


def test_the_tap_job_runs_after_the_signatures_are_verified():
    """Structural: the verification step runs the verifier on the artifacts.

    The outcome, that a failed or skipped verification keeps the tap unpublished, is
    proved by the gate tests below.
    """
    release = load(RELEASE)["jobs"]
    verify = next(s for s in steps(release["host"]) if s.get("name") == VERIFY_STEP)
    assert "release_signing.py verify-dir artifacts" in verify["run"]


# --- K17: the tap waits for a verification that ran and passed ------------------------

STATUS_FUNCTION = re.compile(r"\b(?:always|cancelled|success|failure)\(\)")
VERIFY_STEP = "Verify the signatures against the committed key"
TAP_JOB = "publish-homebrew-formula"


def host_steps(job: dict, fail: frozenset[str]) -> tuple[str, set[str]]:
    """Run the host job's step conditions as Actions does; return its result and steps.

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


def tap_publishes(
    release: dict, fail: frozenset[str] = frozenset()
) -> tuple[bool, set[str]]:
    """Whether the tap job runs after a host job whose steps in ``fail`` fail.

    The jobs before `host` are stand-ins that succeed, with their `needs` kept. The tap
    job's own `if` (a prerelease filter) must have no status function, so Actions adds
    `success()` to it; the proof asserts that, then keeps only the implicit `success()`,
    which can run the tap more often, never less, so a "not published" outcome holds
    for the real condition too.
    """
    status_call = STATUS_FUNCTION.search(str(release[TAP_JOB].get("if", "")))
    assert not status_call, (
        f"the tap job's `if` has a status function, {status_call.group(0)}, "
        "so the proof's implicit success() no longer stands for it"
    )
    result, passed = host_steps(release["host"], fail)
    jobs = {
        name: job if name == "host" else {"needs": job.get("needs", [])}
        for name, job in release.items()
        if name in {"host", TAP_JOB} | _all_needs(release, "host")
    }
    outputs = {"plan": {"publishing": "true"}}
    ran = run_jobs(
        jobs,
        {"github.event.pull_request": None},
        outputs,
        fail=frozenset({"host"}) if result == "failure" else frozenset(),
    )
    assert "host" in ran, "the proof expects the host job to run"
    return TAP_JOB in ran, passed


def _all_needs(jobs: dict, name: str) -> set[str]:
    needs = jobs[name].get("needs", [])
    needs = [needs] if isinstance(needs, str) else needs
    return set(needs).union(*(_all_needs(jobs, n) for n in needs))


def verification_gates_the_tap(release: dict) -> None:
    """Fail unless the tap publishes only after the verification step ran and passed."""
    published, passed = tap_publishes(release)
    assert published, "the proof expects the tap to publish after a clean run"
    assert VERIFY_STEP in passed, "the tap published without the verification step"
    published, _ = tap_publishes(release, fail=frozenset({VERIFY_STEP}))
    assert not published, "the tap published after the verification step failed"


def test_a_failed_or_skipped_verification_blocks_the_tap():
    """K17: the tap publishes only after the host job verified the signatures."""
    verification_gates_the_tap(load(RELEASE)["jobs"])


@pytest.mark.parametrize(
    "condition",
    ["${{ !cancelled() }}", "always()", "success()", "failure()", "${{ cancelled() }}"],
)
def test_the_gate_check_rejects_a_tap_condition_with_a_status_function(condition):
    release = copy.deepcopy(load(RELEASE)["jobs"])
    release[TAP_JOB]["if"] = condition
    with pytest.raises(AssertionError, match="status function"):
        verification_gates_the_tap(release)


@pytest.mark.parametrize(
    "change",
    [{"if": "false"}, {"continue-on-error": "true"}],
    ids=["skipped", "continue-on-error"],
)
def test_the_gate_check_catches_a_verification_that_cannot_block(change):
    release = copy.deepcopy(load(RELEASE)["jobs"])
    next(s for s in steps(release["host"]) if s.get("name") == VERIFY_STEP).update(change)
    with pytest.raises(AssertionError, match="the tap published"):
        verification_gates_the_tap(release)


# --- K17: the tap receives the signed formula bytes -----------------------------------

PUBLISH_HOMEBREW = "sjors-agentic/ci-workflows/actions/publish-homebrew@"
DOWNLOAD_ARTIFACT = "actions/download-artifact@"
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
    dist = tmp_path / "dist"
    dist.mkdir()
    if formula is not None:
        (dist / "slopvac.rb").write_bytes(formula)
    (dist / f"{ARCHIVE}.sha256").write_text(f"{'ab' * 32}  {ARCHIVE}\n")


def formula_at_publish(tmp_path: Path, job_steps: list[dict], formula: bytes | None) -> bytes:
    """Run the tap job up to publish-homebrew; return the formula bytes that step reads.

    The fixture puts the signed formula and an archive checksum where the artifact
    download puts them, then runs every `run` step in order. publish-homebrew is the
    render boundary: its `formula-file` is read there. Any other action could change
    the formula, so it fails the run. A formula of None leaves the file out, as a
    download that did not carry it would.
    """
    stage_dist(tmp_path, formula)
    for step in job_steps:
        uses = step.get("uses", "")
        if uses.startswith(DOWNLOAD_ARTIFACT):
            continue
        if uses.startswith(PUBLISH_HOMEBREW):
            return (tmp_path / step["with"]["formula-file"]).read_bytes()
        assert not uses, f"an unexpected action may change the formula: {uses}"
        done = subprocess.run(
            ["bash", "-e", "-c", step["run"]],
            cwd=tmp_path,
            env={"PATH": os.environ["PATH"], **step.get("env", {})},
            capture_output=True,
            check=False,
        )
        if done.returncode != 0:
            raise StepFailed(step.get("name", ""))
    raise AssertionError("the job has no publish-homebrew step")


def _tap_steps() -> list[dict]:
    return copy.deepcopy(steps(load(RELEASE)["jobs"][TAP_JOB]))


def _publish_index(job_steps: list[dict]) -> int:
    return next(
        i for i, s in enumerate(job_steps) if s.get("uses", "").startswith(PUBLISH_HOMEBREW)
    )


def test_the_tap_receives_the_signed_formula_bytes(tmp_path):
    """K17: publish-homebrew reads the formula with the bytes the release signed."""
    job = load(RELEASE)["jobs"][TAP_JOB]
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "dist/", "merge-multiple": True}
    ]
    publish = _tap_steps()[_publish_index(_tap_steps())]
    assert publish["with"]["kind"] == "formula"
    assert "template" not in publish["with"]
    assert formula_at_publish(tmp_path, _tap_steps(), SIGNED_FORMULA) == SIGNED_FORMULA
    assert (tmp_path / "dist" / "SHA256SUMS").read_text() == f"{'ab' * 32}  {ARCHIVE}\n"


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


def pinned_checkout(publish: dict) -> Path:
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
    (tmp_path / "dist" / "SHA256SUMS").write_text(f"{'ab' * 32}  {ARCHIVE}\n")


def run_pinned_render(tmp_path: Path, publish: dict, checkout: Path):
    """Run the pinned action's `render` step as a dry-run on a hosted Linux runner."""
    action_dir = checkout / PUBLISH_HOMEBREW.split("@")[0].split("ci-workflows/", 1)[1]
    action = yaml.safe_load((action_dir / "action.yml").read_text(encoding="utf-8"))
    (step,) = [s for s in action["runs"]["steps"] if s["name"] == RENDER_STEP]
    context: dict[str, object] = {
        f"inputs.{name}": spec.get("default", "") for name, spec in action["inputs"].items()
    }
    given = {
        name: render(str(value), {"needs.plan.outputs.tag": TAG})
        for name, value in publish["with"].items()
    }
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
            "env": {"FORMULA": "dist/slopvac.rb"},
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


def test_stable_wheels_are_signed_before_the_pypi_upload():
    """K18: a stable run signs no archive, so signing must not depend on one."""
    jobs = load(PYPI)["jobs"]
    ran = run_jobs(jobs, {}, pypi_outputs(stable=True))
    assert "archives" not in jobs, "the tag builds nothing: the merge queue built the files"
    assert {"sign-stable", "stable-signatures", "publish"} <= ran, ran
    assert "sign" not in ran, "the candidate signer must not run for a stable tag"
    assert downloads(jobs["sign-stable"])[0]["name"] == "verified-run"
    failed = run_jobs(
        jobs, {}, pypi_outputs(stable=True), fail=frozenset({"sign-stable"})
    )
    assert "publish" not in failed, "a failed signature must block the stable upload"
    assert "stable-signatures" not in failed
    # The signatures are release assets, uploaded to the release from the signer's artifact.
    assert downloads(jobs["stable-signatures"])[0]["name"] == "signatures-stable"
    assert any("gh release upload" in step.get("run", "") for step in steps(jobs["stable-signatures"]))


def test_candidate_runs_skip_the_stable_signature_jobs():
    jobs = load(PYPI)["jobs"]
    ran = run_jobs(jobs, {}, pypi_outputs(stable=False))
    assert not {"sign-stable", "stable-signatures"} & ran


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


def install_step() -> dict:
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
