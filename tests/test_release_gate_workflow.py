"""Every 3.x release job that publishes waits for the release gate, which runs for its tag.

`release.yml` runs the job `release-gate` (the reusable `release-gate.yml`). `publish-pypi.yml`
runs the job `verified` instead, which fetches the build of the merge queue's run of test.yml
for the tag's commit; that run passed only when its `release-build` job (release-build.yml) ran
the gate. Any job that signs, uploads, attests, publishes, hosts or announces depends on that
job, directly or through other jobs. A job that uses a status
function in its `if:` (`always()`, `!cancelled()`) runs even when a needed job failed, so
it must name the gate's result itself. The publishing jobs are found from what their
steps do, not from a list of names. The gate job holds only read access, no secret and
no environment.

The other tests run `scripts/release_gate.py` and the gate step's `run:` script, to check
which tag the gate runs for and that it reports every command row.
"""

from __future__ import annotations

import json
import os
import re
import string
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.workflow_expr import evaluate as evaluate_expr

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
GATE = "release-gate"
GATE_WORKFLOW = "release-gate.yml"
RELEASE_WORKFLOWS = ("publish-pypi.yml", "release.yml")
# The job each tag workflow's publishing jobs wait for: the gate itself, or the fetch of the
# merge queue's verified build, which the queue's release build gated.
GATE_OF = {"publish-pypi.yml": "verified", "release.yml": GATE}
VERIFIED_RUN = "sjors-agentic/ci-workflows/.github/workflows/release-verified-run.yml@"
RELEASE_BUILD = "release-build.yml"

# The 2.x path inside release.yml. It publishes a draft that release-please made and
# never builds a 3.x artifact; the route job sends only tags before major 3 there.
UNGATED_2X = {("release.yml", "publish-legacy-release")}
# A stable tag runs the gate's items once, in publish-pypi.yml; release.yml's gate job waits
# for that run (the `peer-gate` job of release-gate.yml).
PEER_OF = {"release.yml": {"peer-workflow": "publish-pypi.yml", "own-workflow": "release.yml"}}

# Actions whose steps upload, attest, mint a write token or publish.
PUBLISHING_ACTIONS = (
    "actions/upload-artifact@",
    "actions/attest@",
    "actions/create-github-app-token@",
    "pypa/gh-action-pypi-publish@",
)
PUBLISHING_COMMANDS = re.compile(
    r"\bgh\s+(release|api)\b|\bgit\s+push\b|\btwine\b|\buv\s+publish\b|\bcargo\s+publish\b"
    r"|\brelease_signing\.py\s+sign\b|\bminisign\b"
)
STATUS_FUNCTION = re.compile(r"\b(always|cancelled|failure)\(\)")


def load(name: str) -> dict:
    # BaseLoader keeps every scalar a string, so the `on` key is not read as a boolean.
    return yaml.load(
        (WORKFLOWS / name).read_text(encoding="utf-8"), Loader=yaml.BaseLoader
    )


def needs_of(job: dict) -> list[str]:
    needs = job.get("needs", [])
    return [needs] if isinstance(needs, str) else list(needs)


def publishes(job: dict, docs: dict[str, dict]) -> bool:
    """Whether the job's steps sign, upload, attest, publish, host or announce."""
    if "environment" in job:
        return True
    called = job.get("uses")
    if called:
        if not called.startswith("./"):
            return True  # a call to a remote workflow counts as publishing
        callee = Path(called).name
        if callee == GATE_WORKFLOW:
            return False
        return any(publishes(inner, docs) for inner in docs[callee]["jobs"].values())
    for step in job.get("steps", []):
        if str(step.get("uses", "")).startswith(PUBLISHING_ACTIONS):
            return True
        if PUBLISHING_COMMANDS.search(step.get("run", "")):
            return True
    return False


def ancestors(jobs: dict[str, dict], name: str) -> set[str]:
    seen: set[str] = set()
    todo = needs_of(jobs[name])
    while todo:
        current = todo.pop()
        if current not in seen:
            seen.add(current)
            todo += needs_of(jobs.get(current, {}))
    return seen


