"""The PyPI workflow and the stable gate must agree on what a candidate is."""

from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-pypi.yml"
SCRIPT = ROOT / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
provenance = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = provenance
SPEC.loader.exec_module(provenance)

# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
DOC = yaml.load(WORKFLOW.read_text(), Loader=yaml.BaseLoader)
TRIGGERS = DOC["on"]
JOBS = DOC["jobs"]
CANDIDATE_TAG = "rc/v3.0.0-rc.2"
SHA = "a" * 40


def step(job: str, name: str) -> dict:
    return next(s for s in JOBS[job]["steps"] if s.get("name") == name)


def matches_a_tag_filter(tag: str) -> bool:
    """GitHub's filter glob: ``*`` stays within a path segment, ``+`` repeats."""
    return any(
        re.fullmatch(f.replace(".", r"\.").replace("*", "[^/]*"), tag)
        for f in TRIGGERS["push"]["tags"]
    )


def test_pushing_a_candidate_or_stable_tag_is_the_only_automatic_trigger():
    assert set(TRIGGERS) == {"push", "workflow_dispatch"}
    assert TRIGGERS["push"] == {"tags": ["rc/v*", "v[0-9]+.[0-9]+.[0-9]+"]}


@pytest.mark.parametrize(
    "tag", ["rc/v3.0.0-rc.1", "rc/v10.20.30-rc.12", "v3.0.0", "v10.20.30"]
)
def test_the_tag_filter_catches_every_candidate_and_stable_tag(tag):
    provenance.parse_release_tag(tag)
    assert matches_a_tag_filter(tag)


@pytest.mark.parametrize("tag", ["v3.0.0-rc.1", "release/v3.0.0-rc.1", "3.0.0"])
def test_the_tag_filter_ignores_foreign_tags(tag):
    assert not matches_a_tag_filter(tag)


def test_dispatch_defaults_to_a_dry_run():
    inputs = TRIGGERS["workflow_dispatch"]["inputs"]
    assert inputs["dry-run"]["default"] == "true"
    assert inputs["tag"]["required"] == "true"


def test_no_run_script_interpolates_an_expression():
    scripts = [
        (job, s.get("name", "?"), s["run"])
        for job, body in JOBS.items()
        for s in body.get("steps", [])
        if "run" in s
    ]
    assert scripts, "expected run steps to check"
    assert [(job, name) for job, name, run in scripts if "${{" in run] == []


def test_the_tag_is_validated_first_and_only_through_the_environment():
    parse = JOBS["validate"]["steps"][1]
    assert parse["id"] == "parse"
    assert parse["env"] == {"TAG": "${{ inputs.tag || github.ref_name }}"}
    assert "validate" not in JOBS["validate"].get("needs", [])
    for job, body in JOBS.items():
        if job != "validate":
            assert "validate" in body["needs"], job


def test_workflow_default_permissions_grant_nothing():
    assert DOC["permissions"] == {}


def test_each_job_asks_for_the_least_it_needs():
    granted = {job: body["permissions"] for job, body in JOBS.items()}
    assert granted == {
        "validate": {"contents": "read"},
        "release-gate": {"contents": "read"},
        "evals": {"contents": "read"},
        "heavy": {"contents": "read"},
        # The shared selector reads the merge queue with pull-requests: read.
        "select-heavy-musl": {"contents": "read", "pull-requests": "read"},
        "select-heavy-musl-2": {"contents": "read", "pull-requests": "read"},
        "wheels": {"contents": "read"},
        "archives": {"contents": "read"},
        "sign": {"contents": "read"},
        "sign-stable": {"contents": "read"},
        "stable-signatures": {"contents": "read"},
        "provenance": {"contents": "read", "actions": "read"},
        "publish": {"contents": "read", "id-token": "write"},
        "prerelease": {
            "contents": "read",
            "id-token": "write",
            "attestations": "write",
        },
    }


