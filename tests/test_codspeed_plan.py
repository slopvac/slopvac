"""The CodSpeed selection: which benchmark families a pull request builds and runs.

`scripts/ci/codspeed_plan.py` turns the changed paths of a run into the build and run
commands of `.github/workflows/codspeed.yml`. These tests feed it paths and read the
structured plan back: no CLI text is parsed. The dependency graph is the real one, read from
the workspace's Cargo.toml files, so a new edge between crates moves a case here.
"""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import value

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location(
    "codspeed_plan", ROOT / "scripts" / "ci" / "codspeed_plan.py"
)
assert _spec and _spec.loader
codspeed_plan = importlib.util.module_from_spec(_spec)
# A dataclass looks its module up in sys.modules.
sys.modules[_spec.name] = codspeed_plan
_spec.loader.exec_module(codspeed_plan)

ALL_ENTRIES = [
    "startup --version",
    "startup rules json",
    "startup explain",
    "lint fixture warm",
]
# Every case of the two divan binaries, as divan names it: `binary::function::argument`.
CASES = [
    "lint::lint_markdown::clean.md",
    "lint::lint_markdown::readme.md",
    "lint::build_core_engine",
    "lint::diagram_restatement::25",
    "lint::diagram_restatement::100",
    "lint::diagram_restatement::400",
    "lint::lexical_rules::1",
    "lint::lexical_rules::2",
    "lint::accuracy_subset",
    "claims::repeated_sentences::50",
    "claims::repeated_sentences::200",
    "claims::repeated_sentences::500",
    "claims::near_repeated_sentences::50",
    "claims::near_repeated_sentences::200",
    "claims::near_repeated_sentences::500",
]


def pr(*paths: str) -> dict:
    return codspeed_plan.plan("pull_request", list(paths))


def packages(command: str) -> list[str]:
    return re.findall(r"-p (\S+)", command)


def selected(plan: dict) -> list[str]:
    """The cases that the plan's filter lets through."""
    match = re.search(r"'(.*)'\s*$", plan["command"])
    assert match, plan["command"]
    return [c for c in CASES if re.search(match.group(1), c)]


@pytest.mark.parametrize("event", ["push", "schedule", "workflow_dispatch", "release"])
def test_every_event_but_a_pull_request_keeps_the_complete_baseline(event):
    plan = codspeed_plan.plan(event, ["docs/x.md"])
    assert plan["benches"] and plan["exec"]
    assert packages(plan["build"]) == packages(plan["command"]) == [
        "slopvac-engine",
        "slopvac-agents",
    ]
    assert "'" not in plan["command"]
    assert plan["exec_entries"] == ALL_ENTRIES
    assert "exec-config" not in plan["exec_build"]


def test_a_docs_only_pull_request_builds_nothing():
    plan = pr("docs/guide.md", "README.md")
    assert (plan["benches"], plan["exec"]) == (False, False)
    assert plan["build"] == plan["command"] == plan["exec_build"] == ""


def test_a_claims_change_runs_only_the_claims_family_on_the_50_sentence_cases():
    plan = pr("crates/slopvac-agents/src/claims.rs")
    assert packages(plan["build"]) == packages(plan["command"]) == ["slopvac-agents"]
    assert selected(plan) == [
        "claims::repeated_sentences::50",
        "claims::near_repeated_sentences::50",
    ]


def test_an_engine_change_reaches_the_claims_family_that_builds_on_the_engine():
    graph, _ = codspeed_plan.workspace_graph()
    assert "slopvac-engine" in codspeed_plan.closure("slopvac-agents", graph)
    assert "slopvac-agents" not in codspeed_plan.closure("slopvac-engine", graph)
    plan = pr("crates/slopvac-engine/src/lib.rs")
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]


def test_a_shared_dependency_selects_every_family_that_builds_on_it():
    graph, _ = codspeed_plan.workspace_graph()
    shared = codspeed_plan.closure("slopvac-engine", graph) & codspeed_plan.closure(
        "slopvac-agents", graph
    )
    assert "slopvac-model" in shared
    plan = pr("crates/slopvac-model/src/lib.rs")
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert selected(plan) == [
        "lint::lint_markdown::clean.md",
        "claims::repeated_sentences::50",
        "claims::near_repeated_sentences::50",
    ]