def publishing_jobs(workflow: str, docs: dict[str, dict]) -> list[str]:
    """Jobs that must wait for the gate: publishing steps, or a status-function `if:`.

    dist's `announce` job has no publishing step of its own, but it announces: it runs
    after the others through `always()`, so a status function stands for it.
    """
    jobs = docs[workflow]["jobs"]
    return [
        name
        for name, job in jobs.items()
        if name != GATE_OF[workflow]
        and (workflow, name) not in UNGATED_2X
        and (publishes(job, docs) or STATUS_FUNCTION.search(str(job.get("if", ""))))
    ]


def problems(docs: dict[str, dict]) -> list[str]:
    found: list[str] = []
    for workflow in RELEASE_WORKFLOWS:
        jobs = docs[workflow]["jobs"]
        gate = GATE_OF[workflow]
        if gate not in jobs:
            found.append(f"{workflow}: no {gate} job")
            continue
        found += waiting_problems(workflow, gate, docs)
        found += GATE_CHECKS[gate](workflow, jobs[gate], docs)
    if GATE_WORKFLOW in docs:
        found += gate_workflow_problems(docs[GATE_WORKFLOW])
    else:
        found.append(f"{GATE_WORKFLOW} is missing")
    return found


def waiting_problems(workflow: str, gate: str, docs: dict[str, Any]) -> list[str]:
    """Each publishing job of the workflow waits for `gate`, and `gate` waits for none."""
    found: list[str] = []
    jobs = docs[workflow]["jobs"]
    gate_result = f"needs.{gate}.result == 'success'"
    for name in publishing_jobs(workflow, docs):
        if gate not in ancestors(jobs, name):
            found.append(f"{workflow}:{name} does not depend on {gate}")
        condition = str(jobs[name].get("if", ""))
        if STATUS_FUNCTION.search(condition):
            if gate not in needs_of(jobs[name]):
                found.append(
                    f"{workflow}:{name} runs on a status function but does not need {gate} directly"
                )
            if gate_result not in condition:
                found.append(
                    f"{workflow}:{name} runs on a status function without `{gate_result}`"
                )
    if any(n in publishing_jobs(workflow, docs) for n in ancestors(jobs, gate)):
        found.append(f"{workflow}: {gate} waits for a publishing job")
    return found


def verified_job_problems(
    workflow: str, job: dict[str, Any], docs: dict[str, Any]
) -> list[str]:
    """The fetch reads only test.yml's merge_group run, whose release build ran the gate."""
    found = []
    if not job.get("uses", "").startswith(VERIFIED_RUN):
        found.append(f"{workflow}:{GATE_OF[workflow]} must call {VERIFIED_RUN}")
    if (job.get("with") or {}).get("workflow") != "test.yml":
        found.append(f"{workflow}:{GATE_OF[workflow]} must fetch test.yml's run")
    test_jobs = docs["test.yml"]["jobs"]
    if Path(test_jobs.get("release-build", {}).get("uses", "")).name != RELEASE_BUILD:
        found.append(f"test.yml:release-build must call {RELEASE_BUILD}")
    if "release-build" not in needs_of(test_jobs.get("ci-gate", {})):
        found.append("test.yml:ci-gate must need release-build")
    build_jobs = docs[RELEASE_BUILD]["jobs"]
    if GATE not in build_jobs:
        found.append(f"{RELEASE_BUILD}: no {GATE} job")
    else:
        found += gate_job_problems(RELEASE_BUILD, build_jobs[GATE], docs)
    return found


def gate_job_problems(workflow: str, job: dict, docs: dict[str, dict]) -> list[str]:
    found = []
    if Path(job.get("uses", "")).name != GATE_WORKFLOW:
        found.append(f"{workflow}:{GATE} must call {GATE_WORKFLOW}")
    # GitHub refuses the run at startup unless the caller grants what every job of the
    # called workflow asks for, a job the call skips included (the peer gate's reads).
    allowed: dict[str, str] = {}
    for callee in docs.get(GATE_WORKFLOW, {}).get("jobs", {}).values():
        allowed.update(callee.get("permissions") or {})
    if job.get("permissions") != allowed:
        found.append(f"{workflow}:{GATE} permissions are {job.get('permissions')!r}")
    for key in ("environment", "secrets", "steps"):
        if key in job:
            found.append(f"{workflow}:{GATE} sets `{key}`")
    return found


