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
import shutil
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
JQ = shutil.which("jq")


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


# --- K17: the tap commits the signed formula bytes ------------------------------------

SIGNED_FORMULA = (
    b'class Slopvac < Formula\n  desc "Prose linter"\n'
    b'  version "3.0.0"\n'
    b'  url "https://github.com/slopvac/slopvac/releases/download/v3.0.0/a.tar.xz"\n'
    b'  sha256 "' + b"ab" * 32 + b'"\n'
    b'  def install\n    bin.install "slopvac"\n  end\nend\n'
)
# Steps the tap fixture replaces: it mints no token, and it stands in for the
# checkout and the artifact download. Any other action could change the formula.
TAP_ACTIONS = (
    "actions/create-github-app-token@",
    "actions/checkout@",
    "actions/download-artifact@",
)
# What `brew style --fix` does to a formula, without Homebrew.
FAKE_BREW = """#!/usr/bin/env bash
if [[ "$1" == style && " $* " == *" --fix "* ]]; then
  printf '# restyled\\n' >> "${@: -1}"
fi
"""


def git(*args: str, cwd: Path) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, check=False)


def published_formula(tmp_path: Path, job: dict) -> bytes | None:
    """Run the tap job against a local tap remote; return the formula it pushed.

    The fixture places the signed formula where the artifact download puts it, then
    runs every `run` step of the job in order, with a `brew` on PATH that rewrites
    the formula as `brew style --fix` does.
    """
    if JQ is None:
        pytest.skip("jq is not installed")
    home = tmp_path / "home"
    home.mkdir()
    (home / ".gitconfig").write_text("[commit]\n\tgpgsign = false\n")
    env = {
        "PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}",
        "HOME": str(home),
        "GIT_CONFIG_NOSYSTEM": "1",
    }
    (tmp_path / "bin").mkdir()
    brew = tmp_path / "bin" / "brew"
    brew.write_text(FAKE_BREW)
    brew.chmod(0o755)

    seed = tmp_path / "seed"
    seed.mkdir()
    for args in (
        ("init", "-q", "-b", "main"),
        (
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "seed",
        ),
    ):
        assert git(*args, cwd=seed).returncode == 0
    remote, tap = tmp_path / "remote.git", tmp_path / "tap"
    assert (
        git("clone", "-q", "--bare", str(seed), str(remote), cwd=tmp_path).returncode == 0
    )
    assert git("clone", "-q", str(remote), str(tap), cwd=tmp_path).returncode == 0
    (tap / "Formula").mkdir()
    (tap / "Formula" / "slopvac.rb").write_bytes(SIGNED_FORMULA)

    plan = json.dumps(
        {
            "announcement_is_prerelease": False,
            "releases": [
                {"app_version": "3.0.0", "artifacts": ["slopvac.rb", "slopvac.rb.sig"]}
            ],
        }
    )
    context = {"needs.plan.outputs.val": plan, "steps.tap-token.outputs.token": "t"}
    job_env = {k: render(str(v), context) for k, v in job.get("env", {}).items()}
    for step in steps(job):
        if "uses" in step:
            assert step["uses"].startswith(TAP_ACTIONS), (
                f"an unexpected action may change the formula: {step['uses']}"
            )
            continue
        step_env = {k: render(str(v), context) for k, v in step.get("env", {}).items()}
        done = subprocess.run(
            ["bash", "-e", "-c", render(step["run"], context)],
            cwd=tap,
            env={**env, **job_env, **step_env},
            capture_output=True,
            check=False,
        )
        assert done.returncode == 0, (step.get("name"), done.stderr.decode())
    shown = git("show", "main:Formula/slopvac.rb", cwd=remote)
    return shown.stdout if shown.returncode == 0 else None


def test_the_tap_receives_the_signed_formula_bytes(tmp_path):
    """K17: the formula the tap job pushes has the bytes the release signed."""
    job = load(RELEASE)["jobs"]["publish-homebrew-formula"]
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "Formula/", "merge-multiple": True}
    ]
    assert published_formula(tmp_path, job) == SIGNED_FORMULA


def test_the_formula_check_catches_the_rewrite_in_the_generated_workflow(tmp_path):
    """cargo-dist's own job runs `brew style --fix` on the formula after signing."""
    job = load(GENERATED)["jobs"]["publish-homebrew-formula"]
    pushed = published_formula(tmp_path, job)
    assert pushed is not None and pushed != SIGNED_FORMULA