def test_a_fixture_the_benchmark_reads_selects_its_family_and_the_matching_entry():
    plan = pr("scripts/perf/fixtures/clean.md")
    assert packages(plan["command"]) == ["slopvac-engine"]
    assert plan["exec_entries"] == ["lint fixture warm"]


def test_the_core_rules_move_the_lint_and_rules_entries_and_not_the_claims_family():
    plan = pr("crates/slopvac-plugin-loader/core/categories/x.json")
    assert plan["exec_entries"] == ALL_ENTRIES
    assert "slopvac-engine" in packages(plan["command"])


@pytest.mark.parametrize(
    "path", ["Cargo.lock", "rust-toolchain.toml", ".github/workflows/codspeed.yml"]
)
def test_a_global_input_selects_every_family_on_the_small_cases(path):
    plan = pr(path)
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert len(selected(plan)) == 3
    assert plan["exec_entries"] == ALL_ENTRIES


def test_a_diff_that_cannot_be_read_selects_everything_and_never_the_full_cases():
    plan = codspeed_plan.plan("pull_request", None)
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert len(selected(plan)) == 3
    assert plan["exec_entries"] == ALL_ENTRIES


def test_a_pull_request_never_runs_a_large_case():
    plan = pr("Cargo.lock")
    large = ("readme.md", "::200", "::500", "::400", "::100", "build_core_engine")
    assert not [c for c in selected(plan) if c.endswith(large)]


def test_the_exec_entries_are_the_entries_of_the_root_config():
    config = yaml.safe_load((ROOT / "codspeed.yml").read_text(encoding="utf-8"))
    assert [b["name"] for b in config["benchmarks"]] == ALL_ENTRIES
    assert [e.name for e in codspeed_plan.EXEC_ENTRIES] == ALL_ENTRIES


@pytest.mark.parametrize("keep", [["startup --version"], ["startup explain", "lint fixture warm"]])
def test_the_exec_config_keeps_only_the_chosen_entries(keep):
    text = (ROOT / "codspeed.yml").read_text(encoding="utf-8")
    config = yaml.safe_load(codspeed_plan.filter_exec_config(text, keep))
    assert [b["name"] for b in config["benchmarks"]] == keep
    assert config["$schema"] == yaml.safe_load(text)["$schema"]


def test_the_exec_config_refuses_a_name_it_does_not_have():
    text = (ROOT / "codspeed.yml").read_text(encoding="utf-8")
    with pytest.raises(SystemExit):
        codspeed_plan.filter_exec_config(text, ["startup nonsense"])


WORKFLOW = yaml.safe_load(
    (ROOT / ".github" / "workflows" / "codspeed.yml").read_text(encoding="utf-8")
)
JOBS = WORKFLOW["jobs"]


@pytest.mark.parametrize(
    "context",
    [
        {"github.event_name": "pull_request", "inputs.gen": None},
        {"github.event_name": "pull_request", "inputs.gen": "gen2"},
    ],
)
def test_no_walltime_job_starts_on_a_pull_request(context):
    assert value(JOBS["benches"]["with"]["macro"], context) == "none"
    assert JOBS["exec"]["with"]["macro"] == "none"


@pytest.mark.parametrize(
    ("context", "gen"),
    [
        ({"github.event_name": "schedule", "inputs.gen": None}, "gen1"),
        ({"github.event_name": "workflow_dispatch", "inputs.gen": "gen2"}, "gen2"),
    ],
)
def test_walltime_keeps_its_generation_off_a_pull_request(context, gen):
    assert value(JOBS["benches"]["with"]["macro"], context) == gen


def test_the_benchmark_jobs_take_their_commands_from_the_plan():
    assert JOBS["plan"]["permissions"] == {"contents": "read"}
    plan_outputs = JOBS["plan"]["outputs"]
    for name in ("benches", "exec"):
        assert JOBS[name]["needs"] == "plan"
        assert f"steps.plan.outputs.{name} " in plan_outputs[name]
    expression = "${{ needs.plan.outputs.%s }}"
    assert JOBS["benches"]["with"]["build"] == expression % "build"
    assert JOBS["benches"]["with"]["command"] == expression % "command"
    assert JOBS["exec"]["with"]["build"] == expression % "exec-build"
    assert "needs.plan.outputs.benches == 'true'" in JOBS["benches"]["if"]
    assert "needs.plan.outputs.exec == 'true'" in JOBS["exec"]["if"]
