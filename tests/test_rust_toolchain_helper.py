"""The pinned Rust toolchain helper recovers from a partial install.

The script runs against a fake ``rustup`` on PATH that logs each call and fails
the first N ``toolchain install`` calls.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "install-rust-toolchain.sh"
WORKFLOWS = ROOT / ".github" / "workflows"
HELPER = "scripts/ci/install-rust-toolchain.sh"

FAKE_RUSTUP = """#!/usr/bin/env bash
echo "$*" >> "$RUSTUP_LOG"
if [[ "$1 $2" == "toolchain install" ]]; then
    n=$(( $(cat "$RUSTUP_COUNT" 2>/dev/null || echo 0) + 1 ))
    echo "$n" > "$RUSTUP_COUNT"
    if (( n <= RUSTUP_FAIL_FIRST )); then
        echo "detected conflict bin/cargo-clippy" >&2
        exit 1
    fi
fi
exit 0
"""


DEFAULT_TOML = '[toolchain]\nchannel = "9.8.7"\ncomponents = ["clippy"]\n'


def run_helper(
    tmp_path: Path, fail_first: int, toml: str = DEFAULT_TOML
) -> tuple[int, list[str]]:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    fake = bin_dir / "rustup"
    fake.write_text(FAKE_RUSTUP)
    fake.chmod(0o755)
    repo = tmp_path / "repo"
    repo.mkdir()
    (repo / "rust-toolchain.toml").write_text(toml)
    log = tmp_path / "log"
    env = {
        **os.environ,
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "RUST_TOOLCHAIN_DIR": str(repo),
        "RUSTUP_LOG": str(log),
        "RUSTUP_COUNT": str(tmp_path / "count"),
        "RUSTUP_FAIL_FIRST": str(fail_first),
    }
    result = subprocess.run(
        ["bash", str(SCRIPT)], env=env, capture_output=True, text=True, check=False
    )
    calls = log.read_text().splitlines() if log.exists() else []
    return result.returncode, calls


def test_clean_install_does_not_uninstall(tmp_path: Path) -> None:
    code, calls = run_helper(tmp_path, fail_first=0)
    assert code == 0
    assert calls == ["toolchain install", "show active-toolchain"]


def test_partial_install_is_uninstalled_then_reinstalled(tmp_path: Path) -> None:
    code, calls = run_helper(tmp_path, fail_first=1)
    assert code == 0
    assert calls == [
        "toolchain install",
        "toolchain uninstall 9.8.7",
        "toolchain install",
        "show active-toolchain",
    ]


def test_failed_retry_exits_non_zero(tmp_path: Path) -> None:
    code, calls = run_helper(tmp_path, fail_first=2)
    assert code != 0
    assert "show active-toolchain" not in calls


@pytest.mark.parametrize(
    "toml",
    [
        '[toolchain]\nchannel = "9.8.7"\n',
        "[toolchain]\nchannel = '9.8.7'\n",
        '[toolchain]\nchannel = "9.8.7" # pinned\n',
        '[toolchain]\n  channel   =   "9.8.7"  \ncomponents = ["clippy"]\n',
    ],
    ids=["double", "single", "comment", "whitespace"],
)
def test_channel_is_parsed_as_toml(tmp_path: Path, toml: str) -> None:
    code, calls = run_helper(tmp_path, fail_first=1, toml=toml)
    assert code == 0
    assert "toolchain uninstall 9.8.7" in calls


def test_missing_channel_fails_before_rustup(tmp_path: Path) -> None:
    code, calls = run_helper(tmp_path, fail_first=0, toml="[toolchain]\n")
    assert code != 0
    assert calls == []


def test_malformed_toml_fails_before_rustup(tmp_path: Path) -> None:
    # A line-oriented regex would still find the channel and install it.
    toml = '[toolchain]\nchannel = "9.8.7"\n= broken\n'
    code, calls = run_helper(tmp_path, fail_first=0, toml=toml)
    assert code != 0
    assert calls == []


# A runner without rustup, such as a self-hosted pool runner, bootstraps the pinned
# rustup-init. These fakes stand in for the download and the platform; the stand-in
# rustup-init logs a run, so a download that fails its checksum must never run.
FAKE_CURL = """#!/usr/bin/env bash
out=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        -o) out="$2"; shift 2 ;;
        https://*) echo "$1" >> "$CURL_LOG"; shift ;;
        *) shift ;;
    esac
