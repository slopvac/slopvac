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
WORKFLOW = ROOT / ".github" / "workflows" / "rust-fuzz.yml"
SCRIPT = ROOT / "scripts" / "ci" / "fuzz_matrix.py"
WORKERS = ROOT / "scripts" / "ci" / "fuzz_workers.py"
BUDGETS = ROOT / "fuzz" / "budgets.toml"
SEEDS = ROOT / "fuzz" / "seeds"
# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
DOC = yaml.load(WORKFLOW.read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
JOBS = DOC["jobs"]
TARGETS = tomllib.loads(BUDGETS.read_text(encoding="utf-8"))["targets"]

# The spec's budget table: 7 heavy targets and 11 others. config_extends, extract_reply and
# claims_compare moved to proptest (slopvac-8l4.23.186) and keep their seeds as replayed inputs.
# The `fuzz-campaign-roster` pre-commit hook runs the roster tests of this table offline.
HEAVY = {
    "lint_document",
    "fix_document",
    "lsp_wire",
    "lsp_session",
    "office_extract",
    "diagram_extract",
    "plugin_frame",
}
OTHER = {
    "parse_document",
    "config_load",
    "frontmatter_spans_parse",
    "comments_extract",
    "pack_load",
    "lockfile",
    "plugin_index",
    "trust_store",
    "terms_import",
    "term_pattern_work",
    "migrate_inputs",
}
EXTRACTION = {"office_extract", "diagram_extract"}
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
    assert len(HEAVY) == 7
    assert len(OTHER) == 11


@pytest.mark.parametrize("target", sorted(HEAVY | OTHER))
def test_a_budget_is_its_cpu_hours_divided_by_the_workers(target):
    per_round, final = (8, 16) if target in HEAVY else (4, 8)
    entry = TARGETS[target]
    assert entry["round"] == per_round * HOUR // WORKER_COUNT
    assert entry["final"] == final * HOUR // WORKER_COUNT
    # The nightly schedule keeps the 5 minutes it ran before the campaign.
    assert entry["nightly"] == 300


LSP = {"lsp_wire", "lsp_session"}


@pytest.mark.parametrize("target", sorted((HEAVY | OTHER) - LSP))
def test_the_extraction_targets_wait_past_their_30_second_deadline(target):
    assert TARGETS[target].get("timeout", 10) == (40 if target in EXTRACTION else 10)


@pytest.mark.parametrize("target", sorted(LSP))
def test_the_lsp_targets_wait_past_the_servers_own_waits(target):
    # Both call run_case; the 30 second timeout covers the whole callback, the main-loop lints
    # before the last answer and then SERVE_DEADLINE (12 s) in fuzz/src/lsp.rs.
    assert TARGETS[target].get("timeout", 10) == 30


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


# Targets that proptest replaced: fuzz/src/cases.rs replays their seeds and mutates them.
REPLAYED = {"config_extends", "extract_reply", "claims_compare"}


def test_every_seed_directory_belongs_to_a_target():
    for path in SEEDS.iterdir():
        if path.is_dir():
            assert path.name in TARGETS or path.name in REPLAYED, path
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


def test_the_fuzz_matrix_leaves_hosted_runners_for_pull_request_ci():
    # The org runs at most 20 hosted jobs at once; one full run held 19 of them. A campaign
    # takes no more than 4.
    assert JOBS["fuzz"]["strategy"]["max-parallel"] == "4"


def test_the_fuzz_jobs_of_one_directory_share_one_cargo_cache():
    # Every target of a directory compiles the same dependencies. The 20 per-target caches
    # used 7.7 GB of the repository's 10 GB cache limit.
    cache = step("fuzz", "Cache cargo artifacts")["with"]
    assert cache["workspaces"] == "${{ matrix.dir }}"
    assert cache["key"] == "fuzz-${{ matrix.dir }}"


def test_the_plan_job_runs_the_fuzz_crate_unit_tests_before_any_fuzz_job():
    # Every fuzz job needs the plan job, so a failing unit test stops the whole run.
    steps = JOBS["plan"]["steps"]
    runs = [s.get("run") for s in steps]
    command = "cargo test --locked --manifest-path fuzz/Cargo.toml --lib"
    assert runs.count(command) == 1
    # The pinned toolchain of rust-toolchain.toml, not a floating channel.
    assert "bash scripts/ci/install-rust-toolchain.sh" in runs
    assert not any("stable" in (r or "") for r in runs)
    assert runs.index(command) < runs.index("python3 scripts/ci/fuzz_matrix.py")
    assert JOBS["fuzz"]["needs"] == "plan"
    assert "continue-on-error" not in steps[runs.index(command)]


def step(job: str, name: str) -> dict[str, Any]:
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
    assert len(calls) == 4
    for call in calls:
        assert '--target "$HOST_TRIPLE"' in call["run"], call["name"]
        assert call["env"]["HOST_TRIPLE"] == "${{ steps.host.outputs.triple }}"


def test_fuzz_step_passes_no_max_len():
    # Without -max_len, libFuzzer limits a unit to the largest seed or corpus file, clamped to
    # 4 KiB through 1 MiB. SERVE_DEADLINE in fuzz/src/lsp.rs assumes a unit that small: the
    # decode before the close takes milliseconds. A larger -max_len needs that bound re-derived.
    assert "-max_len" not in step("fuzz", "Fuzz")["run"]


def test_the_lsp_wire_corpus_steps_run_after_the_fuzz_step_of_lsp_wire_alone(tmp_path):
    names = [s.get("name") for s in JOBS["fuzz"]["steps"]]
    minimise = step("fuzz", "Minimise the lsp_wire corpus")
    upload = step("fuzz", "Upload the minimised lsp_wire corpus")
    assert names.index("Fuzz") < names.index(minimise["name"]) < names.index(upload["name"])
    entry = matrix(plan(tmp_path))["lsp_wire"]
    others = [e for e in matrix(plan(tmp_path)).values() if e["id"] != "lsp_wire"]
    for each in (minimise, upload):
        assert evaluate(each["if"], {"matrix.id": entry["id"]})
        assert not any(evaluate(each["if"], {"matrix.id": e["id"]}) for e in others)
    # No status function: a failed minimise step skips the upload.
    assert not re.search(r"\b(?:always|failure|cancelled)\(\)", upload["if"])
    assert "github.run_attempt" in upload["with"]["name"]
    assert upload["with"]["retention-days"] == "90"
    assert upload["with"]["if-no-files-found"] == "error"


# cargo-fuzz 0.13.2, src/project.rs: `exec_fuzz` passes the arguments after `--`, then the
# corpus directories, and fails when the fuzz binary fails. `exec_cmin` merges into a
# temporary directory and, when the merge child fails, prints the status and exits 0 with the
# corpus as it was.
FAKE_CARGO = r'''#!/usr/bin/env python3
import os, shutil, subprocess, sys, tempfile
args = sys.argv[1:]
split = args.index("--") if "--" in args else len(args)
head, libfuzzer = args[:split], args[split + 1:]
assert head[0].startswith("+") and head[1] == "fuzz", head
options = {"--target": None, "--fuzz-dir": "fuzz"}
positional = []
rest = iter(head[3:])
for arg in rest:
    if arg in options:
        options[arg] = next(rest)
    else:
        assert not arg.startswith("-"), arg
        positional.append(arg)
target, dirs = positional[0], positional[1:]
child = [os.environ["FAKE_FUZZ_BINARY"], "-artifact_prefix=artifacts/", *libfuzzer]
if head[2] == "run":
    status = subprocess.run([*child, *dirs]).returncode
    if status != 0:
        sys.exit(f"Error: Fuzz target exited with exit status: {status}")
elif head[2] == "cmin":
    corpus = dirs[0] if dirs else os.path.join(options["--fuzz-dir"], "corpus", target)
    tmp = tempfile.mkdtemp(dir=options["--fuzz-dir"])
    out = os.path.join(tmp, "corpus")
    os.mkdir(out)
    status = subprocess.run([*child, "-merge=1", out, corpus]).returncode
    if status == 0:
        os.rename(corpus, os.path.join(tmp, "old"))
        os.rename(out, corpus)
    else:
        print(f"Failed to minimize corpus: exit status: {status}")
    shutil.rmtree(tmp, ignore_errors=True)
else:
    sys.exit(f"unexpected subcommand {head[2]}")
'''

# The merge child: records its arguments, exits MERGE_EXIT when set, and otherwise keeps the
# inputs named keep-* of the later directories in the first one, as -merge=1 does. It prints
# the outer merge log of libfuzzer-sys 0.4.13: `CrashResistantMerge` (FuzzerMerge.cpp) reruns
# a failed inner merge process without the input that failed it, one attempt per such input,
# and `Merge` (FuzzerDriver.cpp) then writes the inputs that survived and exits 0. An input
# named fail-inner-* fails the inner process once.
FAKE_FUZZ_BINARY = """#!/usr/bin/env bash
printf '%s\\n' "$@" > "$FAKE_LOG"
[ "${MERGE_EXIT:-0}" -eq 0 ] || exit "$MERGE_EXIT"
dirs=()
for a in "$@"; do case $a in -*) ;; *) dirs+=("$a") ;; esac; done
attempt=1
for d in "${dirs[@]:1}"; do
  for f in "$d"/fail-inner-*; do
    [ ! -e "$f" ] || { echo "MERGE-OUTER: attempt $attempt" >&2; attempt=$((attempt + 1)); }
  done
done
echo "MERGE-OUTER: attempt $attempt" >&2
echo "MERGE-OUTER: successful in $attempt attempt(s)" >&2
for d in "${dirs[@]:1}"; do
  for f in "$d"/keep-*; do [ ! -e "$f" ] || cp "$f" "${dirs[0]}/"; done
done
"""


def run_minimise_step(
    tmp_path: Path, inputs: list[str], **env: str
) -> tuple[subprocess.CompletedProcess[str], Path]:
    """Run the minimise step on a corpus of `inputs`; return the run and the upload path."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, text in (("cargo", FAKE_CARGO), ("lsp_wire", FAKE_FUZZ_BINARY)):
        (bin_dir / name).write_text(text)
        (bin_dir / name).chmod(0o755)
    corpus = tmp_path / "fuzz" / "corpus" / "lsp_wire"
    corpus.mkdir(parents=True)
    for name in inputs:
        (corpus / name).write_text(name)
    runner_temp = tmp_path / "runner-temp"
    runner_temp.mkdir()
    entry = matrix(plan(tmp_path))["lsp_wire"]
    minimise = step("fuzz", "Minimise the lsp_wire corpus")
    context = {
        "matrix.dir": entry["dir"],
        "matrix.bin": entry["bin"],
        "matrix.timeout": entry["timeout"],
        "steps.host.outputs.triple": "x86_64-unknown-linux-gnu",
        "runner.temp": str(runner_temp),
    }
    step_env = {k: render(v, context) for k, v in minimise.get("env", {}).items()}
    job_env = {k: render(v, context) for k, v in JOBS["fuzz"]["env"].items()}
    run = subprocess.run(
        ["bash", "-c", minimise["run"]],
        cwd=tmp_path,
        env={
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "NIGHTLY": "nightly-x",
            "RUNNER_TEMP": str(runner_temp),
            "FAKE_FUZZ_BINARY": str(bin_dir / "lsp_wire"),
            "FAKE_LOG": str(tmp_path / "child-args"),
            **job_env,
            **step_env,
            **env,
        },
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )
    upload = step("fuzz", "Upload the minimised lsp_wire corpus")
    return run, tmp_path / render(upload["with"]["path"], context)


def test_a_failed_merge_fails_the_minimise_step_and_leaves_nothing_to_upload(tmp_path):
    run, published = run_minimise_step(tmp_path, ["keep-a", "keep-b"], MERGE_EXIT="77")
    assert run.returncode != 0, run.stdout
    assert not published.exists() or not any(published.iterdir())


def test_the_minimise_step_writes_the_merged_inputs_where_the_upload_reads(tmp_path):
    run, published = run_minimise_step(tmp_path, ["keep-a", "keep-b", "dup-c"])
    assert run.returncode == 0, run.stderr
    assert sorted(p.name for p in published.iterdir()) == ["keep-a", "keep-b"]
    corpus = tmp_path / "fuzz" / "corpus" / "lsp_wire"
    assert published.resolve() != corpus.resolve()
    child = (tmp_path / "child-args").read_text().splitlines()
    assert "-merge=1" in child
    # The merge runs under the limits of the fuzz step.
    fuzz_limits = [a for a in step("fuzz", "Fuzz")["run"].split() if a.startswith("-")]
    for limit in ("-rss_limit_mb=", "-malloc_limit_mb="):
        assert [a for a in child if a.startswith(limit)] == [
            a for a in fuzz_limits if a.startswith(limit)
        ]
    timeout = matrix(plan(tmp_path))["lsp_wire"]["timeout"]
    assert f"-timeout={timeout}" in child


def test_a_merge_that_keeps_no_input_fails_the_minimise_step(tmp_path):
    run, _ = run_minimise_step(tmp_path, ["dup-a"])
    assert run.returncode != 0, run.stdout


def test_a_merge_that_skipped_an_input_fails_the_minimise_step_and_keeps_its_log(tmp_path):
    run, _ = run_minimise_step(tmp_path, ["keep-a", "fail-inner-b"])
    # A failed step skips the upload (see the routing test above).
    assert run.returncode != 0, run.stdout
    entry = matrix(plan(tmp_path))["lsp_wire"]
    artifacts = step("fuzz", "Upload the worker artifacts and logs")
    uploaded = tmp_path / render(
        artifacts["with"]["path"], {"matrix.dir": entry["dir"], "matrix.bin": entry["bin"]}
    )
    logs = [p.read_text() for p in uploaded.rglob("*") if p.is_file()]
    assert any("MERGE-OUTER: successful in 2 attempt(s)" in log for log in logs), logs


def run_host_step(tmp_path: Path, rustc_output: str) -> subprocess.CompletedProcess[str]:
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


# ---- the cli-args job ----
# The spec: part 3, "Properties and differential checks" and "Budgets and runners".

CLI_ARGS = JOBS["cli-args"]
_SNAPSHOT_SPEC = importlib.util.spec_from_file_location(
    "tree_snapshot", ROOT / "scripts" / "ci" / "tree_snapshot.py"
)
assert _SNAPSHOT_SPEC is not None and _SNAPSHOT_SPEC.loader is not None
tree_snapshot = importlib.util.module_from_spec(_SNAPSHOT_SPEC)
_SNAPSHOT_SPEC.loader.exec_module(tree_snapshot)
UPLOAD_SHA = "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9"


def cli_step(name: str) -> dict[str, Any]:
    return step("cli-args", name)


def cli_step_index(name: str) -> int:
    return [s.get("name") for s in CLI_ARGS["steps"]].index(name)


def test_the_cli_args_job_runs_in_every_run_after_the_plan():
    # No `if`: it runs on the schedule and on every dispatch, as the fuzz matrix does.
    assert set(DOC["on"]) == {"schedule", "workflow_dispatch"}
    assert "if" not in CLI_ARGS
    assert CLI_ARGS["needs"] == "plan"
    assert CLI_ARGS["runs-on"] == "ubuntu-latest"
    assert CLI_ARGS["permissions"] == {"contents": "read"}


def test_a_failed_plan_stops_the_cli_args_job_and_fails_the_campaign():
    ran = run_jobs(JOBS, {}, {"plan": {}}, fail=frozenset({"plan"}))
    assert "cli-args" not in ran
    assert "fuzz" not in ran
    assert "campaign" in ran


def test_the_proptest_step_has_a_deadline_for_the_hour_and_the_shrinking():
    # The spec's budget is 1 hour of cases; the harness bounds shrinking at 15 minutes.
    step_limit = int(cli_step("Run the cli_args proptest")["timeout-minutes"])
    assert 60 + 15 <= step_limit <= 90
    # The job leaves at least 30 minutes for the build, the snapshots and the upload.
    assert int(CLI_ARGS["timeout-minutes"]) - step_limit >= 30
    assert int(CLI_ARGS["timeout-minutes"]) <= 360


def test_the_job_installs_bubblewrap_from_the_archive_and_proves_a_sandbox():
    install = cli_step("Install bubblewrap")["run"]
    assert "apt-get install" in install
    assert "bubblewrap" in install.split()
    allow = cli_step("Allow unprivileged user namespaces for bubblewrap")["run"]
    assert "sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0" in allow
    assert "bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp" in allow
    assert "--unshare-net --unshare-pid --die-with-parent -- true" in allow
    assert cli_step_index("Allow unprivileged user namespaces for bubblewrap") < (
        cli_step_index("Run the cli_args proptest")
    )


def test_the_job_builds_with_the_pinned_toolchain():
    assert (
        cli_step("Install the pinned toolchain")["run"]
        == "bash scripts/ci/install-rust-toolchain.sh"
    )
    assert not any("dtolnay" in s.get("uses", "") for s in CLI_ARGS["steps"])


PROPERTY = "cli_args::every_invocation_exits_0_1_or_2_and_writes_nothing_outside_its_case"


def run_proptest_step(
    tmp_path: Path,
    libtest_output: str,
    code: int = 0,
    cases: str | None = CLI_ARGS["env"]["PROPTEST_CASES"],
) -> int:
    """Run the proptest step with a stand-in test binary that prints `libtest_output`."""
    exe = tmp_path / "cli_args-0123"
    exe.write_text(
        "#!/usr/bin/env bash\n"
        f'printf "%s\\n" "$*" > {tmp_path / "argv"}\n'
        f"cat <<'EOF'\n{libtest_output}\nEOF\nexit {code}\n"
    )
    exe.chmod(0o755)
    work = tmp_path / "crates" / "slopvac"
    work.mkdir(parents=True, exist_ok=True)
    run = cli_step("Run the cli_args proptest")
    env = {
        "PATH": os.environ["PATH"],
        "CLI_ARGS_EXE": str(exe),
        "CLI_ARGS_LOGS": str(tmp_path / "logs"),
        "CLI_ARGS_TEST": run["env"]["CLI_ARGS_TEST"],
    }
    if cases is not None:
        env["PROPTEST_CASES"] = cases
    return subprocess.run(
        ["bash", "-e", "-c", run["run"]], env=env, cwd=work, check=False
    ).returncode


ONE_PASSED = (
    f"running 1 test\ntest {PROPERTY} ... ok\n\n"
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 60 filtered out;"
    " finished in 1800.00s"
)


def test_the_proptest_step_passes_only_one_passed_property(tmp_path):
    assert run_proptest_step(tmp_path, ONE_PASSED) == 0
    argv = (tmp_path / "argv").read_text().split()
    assert argv == ["--exact", PROPERTY, "--ignored"]
    assert (tmp_path / "logs" / "libtest.log").read_text().startswith("running 1 test")


@pytest.mark.parametrize("cases", [None, "", "256", "20000"])
def test_the_proptest_step_refuses_to_run_with_another_case_count(tmp_path, cases):
    assert run_proptest_step(tmp_path, ONE_PASSED, cases=cases) != 0
    assert not (tmp_path / "argv").exists()


def test_the_job_sets_two_thousand_cases():
    assert CLI_ARGS["env"]["PROPTEST_CASES"] == "2000"


@pytest.mark.parametrize(
    ("output", "code"),
    [
        # A filter that selects nothing: libtest exits 0.
        (
            "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored;"
            " 0 measured; 61 filtered out; finished in 0.00s",
            0,
        ),
        # More than the one property.
        (
            "running 2 tests\n\ntest result: ok. 2 passed; 0 failed; 0 ignored;"
            " 0 measured; 59 filtered out; finished in 0.00s",
            0,
        ),
        ("test result: FAILED. 0 passed; 1 failed; 0 ignored;", 101),
        ("", 0),
        # A valid one-passed summary from a binary that exits 101: only `pipefail`
        # makes the pipe into `tee` carry that status.
        (ONE_PASSED, 101),
    ],
    ids=[
        "no_test",
        "two_tests",
        "failed_summary",
        "no_output",
        "passed_summary_exit_101",
    ],
)
def test_the_proptest_step_fails_unless_exactly_the_property_passed(
    tmp_path, output, code
):
    assert run_proptest_step(tmp_path, output, code) != 0


def test_the_build_step_hands_the_test_executable_to_the_run(tmp_path):
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    exe = tmp_path / "cli_args-0123"
    exe.write_text("")
    exe.chmod(0o755)
    lines = [
        {
            "reason": "compiler-artifact",
            "target": {"name": "slopvac"},
            "profile": {"test": False},
            "executable": "/x/slopvac",
        },
        {
            "reason": "compiler-artifact",
            "target": {"name": "it"},
            "profile": {"test": True},
            "executable": str(exe),
        },
        {"reason": "build-finished", "success": True},
    ]
    cargo = bin_dir / "cargo"
    cargo.write_text(
        "#!/usr/bin/env bash\ncat <<'EOF'\n"
        + "\n".join(json.dumps(line) for line in lines)
        + "\nEOF\n"
    )
    cargo.chmod(0o755)
    output = tmp_path / "output"
    output.write_text("")
    run_step(
        cli_step("Build the cli_args test")["run"],
        {
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "RUNNER_TEMP": str(tmp_path),
            "GITHUB_OUTPUT": str(output),
        },
    )
    assert output.read_text() == f"exe={exe}\n"


def snapshot_env(tmp_path: Path, step_name: str) -> dict[str, str]:
    env = cli_step(step_name)["env"]
    return {
        "PATH": os.environ["PATH"],
        "HOME_EXCLUDE": CLI_ARGS["env"]["HOME_EXCLUDE"],
        "GITHUB_WORKSPACE": str(tmp_path / "home" / "work" / "repo" / "repo"),
        "HOME": str(tmp_path / "home"),
        "SNAPSHOTS": render(env["SNAPSHOTS"], {"runner.temp": str(tmp_path / "temp")}),
    }


@pytest.fixture
def runner_tree(tmp_path: Path) -> Path:
    """A home directory with the runner's own directories and a checkout inside it."""
    home = tmp_path / "home"
    for rel in (
        "work/repo/repo/target",
        "work/_temp",
        "runners/2.330.0/_diag/pages",
        "runners/2.330.0/bin",
        "actions-runner/cached/2.338.2/_diag",
        "actions-runner/cached/2.338.2/bin",
        "actions-runner/extracted/_diag/blocks",
        "actions-runner/extracted/_diag/pages",
        "actions-runner/extracted/bin",
        ".cargo",
    ):
        (home / rel).mkdir(parents=True)
    (home / ".cargo" / "config.toml").write_text("")
    (home / "work" / "repo" / "repo" / "README.md").write_text("readme\n")
    return home


def snapshot_run(tmp_path: Path, change) -> int:
    """Run the record step, apply `change`, then run the compare step."""
    record = "Record the checkout and the home directory"
    compare = "Compare the checkout and the home directory"
    run_step(cli_step(record)["run"], snapshot_env(tmp_path, record), cwd=ROOT)
    change()
    return subprocess.run(
        ["bash", "-e", "-c", cli_step(compare)["run"]],
        env=snapshot_env(tmp_path, compare),
        cwd=ROOT,
        check=False,
    ).returncode


def test_the_snapshot_steps_pass_when_only_the_runner_writes(tmp_path, runner_tree):
    def runner_writes():
        (runner_tree / "work" / "_temp" / "step.sh").write_text("")
        (runner_tree / "runners" / "2.330.0" / "_diag" / "Worker.log").write_text("x")
        (runner_tree / "runners" / "2.330.0" / "_diag" / "pages" / "1.log").write_text(
            "x"
        )
        diag = runner_tree / "actions-runner" / "cached" / "2.338.2" / "_diag"
        (diag / "Worker.log").write_text("x")
        extracted = runner_tree / "actions-runner" / "extracted" / "_diag"
        (extracted / "Runner_1.log").write_text("x")
        (extracted / "blocks" / "b").write_text("x")
        (extracted / "pages" / "p").write_text("x")
        (runner_tree / "work" / "repo" / "repo" / "target" / "x").write_text("")

    assert snapshot_run(tmp_path, runner_writes) == 0


def test_the_home_snapshot_leaves_out_only_the_runner_logs():
    excludes = CLI_ARGS["env"]["HOME_EXCLUDE"].split()
    assert "work" in excludes
    assert "runners" not in excludes and "actions-runner" not in excludes
    assert all(e == "work" or e.endswith("/_diag") for e in excludes), excludes
    patterns = [e.split("/") for e in excludes]
    for rel in (
        "actions-runner/extracted/_diag",
        "actions-runner/cached/_diag",
        "actions-runner/cached/2.338.2/_diag",
    ):
        assert tree_snapshot.excluded(rel, patterns), rel
    assert not tree_snapshot.excluded("actions-runner/extracted/bin", patterns)
    assert not tree_snapshot.excluded("actions-runner/extracted/bin/_diag", patterns)


@pytest.mark.parametrize(
    "rel",
    [
        ".cargo/config.toml",
        "work/repo/repo/README.md",
        "runners/2.330.0/bin/stray",
        "actions-runner/cached/2.338.2/bin/stray",
        "actions-runner/extracted/bin/_diag",
    ],
)
def test_the_snapshot_steps_fail_on_a_change_in_home_or_the_checkout(
    tmp_path, runner_tree, rel
):
    def change():
        (runner_tree / rel).write_text("changed\n")

    assert snapshot_run(tmp_path, change) == 1


def test_the_snapshots_surround_the_run_and_compare_after_a_failure_or_timeout():
    record = cli_step_index("Record the checkout and the home directory")
    run = cli_step_index("Run the cli_args proptest")
    compare = cli_step_index("Compare the checkout and the home directory")
    assert cli_step_index("Build the cli_args test") < record < run < compare
    assert cli_step("Record the checkout and the home directory")["id"] == "record"
    condition = cli_step("Compare the checkout and the home directory")["if"]
    recorded = {"steps.record.outcome": "success"}
    # A step past its timeout-minutes concludes failure, not cancelled
    # (actions/runner, StepsRunner.cs), so a timed-out proptest leaves this status.
    assert evaluate(condition, recorded, status="failure")
    assert evaluate(condition, recorded, status="success")
    assert not evaluate(condition, recorded, status="cancelled")
    assert not evaluate(condition, {"steps.record.outcome": "failure"}, status="failure")


def test_a_failure_or_timeout_uploads_the_regressions_and_the_case_logs():
    upload = cli_step("Upload the regressions and the case logs")
    assert evaluate(upload["if"], {}, status="failure")
    assert not evaluate(upload["if"], {}, status="success")
    assert not evaluate(upload["if"], {}, status="cancelled")
    assert upload["uses"].startswith(UPLOAD_SHA)
    assert step("fuzz", "Upload the worker artifacts and logs")["uses"] == upload["uses"]
    assert "github.run_attempt" in upload["with"]["name"]
    paths = upload["with"]["path"].strip().splitlines()
    logs = cli_step("Run the cli_args proptest")["env"]["CLI_ARGS_LOGS"]
    # The harness writes the regressions file into the logs directory, not the checkout.
    assert logs in paths
    assert "${{ runner.temp }}/cli-args-snapshots" in paths
    assert not any("crates/" in p for p in paths)
    harness = (ROOT / "crates" / "slopvac" / "tests" / "it" / "cli_args.rs").read_text()
    assert 'std::env::var_os("CLI_ARGS_LOGS")' in harness


def test_every_cli_args_action_is_pinned_by_sha():
    for s in CLI_ARGS["steps"]:
        if "uses" in s:
            ref = s["uses"].split("@", 1)[1]
            assert len(ref) == 40 and all(c in "0123456789abcdef" for c in ref), s["uses"]


def cli_args_gate(result: str) -> int:
    script = step("campaign", "Check that the cli_args proptest passed")["run"]
    env = {"PATH": os.environ["PATH"], "CLI_ARGS_RESULT": result}
    return subprocess.run(["bash", "-c", script], env=env, check=False).returncode


@pytest.mark.parametrize(
    ("result", "code"),
    [("success", 0), ("failure", 1), ("skipped", 1), ("cancelled", 1)],
)
def test_the_campaign_requires_the_cli_args_job(result, code):
    assert "cli-args" in JOBS["campaign"]["needs"]
    env = step("campaign", "Check that the cli_args proptest passed")["env"]
    assert env["CLI_ARGS_RESULT"] == "${{ needs.cli-args.result }}"
    assert cli_args_gate(result) == code


def test_the_campaign_runs_after_a_failed_cli_args_job():
    ran = run_jobs(JOBS, {}, {"plan": {}}, fail=frozenset({"cli-args"}))
    assert "campaign" in ran
