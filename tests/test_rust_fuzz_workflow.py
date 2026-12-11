"""rust-fuzz.yml runs every campaign target of fuzz/budgets.toml with its own budget.

scripts/ci/fuzz_matrix.py turns budgets.toml into the matrix. These tests drive it through
its command line and GITHUB_OUTPUT, check budgets.toml against the budget table of
docs/design/0003-release-validation.md and the fuzz manifests, and run the shell steps of
the workflow with a stand-in for cargo. The spec is part 3, "Budgets and runners".
"""

from __future__ import annotations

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
FORKS = 4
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
def test_a_budget_is_its_cpu_hours_divided_by_the_forks(target):
    per_round, final = (8, 16) if target in HEAVY else (4, 8)
    entry = TARGETS[target]
    assert entry["round"] == per_round * HOUR // FORKS
    assert entry["final"] == final * HOUR // FORKS
    # The nightly schedule keeps the 5 minutes it ran before the campaign.
    assert entry["nightly"] == 300


@pytest.mark.parametrize("target", sorted(HEAVY | OTHER))
def test_the_extraction_targets_wait_past_their_30_second_deadline(target):
    assert TARGETS[target].get("timeout", 10) == (40 if target in EXTRACTION else 10)


def test_the_longest_final_budget_leaves_room_for_the_build():
    longest = max(entry["final"] for entry in TARGETS.values())
    assert longest <= 4 * HOUR
    assert int(JOBS["fuzz"]["timeout-minutes"]) * 60 > longest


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
    assert all(e["seconds"] == 300 and e["fork"] == "" for e in entries.values())


@pytest.mark.parametrize("profile", ["round", "final"])
def test_a_campaign_profile_takes_each_targets_own_seconds(tmp_path, profile):
    entries = matrix(plan(tmp_path, FUZZ_PROFILE=profile, FUZZ_FORK="4"))
    for target, entry in entries.items():
        assert entry["seconds"] == TARGETS[target][profile]
        assert entry["fork"] == "4"


def test_a_crate_local_target_keeps_its_directory_and_binary(tmp_path):
    entry = matrix(plan(tmp_path))["comments_extract"]
    assert entry["dir"] == "crates/slopvac-comments/fuzz"
    assert entry["bin"] == "extract"


def test_the_seconds_input_overrides_every_budget(tmp_path):
    entries = matrix(plan(tmp_path, FUZZ_PROFILE="round", FUZZ_SECONDS="45"))
    assert {e["seconds"] for e in entries.values()} == {45}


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
        ({"FUZZ_SECONDS": "0"}, "seconds must be a positive integer"),
        ({"FUZZ_SECONDS": "5m"}, "seconds must be a positive integer"),
        ({"FUZZ_FORK": "0"}, "fork must be an integer from 1 to 16"),
        ({"FUZZ_FORK": "4; id"}, "fork must be an integer from 1 to 16"),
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


def test_the_dispatch_inputs_are_profile_fork_and_seconds():
    inputs = DOC["on"]["workflow_dispatch"]["inputs"]
    assert inputs["profile"]["options"] == ["nightly", "round", "final"]
    assert inputs["profile"]["default"] == "nightly"
    assert inputs["fork"]["default"] == ""
    # Empty, so that the profile decides unless a manual run of the old form sets it.
    assert inputs["seconds"]["default"] == ""


def test_the_schedule_plans_the_nightly_profile_without_fork():
    env = JOBS["plan"]["steps"][-1]["env"]
    scheduled = {"inputs.profile": None, "inputs.fork": None, "inputs.seconds": None}
    assert render(env["FUZZ_PROFILE"], scheduled) == "nightly"
    assert render(env["FUZZ_FORK"], scheduled) == ""
    assert render(env["FUZZ_SECONDS"], scheduled) == ""


def test_the_fuzz_matrix_comes_from_the_plan_job():
    assert JOBS["fuzz"]["needs"] == "plan"
    assert "needs.plan.outputs.matrix" in JOBS["fuzz"]["strategy"]["matrix"]
    assert JOBS["fuzz"]["timeout-minutes"] == "360"


def step(job: str, name: str) -> dict:
    return next(s for s in JOBS[job]["steps"] if s.get("name") == name)


def test_the_upload_keeps_every_attempts_artifacts_for_90_days():
    upload = step("fuzz", "Upload crash, timeout and OOM inputs")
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


def fuzz_args(tmp_path: Path, fake_cargo: Path, fork: str, timeout: str) -> list[str]:
    args = tmp_path / "args"
    run_step(
        step("fuzz", "Fuzz")["run"],
        {
            "PATH": f"{fake_cargo}:{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "NIGHTLY": "nightly-x",
            "FUZZ_DIR": "crates/slopvac-comments/fuzz",
            "TARGET": "extract",
            "SECONDS_PER_TARGET": "3600",
            "TIMEOUT": timeout,
            "FORK": fork,
        },
    )
    return args.read_text().splitlines()


def test_the_fuzz_step_caps_memory_and_time(tmp_path, fake_cargo):
    args = fuzz_args(tmp_path, fake_cargo, fork="", timeout="40")
    assert args[:6] == [
        "+nightly-x",
        "fuzz",
        "run",
        "--fuzz-dir",
        "crates/slopvac-comments/fuzz",
        "extract",
    ]
    flags = args[args.index("--") + 1 :]
    assert flags == [
        "-max_total_time=3600",
        "-rss_limit_mb=2048",
        "-malloc_limit_mb=2048",
        "-timeout=40",
    ]


def test_fork_mode_never_ignores_a_crash_timeout_or_oom(tmp_path, fake_cargo):
    flags = fuzz_args(tmp_path, fake_cargo, fork="4", timeout="10")
    for flag in (
        "-fork=4",
        "-ignore_crashes=0",
        "-ignore_timeouts=0",
        "-ignore_ooms=0",
    ):
        assert flag in flags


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
