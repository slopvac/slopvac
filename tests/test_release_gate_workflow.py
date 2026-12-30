"""Every 3.x release job that publishes waits for the release gate, which runs for its tag.

`publish-pypi.yml` and `release.yml` each run the job `release-gate` (the reusable
`release-gate.yml`), and any job that signs, uploads, attests, publishes, hosts or
announces depends on it, directly or through other jobs. A job that uses a status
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
import tomllib
from copy import deepcopy
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
GATE = "release-gate"
GATE_WORKFLOW = "release-gate.yml"
RELEASE_WORKFLOWS = ("publish-pypi.yml", "release.yml")

# The 2.x path inside release.yml. It publishes a draft that release-please made and
# never builds a 3.x artifact; the route job sends only tags before major 3 there.
UNGATED_2X = {("release.yml", "publish-legacy-release")}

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
GATE_RESULT = "needs.release-gate.result == 'success'"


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
        if name != GATE
        and (workflow, name) not in UNGATED_2X
        and (publishes(job, docs) or STATUS_FUNCTION.search(str(job.get("if", ""))))
    ]


def problems(docs: dict[str, dict]) -> list[str]:
    found: list[str] = []
    for workflow in RELEASE_WORKFLOWS:
        jobs = docs[workflow]["jobs"]
        if GATE not in jobs:
            found.append(f"{workflow}: no {GATE} job")
            continue
        for name in publishing_jobs(workflow, docs):
            if GATE not in ancestors(jobs, name):
                found.append(f"{workflow}:{name} does not depend on {GATE}")
            condition = str(jobs[name].get("if", ""))
            if STATUS_FUNCTION.search(condition):
                if GATE not in needs_of(jobs[name]):
                    found.append(
                        f"{workflow}:{name} runs on a status function but does not need {GATE} directly"
                    )
                if GATE_RESULT not in condition:
                    found.append(
                        f"{workflow}:{name} runs on a status function without `{GATE_RESULT}`"
                    )
        if any(n in publishing_jobs(workflow, docs) for n in ancestors(jobs, GATE)):
            found.append(f"{workflow}: {GATE} waits for a publishing job")
        found += gate_job_problems(workflow, jobs[GATE], docs)
    if GATE_WORKFLOW in docs:
        found += gate_workflow_problems(docs[GATE_WORKFLOW])
    else:
        found.append(f"{GATE_WORKFLOW} is missing")
    return found


def gate_job_problems(workflow: str, job: dict, docs: dict[str, dict]) -> list[str]:
    found = []
    if Path(job.get("uses", "")).name != GATE_WORKFLOW:
        found.append(f"{workflow}:{GATE} must call {GATE_WORKFLOW}")
    if job.get("permissions") != {"contents": "read"}:
        found.append(f"{workflow}:{GATE} permissions are {job.get('permissions')!r}")
    for key in ("environment", "secrets", "steps"):
        if key in job:
            found.append(f"{workflow}:{GATE} sets `{key}`")
    return found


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
        if job.get("permissions") != {"contents": "read"}:
            found.append(
                f"{GATE_WORKFLOW}:{name} permissions are {job.get('permissions')!r}"
            )
    return found


@pytest.fixture(scope="module")
def docs() -> dict[str, dict]:
    return {path.name: load(path.name) for path in WORKFLOWS.glob("*.yml")}


def test_every_publishing_job_waits_for_the_release_gate(docs):
    assert problems(docs) == []


@pytest.mark.parametrize(
    ("workflow", "expected"),
    [
        ("publish-pypi.yml", {"sign", "publish", "prerelease"}),
        (
            "release.yml",
            {
                "plan",
                "build-local-artifacts",
                "sign",
                "host",
                "publish-homebrew-formula",
            },
        ),
    ],
)
def test_the_publishing_jobs_are_found_from_their_steps(docs, workflow, expected):
    assert expected <= set(publishing_jobs(workflow, docs))


def test_removing_a_needs_edge_is_caught(docs):
    broken = deepcopy(docs)
    jobs = broken["publish-pypi.yml"]["jobs"]
    jobs["sign"]["needs"] = [n for n in needs_of(jobs["sign"]) if n != GATE]
    # `archives` and `wheels` still reach the gate, so cut every path to it.
    for name in ("wheels", "archives", "validate"):
        jobs[name]["needs"] = [n for n in needs_of(jobs[name]) if n != GATE]
    jobs["sign"]["needs"] = ["validate"]
    assert "publish-pypi.yml:sign does not depend on release-gate" in problems(broken)


@pytest.mark.parametrize(
    ("workflow", "job"),
    [
        ("release.yml", "sign"),
        ("release.yml", "host"),
        ("release.yml", "announce"),
        ("publish-pypi.yml", "publish"),
    ],
)
def test_dropping_the_result_check_from_a_status_function_job_is_caught(
    docs, workflow, job
):
    broken = deepcopy(docs)
    jobs = broken[workflow]["jobs"]
    assert GATE_RESULT in jobs[job]["if"]
    jobs[job]["if"] = jobs[job]["if"].replace(f"{GATE_RESULT} && ", "")
    assert GATE_RESULT not in jobs[job]["if"]
    assert any(
        f"{workflow}:{job} runs on a status function" in p for p in problems(broken)
    )


@pytest.mark.parametrize(
    ("mutate", "expected"),
    [
        (lambda job: job.update(environment="release"), "sets `environment`"),
        (
            lambda job: job.update(permissions={"contents": "write"}),
            "permissions are {'contents': 'write'}",
        ),
        (lambda job: job.update(secrets="inherit"), "sets `secrets`"),
    ],
    ids=["environment", "write-permission", "secrets"],
)
def test_a_gate_job_with_an_environment_a_write_or_secrets_is_caught(
    docs, mutate, expected
):
    broken = deepcopy(docs)
    jobs = broken["release.yml"]["jobs"]
    assert GATE in jobs, "release.yml has no release-gate job"
    mutate(jobs[GATE])
    assert any(expected in p for p in problems(broken))


# --- the gate workflow itself ------------------------------------------------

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


# --- the guard's own holes ---------------------------------------------------


def test_a_job_that_only_runs_the_signing_command_is_caught(docs):
    broken = deepcopy(docs)
    broken["release.yml"]["jobs"]["resign"] = {
        "runs-on": "ubuntu-24.04",
        "needs": ["route"],
        "steps": [{"run": "python3 scripts/release_signing.py sign artifacts"}],
    }
    assert "release.yml:resign does not depend on release-gate" in problems(broken)


def running_publishers(
    docs: dict[str, dict], workflow: str, outputs: dict, gate: str
) -> set[str]:
    """The publishing jobs that still run on a tag push when the gate ends as `gate`.

    The jobs run through tests/workflow_expr.py, which reads each `fromJson(...)` from the
    JSON in `outputs`.
    """
    jobs = deepcopy(docs[workflow]["jobs"])
    if gate == "skipped":
        jobs[GATE]["if"] = "${{ false }}"
    failing = frozenset({GATE}) if gate == "failure" else frozenset()
    ran = run_jobs(jobs, {}, outputs, fail=failing)
    return ran & set(publishing_jobs(workflow, docs))


@pytest.mark.parametrize("gate", ["failure", "skipped"])
def test_a_success_check_inside_an_or_branch_is_caught(docs, gate):
    broken = deepcopy(docs)
    broken["release.yml"]["jobs"]["rogue"] = {
        "needs": ["route", GATE],
        "environment": "release",
        "if": (
            "${{ always() && (needs.release-gate.result == 'success'"
            " || needs.route.result == 'success') }}"
        ),
        "runs-on": "ubuntu-24.04",
        "steps": [{"run": "true"}],
    }
    assert "rogue" in running_publishers(broken, "release.yml", RELEASE_OUTPUTS, gate)


# --- the reusable job really produces the failure the simulations inject -------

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


def rogue_from_json(condition: str, needs: list[str]) -> dict:
    return {
        "needs": [*needs, GATE],
        "environment": "release",
        "if": condition,
        "runs-on": "ubuntu-24.04",
        "steps": [{"run": "true"}],
    }


@pytest.mark.parametrize("gate", ["failure", "skipped"])
def test_a_from_json_condition_with_an_always_branch_is_caught(docs, gate):
    """`route` succeeds whatever the gate does, so its JSON is readable in both cases."""
    broken = deepcopy(docs)
    broken["release.yml"]["jobs"]["rogue"] = rogue_from_json(
        "${{ fromJson(needs.route.outputs.val).publish || always() }}", ["route"]
    )
    outputs = {**RELEASE_OUTPUTS, "route": {"gated": "true", "val": '{"publish": false}'}}
    assert "rogue" in running_publishers(broken, "release.yml", outputs, gate)


@pytest.mark.parametrize("gate", ["failure", "skipped"])
def test_a_from_json_condition_needing_different_fields_from_two_jobs_is_caught(
    docs, gate
):
    """One job's field must be true and another's false, so no single true or false
    stand-in for every `fromJson` reaches the publisher."""
    broken = deepcopy(docs)
    broken["release.yml"]["jobs"]["meta"] = {
        "needs": ["route"],
        "runs-on": "ubuntu-24.04",
        "steps": [{"run": "true"}],
    }
    broken["release.yml"]["jobs"]["rogue"] = rogue_from_json(
        "${{ always() && fromJson(needs.route.outputs.val).ready"
        " && !fromJson(needs.meta.outputs.val).ready }}",
        ["route", "meta"],
    )
    outputs = {
        **RELEASE_OUTPUTS,
        "route": {"gated": "true", "val": '{"ready": true}'},
        "meta": {"val": '{"ready": false}'},
    }
    assert "rogue" in running_publishers(broken, "release.yml", outputs, gate)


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


@pytest.mark.parametrize(
    "line",
    [
        'echo "SLOPVAC_RST_LIVE=1" >> "$GITHUB_ENV"',
        'echo   "SLOPVAC_RST_LIVE=1"   >>   "$GITHUB_ENV"',
        'echo\t"SLOPVAC_RST_LIVE=1" >> "$GITHUB_ENV"  # live RST cases',
    ],
)
def test_a_setup_write_is_read_whatever_its_spacing(line):
    match = GITHUB_FILE_WRITE.match(line)
    assert match
    assert (match["value"], match["file"]) == ("SLOPVAC_RST_LIVE=1", "ENV")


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
