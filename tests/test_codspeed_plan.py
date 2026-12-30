"""The CodSpeed selection: which benchmark families a pull request builds and runs.

`scripts/ci/codspeed_plan.py` turns the changed paths of a run into the build and run
commands of `.github/workflows/codspeed.yml`. These tests feed it paths and read the
structured plan back: no CLI text is parsed. The dependency graph is the real one, read from
the workspace's Cargo.toml files, so a new edge between crates moves a case here.
"""

from __future__ import annotations

import importlib.util
import json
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
BENCH_FILES = (
    "crates/slopvac-engine/benches/lint.rs",
    "crates/slopvac-agents/benches/claims.rs",
)
# The cases a pull request runs, as CodSpeed names them. A run of the pinned runtime
# (codspeed-divan-compat 6.2.0, `--cfg codspeed`, filter `lint_markdown\[clean\.md\]$|
# repeated_sentences\[50\]$`) printed exactly these three `Checked:` lines at the head
# bound to this change, and the earlier `::`-joined filters printed none.
PR_URIS = [
    "crates/slopvac-agents/benches/claims.rs::near_repeated_sentences[50]",
    "crates/slopvac-agents/benches/claims.rs::repeated_sentences[50]",
    "crates/slopvac-engine/benches/lint.rs::lint_markdown[clean.md]",
]


def display(item: str) -> str:
    """The `Display` text of one `args` item: a `&str` literal or a decimal integer literal,
    whose `_` separators are not part of the value."""
    if re.fullmatch(r"\d[\d_]*", item):
        return item.replace("_", "")
    return item.strip('"')


def bench_sources() -> dict[str, str]:
    return {rel: (ROOT / rel).read_text(encoding="utf-8") for rel in BENCH_FILES}


def bench_uris(sources: dict[str, str] | None = None) -> list[str]:
    """Every case of the two benchmark files, named `file::function[argument]` as the runtime does.

    Read from the sources, so a new benchmark or argument joins the list without an edit here.
    A `&str` or integer argument is named by its `Display` text (codspeed-rust v6.2.0,
    crates/divan_compat/src/compat/uri.rs); a top-level function has no module part.
    """
    uris = []
    for rel, text in (sources or bench_sources()).items():
        for bench in re.finditer(
            r"#\[divan::bench\((?P<attrs>.*?)\)\]\s*fn (?P<name>\w+)", text, re.S
        ):
            args = re.search(r"\bargs = (\[[^\]]*\]|\w+)", bench["attrs"])
            if not args:
                uris.append(f"{rel}::{bench['name']}")
                continue
            items = args[1]
            if not items.startswith("["):
                const = re.search(rf"const {items}: [^=]+= (\[[^\]]*\]);", text)
                assert const, items
                items = const[1]
            for item in items.strip("[]").split(","):
                uris.append(f"{rel}::{bench['name']}[{display(item.strip())}]")
    return uris


def pr(*paths: str) -> dict:
    return codspeed_plan.plan("pull_request", list(paths))


def packages(command: str) -> list[str]:
    return re.findall(r"-p (\S+)", command)


def selected(plan: dict) -> list[str]:
    """The cases that the plan's filter lets through, as the runtime applies it: an unanchored
    regex on each URI."""
    match = re.search(r"'(.*)'\s*$", plan["command"])
    assert match, plan["command"]
    return sorted(u for u in bench_uris() if re.search(match.group(1), u))


# The `Checked:` lines of an unfiltered run of the two benchmark binaries (cargo-codspeed 6.2.0:
# `cargo codspeed build -m simulation --features codspeed -p slopvac-engine -p slopvac-agents`,
# then `cargo codspeed run -p slopvac-engine -p slopvac-agents`). The names come from a run, not
# from the sources, so a new benchmark or argument adds its line here from such a run.
RUNTIME_URIS = [
    f"crates/slopvac-agents/benches/claims.rs::{case}"
    for case in (
        "dropped_sentence_against_blank_lines[1048576]",
        "dropped_sentence_against_blank_lines[4194304]",
        "near_repeated_sentences[50]",
        "near_repeated_sentences[200]",
        "near_repeated_sentences[500]",
        "repeated_sentences[50]",
        "repeated_sentences[200]",
        "repeated_sentences[500]",
    )
] + [
    f"crates/slopvac-engine/benches/lint.rs::{case}"
    for case in (
        "diagram_restatement[25]",
        "diagram_restatement[100]",
        "diagram_restatement[400]",
        "long_line_matches[250]",
        "long_line_matches[500]",
        "long_line_matches[1000]",
        "build_core_engine",
        "accuracy_subset",
        "lint_markdown[clean.md]",
        "lint_markdown[readme.md]",
        "lexical_rules[1]",
        "lexical_rules[2]",
    )
]


