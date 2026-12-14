"""rust-fuzz.yml runs every campaign target of fuzz/budgets.toml with its own budget.

scripts/ci/fuzz_matrix.py turns budgets.toml into the matrix. These tests drive it through
its command line and GITHUB_OUTPUT, check budgets.toml against the budget table of
docs/design/0003-release-validation.md and the fuzz manifests, and run the shell steps of
the workflow with a stand-in for cargo. The spec is part 3, "Budgets and runners".
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate, render, run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "rust-fuzz.yml"
SCRIPT = ROOT / "scripts" / "ci" / "fuzz_matrix.py"
WORKERS = ROOT / "scripts" / "ci" / "fuzz_workers.py"
BUDGETS = ROOT / "fuzz" / "budgets.toml"
SEEDS = ROOT / "fuzz" / "seeds"
# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
DOC = yaml.load(WORKFLOW.read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
JOBS = DOC["jobs"]
TARGETS = tomllib.loads(BUDGETS.read_text(encoding="utf-8"))["targets"]

# The spec's budget table: 8 heavy targets and 13 others, the 16 new ones included.
HEAVY = {
    "lint_document",
    "fix_document",
    "lsp_wire",
    "lsp_session",
    "office_extract",
    "diagram_extract",
    "config_extends",
    "plugin_frame",
}
OTHER = {
    "parse_document",
    "frontmatter_spans",
    "config_load",
    "frontmatter_spans_parse",
    "comments_extract",
    "pack_load",
    "lockfile",
    "plugin_index",
    "trust_store",
    "extract_reply",
    "terms_import",
    "migrate_inputs",
    "claims_compare",
}
EXTRACTION = {"office_extract", "diagram_extract", "extract_reply"}
WORKER_COUNT = 4
HOUR = 3600
FUZZ_DIRS = ("fuzz", "crates/frontmatter-spans/fuzz", "crates/slopvac-comments/fuzz")


def plan(tmp_path: Path, root: Path = ROOT, **env: str) -> dict[str, str]:
    """Run the planner with `env` and return its GITHUB_OUTPUT values."""
    output = tmp_path / "output"
    output.write_text("")
    summary = tmp_path / "summary.md"
    run = subprocess.run(
        [sys.executable, str(SCRIPT), "--root", str(root)],
        env={
            "PATH": os.environ["PATH"],
            "GITHUB_OUTPUT": str(output),
            "GITHUB_STEP_SUMMARY": str(summary),
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
    )
    assert run.returncode == 0, run.stderr
    values = dict(line.split("=", 1) for line in output.read_text().splitlines() if line)
    values["summary"] = summary.read_text()
    return values


def matrix(values: dict[str, str]) -> dict[str, dict[str, object]]:
    return {entry["id"]: entry for entry in json.loads(values["matrix"])["include"]}


def declared_bins(fuzz_dir: str) -> set[str]:
    manifest = tomllib.loads((ROOT / fuzz_dir / "Cargo.toml").read_text())
    return {b["name"] for b in manifest.get("bin", [])}


# ---- budgets.toml ----


def test_budgets_list_every_campaign_target_of_the_spec():
    assert set(TARGETS) == HEAVY | OTHER
    assert len(HEAVY) == 8
    assert len(OTHER) == 13


@pytest.mark.parametrize("target", sorted(HEAVY | OTHER))
def test_a_budget_is_its_cpu_hours_divided_by_the_workers(target):
    per_round, final = (8, 16) if target in HEAVY else (4, 8)
    entry = TARGETS[target]
    assert entry["round"] == per_round * HOUR // WORKER_COUNT
    assert entry["final"] == final * HOUR // WORKER_COUNT
    # The nightly schedule keeps the 5 minutes it ran before the campaign.
    assert entry["nightly"] == 300


@pytest.mark.parametrize("target", sorted(HEAVY | OTHER))
def test_the_extraction_targets_wait_past_their_30_second_deadline(target):
    assert TARGETS[target].get("timeout", 10) == (40 if target in EXTRACTION else 10)


def test_the_seconds_cap_is_the_job_limit_less_the_build_and_the_grace():
    spec = importlib.util.spec_from_file_location("fuzz_matrix", SCRIPT)
    assert spec is not None and spec.loader is not None
    fuzz_matrix = importlib.util.module_from_spec(spec)
    # A dataclass looks its module up in sys.modules while the module runs.
    sys.modules["fuzz_matrix"] = fuzz_matrix
    try:
        spec.loader.exec_module(fuzz_matrix)
    finally:
        del sys.modules["fuzz_matrix"]
    job = int(JOBS["fuzz"]["timeout-minutes"]) * 60
    assert job == fuzz_matrix.JOB_SECONDS == 21600
    assert (
        fuzz_matrix.MAX_SECONDS
        == job - fuzz_matrix.BUILD_SECONDS - fuzz_matrix.GRACE_SECONDS
    )
    assert fuzz_matrix.MAX_SECONDS == 17400
    longest = max(entry["final"] for entry in TARGETS.values())
    assert longest <= fuzz_matrix.MAX_SECONDS


def test_every_fuzz_binary_has_a_budget():
    budgeted = {(e["dir"], e.get("bin", t)) for t, e in TARGETS.items()}
    for fuzz_dir in FUZZ_DIRS:
        for name in declared_bins(fuzz_dir):
            assert (fuzz_dir, name) in budgeted, f"{fuzz_dir}: {name} has no budget"


def test_every_seed_directory_belongs_to_a_target():
    for path in SEEDS.iterdir():
        if path.is_dir():
            assert path.name in TARGETS, path
            assert any(path.iterdir()), f"{path} is empty"


@pytest.mark.parametrize("target", ["lint_document", "fix_document"])
def test_the_engine_targets_have_a_small_seed_set(target):
    seeds = [p for p in (SEEDS / target).iterdir() if p.is_file()]
    assert 10 <= len(seeds) <= 50
    assert all(p.stat().st_size <= 16 * 1024 for p in seeds)


def test_fuzz_corpus_stays_ignored_and_the_seeds_are_tracked():
    ignored = subprocess.run(
        ["git", "check-ignore", "-q", "fuzz/corpus/lint_document/x"],
        cwd=ROOT,
        check=False,
    )
    assert ignored.returncode == 0
    tracked = subprocess.run(
        ["git", "check-ignore", "-q", "fuzz/seeds/lint_document/x"],
        cwd=ROOT,
        check=False,
    )
    assert tracked.returncode == 1


# ---- the planner ----


def test_the_nightly_plan_runs_each_existing_target_for_its_nightly_seconds(tmp_path):
    values = plan(tmp_path)
    entries = matrix(values)
    assert values["profile"] == "nightly"
    assert set(entries) == {
        t for t, e in TARGETS.items() if e.get("bin", t) in declared_bins(e["dir"])
    }
    assert {"lint_document", "fix_document", "comments_extract"} <= set(entries)
    assert all(e["seconds"] == 300 and e["workers"] == 1 for e in entries.values())
    assert all(e["grace"] == 600 for e in entries.values())


@pytest.mark.parametrize("profile", ["round", "final"])
def test_a_campaign_profile_takes_each_targets_own_seconds(tmp_path, profile):
    entries = matrix(plan(tmp_path, FUZZ_PROFILE=profile))
    for target, entry in entries.items():
        assert entry["seconds"] == TARGETS[target][profile]
        assert entry["workers"] == WORKER_COUNT


def test_a_crate_local_target_keeps_its_directory_and_binary(tmp_path):
    entry = matrix(plan(tmp_path))["comments_extract"]
    assert entry["dir"] == "crates/slopvac-comments/fuzz"
    assert entry["bin"] == "extract"


def test_a_nightly_run_takes_the_seconds_and_workers_overrides(tmp_path):
    values = plan(tmp_path, FUZZ_SECONDS="0120", FUZZ_WORKERS="2")
    entries = matrix(values)
    assert {e["seconds"] for e in entries.values()} == {120}
    assert {e["workers"] for e in entries.values()} == {2}
    # The validated integers go out as JSON numbers, never as the raw input text.
    assert '"seconds":120' in values["matrix"]
    assert '"workers":2' in values["matrix"]


def fake_root(tmp_path: Path, bins: list[str]) -> Path:
    root = tmp_path / "root"
    (root / "fuzz").mkdir(parents=True)
    shutil.copy(BUDGETS, root / "fuzz" / "budgets.toml")
    manifest = "".join(f'[[bin]]\nname = "{b}"\npath = "x.rs"\n\n' for b in bins)
    (root / "fuzz" / "Cargo.toml").write_text(manifest)
    return root


def test_a_target_with_no_binary_is_skipped_and_named_in_the_summary(tmp_path):
    values = plan(tmp_path, fake_root(tmp_path, ["lint_document"]), FUZZ_PROFILE="round")
    assert set(matrix(values)) == {"lint_document"}
    missing = set(values["missing"].split())
    assert missing == set(TARGETS) - {"lint_document"}
    assert "`fix_document`" in values["summary"]
    assert "The `campaign` job fails this run" in values["summary"]


@pytest.mark.parametrize(
    ("env", "message"),
    [
        ({"FUZZ_PROFILE": "weekly"}, "profile must be one of"),
        ({"FUZZ_SECONDS": "5m"}, "seconds must be ASCII digits"),
        ({"FUZZ_SECONDS": "1e3"}, "seconds must be ASCII digits"),
        ({"FUZZ_SECONDS": "-60"}, "seconds must be ASCII digits"),
        ({"FUZZ_SECONDS": " 60"}, "seconds must be ASCII digits"),
        ({"FUZZ_SECONDS": "\u0664\u0660\u0660"}, "seconds must be ASCII digits"),
        ({"FUZZ_SECONDS": "59"}, "seconds must be from 60 to 17400"),
        ({"FUZZ_SECONDS": "17401"}, "seconds must be from 60 to 17400"),
        ({"FUZZ_SECONDS": "99999999999"}, "seconds must be from 60 to 17400"),
        ({"FUZZ_WORKERS": "\u0664"}, "workers must be ASCII digits"),
        ({"FUZZ_WORKERS": "4; id"}, "workers must be ASCII digits"),
        ({"FUZZ_WORKERS": "0"}, "workers must be from 1 to 4"),
        ({"FUZZ_WORKERS": "5"}, "workers must be from 1 to 4"),
        (
            {"FUZZ_PROFILE": "round", "FUZZ_SECONDS": "60"},
            "a round run takes the seconds of budgets.toml and 4 workers",
        ),
        (
            {"FUZZ_PROFILE": "final", "FUZZ_SECONDS": "1"},
            "a final run takes the seconds of budgets.toml and 4 workers",
        ),
        (
            {"FUZZ_PROFILE": "final", "FUZZ_WORKERS": "4"},
            "a final run takes the seconds of budgets.toml and 4 workers",
        ),
    ],
)
def test_a_bad_input_fails_the_plan(tmp_path, env, message):
    run = subprocess.run(
        [sys.executable, str(SCRIPT)],
        env={"PATH": os.environ["PATH"], "GITHUB_OUTPUT": str(tmp_path / "o"), **env},
        capture_output=True,
        text=True,
        check=False,
    )
    assert run.returncode == 1
    assert message in run.stderr


@pytest.mark.parametrize(
    ("entry", "message"),
    [
        ('dir = "fuzz"\nnightly = 59\nround = 60\nfinal = 60', "nightly must be from 60"),
        (
            'dir = "fuzz"\nnightly = 60\nround = 60\nfinal = 17401',
            "final must be from 60",
        ),
        ('dir = "../elsewhere"\nnightly = 1\nround = 1\nfinal = 1', "dir is not"),
        ('dir = "fuzz"\nnightly = 1\nround = 1', "final must be a positive"),
        ('dir = "fuzz"\nnightly = 1\nround = 1\nfinal = 1\nforks = 4', "unknown keys"),
        ('dir = "fuzz"\nbin = "a b"\nnightly = 1\nround = 1\nfinal = 1', "bin is not"),
    ],
)
def test_a_bad_budget_entry_fails_the_plan(tmp_path, entry, message):
    root = tmp_path / "root"
    (root / "fuzz").mkdir(parents=True)
    (root / "fuzz" / "budgets.toml").write_text(f"[targets.t]\n{entry}\n")
    run = subprocess.run(
        [sys.executable, str(SCRIPT), "--root", str(root)],
        env={"PATH": os.environ["PATH"], "GITHUB_OUTPUT": str(tmp_path / "o")},
        capture_output=True,
        text=True,
        check=False,
    )
    assert run.returncode == 1
    assert message in run.stderr


# ---- the workflow ----


def test_the_dispatch_inputs_are_profile_workers_and_seconds():
    inputs = DOC["on"]["workflow_dispatch"]["inputs"]
    assert inputs["profile"]["options"] == ["nightly", "round", "final"]
    assert inputs["profile"]["default"] == "nightly"
    assert inputs["workers"]["default"] == ""
    assert "fork" not in inputs
    # Empty, so that the profile decides unless a manual run of the old form sets it.
    assert inputs["seconds"]["default"] == ""


def test_the_schedule_plans_the_nightly_profile_with_no_override():
    env = JOBS["plan"]["steps"][-1]["env"]
    scheduled = {"inputs.profile": None, "inputs.workers": None, "inputs.seconds": None}
    assert render(env["FUZZ_PROFILE"], scheduled) == "nightly"
    assert render(env["FUZZ_WORKERS"], scheduled) == ""
    assert render(env["FUZZ_SECONDS"], scheduled) == ""


def test_the_fuzz_matrix_comes_from_the_plan_job():
    assert JOBS["fuzz"]["needs"] == "plan"
    assert "needs.plan.outputs.matrix" in JOBS["fuzz"]["strategy"]["matrix"]
    assert JOBS["fuzz"]["timeout-minutes"] == "360"


def step(job: str, name: str) -> dict:
    return next(s for s in JOBS[job]["steps"] if s.get("name") == name)


def test_every_cargo_fuzz_call_passes_the_host_triple():
    steps = JOBS["fuzz"]["steps"]
    names = [s.get("name") for s in steps]
    host = step("fuzz", "Read the host triple")
    assert host["id"] == "host"
    assert names.index("Read the host triple") < names.index("Build the target")
    assert 'rustc "+$NIGHTLY" -vV' in host["run"]
    calls = [
        s
        for s in steps
        if "fuzz build" in s.get("run", "") or "fuzz run" in s.get("run", "")
    ]
    assert len(calls) == 3
    for call in calls:
        assert '--target "$HOST_TRIPLE"' in call["run"], call["name"]
        assert call["env"]["HOST_TRIPLE"] == "${{ steps.host.outputs.triple }}"


def run_host_step(tmp_path: Path, rustc_output: str) -> subprocess.CompletedProcess:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    rustc = bin_dir / "rustc"
    rustc.write_text(f"#!/usr/bin/env bash\nprintf '%s' '{rustc_output}'\n")
    rustc.chmod(0o755)
    out = tmp_path / "out"
    out.write_text("")
    return subprocess.run(
        ["bash", "-c", step("fuzz", "Read the host triple")["run"]],
        env={
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "NIGHTLY": "nightly-x",
            "GITHUB_OUTPUT": str(out),
        },
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_host_step_writes_the_triple_of_the_rustc_host_line(tmp_path):
    run = run_host_step(
        tmp_path, "rustc 1.0\nhost: x86_64-unknown-linux-gnu\nrelease: 1.0\n"
    )
    assert run.returncode == 0, run.stderr
    assert (tmp_path / "out").read_text() == "triple=x86_64-unknown-linux-gnu\n"


def test_the_host_step_fails_on_an_empty_host_line(tmp_path):
    run = run_host_step(tmp_path, "rustc 1.0\nhost: \n")
    assert run.returncode == 1
    assert (tmp_path / "out").read_text() == ""


def test_the_upload_keeps_every_attempts_artifacts_for_90_days():
    upload = step("fuzz", "Upload the worker artifacts and logs")
    assert upload["if"] == "always()"
    assert evaluate(upload["if"], {}, status="failure")
    assert "github.run_attempt" in upload["with"]["name"]
    assert upload["with"]["retention-days"] == "90"
    assert upload["with"]["path"] == "${{ matrix.dir }}/artifacts/${{ matrix.bin }}"


@pytest.fixture
def fake_cargo(tmp_path: Path) -> Path:
    """A `cargo` that records its arguments, one per line."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    cargo = bin_dir / "cargo"
    cargo.write_text('#!/usr/bin/env bash\nprintf "%s\\n" "$@" > "$CARGO_ARGS"\n')
    cargo.chmod(0o755)
    return bin_dir