# How each kind of gate job is checked: the gate call itself, or the fetch of the verified build.
GATE_CHECKS = {GATE: gate_job_problems, "verified": verified_job_problems}


def gate_workflow_problems(doc: dict) -> list[str]:
    found = []
    text = (WORKFLOWS / GATE_WORKFLOW).read_text(encoding="utf-8")
    if "secrets." in text or "secrets:" in text:
        found.append(f"{GATE_WORKFLOW} names a secret")
    call = (doc["on"] or {}).get("workflow_call") or {}
    if "secrets" in call:
        found.append(f"{GATE_WORKFLOW} declares secrets")
    if doc.get("permissions") not in ({}, "{}", None):
        found.append(
            f"{GATE_WORKFLOW} top-level permissions are {doc.get('permissions')!r}"
        )
    for name, job in doc["jobs"].items():
        if "environment" in job:
            found.append(f"{GATE_WORKFLOW}:{name} sets an environment")
        allowed = {"contents": "read", **({"actions": "read"} if name == "peer-gate" else {})}
        if name == "verdict":
            allowed = {}
        if job.get("permissions") != allowed:
            found.append(
                f"{GATE_WORKFLOW}:{name} permissions are {job.get('permissions')!r}"
            )
    return found


@pytest.fixture(scope="module")
def docs() -> dict[str, dict]:
    return {path.name: load(path.name) for path in WORKFLOWS.glob("*.yml")}


def test_every_publishing_job_waits_for_the_release_gate(docs):
    assert problems(docs) == []


# --- the gate workflow itself ------------------------------------------------

# The jobs a release-gate.yml call runs when it runs the gate itself; its `verdict` needs them.
GATE_JOBS = ["a11y", GATE, "ts-sdk-referee"]


def gate_verdict(results: dict[str, str]) -> tuple[int, str]:
    """The exit code and the GITHUB_OUTPUT of release-gate.yml's verdict for job `results`."""
    (step,) = load(GATE_WORKFLOW)["jobs"]["verdict"]["steps"]
    assert step["env"] == {"NEEDS": "${{ toJSON(needs) }}"}
    needs = {name: {"result": result, "outputs": {}} for name, result in results.items()}
    with tempfile.TemporaryDirectory() as where:
        output = Path(where) / "output"
        output.write_text("")
        env = {"PATH": os.environ["PATH"], "NEEDS": json.dumps(needs), "GITHUB_OUTPUT": str(output)}
        done = subprocess.run(["bash", "-c", step["run"]], env=env, check=False)
        return done.returncode, output.read_text()


def test_the_gate_verdict_is_what_a_release_build_reads():
    doc = load(GATE_WORKFLOW)
    job = doc["jobs"]["verdict"]
    assert sorted(job["needs"]) == GATE_JOBS
    outputs = doc["on"]["workflow_call"]["outputs"]
    assert outputs["passed"]["value"] == "${{ jobs.verdict.outputs.passed }}"
    # It runs whenever the gate's own jobs would, a skip of theirs included; a peer call skips it.
    context = {"inputs.peer-workflow": "", "github.event.pull_request.draft": None}
    assert evaluate_expr(job["if"], context, status="failure") is True
    assert evaluate_expr(job["if"], context | {"inputs.peer-workflow": "publish-pypi.yml"}) is False


def test_the_gate_verdict_passes_when_the_command_items_axe_and_the_referee_succeeded():
    assert gate_verdict(dict.fromkeys(GATE_JOBS, "success")) == (0, "passed=true\n")


@pytest.mark.parametrize("job", GATE_JOBS)
@pytest.mark.parametrize("result", ["skipped", "failure", "cancelled"])
def test_the_gate_verdict_fails_when_a_gate_job_did_not_succeed(job, result):
    assert gate_verdict(dict.fromkeys(GATE_JOBS, "success") | {job: result}) == (1, "")