def test_the_benchmark_sources_name_the_cases_the_runtime_ran():
    uris = bench_uris()
    assert sorted(uris) == sorted(RUNTIME_URIS)
    assert set(PR_URIS) <= set(uris)


@pytest.mark.parametrize(("literal", "recorded"), [("1_000", True), ("1000", True), ("1_001", False)])
def test_an_integer_argument_is_compared_by_value_not_spelling(literal, recorded):
    sources = bench_sources()
    rel = "crates/slopvac-engine/benches/lint.rs"
    sources[rel], count = re.subn(r"args = \[250, 500, [\d_]+\]", f"args = [250, 500, {literal}]", sources[rel])
    assert count == 1
    assert (sorted(bench_uris(sources)) == sorted(RUNTIME_URIS)) is recorded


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
    assert selected(plan) == PR_URIS[:2]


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
    assert selected(plan) == PR_URIS


def test_a_fixture_the_benchmark_reads_selects_its_family_and_the_matching_entry():
    plan = pr("scripts/perf/fixtures/clean.md")
    assert packages(plan["command"]) == ["slopvac-engine"]
    assert plan["exec_entries"] == ["lint fixture warm"]


def test_the_core_rules_select_every_entry_and_both_families_that_build_on_the_plugin_loader():
    plan = pr("crates/slopvac-plugin-loader/core/categories/x.json")
    assert plan["exec_entries"] == ALL_ENTRIES
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]


@pytest.mark.parametrize(
    "path",
    ["crates/slopvac/src/run.rs", "crates/slopvac-rules/src/lib.rs", "crates/slopvac-model/src/lib.rs"],
)
def test_a_change_to_the_binary_or_a_crate_it_builds_on_selects_every_exec_entry(path):
    assert pr(path)["exec_entries"] == ALL_ENTRIES


def test_a_schema_the_config_crate_embeds_selects_the_exec_build_and_both_families():
    # The binary embeds schemas/v3/config.schema.json through slopvac-config, so a change or a
    # deletion of it must build and run the exec entries and the families.
    plan = pr("schemas/v3/config.schema.json")
    assert plan["exec_entries"] == ALL_ENTRIES
    assert plan["exec_build"]
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]


@pytest.mark.parametrize(
    ("path", "entries"),
    [
        ("scripts/perf/fixtures/clean.md", ["lint fixture warm"]),
        ("scripts/perf/fixtures/slopvac.toml", ALL_ENTRIES[1:]),
    ],
)
def test_only_a_fixture_change_narrows_the_exec_entries(path, entries):
    assert pr(path)["exec_entries"] == entries


@pytest.mark.parametrize(
    "paths",
    [
        ["crates/slopvac-gone/src/lib.rs"],
        ["scripts/perf/fixtures/clean.md", "crates/slopvac-gone/Cargo.toml"],
    ],
)
def test_a_path_that_no_workspace_crate_owns_selects_everything(paths):
    plan = pr(*paths)
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert plan["exec_entries"] == ALL_ENTRIES


def test_a_deleted_benchmark_input_selects_its_family():
    # The diff lists a deleted path like any other (scripts/ci/docs_scope.py).
    plan = pr("scripts/perf/fixtures/readme.md")
    assert packages(plan["command"]) == ["slopvac-engine"]


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-engine/tests/it/main.rs",
        "crates/slopvac-agents/tests/it/claims.rs",
        "crates/slopvac/tests/it/lint.rs",
        "crates/slopvac-model/tests/fixtures/x.json",
    ],
)
def test_an_integration_test_file_selects_no_benchmark_job(path):
    # Integration tests and their fixtures compile only under `cargo test`: `cargo codspeed
    # build` and `cargo build -p slopvac` never read them, and every `include_str!` or
    # `#[path]` into a `tests/` directory sits behind `#[cfg(test)]`.
    plan = pr(path)
    assert (plan["benches"], plan["exec"]) == (False, False)
    assert plan["build"] == plan["command"] == plan["exec_build"] == ""