def run_step(script: str, env: dict[str, str], cwd: Path = ROOT) -> None:
    subprocess.run(["bash", "-c", script], env=env, cwd=cwd, check=True)


def fuzz_args(tmp_path: Path, fake_cargo: Path, workers: str, timeout: str) -> list[str]:
    args = tmp_path / "args"
    run_step(
        step("fuzz", "Fuzz")["run"],
        {
            "PATH": f"{fake_cargo}:{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "NIGHTLY": "nightly-x",
            "HOST_TRIPLE": "x86_64-unknown-linux-gnu",
            "FUZZ_DIR": str(tmp_path / "crates" / "slopvac-comments" / "fuzz"),
            "TARGET": "extract",
            "SECONDS_PER_TARGET": "3600",
            "TIMEOUT": timeout,
            "WORKERS": workers,
            "GRACE": "600",
        },
    )
    return args.read_text().splitlines()


def test_the_fuzz_step_runs_each_worker_with_caps_and_its_own_prefix(
    tmp_path, fake_cargo
):
    fuzz_dir = tmp_path / "crates" / "slopvac-comments" / "fuzz"
    args = fuzz_args(tmp_path, fake_cargo, workers="1", timeout="40")
    assert args[:9] == [
        "+nightly-x",
        "fuzz",
        "run",
        "--target",
        "x86_64-unknown-linux-gnu",
        "--fuzz-dir",
        str(fuzz_dir),
        "extract",
        str(fuzz_dir / "corpus" / "extract"),
    ]
    flags = args[args.index("--") + 1 :]
    assert flags == [
        "-rss_limit_mb=2048",
        "-malloc_limit_mb=2048",
        "-timeout=40",
        f"-artifact_prefix={fuzz_dir / 'artifacts' / 'extract' / 'w1'}/",
        "-max_total_time=3600",
    ]
    assert (fuzz_dir / "artifacts" / "extract" / "logs" / "w1.log").is_file()
    assert not any("-fork" in a for a in args)