CANDIDATE_OUTPUTS = {
    "validate": {
        "cargo-version": "3.0.0-rc.2",
        "pypi-version": "3.0.0rc2",
        "stable": "false",
        "active": "true",
        "publish": "true",
    }
}
STABLE_OUTPUTS = {"validate": {**CANDIDATE_OUTPUTS["validate"], "stable": "true"}}


def plan_outputs(*, prerelease: bool, publish_prereleases: bool) -> dict:
    """The plan job's outputs on a tag push, with the manifest `dist plan` emits.

    Only the fields release.yml reads are set. A release.yml expression that reads
    another field raises in the simulator, so the fixture must grow with the workflow.
    """
    manifest = {
        "announcement_tag": "v3.0.0-rc.1" if prerelease else "v3.0.0",
        "announcement_tag_is_implicit": False,
        "announcement_is_prerelease": prerelease,
        "publish_prereleases": publish_prereleases,
        "ci": {
            "github": {
                "pr_run_mode": "plan",
                "artifacts_matrix": {
                    "include": [
                        {"targets": ["x86_64-unknown-linux-gnu"], "runner": "ubuntu"}
                    ]
                },
            }
        },
    }
    return {
        "route": {"gated": "true"},
        "plan": {"publishing": "true", "val": json.dumps(manifest)},
    }


RELEASE_OUTPUTS = plan_outputs(prerelease=False, publish_prereleases=False)
def gate_job(docs: dict[str, dict]) -> dict:
    return docs[GATE_WORKFLOW]["jobs"][GATE]


def _release_tag_seen_by_a_command(tag_args: list[str], monkeypatch) -> str | None:
    """The SLOPVAC_RELEASE_TAG that a command started by `release_gate.main` inherits."""
    import importlib.util

    spec = importlib.util.spec_from_file_location("gate_under_test", ROOT / "scripts/release_gate.py")
    assert spec is not None and spec.loader is not None
    gate = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, gate)
    spec.loader.exec_module(gate)
    seen: list[str | None] = []

    def record(argv, **kwargs):
        seen.append(kwargs["env"].get("SLOPVAC_RELEASE_TAG"))
        return subprocess.CompletedProcess(argv, 0, "", "")

    def run_gate(config, runner, *_args, **_kwargs):
        runner(["true"])
        return []

    monkeypatch.setattr(gate.subprocess, "run", record)
    monkeypatch.setattr(gate, "run_gate", run_gate)
    monkeypatch.setenv("SLOPVAC_RELEASE_TAG", "stale/inherited")
    gate.main(tag_args)
    assert os.environ["SLOPVAC_RELEASE_TAG"] == "stale/inherited", "main leaks its change"
    assert len(seen) == 1
    return seen[0]


def test_the_gate_hands_its_tag_to_the_commands_as_the_release_identity(monkeypatch):
    assert _release_tag_seen_by_a_command(["--tag", "v3.1.0"], monkeypatch) == "v3.1.0"


def test_a_candidate_only_promotion_hands_the_candidate_on_as_the_release_identity(
    monkeypatch,
):
    args = ["--candidate", "rc/v3.0.0-rc.10"]
    assert _release_tag_seen_by_a_command(args, monkeypatch) == "rc/v3.0.0-rc.10"


def test_an_explicit_tag_wins_over_the_candidate_as_the_release_identity(monkeypatch):
    args = ["--tag", "v3.0.0", "--candidate", "rc/v3.0.0-rc.10"]
    assert _release_tag_seen_by_a_command(args, monkeypatch) == "v3.0.0"


def test_a_gate_run_without_a_tag_hands_no_release_identity_on(monkeypatch):
    assert _release_tag_seen_by_a_command([], monkeypatch) is None


# --- the gate step ------------------------------------------------------------

GATE_COMMAND = [
    "uv",
    "run",
    "--no-sync",
    "python",
    "scripts/release_gate.py",
    "--commands-only",
]
def gate_run_step(docs: dict[str, dict]) -> dict:
    steps = [s for s in gate_job(docs)["steps"] if "release_gate.py" in s.get("run", "")]
    assert len(steps) == 1, [s.get("name") for s in steps]
    return steps[0]