@pytest.mark.parametrize(
    ("path", "crate"),
    [
        ("crates/slopvac-engine/benches/lint.rs", "slopvac-engine"),
        ("crates/slopvac-agents/benches/claims.rs", "slopvac-agents"),
    ],
)
def test_a_benchmark_source_selects_only_its_own_family_and_no_exec_job(path, crate):
    # The claims bench builds on the engine library, not on the engine's bench binary, and the
    # shipped binary contains no benchmark.
    plan = pr(path)
    assert packages(plan["build"]) == packages(plan["command"]) == [crate]
    assert (plan["exec"], plan["exec_entries"]) == (False, [])


def test_the_walltime_benchmark_selects_nothing_on_a_pull_request():
    # No family builds it and a pull request never runs walltime.
    plan = pr("crates/slopvac/benches/plugin_host.rs")
    assert (plan["benches"], plan["exec"]) == (False, False)


def test_a_source_file_beside_a_tests_directory_still_selects_its_crate():
    plan = pr("crates/slopvac-engine/src/discover/tests.rs")
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert plan["exec_entries"] == ALL_ENTRIES


def test_a_pull_request_builds_simulation_only_and_the_baseline_adds_memory():
    assert " -m memory" not in pr("Cargo.lock")["build"]
    assert "-m simulation" in pr("Cargo.lock")["build"]
    assert "-m simulation -m memory" in codspeed_plan.plan("push", [])["build"]


@pytest.mark.parametrize(
    "path", ["Cargo.lock", "rust-toolchain.toml", ".github/workflows/codspeed.yml"]
)
def test_a_global_input_selects_every_family_on_the_small_cases(path):
    plan = pr(path)
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert selected(plan) == PR_URIS
    assert plan["exec_entries"] == ALL_ENTRIES


def test_a_diff_that_cannot_be_read_selects_everything_and_never_the_full_cases():
    plan = codspeed_plan.plan("pull_request", None)
    assert packages(plan["command"]) == ["slopvac-engine", "slopvac-agents"]
    assert selected(plan) == PR_URIS
    assert plan["exec_entries"] == ALL_ENTRIES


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
    for job in ("benches", "exec"):
        assert value(JOBS[job]["with"]["macro"], context) == "none"


@pytest.mark.parametrize(
    ("context", "gen"),
    [
        ({"github.event_name": "schedule", "inputs.gen": None}, "gen1"),
        ({"github.event_name": "workflow_dispatch", "inputs.gen": "gen2"}, "gen2"),
    ],
)
@pytest.mark.parametrize("job", ["benches", "exec"])
def test_walltime_keeps_its_generation_off_a_pull_request(job, context, gen):
    assert value(JOBS[job]["with"]["macro"], context) == gen


def test_the_exec_entries_run_in_walltime_with_no_command_of_their_own():
    # Empty `command` and `macro-command` make the macro job run the entries of codspeed.yml.
    with_ = JOBS["exec"]["with"]
    assert "command" not in with_
    assert "macro-command" not in with_
    assert with_["macro-schedule"] == JOBS["benches"]["with"]["macro-schedule"]


# The shared block reads `pr-mode` on a pull request and `mode` on every other event.
@pytest.mark.parametrize("job", ["benches", "exec"])
def test_a_pull_request_measures_simulation_only_and_other_events_add_memory(job):
    assert JOBS[job]["with"]["pr-mode"] == "simulation"
    assert JOBS[job]["with"]["mode"] == "simulation,memory"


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


def test_each_benchmark_job_keeps_its_own_rust_cache():
    # Both jobs run as the job `simulation` of the shared block, so without a `cache-key` they
    # share one rust-cache key. The jobs build with different profiles (`bench` and `codspeed`),
    # and main saves only one of them: the other restores no dependencies and recompiles all of
    # them on every pull request (run 51640027014: 267 crates in the benches job, 29 in exec).
    keys = {json.loads(JOBS[job]["with"]["setup"]).get("cache-key") for job in ("benches", "exec")}
    assert len(keys) == 2
    assert None not in keys