# ---- the worker runner ----

# A fake libFuzzer worker. It reads its prefix from -artifact_prefix= and acts on the
# FAKE_<N> variable of its worker number: `ok`, `fail`, `crash` (write a crash- file and
# exit 0), `leak` (the same with leak-), `slow` (write a slow-unit- file) or `hang`.
FAKE_WORKER = """
import os, sys, time
prefix = next(a.split("=", 1)[1] for a in sys.argv if a.startswith("-artifact_prefix="))
number = os.path.basename(prefix.rstrip("/"))[1:]
with open(os.environ["PIDS"], "a") as f:
    f.write(f"{os.getpid()}\\n")
action = os.environ.get(f"FAKE_{number}", "ok")
print("worker", number, action, sys.argv[1:])
if action in ("crash", "leak", "slow"):
    name = {"crash": "crash-1", "leak": "leak-1", "slow": "slow-unit-1"}[action]
    open(os.path.join(prefix, name), "w").write("x")
if action == "hang":
    time.sleep(600)
sys.exit(3 if action == "fail" else 0)
"""


def run_workers(tmp_path: Path, workers: str = "4", seconds: str = "1", **actions: str):
    script = tmp_path / "worker.py"
    script.write_text(FAKE_WORKER)
    env = {"PATH": os.environ["PATH"], "PIDS": str(tmp_path / "pids"), **actions}
    run = subprocess.run(
        [
            sys.executable,
            str(WORKERS),
            "--workers",
            workers,
            "--seconds",
            seconds,
            "--grace",
            "1",
            "--artifacts",
            str(tmp_path / "artifacts"),
            "--logs",
            str(tmp_path / "logs"),
            "--",
            sys.executable,
            str(script),
            "-timeout=10",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    return run


def test_four_clean_workers_pass_with_a_prefix_and_log_each(tmp_path):
    run = run_workers(tmp_path, FAKE_3="slow")
    assert run.returncode == 0, run.stderr
    for n in range(1, 5):
        assert (tmp_path / "artifacts" / f"w{n}").is_dir()
        log = (tmp_path / "logs" / f"w{n}.log").read_text()
        assert f"-artifact_prefix={tmp_path / 'artifacts' / f'w{n}'}/" in log
        assert "-max_total_time=1" in log


@pytest.mark.parametrize(
    ("action", "message"),
    [
        ("fail", "exited 3"),
        ("crash", "crash-1"),
        ("leak", "leak-1"),
    ],
)
def test_one_failing_worker_fails_the_run(tmp_path, action, message):
    run = run_workers(tmp_path, FAKE_2=action)
    assert run.returncode == 1
    assert f"worker 2 (log {tmp_path / 'logs' / 'w2.log'})" in run.stderr
    assert message in run.stderr
    assert "worker 1 " not in run.stderr


def test_a_worker_past_the_deadline_is_killed_and_fails_the_run(tmp_path):
    run = run_workers(tmp_path, FAKE_4="hang")
    assert run.returncode == 1
    assert "worker 4 (log" in run.stderr
    assert "was killed" in run.stderr
    for pid in (tmp_path / "pids").read_text().split():
        with pytest.raises(ProcessLookupError):
            os.kill(int(pid), 0)


@pytest.mark.parametrize(
    ("workers", "seconds", "message"),
    [
        ("\u0664", "1", "workers must be ASCII digits"),
        ("", "1", "workers must be ASCII digits"),
        ("5", "1", "workers must be from 1 to 4"),
        ("1", "1e3", "seconds must be ASCII digits"),
        ("1", "", "seconds must be ASCII digits"),
    ],
)
def test_the_runner_refuses_a_count_that_is_not_ascii_digits(
    tmp_path, workers, seconds, message
):
    run = run_workers(tmp_path, workers=workers, seconds=seconds)
    assert run.returncode == 2
    assert message in run.stderr


def test_the_seed_step_copies_the_committed_seeds_into_the_corpus(tmp_path):
    root = tmp_path / "repo"
    shutil.copytree(SEEDS / "lint_document", root / "fuzz" / "seeds" / "lint_document")
    run_step(
        step("fuzz", "Seed the corpus")["run"],
        {
            "PATH": os.environ["PATH"],
            "FUZZ_DIR": "fuzz",
            "TARGET": "lint_document",
            "TARGET_ID": "lint_document",
        },
        cwd=root,
    )
    copied = {p.name for p in (root / "fuzz" / "corpus" / "lint_document").iterdir()}
    assert copied == {p.name for p in (SEEDS / "lint_document").iterdir()}


def test_a_target_without_seeds_starts_from_an_empty_corpus(tmp_path):
    run_step(
        step("fuzz", "Seed the corpus")["run"],
        {
            "PATH": os.environ["PATH"],
            "FUZZ_DIR": "d",
            "TARGET": "parse",
            "TARGET_ID": "none",
        },
        cwd=tmp_path,
    )
    assert (tmp_path / "d" / "corpus" / "parse").is_dir()


def campaign(plan_result: str, profile: str, missing: str) -> int:
    script = step("campaign", "Check that no campaign target was skipped")["run"]
    env = {
        "PATH": os.environ["PATH"],
        "PLAN_RESULT": plan_result,
        "PROFILE": profile,
        "MISSING": missing,
    }
    return subprocess.run(["bash", "-c", script], env=env, check=False).returncode


@pytest.mark.parametrize(
    ("plan_result", "profile", "missing", "code"),
    [
        ("success", "round", "", 0),
        ("success", "final", "", 0),
        ("success", "nightly", "lsp_wire", 0),
        ("success", "round", "lsp_wire", 1),
        ("success", "final", "lsp_wire pack_load", 1),
        ("failure", "round", "", 1),
        ("skipped", "nightly", "", 1),
    ],
)
def test_a_round_fails_unless_every_campaign_target_ran(
    plan_result, profile, missing, code
):
    assert campaign(plan_result, profile, missing) == code


def test_the_campaign_job_runs_after_any_fuzz_result():
    ran = run_jobs(JOBS, {}, {"plan": {}}, fail=frozenset({"fuzz"}))
    assert "campaign" in ran