def test_publishing_waits_for_the_pypi_environment_and_every_build():
    publish = JOBS["publish"]
    assert publish["environment"]["name"] == "pypi"
    assert set(publish["needs"]) == {
        "validate",
        "release-gate",
        "evals",
        "heavy",
        "select-heavy-musl",
        "select-heavy-musl-2",
        "wheels",
        "archives",
        "sign",
        "sign-stable",
        "provenance",
    }
    assert set(JOBS["prerelease"]["needs"]) >= {"publish", "wheels", "archives"}


def test_the_upload_job_does_not_skip_existing_versions():
    assert "skip-existing" not in str(JOBS["publish"])


def validate_outputs(tag: str, publish: bool) -> dict[str, str]:
    """The outputs the real ``validate`` job emits for ``tag``."""
    release = provenance.parse_release_tag(tag)

    def flag(value: bool) -> str:
        return "true" if value else "false"

    return {
        "cargo-version": release.cargo_version,
        "pypi-version": release.pypi_version,
        "stable": flag(release.stable),
        "active": flag(release.active),
        "publish": flag(publish),
    }


def jobs_that_run(tag: str, publish: bool, fail: frozenset[str] = frozenset()):
    return run_jobs(JOBS, {}, {"validate": validate_outputs(tag, publish)}, fail=fail)


CANDIDATE = "rc/v3.0.0-rc.2"
STABLE = "v3.0.0"
LEGACY = "v2.19.0"
HEAVY_TIER = {"heavy", "select-heavy-musl", "select-heavy-musl-2"}
CANDIDATE_ALL = {
    "validate", "release-gate", "evals", "wheels", "archives", "sign", "publish",
    "prerelease", *HEAVY_TIER,
}  # fmt: skip
STABLE_ALL = {
    "validate", "release-gate", "evals", "wheels", "provenance", "sign-stable",
    "stable-signatures", "publish",
}  # fmt: skip


@pytest.mark.parametrize(
    ("tag", "publish", "expected"),
    [
        (CANDIDATE, True, CANDIDATE_ALL),
        (
            CANDIDATE,
            False,
            {"validate", "release-gate", "evals", "wheels", "archives", *HEAVY_TIER},
        ),
        (STABLE, True, STABLE_ALL),
        (STABLE, False, {"validate", "release-gate", "evals", "wheels"}),
        (LEGACY, True, {"validate"}),
        (LEGACY, False, {"validate"}),
    ],
    ids=[
        "candidate-publish",
        "candidate-dry-run",
        "stable-publish",
        "stable-dry-run",
        "legacy-push",
        "legacy-dry-run",
    ],
)
def test_each_tag_kind_runs_exactly_its_jobs(tag, publish, expected):
    assert jobs_that_run(tag, publish) == expected


@pytest.mark.parametrize(
    ("tag", "failing"),
    [
        (CANDIDATE, "release-gate"),
        (CANDIDATE, "evals"),
        (CANDIDATE, "heavy"),
        (CANDIDATE, "wheels"),
        (CANDIDATE, "archives"),
        (CANDIDATE, "sign"),
        (STABLE, "release-gate"),
        (STABLE, "evals"),
        (STABLE, "wheels"),
        (STABLE, "provenance"),
        (STABLE, "sign-stable"),
    ],
)
def test_a_failed_gate_or_build_stops_the_pypi_upload(tag, failing):
    assert "publish" not in jobs_that_run(tag, True, frozenset({failing}))


@pytest.mark.parametrize("failing", ["publish", "sign", "archives"])
def test_the_prerelease_waits_for_a_successful_upload(failing):
    assert "prerelease" not in jobs_that_run(CANDIDATE, True, frozenset({failing}))


def test_a_candidate_runs_the_heavy_tier_and_a_stable_tag_does_not():
    # The job id is `heavy`, so the gate in heavy.yml is `heavy / heavy-gate`.
    assert JOBS["heavy"]["uses"] == "./.github/workflows/heavy.yml"
    assert HEAVY_TIER <= jobs_that_run(CANDIDATE, False)
    assert not HEAVY_TIER & jobs_that_run(STABLE, True)