done
printf '#!/usr/bin/env bash\\necho ran >> "%s"\\n' "$RAN_LOG" > "$out"
"""
FAKE_UNAME = """#!/usr/bin/env bash
case "$1" in -s) echo "$FAKE_OS" ;; -m) echo "$FAKE_ARCH" ;; esac
"""
RUSTUP_INIT_URL = (
    "https://static.rust-lang.org/rustup/archive/1.29.4/"
    "x86_64-unknown-linux-gnu/rustup-init"
)


def run_without_rustup(
    tmp_path: Path, os_name: str = "Linux", arch: str = "x86_64"
) -> tuple[subprocess.CompletedProcess, list[str], bool]:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, body in (("curl", FAKE_CURL), ("uname", FAKE_UNAME)):
        (bin_dir / name).write_text(body)
        (bin_dir / name).chmod(0o755)
    repo = tmp_path / "repo"
    repo.mkdir()
    (repo / "rust-toolchain.toml").write_text(DEFAULT_TOML)
    # The test's own interpreter reads the toml; the system directories hold the coreutils.
    path = os.pathsep.join(
        [str(bin_dir), str(Path(sys.executable).parent), "/usr/bin", "/bin"]
    )
    if shutil.which("rustup", path=path):
        pytest.skip("rustup is installed in a system directory")
    curl_log, ran_log = tmp_path / "curl.log", tmp_path / "ran.log"
    env = {
        "PATH": path,
        "HOME": str(tmp_path / "home"),
        "RUST_TOOLCHAIN_DIR": str(repo),
        "CURL_LOG": str(curl_log),
        "RAN_LOG": str(ran_log),
        "FAKE_OS": os_name,
        "FAKE_ARCH": arch,
    }
    result = subprocess.run(
        ["bash", str(SCRIPT)], env=env, capture_output=True, text=True, check=False
    )
    urls = curl_log.read_text().splitlines() if curl_log.exists() else []
    return result, urls, ran_log.exists()


def test_missing_rustup_downloads_the_pinned_rustup_init(tmp_path: Path) -> None:
    result, urls, _ = run_without_rustup(tmp_path)
    assert urls == [RUSTUP_INIT_URL]
    assert "command not found" not in result.stderr


def test_a_rustup_init_that_fails_its_checksum_never_runs(tmp_path: Path) -> None:
    result, _, ran = run_without_rustup(tmp_path)
    assert result.returncode != 0
    assert not ran
    assert (
        "expected dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13"
        in result.stderr
    )


def test_missing_rustup_on_a_platform_with_no_pin_fails_before_downloading(
    tmp_path: Path,
) -> None:
    result, urls, ran = run_without_rustup(tmp_path, os_name="Darwin", arch="arm64")
    assert result.returncode != 0
    assert urls == []
    assert not ran
    assert "no rustup-init is pinned" in result.stderr


# The installer a verified bootstrap runs: it logs its arguments and leaves a rustup
# in $CARGO_HOME/bin that logs its own calls.
FAKE_INSTALLER = """#!/usr/bin/env bash
echo "init $*" >> "$RUSTUP_LOG"
mkdir -p "$CARGO_HOME/bin"
printf '#!/usr/bin/env bash\\necho "$*" >> "%s"\\n' "$RUSTUP_LOG" > "$CARGO_HOME/bin/rustup"
chmod +x "$CARGO_HOME/bin/rustup"
"""
FAKE_CURL_INSTALLER = """#!/usr/bin/env bash
while [[ $# -gt 0 ]]; do
    case "$1" in
        -o) cp "$INSTALLER" "$2"; shift 2 ;;
        *) shift ;;
    esac
