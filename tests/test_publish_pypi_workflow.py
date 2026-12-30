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

from tests.workflow_expr import evaluate

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "publish-pypi.yml"
SCRIPT = ROOT / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
provenance = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = provenance
SPEC.loader.exec_module(provenance)

_SUITES_SPEC = importlib.util.spec_from_file_location(
    "heavy_suites", ROOT / "scripts" / "ci" / "heavy_suites.py"
)
assert _SUITES_SPEC is not None and _SUITES_SPEC.loader is not None
heavy_suites = importlib.util.module_from_spec(_SUITES_SPEC)
sys.modules[_SUITES_SPEC.name] = heavy_suites
_SUITES_SPEC.loader.exec_module(heavy_suites)

# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
DOC = yaml.load(WORKFLOW.read_text(), Loader=yaml.BaseLoader)
JOBS = DOC["jobs"]
CANDIDATE_TAG = "rc/v3.0.0-rc.2"
SHA = "a" * 40


def step(job: str, name: str) -> dict:
    return next(s for s in JOBS[job]["steps"] if s.get("name") == name)


def test_each_job_asks_for_the_least_it_needs():
    granted = {job: body["permissions"] for job, body in JOBS.items()}
    assert granted == {
        "validate": {"contents": "read"},
        # What the called gate asks for in any of its jobs, the skipped peer gate included.
        "release-gate": {"contents": "read", "actions": "read"},
        "evals": {"contents": "read"},
        "heavy": {"contents": "read"},
        "heavy-suites": {"contents": "read"},
        "wheels": {"contents": "read"},
        "archives": {"contents": "read"},
        "sign": {"contents": "read"},
        "sign-stable": {"contents": "read"},
        "stable-signatures": {"contents": "read"},
        "provenance": {"contents": "read", "actions": "read"},
        "dist-checks": {"contents": "read"},
        "publish": {"contents": "read", "id-token": "write"},
        "prerelease": {
            "contents": "read",
            "id-token": "write",
            "attestations": "write",
        },
    }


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


HEAVY_TIER = {"heavy", "heavy-suites"}


def publish_runs(tag: str, results: dict[str, str]) -> bool:
    """Whether `publish` starts when its needs end as ``results`` (default success)."""
    context: dict[str, object] = {
        f"needs.{need}.result": results.get(need, "success") for need in JOBS["publish"]["needs"]
    }
    for key, value in validate_outputs(tag, True).items():
        context[f"needs.validate.outputs.{key}"] = value
    status = "cancelled" if "cancelled" in results.values() else "success"
    return evaluate(JOBS["publish"]["if"], context, status=status)


def test_with_every_candidate_prerequisite_green_the_upload_starts():
    assert publish_runs(CANDIDATE_TAG, {"sign-stable": "skipped", "provenance": "skipped"})


def test_the_candidate_runbook_names_every_job_the_candidate_upload_waits_for():
    # docs/release/candidates.md step 7 lists the upload's candidate prerequisites; the
    # stable-only jobs and `validate`, which every job needs, are left out.
    text = (ROOT / "docs" / "release" / "candidates.md").read_text(encoding="utf-8")
    (line,) = [row for row in text.splitlines() if row.startswith("7. `publish` waits")]
    stable_only = {"sign-stable", "provenance"}
    for job in sorted(set(JOBS["publish"]["needs"]) - stable_only - {"validate"}):
        assert f"`{job}`" in line, job


@pytest.mark.parametrize("job", sorted(HEAVY_TIER))
@pytest.mark.parametrize("result", ["failure", "skipped", "cancelled"])
def test_a_candidate_upload_needs_the_heavy_tier_and_its_suite_check_to_succeed(job, result):
    skipped = {"sign-stable": "skipped", "provenance": "skipped"}
    assert not publish_runs(CANDIDATE_TAG, {**skipped, job: result})


def test_the_heavy_tier_runs_beside_the_release_gate_and_the_upload_waits_for_both():
    assert "release-gate" not in JOBS["heavy"]["needs"]
    skipped = {"sign-stable": "skipped", "provenance": "skipped"}
    assert not publish_runs(CANDIDATE_TAG, {**skipped, "release-gate": "failure"})