@pytest.mark.parametrize("router", ["select-heavy-musl", "select-heavy-musl-2"])
def test_a_failed_router_still_runs_the_heavy_tier_but_holds_the_upload(router):
    # A routing miss is a successful router job, so it never holds anything. A failed
    # router job leaves its partition on the fallback, so the heavy tier still runs. It
    # turns the run red, and the stable provenance gate refuses a candidate whose run
    # failed, so the upload waits for a re-run instead of burning the version.
    ran = jobs_that_run(CANDIDATE, True, frozenset({router}))
    assert "heavy" in ran
    assert not {"publish", "prerelease"} & ran


@pytest.mark.parametrize("router", ["select-heavy-musl", "select-heavy-musl-2"])
def test_a_stable_tag_does_not_need_the_heavy_routers(router):
    # A stable tag skips both routers; the skip must not hold its upload.
    ran = jobs_that_run(STABLE, True, frozenset({router}))
    assert "publish" in ran


def test_a_failed_release_gate_skips_the_heavy_tier():
    assert "heavy" not in jobs_that_run(CANDIDATE, True, frozenset({"release-gate"}))


def test_the_prerelease_does_not_run_when_the_upload_is_skipped():
    jobs = {**JOBS, "publish": {**JOBS["publish"], "if": "${{ false }}"}}
    outputs = {"validate": validate_outputs(CANDIDATE, True)}
    assert "prerelease" not in run_jobs(jobs, {}, outputs)


def test_a_tag_without_the_active_output_runs_nothing_but_validation():
    outputs = {"validate": {**validate_outputs(STABLE, True), "active": ""}}
    assert run_jobs(JOBS, {}, outputs) == {"validate"}


def test_the_stable_provenance_job_reuses_the_shared_gate():
    job = JOBS["provenance"]
    assert job["uses"] == "./.github/workflows/release-provenance.yml"
    assert set(job["needs"]) == {"validate", "release-gate"}


def test_a_stable_upload_first_rechecks_that_the_tag_still_points_at_the_commit():
    names = [s.get("name") for s in JOBS["publish"]["steps"]]
    recheck = step("publish", "Require the tag to still point at the built commit")
    assert recheck["if"] == "${{ needs.validate.outputs.stable == 'true' }}"
    assert recheck["run"] == (
        'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'
    )
    assert names.index(recheck["name"]) < names.index("Publish")


def test_every_external_action_is_pinned_by_commit():
    refs = [
        s["uses"]
        for body in JOBS.values()
        for s in body.get("steps", [])
        if "uses" in s
    ]
    assert refs
    unpinned = [r for r in refs if not re.fullmatch(r"[\w./-]+@[0-9a-f]{40}", r)]
    assert unpinned == []


def run_publish_decision(
    tmp_path: Path, **env: str
) -> subprocess.CompletedProcess[str]:
    script = step("validate", "Decide whether this run may publish")["run"]
    output = tmp_path / "github_output"
    output.write_text("")
    done = subprocess.run(
        ["bash", "-c", script],
        env={"PATH": os.environ["PATH"], "GITHUB_OUTPUT": str(output), **env},
        capture_output=True,
        text=True,
        check=False,
    )
    done.stdout = output.read_text().strip()
    return done


@pytest.mark.parametrize(
    ("env", "published"),
    [
        ({"EVENT": "push"}, "publish=true"),
        ({"EVENT": "workflow_dispatch", "DRY_RUN": "true"}, "publish=false"),
        (
            {
                "EVENT": "workflow_dispatch",
                "DRY_RUN": "false",
                "INPUT_TAG": CANDIDATE_TAG,
            },
            "publish=true",
        ),
    ],
)
def test_a_tag_push_or_a_real_dispatch_on_the_tag_publishes(tmp_path, env, published):
    base = {
        "DRY_RUN": "",
        "INPUT_TAG": "",
        "REF_TYPE": "tag",
        "REF_NAME": CANDIDATE_TAG,
    }
    done = run_publish_decision(tmp_path, **{**base, **env})
    assert done.returncode == 0, done.stderr
    assert done.stdout == published