def test_the_gate_step_cannot_be_skipped_or_tolerate_its_failure(docs):
    # A step-level `if` or a `continue-on-error` leaves the job green without a passing
    # gate. The job's own `if` is the draft skip and the peer skip (a caller that waits for
    # its peer's gate) and nothing else.
    job = gate_job(docs)
    assert set(gate_run_step(docs)) == {"name", "run", "env"}
    assert job["if"] == "github.event.pull_request.draft != true && !inputs.peer-workflow"
    assert "continue-on-error" not in job
    assert "continue-on-error" not in docs[GATE_WORKFLOW]


def test_the_gate_regenerates_the_tagged_tree_before_its_command_items(docs):
    # A candidate tag can point at a release-please branch whose own run has not passed, so
    # the tag runs the one regenerate-and-diff check here: a stale generated file, such as
    # packages/slopvac-plugin-ts/src/protocol.ts, fails the gate, and every publishing job
    # needs the gate.
    steps = gate_job(docs)["steps"]
    runs = [s.get("run", "") for s in steps]
    generated = [i for i, run in enumerate(runs) if "scripts/generated.py" in run]
    gate = next(i for i, run in enumerate(runs) if "release_gate.py" in run)
    assert len(generated) == 1 and generated[0] < gate
    assert runs[generated[0]] == "python3 scripts/generated.py"
    assert set(steps[generated[0]]) == {"name", "run"}


# --- the gate learns which tag it runs for --------------------------------------

INPUT_TAG = re.compile(r"\$\{\{\s*inputs\.tag\s*\}\}")