def test_the_formula_check_catches_a_script_that_rewrites_the_formula(tmp_path):
    """A rewrite through a script, not a known command, changes the pushed bytes too."""
    job = copy.deepcopy(load(RELEASE)["jobs"]["publish-homebrew-formula"])
    commit = next(
        i for i, s in enumerate(steps(job)) if s.get("name") == "Commit formula files"
    )
    steps(job).insert(
        commit,
        {
            "name": "Tidy",
            "run": f'{sys.executable} -c "import pathlib; '
            "p = pathlib.Path('Formula/slopvac.rb'); "
            "p.write_bytes(p.read_bytes().replace(b'  ', b'\\t'))\"",
        },
    )
    pushed = published_formula(tmp_path, job)
    assert pushed is not None and pushed != SIGNED_FORMULA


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
    assert downloads(jobs["sign"])[0]["pattern"] == "{archive,wheels}-*"
    ran = run_jobs(jobs, {}, pypi_outputs(stable=False))
    assert {"sign", "publish"} <= ran
    failed = run_jobs(jobs, {}, pypi_outputs(stable=False), fail=frozenset({"sign"}))
    assert "publish" not in failed


def test_stable_wheels_are_signed_before_the_pypi_upload():
    """K18: a stable run skips the archive job, so signing must not depend on it."""
    jobs = load(PYPI)["jobs"]
    ran = run_jobs(jobs, {}, pypi_outputs(stable=True))
    assert "archives" not in ran, "the proof expects the stable run to skip archives"
    assert {"sign-stable", "stable-signatures", "publish"} <= ran, ran
    assert "sign" not in ran, "the candidate signer must not run for a stable tag"
    assert downloads(jobs["sign-stable"])[0]["pattern"] == "wheels-*"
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
    "0.13.4": {
        "value": (
            "-w --with --with-requirements --with-editable --with-executables-from "
            "-c --constraints --overrides --excludes -b --build-constraints "
            "--python-platform --torch-backend --index --default-index -i --index-url "
            "--extra-index-url -f --find-links --index-strategy --keyring-provider "
            "-P --upgrade-package --upgrade-group --resolution --prerelease "
            "--prerelease-package --fork-strategy --exclude-newer "
            "--exclude-newer-package --no-sources-package --reinstall-package "
            "--link-mode -C --config-setting --config-settings-package "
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


def release_pinned_default() -> str:
    """The PyPI version of this checkout's release, from the workspace Cargo.toml."""
    cargo = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"][
        "version"
    ]
    match = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-rc\.(\d+))?", cargo)
    assert match, f"unexpected workspace version {cargo}"
    return match[1] + (f"rc{match[2]}" if match[2] else "")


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
    reason="pending slopvac-8l4.13.135: expected an exact, hash-pinned install whose "
    "empty version is the release-pinned default; today the install takes no hash, "
    "and an empty version installs the newest release",
)
@pytest.mark.parametrize("version", ["", "3.0.0"], ids=["empty", "explicit"])
def test_the_action_installs_only_an_exact_hash_checked_slopvac(tmp_path, version):
    """K19: one exact version, and a wheel that does not match its hash is refused.

    This is a structural check: the fake `uv` enforces the `--hash` values it reads from
    a requirements file, and pinned uv (0.13.4, `resolve_names`) drops that metadata
    for `--with-requirements` entries. So the test shows what the Action requests, not
    that the pinned uv rejects the wrong wheel. The enforcement proof against the pinned
    verifier belongs to slopvac-8l4.13.135.
    """
    tampered = hashlib.sha256(b"a tampered wheel").hexdigest()
    done, request = run_install(tmp_path, version, served=tampered)
    assert request is not None, f"uv refused the Action's request: {done.stderr}"
    assert request["exact"], f"the install is not pinned to one version: {request}"
    assert request["version"] == (version or release_pinned_default()), request
    assert request["hashes"], f"the install takes no wheel hash: {request}"
    assert done.returncode != 0, "a wheel with the wrong hash was installed"
    done, _ = run_install(tmp_path, version, served=request["hashes"][0])
    assert done.returncode == 0, f"the wheel with the pinned hash failed: {done.stderr}"