@pytest.mark.parametrize(
    ("ref_type", "ref_name"),
    [("branch", "main"), ("branch", CANDIDATE_TAG), ("tag", "rc/v3.0.0-rc.9")],
)
def test_a_real_dispatch_run_must_start_on_the_input_tag(tmp_path, ref_type, ref_name):
    done = run_publish_decision(
        tmp_path,
        EVENT="workflow_dispatch",
        DRY_RUN="false",
        INPUT_TAG=CANDIDATE_TAG,
        REF_TYPE=ref_type,
        REF_NAME=ref_name,
    )
    assert done.returncode == 1
    assert "dry-run is off" in done.stderr
    assert done.stdout == ""


# The contract with scripts/release_provenance.py (check-stable).


def run_the_workflow_would_record(event: str = "push") -> dict:
    """The fields of the API run that a pushed candidate tag produces."""
    return {
        "event": event,
        "status": "completed",
        "conclusion": "success",
        "head_sha": SHA,
        "head_branch": CANDIDATE_TAG,
        "path": WORKFLOW.relative_to(ROOT).as_posix(),
    }


def gate_runner(runs: list[dict]):
    def runner(argv):
        if argv[:2] == ["git", "tag"]:
            return CANDIDATE_TAG
        if argv[:2] == ["git", "rev-parse"]:
            return "tree1" if argv[2].endswith("^{tree}") else SHA
        assert argv[:2] == ["gh", "api"]
        return json.dumps({"workflow_runs": runs})

    return runner


def test_the_gate_accepts_a_passed_push_run_of_this_workflow_file():
    runner = gate_runner([run_the_workflow_would_record()])
    assert provenance.check_stable("v3.0.0", "o/r", SHA, runner) == CANDIDATE_TAG


def test_the_gate_does_not_count_a_dispatch_run():
    runner = gate_runner([run_the_workflow_would_record(event="workflow_dispatch")])
    with pytest.raises(ValueError, match="no passed candidate"):
        provenance.check_stable("v3.0.0", "o/r", SHA, runner)