def gate_argv(docs: dict[str, dict], tag_input: str) -> list[str]:
    """The argv the gate step hands to `uv`, when the `tag` input is `tag_input`.

    The step runs in bash with `uv` replaced by a function that prints its arguments, and
    with the workflow, job and step env, where `${{ inputs.tag }}` takes the value. A
    pull request run has no input, so an empty value stands for it. No expression may be
    pasted into the script itself, where a tag name would be shell syntax.
    """
    step = gate_run_step(docs)
    assert "${{" not in step["run"]
    env = {
        **(docs[GATE_WORKFLOW].get("env") or {}),
        **(gate_job(docs).get("env") or {}),
        **(step.get("env") or {}),
    }
    other = {"${{ github.token }}": "token", "${{ github.repository }}": "owner/repo"}
    resolved = {
        k: INPUT_TAG.sub(lambda _: tag_input, other.get(str(v), str(v))) for k, v in env.items()
    }
    assert not [k for k, v in resolved.items() if "${{" in v]
    script = 'uv() { printf "%s\\0" "$@"; }\n' + step["run"]
    done = subprocess.run(
        ["bash", "-e", "-c", script],
        env={"PATH": os.environ["PATH"], **resolved},
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.split("\0")[:-1]


@pytest.mark.parametrize(
    "tag",
    ["rc/v3.0.0-rc.1", "v3.0.0", "v3.0.0$(false);exit 0"],
    ids=["rc", "stable", "shell"],
)
def test_the_gate_step_passes_the_tag_input_as_one_argument(docs, tag):
    assert gate_argv(docs, tag) == [
        *GATE_COMMAND[1:],
        "--tag",
        tag,
        "--nightly-repo",
        "owner/repo",
        "--release-repo",
        "owner/repo",
    ]


def test_the_gate_step_passes_no_tag_on_a_pull_request_run(docs):
    assert gate_argv(docs, "") == GATE_COMMAND[1:]


# --- the real entry point, under the job's own setup ---------------------------

GATE_CONFIG = ROOT / "scripts" / "release-gate.toml"
# `echo "<value>" >> "$GITHUB_ENV"` and `... >> "$GITHUB_PATH"`, the only forms the
# job's setup steps may use to change what the gate step inherits.
JOB_ENV_FOR_THE_GATE = {
    "SLOPVAC_REQUIRE_NEXTEST",
    "SLOPVAC_RST_CONVERTER",
    "SLOPVAC_RST_LIVE",
}
# What `scripts/release_gate.py` itself adds to the environment of every command it runs.
GATE_SCRIPT_ENV = {"SLOPVAC_REQUIRE_PREVIOUS_RELEASE_LOCK", "SLOPVAC_RELEASE_TAG"}
GITHUB_FILE_WRITE = re.compile(
    r'^echo\s+"(?P<value>[^"]*)"\s*>>\s*"\$GITHUB_(?P<file>ENV|PATH)"\s*(#.*)?$'
)
# What the stub tools record for every call: the argv and the environment they inherit.
STUB = """#!/bin/sh
{{
  printf 'ARGV\\0%s\\0' "$0"
  for arg in "$@"; do printf '%s\\0' "$arg"; done
  printf 'ENV\\0'
  /usr/bin/env -0
  printf 'END\\0'
}} >> "{log}"
# A pytest run asked for a JUnit report gets one passed test, as a real run would write.
for arg in "$@"; do
  case "$arg" in
    --junitxml=*) printf '<testsuite tests="1"><testcase name="t"/></testsuite>' > "${{arg#--junitxml=}}" ;;
  esac
done
exit 0
"""


def job_setup(docs: dict[str, dict], scratch: Path) -> tuple[dict[str, str], list[str]]:
    """The environment variables and PATH entries the job's steps before the gate step
    leave for it: the job's `env`, then each `$GITHUB_ENV` and `$GITHUB_PATH` write.

    A write in any form other than the `echo` one is an error, a step that writes and
    carries an `if:` is an error, and so is a `PATH=` write through `$GITHUB_ENV`, so a
    setup step cannot change the gate's environment in a way this test does not see.
    A step that uses a local composite action (`uses: ./...`) contributes the run steps of
    its action.yml.
    Not modelled: writes made by scripts a step calls (for example
    scripts/ci/install-rust-toolchain.sh writing `$GITHUB_PATH`), outputs of other actions,
    and the runner's base environment.
    """
    job = gate_job(docs)
    fill = {"HOME": str(scratch / "home"), "RUNNER_TEMP": str(scratch / "runner-temp")}
    env: dict[str, str] = dict(job.get("env", {}))
    path: list[str] = []
    for step in job["steps"]:
        if step is gate_run_step(docs):
            break
        assert not step.get("env"), f"step env of {step.get('name')} is not modelled"
        run = step.get("run", "")
        if str(step.get("uses", "")).startswith("./"):
            action = yaml.safe_load((ROOT / step["uses"] / "action.yml").read_text())
            assert all(not s.get("env") for s in action["runs"]["steps"]), step["uses"]
            run = "\n".join(s.get("run", "") for s in action["runs"]["steps"])
        for line in run.replace("\\\n", " ").splitlines():
            if "GITHUB_ENV" not in line and "GITHUB_PATH" not in line:
                continue
            match = GITHUB_FILE_WRITE.match(line.strip())
            assert match, f"{step.get('name')}: unmodelled write to the job: {line!r}"
            assert "if" not in step, (
                f"{step.get('name')}: conditional setup step not modelled"
            )
            value = string.Template(match["value"]).substitute(fill)
            if match["file"] == "PATH":
                path.insert(0, value)
            else:
                key, _, text = value.partition("=")
                assert key != "PATH", (
                    f"{step.get('name')}: a PATH= write through GITHUB_ENV is not modelled"
                )
                env[key] = text
    return env, path


def run_gate_step_for_real(docs: dict[str, dict], scratch: Path) -> tuple[list[dict], list]:
    """Run scripts/release_gate.py as the gate step does, with the job's environment and
    PATH. Returns the report rows and the calls the stub tools recorded.

    Real cargo, nextest and pytest would build and test the whole workspace, so a stub
    stands in for each tool the commands name; the script, its config, the PATH lookup
    and the process environment are the real ones. `uv run` puts the dev environment's
    `bin` ahead of everything, so the `python3` stub sits first; `cargo` and
    `cargo-nextest` sit after the job's own PATH entries, as the installed ones do.
    """
    env, extra_path = job_setup(docs, scratch)
    log = scratch / "calls.bin"
    log.touch()
    dev_bin, tool_bin = scratch / "dev-bin", scratch / "tool-bin"
    for directory, names in ((dev_bin, ["python3"]), (tool_bin, ["cargo", "cargo-nextest"])):
        directory.mkdir()
        for name in names:
            tool = directory / name
            tool.write_text(STUB.format(log=log), encoding="utf-8")
            tool.chmod(0o755)
    for entry in extra_path:
        Path(entry).mkdir(parents=True, exist_ok=True)
    path = os.pathsep.join([str(dev_bin), *extra_path, str(tool_bin), "/usr/bin", "/bin"])
    argv = [
        sys.executable,
        "scripts/release_gate.py",
        *GATE_COMMAND[GATE_COMMAND.index("scripts/release_gate.py") + 1 :],
        "--json",
    ]
    done = subprocess.run(
        argv,
        cwd=ROOT,
        env={"HOME": str(scratch / "home"), **env, "PATH": path},
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stdout + done.stderr
    calls = []
    for record in log.read_bytes().split(b"END\0")[:-1]:
        head, _, env_block = record.partition(b"ENV\0")
        words = [w.decode() for w in head.split(b"\0")[1:-1]]
        calls.append(
            {
                "tool": words[0],
                "argv": words[1:],
                "env": dict(
                    w.decode().split("=", 1) for w in env_block.split(b"\0") if w
                ),
            }
        )
    return json.loads(done.stdout), calls


def test_the_gate_step_reports_every_command_row_under_the_jobs_setup(docs, tmp_path):
    configured = tomllib.loads(GATE_CONFIG.read_text(encoding="utf-8"))["command"]
    rows, calls = run_gate_step_for_real(docs, tmp_path)
    by_id = {row["id"]: row for row in rows}
    assert len(by_id) == len(rows), "a row is reported twice"
    assert "suites-configured" in by_id
    # The configured-suites row, the compatibility row, the install docs row and one row per command, none
    # skipped or incomplete.
    assert set(by_id) == {"suites-configured", "compat-pending", "docs-released"} | {
        entry["id"] for entry in configured
    }
    assert not [r for r in rows if r["status"] != "pass"], rows
    # Each command ran once, through the stub, with exactly its configured argv; the
    # tools inherit only the variables the job's setup adds.
    # Only the SDK conformance item adds a JUnit report option, exactly one, to its pinned
    # argv; every other command (this untagged run included) has none and its exact argv.
    sdk = next(e["run"] for e in configured if e["id"] == "conformance-sdk")
    ran = []
    for c in calls:
        argv = [Path(c["tool"]).name, *c["argv"]]
        reports = [a for a in argv if a.startswith("--junitxml=")]
        if argv[: len(sdk)] == list(sdk):
            assert len(reports) == 1 and argv[-1] == reports[0], argv
            argv = argv[:-1]
        else:
            assert not reports, argv
        ran.append(argv)
    expected = [[entry["run"][0], *entry["run"][1:]] for entry in configured]
    assert sorted(ran) == sorted(expected)
    # Any other variable (a pytest or nextest filter, a toolchain override) is a change
    # to what a command runs, so a new one needs a deliberate edit here.
    # The host's own variables (macOS adds __CF_USER_TEXT_ENCODING, Python sets LC_CTYPE
    # under a C locale) are measured by starting the same stub from a Python process
    # with no job setup, as the gate script starts its tools.
    baseline_log = tmp_path / "baseline.bin"
    baseline_log.touch()
    baseline_stub = tmp_path / "baseline-stub"
    baseline_stub.write_text(STUB.format(log=baseline_log), encoding="utf-8")
    baseline_stub.chmod(0o755)
    subprocess.run(
        [
            sys.executable,
            "-c",
            "import subprocess, sys; subprocess.run([sys.argv[1]], check=True)",
            str(baseline_stub),
        ],
        env={"HOME": str(tmp_path / "home"), "PATH": "/usr/bin:/bin"},
        check=True,
    )
    _, _, baseline_env = baseline_log.read_bytes().partition(b"ENV\0")
    host = {w.decode().split("=", 1)[0] for w in baseline_env.split(b"\0") if w}
    for call in calls:
        assert call["tool"].startswith(str(tmp_path)), call["tool"]
        assert set(call["env"]) - host <= JOB_ENV_FOR_THE_GATE | GATE_SCRIPT_ENV