def test_the_suite_check_reads_the_heavy_tier_s_linux_x64_reports():
    # heavy.yml names each leg's JUnit artifact `junit-<leg>[-<part>of<parts>]`; the whole
    # suite runs on linux-x64 in every scope, split in two partitions.
    job = JOBS["heavy-suites"]
    assert set(job["needs"]) == {"validate", "heavy"}
    heavy = yaml.load(
        (ROOT / ".github" / "workflows" / "heavy.yml").read_text(), Loader=yaml.BaseLoader
    )
    rows = heavy["jobs"]["rust"]["strategy"]["matrix"]["include"]
    linux = [f"junit-linux-x64-{r['part']}of{r['parts']}" for r in rows if r["name"] == "linux-x64"]
    downloads = [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/download-artifact@")]
    assert sorted(s["with"]["name"] for s in downloads) == sorted(linux) == [
        "junit-linux-x64-1of2",
        "junit-linux-x64-2of2",
    ]
    assert {s["with"]["path"] for s in downloads} == {f"junit/{name}" for name in linux}
    # The script requires a report of each profile from each downloaded partition.
    assert list(heavy_suites.PARTITIONS) == linux
    (upload,) = [
        s
        for s in heavy["jobs"]["rust"]["steps"]
        if str(s.get("uses", "")).startswith("actions/upload-artifact@")
    ]
    assert upload["with"]["path"].split() == [
        f"target/nextest/{profile}/junit.xml" for profile in heavy_suites.PROFILES
    ]
    (check,) = [s for s in job["steps"] if "heavy_suites.py" in s.get("run", "")]
    assert check["run"] == "python3 scripts/ci/heavy_suites.py junit"
    assert "if" not in check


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
        "id": 7,
        "run_attempt": 1,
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
        if "/jobs?" in argv[2]:
            # The jobs this workflow lists for a passed candidate that a stable tag inherits.
            names = [JOBS["heavy-suites"]["name"], "heavy / heavy-gate"]
            jobs = [{"id": n, "name": name, "conclusion": "success"} for n, name in enumerate(names)]
            return json.dumps({"total_count": len(jobs), "jobs": jobs})
        # The gate reads the run again after its jobs: still the attempt it listed.
        found = re.fullmatch(r"repos/o/r/actions/runs/(\d+)", argv[2])
        if found:
            (run,) = [r for r in runs if r["id"] == int(found[1])]
            return json.dumps(run)
        return json.dumps({"workflow_runs": runs})

    return runner


def test_the_gate_accepts_a_passed_push_run_of_this_workflow_file():
    runner = gate_runner([run_the_workflow_would_record()])
    assert provenance.check_stable("v3.0.0", "o/r", SHA, runner) == CANDIDATE_TAG


def test_the_gate_does_not_count_a_dispatch_run():
    runner = gate_runner([run_the_workflow_would_record(event="workflow_dispatch")])
    with pytest.raises(ValueError, match="no passed candidate"):
        provenance.check_stable("v3.0.0", "o/r", SHA, runner)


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
    ("env", "tag"),
    [
        ({"EVENT": "push", "REF_NAME": CANDIDATE_TAG}, CANDIDATE_TAG),
        ({"DRY_RUN": "true", "INPUT_TAG": CANDIDATE_TAG}, CANDIDATE_TAG),
        ({"DRY_RUN": "false", "INPUT_TAG": CANDIDATE_TAG}, CANDIDATE_TAG),
        ({"DRY_RUN": "true"}, "rc/v3.0.0-rc.15"),
        ({"DRY_RUN": "false"}, None),
    ],
)
def test_only_a_dry_run_may_leave_the_tag_to_the_manifest(tmp_path, env, tag):
    (tmp_path / "scripts").symlink_to(ROOT / "scripts")
    (tmp_path / ".release-please-manifest.json").write_text('{".": "3.0.0-rc.15"}')
    output = tmp_path / "out"
    output.write_text("")
    base = {"EVENT": "workflow_dispatch", "DRY_RUN": "", "INPUT_TAG": "", "REF_NAME": "main"}
    done = run_step(
        "validate", "Choose the tag", tmp_path, {**base, **env, "GITHUB_OUTPUT": str(output)}
    )
    assert (done.returncode == 0) == (tag is not None), done.stderr
    assert output.read_text().splitlines() == ([f"tag={tag}"] if tag else [])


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


# --- the draft lookup and signing of the candidate assets ------------------------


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