def test_the_parse_step_emits_the_outputs_the_jobs_read():
    lines = subprocess.run(
        [sys.executable, str(SCRIPT), "parse-tag", CANDIDATE_TAG],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.splitlines()
    emitted = {line.split("=", 1)[0] for line in lines}
    read = {
        name
        for key in ("cargo-version", "pypi-version", "stable", "active")
        for name in re.findall(
            r"steps\.parse\.outputs\.(\w+)", JOBS["validate"]["outputs"][key]
        )
    }
    assert read == emitted == {"cargo", "pypi", "stable", "active"}


# Behaviour of the guard steps, run as the workflow runs them.


def run_step(job: str, name: str, cwd: Path, env: dict[str, str]):
    script = step(job, name)["run"]
    return subprocess.run(
        ["bash", "-c", script],
        cwd=cwd,
        env={"PATH": os.environ["PATH"], **env},
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize(
    ("tag", "cargo", "pypi", "stable", "active"),
    [
        ("rc/v3.0.0-rc.1", "3.0.0-rc.1", "3.0.0rc1", "false", "true"),
        ("rc/v3.1.20-rc.12", "3.1.20-rc.12", "3.1.20rc12", "false", "true"),
        ("v3.0.0", "3.0.0", "3.0.0", "true", "true"),
        ("v2.19.0", "2.19.0", "2.19.0", "true", "false"),
    ],
)
def test_the_parse_step_writes_the_versions_and_kind_of_a_tag(
    tmp_path, tag, cargo, pypi, stable, active
):
    output = tmp_path / "out"
    output.write_text("")
    done = run_step(
        "validate", "Parse the tag", ROOT, {"TAG": tag, "GITHUB_OUTPUT": str(output)}
    )
    assert done.returncode == 0, done.stderr
    assert output.read_text().splitlines() == [
        f"cargo={cargo}",
        f"pypi={pypi}",
        f"stable={stable}",
        f"active={active}",
    ]


@pytest.mark.parametrize(
    "tag",
    [
        "v3.0.0-rc.1",
        "v3.0",
        "v03.0.0",
        "3.0.0-rc.1",
        "rc/3.0.0-rc.1",
        "rc/v3.0.0",
        "rc/v3.0.0-rc.0",
        "rc/v3.0.0-rc.01",
        "rc/v03.0.0-rc.1",
        "rc/v3.00.0-rc.1",
        "rc/v3.0.00-rc.1",
        "rc/v3.0.0-rc.1\u0663",
        "rc/v3.0-rc.1",
        "x/rc/v3.0.0-rc.1",
        "rc/v3.0.0-rc.1/extra",
        "rc/v3.0.0-rc.1 ",
        "rc/v3.0.0-rc.1$(id)",
        "rc/v3.0.0-rc.1`id`",
        "rc/v3.0.0-rc.1;id",
        "",
    ],
)
def test_the_parse_step_rejects_anything_but_a_candidate_or_stable_tag(tmp_path, tag):
    output = tmp_path / "out"
    output.write_text("")
    done = run_step(
        "validate", "Parse the tag", ROOT, {"TAG": tag, "GITHUB_OUTPUT": str(output)}
    )
    assert done.returncode != 0
    assert output.read_text() == ""


GIT_ENV = {
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "t@example.com",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "t@example.com",
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_SYSTEM": os.devnull,
}


def git(cwd: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args],
        cwd=cwd,
        env={"PATH": os.environ["PATH"], **GIT_ENV},
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


@pytest.fixture
def clone(tmp_path):
    """A checkout whose origin has one commit per branch: main, main-foo, feature,
    release-please--branches--main, release-please--branches--main--components--rc
    and release-please--x."""
    origin = tmp_path / "origin.git"
    seed = tmp_path / "seed"
    git(tmp_path, "init", "-q", "--bare", "-b", "main", str(origin))
    git(tmp_path, "init", "-q", "-b", "main", str(seed))
    git(seed, "remote", "add", "origin", str(origin))
    shas = {}
    for branch in (
        "main",
        "main-foo",
        "feature",
        "release-please--branches--main",
        "release-please--branches--main--components--rc",
        "release-please--x",
    ):
        git(seed, "checkout", "-q", "--orphan", branch)
        (seed / "f").write_text(branch)
        git(seed, "add", "f")
        git(seed, "commit", "-q", "-m", branch)
        git(seed, "push", "-q", "origin", branch)
        shas[branch] = git(seed, "rev-parse", "HEAD")
    work = tmp_path / "work"
    git(tmp_path, "clone", "-q", str(origin), str(work))
    return work, shas


@pytest.mark.parametrize(
    ("branch", "passes"),
    [
        ("main", True),
        ("release-please--branches--main", True),
        # The RC release PR head, for a candidate tag pushed by hand.
        ("release-please--branches--main--components--rc", True),
        ("main-foo", False),
        ("feature", False),
        ("release-please--x", False),
    ],
)
def test_the_ancestry_guard_accepts_only_main_and_the_release_please_main_branch(
    clone, branch, passes
):
    work, shas = clone
    done = run_step(
        "validate",
        "Require the commit to be on main or the release PR branch",
        work,
        {**GIT_ENV, "GITHUB_SHA": shas[branch]},
    )
    assert (done.returncode == 0) is passes, done.stderr
    if not passes:
        assert "not on main" in done.stderr


def test_the_wheel_check_binds_the_upload_to_the_version_and_the_wheels_matrix():
    check = step("publish", "Check the wheel versions")
    assert check["env"]["EXPECTED"] == "${{ needs.validate.outputs.pypi-version }}"
    assert check["run"].split() == [
        "python3", "scripts/release_provenance.py", "check-dist", "dist",
        "--version", '"$EXPECTED"',
        "--wheel-targets-from", ".github/workflows/wheels.yml",
    ]  # fmt: skip


def test_the_wheels_are_checked_after_the_download_and_before_the_upload():
    names = [s.get("name") for s in JOBS["publish"]["steps"]]
    assert (
        names.index("Download wheels")
        < names.index("Check the wheel versions")
        < names.index("Publish")
    )


# --- minisign signing of the candidate assets -----------------------------------


def test_candidate_assets_are_signed_in_a_job_that_gates_the_pypi_upload():
    names = [s.get("name") for s in JOBS["sign"]["steps"]]
    order = [
        names.index(n)
        for n in (
            "Download archives and wheels",
            "Install minisign",
            "Sign the release artifacts",
            "Upload signatures",
        )
    ]
    assert order == sorted(order)
    signing = step("sign", "Sign the release artifacts")
    assert (
        signing["run"]
        == 'python3 scripts/release_signing.py sign artifacts --version "$VERSION"'
    )
    # The version is the validated tag's, passed by environment, never interpolated.
    assert signing["env"]["VERSION"] == "${{ needs.validate.outputs.cargo-version }}"
    # Signing must finish before the irreversible PyPI upload and the prerelease.
    assert "sign" in JOBS["publish"]["needs"]
    assert "sign" in JOBS["prerelease"]["needs"]
    assert JOBS["sign"]["if"] == (
        "${{ needs.validate.outputs.publish == 'true' && "
        "needs.validate.outputs.stable != 'true' }}"
    )


def test_stable_wheels_are_signed_before_the_pypi_upload():
    job = JOBS["sign-stable"]
    # Only the `release` environment deploys from `v*` tags; `candidate-signing` does not.
    assert job["environment"] == "release"
    assert "provenance" in job["needs"]
    signing = step("sign-stable", "Sign the release artifacts")
    assert (
        signing["run"]
        == 'python3 scripts/release_signing.py sign artifacts --version "$VERSION"'
    )
    assert signing["env"]["VERSION"] == "${{ needs.validate.outputs.cargo-version }}"
    # Wheels only: release.yml signs the archives of a stable release.
    download = step("sign-stable", "Download wheels")
    assert download["with"]["pattern"] == "wheels-*"
    assert "sign-stable" in JOBS["publish"]["needs"]
    assert "needs.sign-stable.result == 'success'" in JOBS["publish"]["if"]


def test_the_stable_signatures_become_assets_of_the_draft_release():
    upload = step("sign-stable", "Upload signatures")
    assert upload["with"]["name"] == "signatures-stable"
    assert upload["with"]["path"] == "artifacts/*.minisig"
    job = JOBS["stable-signatures"]
    assert job["environment"] == "release-app"
    assert {"release-gate", "sign-stable"} <= set(job["needs"])
    download = step("stable-signatures", "Download the signatures")
    assert download["with"]["name"] == "signatures-stable"
    attach = step("stable-signatures", "Upload the signatures to the draft release")
    assert 'gh release upload "$TAG"' in attach["run"]
    assert "artifacts/*.minisig" in attach["run"]
    # Only a draft takes assets: any other state fails the job instead of publishing.
    assert '"$draft" != true' in attach["run"]
    assert "--draft=false" not in attach["run"]
    # Nothing but the prerelease job and this one downloads a signature artifact.
    for name, other in JOBS.items():
        for s in other.get("steps", []):
            pattern = str(s.get("with", {}).get("pattern", ""))
            assert pattern != "signatures-*" or name == "prerelease", name



def test_the_prerelease_attaches_the_signatures_without_the_secret():
    download = step("prerelease", "Download archives and wheels")
    assert download["with"]["pattern"] == "{archive,wheels,signatures}-*"
    assert "artifacts/*" in step("prerelease", "Create the prerelease")["run"]
    assert "MINISIGN" not in str(JOBS["prerelease"])


def test_the_prerelease_fills_the_draft_release_please_made():
    # release-please cuts the candidate tag with a draft prerelease (`draft` and
    # `force-tag-creation`); the assets go on that draft before it is published.
    run = step("prerelease", "Create the prerelease")["run"]
    upload = run.index('gh release upload "$TAG"')
    publish = run.index("--draft=false --prerelease")
    assert upload < publish
    # A hand-pushed tag has no draft, so the job still makes one.
    assert 'gh release create "$TAG"' in run


def test_the_draft_lookup_lists_the_releases_instead_of_viewing_the_tag():
    # `gh release view` reports "release not found" when its draft lookup fails
    # after a 404, so its message does not prove absence. The list endpoint
    # includes drafts for the workflow token.
    run = step("prerelease", "Create the prerelease")["run"]
    assert "gh release view" not in run
    assert "release not found" not in run
    assert 'gh api "repos/$GITHUB_REPOSITORY/releases" --paginate' in run
    assert "select(.tag_name == env.TAG)" in run


# The draft lookup, run against a fake `gh` on PATH. Each `gh api` call of the
# release list takes the next scripted answer. A page set (see PAGES) answers
# with exit 0 and applies the step's own --jq filter to every page, as
# `gh api --paginate --jq` does. `404` and `error` fail the call.
FAKE_GH = r"""#!/usr/bin/env bash
printf '%s\n' "gh $*" >> "$FAKE_LOG"
if [[ "$1" == "api" ]]; then
  if [[ "$2" != "repos/$GITHUB_REPOSITORY/releases" || "$3" != "--paginate" || "$4" != "--jq" ]]; then
    echo "unexpected call: gh $*" >&2
    exit 64
  fi
  n=$(( $(cat "$FAKE_STATE/lookups" 2>/dev/null || echo 0) + 1 ))
  echo "$n" > "$FAKE_STATE/lookups"
  answer="$(sed -n "${n}p" "$FAKE_STATE/answers")"
  case "$answer" in
    404) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
    error) echo "gh: Bad Gateway (HTTP 502)" >&2; exit 1 ;;
  esac
  jq -r ".[] | ($5)" "$FAKE_STATE/$answer.json"
fi
"""
FAKE_SLEEP = '#!/usr/bin/env bash\nprintf "sleep %s\\n" "$1" >> "$FAKE_LOG"\n'
OTHER_RELEASES = [
    {"tag_name": "rc/v3.0.0-rc.1", "draft": True},
    {"tag_name": "v2.18.1", "draft": False},
]
# Each answer is a list of pages. The release for the tag sits on a later page.
PAGES = {
    "absent": [OTHER_RELEASES, []],
    "draft": [OTHER_RELEASES, [{"tag_name": CANDIDATE_TAG, "draft": True}]],
    "published": [OTHER_RELEASES, [{"tag_name": CANDIDATE_TAG, "draft": False}]],
    "two": [[{"tag_name": CANDIDATE_TAG, "draft": True}]] * 2,
}
LOOKUP = "gh api repos/slopvac/slopvac/releases"


def run_the_prerelease_step(tmp_path: Path, answers: list[str]):
    if shutil.which("jq") is None:
        pytest.skip("the fake gh applies the --jq filter with jq")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, body in (("gh", FAKE_GH), ("sleep", FAKE_SLEEP)):
        (bin_dir / name).write_text(body)
        (bin_dir / name).chmod(0o755)
    state = tmp_path / "state"
    state.mkdir()
    (state / "answers").write_text("\n".join(answers) + "\n")
    for name, pages in PAGES.items():
        (state / f"{name}.json").write_text(json.dumps(pages))
    (tmp_path / "artifacts").mkdir()
    (tmp_path / "artifacts" / "slopvac.whl").write_text("wheel")
    log = tmp_path / "log"
    log.touch()
    script = step("prerelease", "Create the prerelease")["run"]
    done = subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={
            "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
            "FAKE_LOG": str(log),
            "FAKE_STATE": str(state),
            "TAG": CANDIDATE_TAG,
            "GITHUB_REPOSITORY": "slopvac/slopvac",
            "PYPI_VERSION": "3.0.0rc2",
        },
        capture_output=True,
        text=True,
        check=False,
    )
    return done, log.read_text().splitlines()


def _verbs(calls: list[str]) -> list[str]:
    return [" ".join(c.split()[:3]) if c.startswith("gh ") else "sleep" for c in calls]


_WRITES = {"gh release create", "gh release upload", "gh release edit"}


def test_a_present_draft_gets_the_assets_and_is_published(tmp_path):
    done, calls = run_the_prerelease_step(tmp_path, ["draft"])
    assert done.returncode == 0, done.stderr
    assert _verbs(calls) == [LOOKUP, "gh release upload", "gh release edit"]
    assert "artifacts/slopvac.whl" in calls[1]
    assert "--draft=false --prerelease" in calls[2]


def test_a_draft_that_appears_late_is_filled_not_duplicated(tmp_path):
    # release-please creates the tag before the draft, so the first lookups can
    # miss a draft that is on its way.
    done, calls = run_the_prerelease_step(tmp_path, ["absent", "absent", "draft"])
    assert done.returncode == 0, done.stderr
    verbs = _verbs(calls)
    assert "gh release create" not in verbs
    assert verbs[-2:] == ["gh release upload", "gh release edit"]
    assert verbs.count(LOOKUP) == 3


def test_an_absent_release_is_created_after_a_bounded_backoff(tmp_path):
    done, calls = run_the_prerelease_step(tmp_path, ["absent"] * 10)
    assert done.returncode == 0, done.stderr
    verbs = _verbs(calls)
    assert verbs.count(LOOKUP) == 5
    sleeps = [int(c.split()[1]) for c in calls if c.startswith("sleep ")]
    assert len(sleeps) == 4
    assert 45 <= sum(sleeps) <= 75
    assert verbs[-2:] == ["gh release create", "gh release edit"]
    create = calls[-2]
    assert "--verify-tag --draft --prerelease" in create
    assert "artifacts/slopvac.whl" in create
    assert "gh release upload" not in verbs


@pytest.mark.parametrize("failure", ["error", "404"])
def test_a_lookup_error_fails_before_any_release_is_made(tmp_path, failure):
    # Only a call that succeeds with no match counts as absent. A 404 from the
    # list endpoint is an error, not an absent release.
    done, calls = run_the_prerelease_step(tmp_path, [failure])
    assert done.returncode != 0
    assert "looking up the release" in done.stderr
    assert _verbs(calls) == [LOOKUP]


@pytest.mark.parametrize(
    "answers", [["absent", "error"], ["absent", "404"], ["404", "error"]]
)
def test_a_lookup_error_after_an_absence_or_a_404_still_fails(tmp_path, answers):
    done, calls = run_the_prerelease_step(tmp_path, answers)
    assert done.returncode != 0
    assert not _WRITES & set(_verbs(calls))


def test_two_releases_for_the_tag_fail_the_lookup(tmp_path):
    done, calls = run_the_prerelease_step(tmp_path, ["two"])
    assert done.returncode != 0
    assert not _WRITES & set(_verbs(calls))


def test_an_already_published_release_is_not_touched(tmp_path):
    done, calls = run_the_prerelease_step(tmp_path, ["published"])
    assert done.returncode != 0
    assert "already published" in done.stderr
    assert _verbs(calls) == [LOOKUP]


def test_candidate_signing_runs_in_its_own_environment():
    assert JOBS["sign"]["environment"] == "candidate-signing"


def test_the_signing_secret_is_in_the_candidate_signing_step_env_only():
    text = WORKFLOW.read_text(encoding="utf-8")
    # One read per signing job: `sign` for candidates, `sign-stable` for stable wheels.
    assert text.count("secrets.MINISIGN_SECRET_KEY") == 2
    for job in ("sign", "sign-stable"):
        holders = [
            s["name"] for s in JOBS[job]["steps"] if "MINISIGN_SECRET_KEY" in str(s)
        ]
        assert holders == ["Sign the release artifacts"]
    assert "MINISIGN_PASSWORD" not in text


def test_a_publishing_run_requires_the_public_key_before_anything_is_built():
    guard = step("validate", "Require the release public key")
    assert guard["if"] == (
        "${{ steps.mode.outputs.publish == 'true' && "
        "steps.parse.outputs.active == 'true' }}"
    )
    assert guard["run"] == "python3 scripts/release_signing.py require-key"


def test_the_stable_provenance_call_keeps_the_default_candidate_requirement():
    assert "require-candidate" not in JOBS["provenance"].get("with", {})