done
"""


def test_a_verified_bootstrap_installs_the_toolchain_and_exports_cargo_bin(
    tmp_path: Path,
) -> None:
    import hashlib

    installer = tmp_path / "installer"
    installer.write_text(FAKE_INSTALLER)
    pin = hashlib.sha256(installer.read_bytes()).hexdigest()
    # Run a copy whose x86_64 pin is the fake installer's hash.
    text = SCRIPT.read_text()
    old = "dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13"
    assert text.count(old) == 1
    script = tmp_path / "install.sh"
    script.write_text(text.replace(old, pin))
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, body in (
        ("curl", FAKE_CURL_INSTALLER),
        ("uname", FAKE_UNAME),
    ):
        (bin_dir / name).write_text(body)
        (bin_dir / name).chmod(0o755)
    repo = tmp_path / "repo"
    repo.mkdir()
    (repo / "rust-toolchain.toml").write_text(DEFAULT_TOML)
    path = os.pathsep.join(
        [str(bin_dir), str(Path(sys.executable).parent), "/usr/bin", "/bin"]
    )
    if shutil.which("rustup", path=path):
        pytest.skip("rustup is installed in a system directory")
    cargo_home = tmp_path / "cargo"
    github_path = tmp_path / "github_path"
    log = tmp_path / "log"
    env = {
        "PATH": path,
        "HOME": str(tmp_path / "home"),
        "CARGO_HOME": str(cargo_home),
        "GITHUB_PATH": str(github_path),
        "RUST_TOOLCHAIN_DIR": str(repo),
        "INSTALLER": str(installer),
        "RUSTUP_LOG": str(log),
        "FAKE_OS": "Linux",
        "FAKE_ARCH": "x86_64",
    }
    result = subprocess.run(
        ["bash", str(script)], env=env, capture_output=True, text=True, check=False
    )
    assert result.returncode == 0, result.stderr
    assert log.read_text().splitlines() == [
        "init -y --no-modify-path --profile minimal --default-toolchain none",
        "toolchain install",
        "show active-toolchain",
    ]
    assert github_path.read_text().splitlines() == [f"{cargo_home}/bin"]


# Every job that checks out the repository installs the pinned toolchain first,
# because any cargo, rustc or rustfmt call under the checkout (from a script, a
# test or a hook) makes rustup auto-install it, and a partial preinstalled copy
# breaks that. A job without a repository checkout (a reusable-workflow call, an
# artifact-only or API-only job) has no pinned toolchain to read and is not
# checked.
#
# These jobs check out the repository but never run Rust. Add the helper to a
# new job, or list it here with a reason.
_NO_RUST_GROUPS = {
    "Python-only or installed-package job; no cargo": [
        ("journeys-pty.yml", "pty"),
        ("nightly-rerun.yml", "rerun"),
        ("publish-pypi.yml", "validate"),
        ("nightly.yml", "nightly-issue"),
        ("nightly.yml", "upstream-schemas"),
        ("publish-plugin-sdk.yml", "release"),
        ("publish-plugin-sdk.yml", "build"),
        ("publish-plugin-sdk.yml", "collect"),
        ("publish-plugin-sdk.yml", "pypi"),
        ("release-guards.yml", "release-guards"),
        ("plugin-release.yml", "route"),
        ("plugin-release.yml", "ruleset"),
        ("plugin-release.yml", "index-build"),
        ("plugin-release.yml", "index-sign"),
        ("plugin-release.yml", "index-push"),
        ("release-provenance.yml", "provenance"),
        ("release-smoke.yml", "installer-signature"),
        ("docs-deploy.yml", "probe"),
        ("release-smoke.yml", "resolve"),
        ("release-smoke-homebrew.yml", "resolve"),
        # Node and Chromium only: axe-core runs on the committed report snapshots.
        ("a11y.yml", "a11y"),
        # Node only: it packs the addons that the `addon` job built and checks the tarballs.
        ("ts-sdk.yml", "contents"),
        # Node and Chromium only: the theme test runs on the built site artifact.
        ("docs-site.yml", "theme"),
        ("release.yml", "route"),
        ("release.yml", "publish-legacy-release"),
        ("oci-live.yml", "cleanup"),
    ],
    "runs only third-party actions or linters on files": [
        # Python and git only: it chooses benchmarks from Cargo.toml files.
        ("codspeed.yml", "plan"),
        # Python and git only: it classifies the changed files for the TypeScript SDK jobs.
        ("ts-sdk.yml", "changes"),
        # pinact-action and the cache actions only: it saves aqua's registry on main.
        ("aqua-registry-cache.yml", "warm-registry"),
    ],
    "handles released artifacts, git or the API only; builds nothing": [
        ("publish-pypi.yml", "sign"),
        ("publish-pypi.yml", "sign-stable"),
        ("publish-pypi.yml", "publish"),
        ("release-smoke.yml", "archive"),
        ("release-smoke.yml", "shell-installer"),
        ("release-smoke-homebrew.yml", "homebrew"),
        # Python, minisign and the released assets only: it verifies and installs a candidate.
        ("release-candidate-smoke.yml", "verify"),
        ("release-candidate-smoke.yml", "install"),
        ("release-candidate-smoke.yml", "evidence"),
        ("release.yml", "plan"),
        ("release.yml", "sign"),
        ("release.yml", "host"),
        ("release.yml", "publish-homebrew-formula"),
        ("release.yml", "announce"),
        ("revocations.yml", "build-sign"),
        ("revocations.yml", "push"),
        ("tag-roots.yml", "tag-roots"),
        ("trunk-dev-stale-branches.yml", "stale-bead-branches"),
        # Python and the GitHub API only: it reads `releases/latest`.
        ("nightly.yml", "latest-release"),
        # Python and the GitHub API only: they select the release PRs and commit the pin files.
        ("release-please.yml", "trust-pin-select"),
        ("release-please.yml", "trust-pin-publish"),
    ],
}
NO_RUST = {job: why for why, jobs in _NO_RUST_GROUPS.items() for job in jobs}
# Steps that may sit between checkout and the helper.
RUNTIME_SETUP = (
    "actions/setup-python@",
    "astral-sh/setup-uv@",
    "actions/setup-node@",
    "jdx/mise-action@",
)
# The security checks that must run before any code from the checkout: the tree secrets scan,
# the merge-group dependency review (tests/test_merge_group_ci.py) and the pin check
# (tests/test_lint_suites.py) of the fast-checks job. They run no cargo, so they may
# sit between checkout and the helper.
ISOLATED_SCAN_ACTIONS = (
    "actions/dependency-review-action@",
    "suzuki-shunsuke/pinact-action@",
)
ISOLATED_SCAN_COMMAND = "gitleaks dir . "


def _is_isolated_scan(step: dict) -> bool:
    return step.get("uses", "").startswith(ISOLATED_SCAN_ACTIONS) or step.get(
        "run", ""
    ).startswith(ISOLATED_SCAN_COMMAND)


# The dist container bootstrap installs rustup, which the helper needs.
BOOTSTRAP = "Install Rust non-interactively if not already installed"
BOOTSTRAP_JOB = ("release.yml", "build-local-artifacts")


def _is_bootstrap(file: str, name: str, step: dict) -> bool:
    """Only the container-gated bootstrap in the dist build job may precede the helper."""
    return (
        (file, name) == BOOTSTRAP_JOB
        and step.get("name") == BOOTSTRAP
        and "matrix.container" in str(step.get("if", ""))
    )


# pinact's aqua registry cache in the Fast checks job, which restores before the pin check.
AQUA_CACHE_JOB = ("test.yml", "fast-checks")
AQUA_CACHE_ACTION = "actions/cache/restore"
AQUA_CACHE_PATH = "~/.local/share/aquaproj-aqua/registries"


def _is_aqua_cache(file: str, name: str, step: dict) -> bool:
    return (
        (file, name) == AQUA_CACHE_JOB
        and step.get("uses", "").partition("@")[0] == AQUA_CACHE_ACTION
        and step.get("with", {}).get("path") == AQUA_CACHE_PATH
    )


def _all_jobs() -> list[tuple[str, str, dict]]:
    found = []
    for path in sorted(WORKFLOWS.glob("*.yml")):
        workflow = yaml.safe_load(path.read_text())
        for name, job in (workflow.get("jobs") or {}).items():
            found.append((path.name, name, job))
    return found


def _is_helper(step: dict) -> bool:
    return step.get("run", "").strip() == f"bash {HELPER}"


def _problem(file: str, name: str, job: dict) -> str | None:
    steps = job.get("steps") or []
    checkout = next(
        (
            i
            for i, s in enumerate(steps)
            if s.get("uses", "").startswith("actions/checkout@")
        ),
        None,
    )
    allowed = (file, name) in NO_RUST
    if checkout is None:
        return _unchecked_source_use(file, name, steps)
    has_helper = any(_is_helper(s) for s in steps)
    if allowed:
        return f"{file}:{name} is in NO_RUST but runs the helper" if has_helper else None
    rest = steps[checkout + 1 :]
    index = 0
    while index < len(rest) and (
        rest[index].get("uses", "").startswith(RUNTIME_SETUP)
        or _is_isolated_scan(rest[index])
        or _is_aqua_cache(file, name, rest[index])
        or _is_bootstrap(file, name, rest[index])
    ):
        index += 1
    if index < len(rest) and _is_helper(rest[index]):
        return None
    return (
        f"{file}:{name} must run `bash {HELPER}` right after checkout "
        "(runtime setup steps may come between), or be added to NO_RUST "
        "with a reason"
    )


@pytest.mark.parametrize(
    ("file", "name", "job"), _all_jobs(), ids=lambda v: v if isinstance(v, str) else ""
)
def test_job_installs_the_toolchain_or_is_classified(
    file: str, name: str, job: dict
) -> None:
    assert _problem(file, name, job) is None


def test_no_rust_entries_name_real_jobs() -> None:
    existing = {(f, n) for f, n, _ in _all_jobs()}
    assert set(NO_RUST) <= existing


# A job without a checkout is not checked above. Flag the two shapes that could
# still run Rust over this repository's source: a shell clone or fetch, and an
# artifact download followed by cargo. Other ways to obtain source are a known limit.
CLONE = re.compile(r"\bgit\s+(clone|fetch)\b|\bgh\s+repo\s+clone\b")
CARGO = re.compile(r"(?:^|[\s;&|(])cargo\s", re.MULTILINE)


def _unchecked_source_use(file: str, name: str, steps: list[dict]) -> str | None:
    runs = "\n".join(s.get("run", "") for s in steps)
    downloads = any(
        s.get("uses", "").startswith("actions/download-artifact@") for s in steps
    )
    if CLONE.search(runs) or (downloads and CARGO.search(runs)):
        return (
            f"{file}:{name} gets source without actions/checkout; "
            f"check out the repository and run `bash {HELPER}`"
        )
    return None


@pytest.mark.parametrize(
    "steps",
    [
        [{"run": "git clone https://github.com/slopvac/slopvac src"}],
        [{"uses": "actions/download-artifact@x"}, {"run": "cargo build"}],
    ],
    ids=["clone", "artifact-and-cargo"],
)
def test_source_without_checkout_is_flagged(steps: list[dict]) -> None:
    assert _problem("x.yml", "job", {"steps": steps}) is not None


def _job(*steps: dict) -> dict:
    return {"steps": [{"uses": "actions/checkout@x"}, *steps]}


_BOOTSTRAP_STEP = {"name": BOOTSTRAP, "if": "${{ matrix.container }}", "run": "x"}
_HELPER_STEP = {"run": f"bash {HELPER}"}


def test_bootstrap_step_is_allowed_only_in_the_dist_build_job() -> None:
    job = _job(_BOOTSTRAP_STEP, _HELPER_STEP)
    assert _problem(*BOOTSTRAP_JOB, job) is None
    assert _problem("test.yml", "build", job) is not None
    assert _problem("release.yml", "other", job) is not None


def test_bootstrap_step_must_stay_container_gated() -> None:
    ungated = {"name": BOOTSTRAP, "run": "x"}
    assert _problem(*BOOTSTRAP_JOB, _job(ungated, _HELPER_STEP)) is not None


@pytest.mark.parametrize(
    ("job_id", "path", "accepted"),
    [
        (AQUA_CACHE_JOB, AQUA_CACHE_PATH, True),
        (AQUA_CACHE_JOB, "target", False),
        (("test.yml", "build"), AQUA_CACHE_PATH, False),
    ],
    ids=["aqua-registry", "other-path", "other-job"],
)
def test_only_the_aqua_registry_cache_may_precede_the_helper(
    job_id: tuple[str, str], path: str, accepted: bool
) -> None:
    cache = {"uses": f"{AQUA_CACHE_ACTION}@x", "with": {"path": path}}
    assert (_problem(*job_id, _job(cache, _HELPER_STEP)) is None) is accepted


def test_source_without_checkout_is_flagged_by_the_workflow_classifier() -> None:
    for steps in (
        [{"run": "git clone https://github.com/slopvac/slopvac src"}],
        [{"uses": "actions/download-artifact@x"}, {"run": "cargo build"}],
    ):
        assert _problem("x.yml", "job", {"steps": steps}) is not None
    assert _problem("x.yml", "job", {"steps": [{"run": "echo hi"}]}) is None
