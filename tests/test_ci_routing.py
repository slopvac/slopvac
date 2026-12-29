"""test.yml routing: path classes, job conditions and the Tests gate behave as classified.

Three layers are exercised by behaviour, not by text:

* path classes in .github/ci-paths.yml, evaluated against sample paths;
* each routed job's `if:` expression, evaluated as a truth table;
* the gate's plan (scripts/ci/ci_plan.py), run as a subprocess, against each gated
  job's own condition and the shared ci-gate's inputs.
"""

from __future__ import annotations

import fnmatch
import functools
import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass
from pathlib import Path

import pytest
import yaml

from tests.ci_plan_runner import run_plan, run_plan_outputs, unnarrowed_mode
from tests.workflow_expr import evaluate as evaluate_expr
from tests.workflow_expr import render, run_jobs
from tests.workflow_expr import value as expression_value
from tests.workflow_files import load

pytest_plugins = ["real_binary"]  # the real-binary fixtures

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
# BaseLoader keeps every scalar a string, so `on` stays a key and not a boolean.
TEST = yaml.load((WORKFLOWS / "test.yml").read_text(), Loader=yaml.BaseLoader)
CLASSES = yaml.safe_load((ROOT / ".github" / "ci-paths.yml").read_text())
JOBS = TEST["jobs"]
GATE_NEEDS = JOBS["ci-gate"]["needs"]
# The plan keys: every gated job. ci-gate also needs the planner and the fast gate.
PLAN_KEYS = set(GATE_NEEDS) - {"changes"}
# The shared workflows test.yml calls, pinned to one ci-workflows release.
SHARED = "sjors-agentic/ci-workflows/.github/workflows/"


def test_every_path_class_is_a_changes_output_and_vice_versa():
    scope_outputs = {
        "force_all",
        *LANES,
        "rust_parts",
        "rust_parts_total",
        "rust_profile",
        "rust_scope",
        "rust_modified",
        "rust_affected",
        "rust_tests_mode",
        "rust_tests_filter",
        "rust_tests_packages",
        "plan",
        "stages",
        "heavy",
        "os_legs",
        "os_legs_report_only",
        "rust-os",
    }
    assert set(JOBS["changes"]["outputs"]) - scope_outputs == set(CLASSES)


def test_gate_needs_every_job():
    # ci-gate needs the planner and every gated job. `rust-os-macos` is report-only in the
    # merge queue (temporary, 2026-12-23), so the gate does not need it.
    assert set(GATE_NEEDS) == set(JOBS) - {"ci-gate", "ci-gate-carry", "rust-os-macos"}


# --- path classes -----------------------------------------------------------


def glob_to_regex(pattern: str) -> re.Pattern[str]:
    """Translate a picomatch-style glob, as dorny/paths-filter evaluates it.

    Assumed semantics (picomatch with dot=true): `**/` matches zero or more
    directories, a bare `**` matches anything including `/`, `*` and `?` stay
    inside one path segment, and dotfiles are matched like any other file.
    """
    out, i = [], 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif pattern[i] == "*":
            out.append("[^/]*")
            i += 1
        elif pattern[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(pattern[i]))
            i += 1
    return re.compile("".join(out) + r"\Z")


def globs(entries: list, status: str = "modified") -> list[str]:
    """The globs of a class that apply to a file with change `status`.

    paths-filter reads an entry `added|renamed: 'glob'` as a glob for those statuses only.
    """
    out = []
    for entry in entries:
        if isinstance(entry, str):
            out.append(entry)
            continue
        for statuses, pattern in entry.items():
            if status in statuses.split("|"):
                out.append(pattern)
    return out


def in_class(klass: str, path: str, status: str = "modified") -> bool:
    return any(glob_to_regex(p).match(path) for p in globs(CLASSES[klass], status))


@pytest.mark.parametrize(
    ("pattern", "path", "matches"),
    [
        ("evals/**", "evals/gate.py", True),
        ("evals/**", "evalsx/gate.py", False),
        ("**/*.md", "README.md", True),
        ("**/*.md", "docs/a/b.md", True),
        ("*.toml", "crates/Cargo.toml", False),
        ("**", ".github/ci-paths.yml", True),
    ],
)
def test_glob_translation_matches_picomatch_semantics(pattern, path, matches):
    assert bool(glob_to_regex(pattern).match(path)) is matches


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_the_hooks_run_on_every_pull_request_and_merge_group(event):
    # The hooks part of fast-checks runs prek on a pull request's changed files, so no path
    # class selects the hooks: a change to any hook input (ruff's trees, the actionlint and
    # zizmor pins, the yamllint config) reaches its hook.
    plan, printed = run_plan({"EVENT_NAME": event})
    assert plan is not None, printed
    assert plan["fast-checks"] is True
    job = JOBS["fast-checks"]
    assert evaluate_expr(job["if"], {"github.event_name": event})
    (prek,) = [s for s in job["steps"] if "prek run" in s.get("run", "")]
    setup = {
        f"steps.{name}.outcome": "success" for name in ("hooks-tree", "mise", "prek")
    }
    # No class reads it, and a failed earlier part does not stop it.
    assert "needs.changes" not in prek["if"]
    for status in ("success", "failure"):
        assert evaluate_expr(
            prek["if"], {"github.event_name": event, **setup}, status=status
        )
    assert not evaluate_expr(prek["if"], {**setup, "steps.mise.outcome": "failure"})
    assert not evaluate_expr(prek["if"], setup, status="cancelled")


def _hooks_mise_step() -> dict:
    return job_step("fast-checks", "hooks: install the hook tools")


def test_the_hook_tools_install_from_the_hook_worktree_and_its_setup_must_succeed():
    step = _hooks_mise_step()
    tree = "steps.hooks-tree.outputs.dir"
    # The install reads the pins of the worktree prek runs in, and trusts that worktree.
    assert step["with"]["working_directory"] == "${{ " + tree + " }}"
    assert tree in step["env"]["MISE_TRUSTED_CONFIG_PATHS"]
    context = {"steps.rust.outcome": "success", "steps.hooks-tree.outcome": "success"}
    assert evaluate_expr(step["if"], context)
    # Without the worktree the install skips, and the prek step skips with it.
    context["steps.hooks-tree.outcome"] = "failure"
    assert not evaluate_expr(step["if"], context)
    (prek,) = [s for s in JOBS["fast-checks"]["steps"] if "prek run" in s.get("run", "")]
    assert "steps.hooks-tree.outcome == 'success'" in prek["if"]
    assert "steps.mise.outcome == 'success'" in prek["if"]


@pytest.mark.skipif(shutil.which("mise") is None, reason="mise is not installed")
def test_mise_resolves_the_pins_of_the_directory_the_install_runs_in(tmp_path):
    # The merge checkout and the release head pin different versions: an install that runs
    # in the working directory the step names reads the head's pin, not the checkout's.
    merge, head = tmp_path / "merge", tmp_path / "hooks-tree"
    for tree, version in ((merge, "0.10.0"), (head, "0.11.0")):
        tree.mkdir()
        (tree / "mise.toml").write_text(f'[tools]\nshellcheck = "{version}"\n')
    (tmp_path / "global.toml").write_text("")
    env = {
        **os.environ,
        "MISE_GLOBAL_CONFIG_FILE": str(tmp_path / "global.toml"),
        "MISE_TRUSTED_CONFIG_PATHS": str(tmp_path),
    }

    def requested(directory: Path) -> str:
        done = subprocess.run(
            ["mise", "tool", "shellcheck", "--requested"],
            cwd=directory, env=env, capture_output=True, text=True, check=True,
        )  # fmt: skip
        return done.stdout.strip()

    assert requested(merge) == "0.10.0"
    assert requested(head) == "0.11.0"


@pytest.mark.parametrize("path", ["CLA.md", "tests/test_cla_text.py"])
def test_code_class_runs_the_cla_text_test(path):
    # tests/test_cla_text.py hashes CLA.md, so a change to the agreement text must run the tests.
    assert in_class("code", path)


@pytest.mark.parametrize(
    "path",
    [
        "CONTRIBUTING.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        ".github/ISSUE_TEMPLATE/config.yml",
    ],
)
def test_the_github_template_inputs_run_the_tools_lane(path):
    # tests/test_github_templates.py couples these files, so a docs-only edit must run it.
    assert in_class("code", path)
    assert in_class("py-tools", path)


@pytest.mark.parametrize(
    "path",
    [
        "tests/test_user_text_literal_files.py",
        "ast-grep/rules/user-text-literal.yml",
        "ast-grep/tests/user-text-literal-test.yml",
    ],
)
def test_rust_class_runs_the_user_text_literal_coverage_test(path):
    # The test needs ast-grep, which only the Rust static job has, so the pytest job skips it.
    # A change to the test or to the rule must select the job that runs it.
    assert in_class("rust", path)


@pytest.mark.parametrize(
    "path",
    [
        "site/astro.config.mjs",
        "docs/site.toml",
        "docs/site-lint.toml",
        ".lychee.toml",
        "scripts/ci/check_site_links.sh",
        "scripts/ci/install_lychee.sh",
        "scripts/docs/build_site.py",
        "tests/docs/test_build.py",
        "schemas/v3/common.schema.json",
        "crates/slopvac-engine/src/lib.rs",
        "Cargo.lock",
        "rust-toolchain.toml",
        "mise.toml",
        "plugins/terms/terms/vendor.toml",
        ".github/workflows/docs-site.yml",
        "docs/guides/quick-start.md",
        "docs/landing.md",
        "scripts/docs/landing.py",
        "scripts/docs/landing-facts.json",
        "docs/reference/cli.md",
        "docs/contract/plugin-protocol.md",
        "slopvac.toml",
        "action.yml",
        # tests/docs/test_journey_step_state.py reads every journey file.
        "docs/journeys/J01-global-flags/journey.md",
        "docs/host-gates.toml",
    ],
)
def test_docs_site_class_includes(path):
    assert in_class("docs-site", path)


def _docs_site_steps() -> list[dict]:
    return load("docs-site.yml")["jobs"]["build"]["steps"]


def test_the_docs_site_checks_links_at_the_root_base_and_the_subpath_base():
    steps = _docs_site_steps()
    names = [s.get("name") for s in steps]
    actions = [s for s in steps if s.get("name") == "Install lychee"]
    # The install runs scripts/ci/install_lychee.sh with its own pins: no action and no override
    # of the URL or the digest. tests/test_install_lychee.py proves what the script checks.
    assert len(actions) == 1
    assert "uses" not in actions[0] and "env" not in actions[0]
    assert 'scripts/ci/install_lychee.sh "$RUNNER_TEMP/lychee-bin"' in actions[0]["run"]
    assert "LYCHEE_" not in actions[0]["run"]
    assert not any(s.get("uses", "").startswith("lycheeverse/") for s in steps)
    checks = [s for s in steps if "check_site_links.sh" in s.get("run", "")]
    assert [s["name"] for s in checks] == [
        "Check internal links at the root base",
        "Check internal links at the subpath base",
    ]
    for step in checks:
        assert "${{" not in step["run"]  # paths reach the script through env only
        assert set(step["env"]) == {"LINK_ROOT", "LINK_SITE", "LINK_OUT"}
        assert names.index(actions[0]["name"]) < steps.index(step)
    # The main build is the root base that slopvac.dev serves; a second build checks the
    # old Pages subpath. The root check runs after the artifact gains CNAME and redirects.
    finish = steps[names.index("Add the custom domain and the old-base redirects")]
    assert "scripts/docs/pages_artifact.py site/dist" in finish["run"]
    assert steps.index(finish) < steps.index(checks[0])
    subpath_build = next(
        s for s in steps if s.get("name") == "Build the site at the subpath base"
    )
    assert subpath_build["env"]["DOCS_BASE"] == "/slopvac/"
    assert steps.index(checks[0]) < steps.index(subpath_build) < steps.index(checks[1])
    # The SDK sections link the rustdoc and pdoc output by relative path, so the subpath tree
    # holds both before its link check: it copies the root tree's `api/`, pdoc output included.
    stage = steps[names.index("Add the API references to the subpath base")]
    assert 'cp -R site/dist/api "$RUNNER_TEMP/dist-subpath/api"' in stage["run"]
    assert names.index("Add the Python SDK reference to the site") < steps.index(stage)
    assert steps.index(subpath_build) < steps.index(stage) < steps.index(checks[1])
    upload = steps[names.index("Upload the Pages artifact")]
    assert upload["with"]["path"] == "site/dist"
    assert steps.index(finish) < steps.index(upload)
    # tests/docs/test_site_link_check.py plants a broken nested link at both bases; the
    # generator test step must run it with lychee required, not skipped.
    test_step = steps[names.index("Test the generator")]
    assert test_step["env"]["SLOPVAC_REQUIRE_LYCHEE"] == "1"


def test_the_docs_site_lints_the_assembled_guides_after_building_the_binary():
    steps = _docs_site_steps()
    names = [s.get("name") for s in steps]
    lint = steps[names.index("Lint the assembled guides")]
    assert "scripts/docs/lint_guides.py" in lint["run"]
    assert names.index("Build the slopvac binary") < names.index(
        "Lint the assembled guides"
    )
    assert "continue-on-error" not in lint


SDK_PAGE_INPUTS = [
    "packages/slopvac-plugin-ts/src/plugin.ts",
    "packages/slopvac-plugin-ts/api/plugin.d.ts",
    "packages/slopvac-plugin-ts/api/protocol.d.ts",
    "packages/slopvac-plugin/src/slopvac_plugin/_core.pyi",
    "crates/slopvac-plugin/examples/scorer.rs",
]


@pytest.mark.parametrize("path", SDK_PAGE_INPUTS)
def test_every_sdk_page_input_routes_to_the_docs_site_build(path):
    assert in_class("docs-site", path)
    assert in_class("docs-site", path, "removed")


@pytest.mark.parametrize("path", SDK_PAGE_INPUTS)
def test_every_sdk_page_input_triggers_the_pages_deploy(path):
    patterns = [glob_to_regex(g) for g in load("docs-deploy.yml")["on"]["push"]["paths"]]
    assert any(rx.fullmatch(path) for rx in patterns)


@pytest.mark.parametrize(
    "path",
    ["docs/landing.md", "scripts/docs/landing.py", "scripts/docs/landing-facts.json"],
)
def test_the_pages_deploy_runs_on_a_push_that_changes_the_landing_page(path):
    # A copy-only change must publish; the deploy filters by path, as ci-paths.yml does.
    patterns = load("docs-deploy.yml")["on"]["push"]["paths"]
    assert any(fnmatch.fnmatchcase(path, p) for p in patterns), path


def test_a_readme_change_routes_to_the_docs_site_build():
    # The install page of the site is the README's install section.
    assert in_class("docs-site", "README.md")
    assert in_class("docs-site", "README.md", "removed")


def test_the_pages_deploy_runs_on_a_main_push_that_changes_only_the_readme():
    # A README-only push must republish the install page it feeds.
    paths = load("docs-deploy.yml")["on"]["push"]["paths"]
    assert any(glob_to_regex(g).fullmatch("README.md") for g in paths)


def test_the_docs_site_checks_the_built_landing_page():
    # The post-build check reads site/dist: the headings and the font licence.
    steps = _docs_site_steps()
    check = [s for s in steps if s.get("name") == "Check the landing page headings"]
    assert len(check) == 1
    assert check[0]["run"] == "uv run python scripts/docs/landing.py site/dist"


def test_the_pages_deploy_runs_on_a_push_under_plugins():
    workflow = load("docs-deploy.yml")
    assert "plugins/**" in workflow["on"]["push"]["paths"]


def test_the_pages_deploy_runs_on_a_push_that_changes_only_the_host_gates():
    workflow = load("docs-deploy.yml")
    assert "docs/host-gates.toml" in workflow["on"]["push"]["paths"]


@pytest.mark.parametrize(
    "name", ["Install cargo-nextest", "Run the host tests that gate the recipe guide"]
)
@pytest.mark.parametrize(
    ("event", "upload", "runs"),
    [
        ("push", True, True),
        ("push", False, False),
        ("pull_request", False, True),
        ("merge_group", False, True),
    ],
)
def test_the_deploy_build_runs_the_gate_tests_before_it_uploads(
    name, event, upload, runs
):
    """docs-deploy.yml calls the build on a push with upload set; it must gate on fresh tests."""
    steps = _docs_site_steps()
    names = [s.get("name") for s in steps]
    step = steps[names.index(name)]
    context = {"github.event_name": event, "inputs.upload": upload}
    assert evaluate_expr(step["if"], context) is runs
    assert (
        names.index(name)
        < names.index("Generate the pages")
        < names.index("Upload the Pages artifact")
    )
    assert load("docs-deploy.yml")["jobs"]["build"]["with"]["upload"] == "true"


def test_the_egress_deny_steps_hide_no_firewall_failure():
    """scripts/docs/egress.py owns the rules; no step may swallow its failure."""
    steps = {s.get("name"): s for s in _docs_site_steps()}
    for name in ("Deny egress for the runner user", "Remove the egress deny"):
        run = steps[name]["run"]
        assert "scripts/docs/egress.py" in run
        assert "|| true" not in run and "|| continue" not in run
        assert "continue-on-error" not in steps[name]
    assert steps["Remove the egress deny"]["if"].startswith("always()")


def test_the_validation_plugins_smoke_runs_on_a_cli_dispatch_change():
    # The managed Python wiring lives in the CLI's dispatch, not in a pack or a plugins crate.
    paths = load("validation-plugins.yml")["on"]["pull_request"]["paths"]
    assert "crates/slopvac/src/run.rs" in paths
    assert "scripts/validation-plugins/**" in paths


@pytest.mark.parametrize(
    "path",
    [
        "evals/gate.py",
        "docs/contract/policies.md",
        "tests/test_style_presets.py",
    ],
)
def test_docs_site_class_excludes_unrelated_paths(path):
    assert not in_class("docs-site", path)


# --- job conditions ---------------------------------------------------------

TERM = re.compile(r"needs\.changes\.outputs(?:\.(\w+)|\['([\w-]+)'\]) == 'true'")


def evaluate(
    condition: str,
    true_outputs: set[str],
    event: str = "pull_request",
    leg: str | None = None,
    row: dict | None = None,
    mode: str | None = None,
    extra: dict | None = None,
    status: str = "success",
) -> bool:
    """Evaluate a test.yml job or step `if` with the shared Actions evaluator.

    `needs.changes.outputs.X == 'true'` terms become literal comparisons from
    `true_outputs`; `github.event_name` and `matrix.name` read `event` and `leg`.
    A matrix `row` also supplies `matrix.part` and `matrix.parts` when it has them.
    `mode` is the Rust test selection, by default the one no path narrows. `extra` adds
    context keys, such as the step outcomes a step condition reads.
    """
    expr = TERM.sub(
        lambda m: (
            "'true' == 'true'"
            if (m.group(1) or m.group(2)) in true_outputs
            else "'false' == 'true'"
        ),
        " ".join(condition.split()),
    )
    context = {
        "github.event_name": event,
        "needs.changes.result": "success",
        "needs.changes.outputs.rust_tests_mode": mode
        or unnarrowed_mode(
            {
                "EVENT_NAME": event,
                "FORCE_ALL": "true" if "force_all" in true_outputs else "false",
                "RUST": "true" if "rust" in true_outputs else "false",
            }
        ),
    }
    if leg is not None:
        context["matrix.name"] = leg
    for key in ("part", "parts"):
        if row is not None and key in row:
            context[f"matrix.{key}"] = row[key]
    context.update(extra or {})
    return evaluate_expr(expr, context, status=status)


def steps_passed(job: str) -> dict:
    """Every step of `job` with an id passed: the outcomes its later steps may read."""
    return {
        f"steps.{s['id']}.outcome": "success" for s in JOBS[job]["steps"] if "id" in s
    }


def job_step(job: str, name: str) -> dict:
    (found,) = [s for s in JOBS[job]["steps"] if s.get("name") == name]
    return found


def part_runs(
    job: str, name: str, true_outputs: set[str], event: str = "pull_request"
) -> bool:
    """Whether the step `name` of a job that holds parts runs, its setup having passed."""
    step = job_step(job, name)
    return evaluate(JOBS[job]["if"], true_outputs, event) and evaluate(
        step.get("if", "true"), true_outputs, event, extra=steps_passed(job)
    )


# The jobs that hold parts, with a check step of each part and the `changes` outputs that
# must all be true to select it (none: the part runs whenever its job does). The SDK and
# contracts parts read the plan's lane outputs.
PARTS = {
    ("fast-checks", "Ruff"): (),
    ("fast-checks", "hooks: prek"): (),
    ("fast-checks", "markdownlint"): ("lint", "docs"),
    ("fast-checks", "markdown audit: audit tracked Markdown"): ("docs",),
    ("fast-checks", "generated: regenerate and compare"): ("generated",),
    ("fast-checks", "release-workflow: install dist"): ("release-workflow",),
    ("fast-checks", "release-workflow: regenerate and compare"): ("release-workflow",),
    ("rust-build-checks", "musl: build"): ("rust",),
    ("rust-build-checks", "macOS: check"): ("rust",),
    ("pytest", "Run the sdk pytest lane"): ("test-sdk",),
    ("pytest", "Run the contracts pytest lane"): ("test-contracts",),
    ("pytest", "Run the live diagram adapter test"): ("diagram-adapter",),
}


@pytest.mark.parametrize(
    ("job", "klass"),
    [
        ("docs-site", "docs-site"),
        ("action-contract", "action"),
        ("a11y", "a11y"),
    ],
)
@pytest.mark.parametrize(
    ("true_outputs", "runs"),
    [
        (set(), False),
        ({"force_all"}, True),
        ({"__class__"}, True),
        ({"code", "rust", "docs"}, False),
    ],
)
def test_folded_job_runs_exactly_when_routed(job, klass, true_outputs, runs):
    outputs = {klass if o == "__class__" else o for o in true_outputs}
    assert evaluate(JOBS[job]["if"], outputs) is runs


def _workflow_steps():
    for path in sorted(WORKFLOWS.glob("*.yml")):
        for job in (load(path.name).get("jobs") or {}).values():
            for step in job.get("steps") or []:
                yield path.name, step


def test_no_workflow_names_an_msrv_toolchain():
    # Every Rust job installs the pinned toolchain through scripts/ci/install-rust-toolchain.sh
    # (test_rust_toolchain_helper.py), and CI does not check the rust-version floor.
    msrv = re.compile(r"msrv|\+\$\{?msrv|rust-version", re.IGNORECASE)
    found = [
        (name, text)
        for name, step in _workflow_steps()
        for text in (step.get("name") or "", step.get("run") or "")
        if msrv.search(text)
    ]
    assert found == []


@pytest.mark.parametrize(("job", "name"), sorted(PARTS), ids=lambda v: v)
def test_each_part_runs_exactly_when_its_classes_are_routed(job, name):
    needed = set(PARTS[(job, name)])
    assert part_runs(job, name, {"force_all"}) is True
    assert part_runs(job, name, needed) is True
    # Without one of its classes the part skips, and the others leave it alone.
    for missing in needed:
        assert part_runs(job, name, needed - {missing}) is False
    others = {
        "code",
        "rust",
        "docs",
        "lint",
        "generated",
        "release-workflow",
        "diagram-adapter",
        "test-sdk",
        "test-contracts",
    }
    assert part_runs(job, name, others - needed) is not needed


@pytest.mark.parametrize(("job", "name"), sorted(PARTS), ids=lambda v: v)
def test_a_part_runs_after_another_part_failed_and_not_after_a_cancel(job, name):
    outputs = {"force_all"}
    step = job_step(job, name)
    context = steps_passed(job)
    assert evaluate_expr(_routed(step["if"], outputs), context, status="failure")
    assert not evaluate_expr(_routed(step["if"], outputs), context, status="cancelled")


def _routed(condition: str, true_outputs: set[str]) -> str:
    """The condition with its `changes` terms decided from `true_outputs`."""
    return TERM.sub(
        lambda m: "true" if (m.group(1) or m.group(2)) in true_outputs else "false",
        " ".join(condition.split()),
    )


def steps_that_run(job: str, failing: str | None = None) -> set[str]:
    """The named steps of `job` that run on a pull request that routes every class.

    The steps are walked in order, as the runner does: a step runs when its `if` holds
    for the job status so far (a bare step reads `success()`), and it leaves the outcome
    `success`, `failure` (the step named `failing`) or `skipped` for the steps after it.
    """
    ran: set[str] = set()
    outcomes: dict = {}
    status = "success"
    for step in JOBS[job]["steps"]:
        name = step.get("name", step.get("uses", ""))
        runs = evaluate(
            step.get("if", "success()"), {"force_all"}, extra=outcomes, status=status
        )
        outcome = "skipped"
        if runs:
            ran.add(name)
            outcome = "failure" if name == failing else "success"
            if outcome == "failure":
                status = "failure"
        if "id" in step:
            outcomes[f"steps.{step['id']}.outcome"] = outcome
    return ran


@pytest.mark.parametrize(("job", "failing"), sorted(PARTS), ids=lambda v: v)
def test_a_failed_part_leaves_every_later_step_of_its_job_to_run(job, failing):
    # A merged job reports every failure: the setup chain reaches each later part after
    # an earlier part failed, so the job lists all the broken parts at once. The steps
    # that depend on the failed step's own outcome are the only ones that may skip.
    baseline = steps_that_run(job)
    assert failing in baseline
    after = steps_that_run(job, failing)
    names = [s.get("name", s.get("uses", "")) for s in JOBS[job]["steps"]]
    later = set(names[names.index(failing) + 1 :])
    own_id = job_step(job, failing).get("id")
    dependents = {
        s.get("name", s.get("uses", ""))
        for s in JOBS[job]["steps"]
        if own_id and f"steps.{own_id}." in s.get("if", "")
    }
    assert (baseline & later) - after <= dependents


def test_the_contracts_setup_chain_runs_after_the_sdk_lane_failed():
    after = steps_that_run("pytest", "Run the sdk pytest lane")
    for name in (
        "Install cargo-nextest",
        "Build the slopvac binary",
        "Run the contracts pytest lane",
        "Run the live diagram adapter test",
    ):
        assert name in after, name


@pytest.mark.parametrize(
    ("true_outputs", "runs"),
    [
        (set(), False),
        ({"force_all"}, True),
        ({"fuzz-locks"}, True),
        ({"code", "rust", "docs"}, False),
    ],
)
def test_the_fuzz_lock_step_runs_exactly_when_routed(true_outputs, runs):
    # The check is a step of fast-checks, which runs on every pull request and queue entry.
    assert evaluate(JOBS["fast-checks"]["if"], true_outputs) is True
    assert (
        part_runs("fast-checks", "Fuzz locks match the workspace lock", true_outputs)
        is runs
    )


@pytest.mark.parametrize(
    ("true_outputs", "runs"),
    [
        (set(), False),
        ({"force_all"}, False),
        ({"fuzz-locks"}, False),
        ({"code", "rust", "docs"}, False),
        ({"fuzz-crate"}, True),
    ],
)
def test_the_fuzz_crate_step_runs_only_for_the_fuzz_crate_class(true_outputs, runs):
    assert part_runs("fast-checks", "Fuzz crate fmt, clippy and unit tests", true_outputs) is runs


@pytest.mark.parametrize(
    ("path", "routed"),
    [
        ("fuzz/src/lsp.rs", True),
        ("fuzz/fuzz_targets/lsp.rs", True),
        ("fuzz/Cargo.toml", True),
        ("fuzz/Cargo.lock", True),
        ("fuzz/seeds/config_load/rv-panic-x", False),
        ("fuzz/budgets.toml", False),
        ("crates/slopvac-engine/src/lint.rs", False),
    ],
)
def test_only_the_fuzz_crate_sources_route_to_the_fuzz_crate_class(path, routed):
    assert ("fuzz-crate" in classes_of([path])) is routed


def test_a_change_to_the_prek_config_alone_runs_the_tools_lane():
    # tests/test_precommit_fuzz_hooks.py reads the config, so the config must reach its lane.
    assert "py-tools" in classes_of([".pre-commit-config.yaml"])


PLUGIN_ROUTED = (
    "Plugins: Refuse a releasing title on a plugin directory change",
    "Plugins: Select the changed plugins",
)


@pytest.mark.parametrize(
    ("true_outputs", "runs"),
    [
        (set(), False),
        ({"force_all"}, True),
        ({"plugins"}, True),
        ({"code", "rust", "docs"}, False),
    ],
)
def test_the_plugin_steps_run_exactly_when_routed(true_outputs, runs):
    # The plugin checks are steps of fast-checks. The first two read the routing; every
    # later one reads what the selection step found, so it skips when that step skipped.
    steps = JOBS["fast-checks"]["steps"]
    plugin = [s for s in steps if s["name"].startswith("Plugins: ")]
    routed = [s for s in plugin if s["name"] in PLUGIN_ROUTED]
    assert [s["name"] for s in routed] == list(PLUGIN_ROUTED)
    for step in routed:
        assert part_runs("fast-checks", step["name"], true_outputs) is runs, step["name"]
    for step in plugin:
        if step not in routed:
            assert re.search(r"steps\.(select|release)\.outputs\.", step["if"]), step[
                "name"
            ]
    # Nothing but plugin steps follow the first one, so no other check reads their state.
    first = steps.index(plugin[0])
    assert steps[first:] == plugin


ADAPTER = ("pytest", "Run the live diagram adapter test")


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-diagrams/src/mermaid.rs",
        "crates/slopvac-engine/src/lint.rs",
        "crates/slopvac-parse/src/lib.rs",
        "crates/slopvac-text/src/lib.rs",
        "evals/diagrams.py",
        "tests/test_evals_diagrams.py",
        "tests/fixtures/diagram_eval_output.json",
    ],
)
def test_live_adapter_path_also_runs_the_python_suite(path):
    # Main classifies these paths as `code`, so a pytest lane runs with the adapter.
    outputs = classes_of([path])
    assert {"diagram-adapter", "code"} <= outputs
    assert part_runs(*ADAPTER, outputs) is True
    assert lanes_for([path])


def test_adapter_class_alone_runs_the_adapter_and_not_the_python_suite():
    # The gates are isolated: the adapter part fires on its own class, and the
    # Python suite does not fire on it.
    outputs = {"diagram-adapter"}
    assert part_runs(*ADAPTER, outputs) is True
    assert not part_runs("pytest", "Run the sdk pytest lane", outputs)
    assert not part_runs("pytest", "Run the contracts pytest lane", outputs)
    assert selected_lanes(outputs) == set()
    assert "pytest" in selected(outputs)


@pytest.mark.parametrize("path", ["README.md", "docs/design/slopvac-3.md"])
def test_prose_change_runs_neither_the_adapter_nor_the_python_suite(path):
    outputs = classes_of([path])
    assert evaluate(JOBS["pytest"]["if"], outputs) is False
    assert lanes_for([path]) == set()


def test_live_diagram_adapter_pytest_step_requires_the_real_engine():
    step = job_step(*ADAPTER)
    assert "pytest" in step["run"]
    assert step.get("env", {}).get("SLOPVAC_EVALS_LIVE_ENGINE") == "1"


def test_the_build_tree_job_puts_uv_in_a_trusted_directory_before_nextest():
    steps = JOBS["rust-doctests"]["steps"]
    names = [step.get("name", "") for step in steps]
    trusted = names.index("Put uv in a trusted directory")
    run = steps[trusted]["run"]
    assert '"$HOME/.local/bin/uv"' in run
    assert '"$HOME/.local/bin" >> "$GITHUB_PATH"' in run
    assert names.index("Install uv for the plugin conformance suite") < trusted
    assert trusted < names.index("Test the binaries that need the build tree")


@pytest.mark.parametrize(
    ("condition", "outputs", "expected"),
    [
        (
            "needs.changes.outputs.a == 'true' || needs.changes.outputs.b == 'true'",
            {"a"},
            True,
        ),
        (
            "needs.changes.outputs.a == 'true' || needs.changes.outputs.b == 'true'",
            set(),
            False,
        ),
        (
            "needs.changes.outputs.a == 'true' && needs.changes.outputs['b'] == 'true'",
            {"a"},
            False,
        ),
        (
            "needs.changes.outputs.a == 'true' && needs.changes.outputs['b'] == 'true'",
            {"a", "b"},
            True,
        ),
    ],
)
def test_evaluator_distinguishes_or_from_and(condition, outputs, expected):
    assert evaluate(condition, outputs) is expected


def classes_of(paths: list[str]) -> set[str]:
    return {klass for klass in CLASSES for path in paths if in_class(klass, path)}


def lanes_for(paths: list[str], event: str = "pull_request") -> set[str]:
    """The pytest lanes the plan selects for a change to `paths`."""
    return selected_lanes(classes_of(paths), event)


DOCS_ONLY = ["README.md", "docs/design/slopvac-3.md", "docs/guide/start.md"]
PYTHON_ONLY = [
    "tests/test_style_presets.py",
    "tests/test_release_please_config.py",
]
HEAVY = [
    "rust-static",
    "rust",
    "rust-build-checks",
]


@pytest.mark.parametrize(
    ("paths", "expected"),
    [
        (DOCS_ONLY, dict.fromkeys(HEAVY, False)),
        (PYTHON_ONLY, dict.fromkeys(HEAVY, False)),
    ],
    ids=["docs-only", "python-only"],
)
def test_docs_and_python_changes_skip_the_rust_legs(paths, expected):
    outputs = classes_of(paths)
    assert {job: evaluate(JOBS[job]["if"], outputs) for job in HEAVY} == expected


def test_a_starter_config_only_change_reaches_the_prose_gate():
    # The prose gate of fast-checks scopes itself on the `lint` and `docs` classes, and its
    # gate step runs once the scope and the binary are ready.
    outputs = classes_of(["crates/slopvac/templates/slopvac.toml"])
    assert {"lint", "docs"} <= outputs
    assert part_runs("fast-checks", "prose: scope the prose gate", outputs) is True
    assert (
        part_runs("fast-checks", "prose: scope the prose gate", outputs - {"docs"})
        is False
    )
    (prose,) = [
        s
        for s in JOBS["fast-checks"]["steps"]
        if "\"$SLOPVAC_BIN\" lint" in s.get("run", "")
    ]
    ready = {
        "steps.scope.outcome": "success",
        "steps.binary.outcome": "success",
        "steps.binary.outputs.cache-hit": "true",
    }
    assert evaluate_expr(prose["if"], ready) is True
    assert (
        evaluate_expr(prose["if"], {**ready, "steps.scope.outcome": "skipped"}) is False
    )


# The path the prose gate and the audit read the restored binary from, and the one the
# main-branch writer saves. It is outside target/, which rust-cache rewrites.
PROSE_BIN = "${{ runner.temp }}/slopvac-bin/slopvac"


@pytest.mark.parametrize(
    "paths",
    [
        # The files of PR #1714, whose prose gate exited 127 (run 51649934902).
        [
            ".github/workflows/codspeed.yml",
            "docs/testing-rust.md",
            "scripts/ci/codspeed_plan.py",
            "tests/test_codspeed_plan.py",
        ],
        ["scripts/ci/rust_test_filter.py", "docs/testing-rust.md"],
    ],
    ids=["pr-1714", "ci-script-and-doc"],
)
def test_rust_cache_after_the_restore_cannot_remove_the_prose_binary(paths):
    outputs = classes_of(paths)
    assert {"docs", "generated"} <= outputs
    steps = JOBS["fast-checks"]["steps"]
    names = [s.get("name") for s in steps]
    restore = names.index("docs: restore the trusted-main debug binary")
    (cache,) = [
        i
        for i, s in enumerate(steps)
        if s.get("name") == "Cache cargo artifacts" and "rust-cache@" in s.get("uses", "")
    ]
    hit = {**steps_passed("fast-checks"), "steps.binary.outputs.cache-hit": "true"}
    # On a cache hit both run, rust-cache second: the order that deleted the binary.
    assert evaluate(steps[restore]["if"], outputs, extra=hit) is True
    assert evaluate(steps[cache]["if"], outputs, extra=hit) is True
    assert restore < cache
    assert steps[restore]["with"]["path"] == PROSE_BIN
    # No step that runs after rust-cache reads the binary from target/: none of its script
    # lines, env values or inputs names the build output.
    later = [s for s in steps[cache + 1 :] if evaluate(s.get("if", "true"), outputs, extra=hit)]
    assert not [s["name"] for s in later if "target/debug/slopvac" in s.get("run", "")]
    assert not [
        s["name"]
        for s in later
        for value in (*s.get("env", {}).values(), *s.get("with", {}).values())
        if "target/debug/slopvac" in str(value)
    ]
    gate = job_step("fast-checks", "prose: gate this repo's own docs")
    audit = job_step("fast-checks", "markdown audit: audit tracked Markdown")
    assert gate in later and audit in later
    assert gate["env"]["SLOPVAC_BIN"] == PROSE_BIN
    assert gate["run"].count('"$SLOPVAC_BIN" lint') == 2
    assert audit["with"]["slopvac-bin"] == PROSE_BIN


CONSUMERS = ["prose: gate this repo's own docs", "markdown audit: audit tracked Markdown"]


@pytest.mark.parametrize(
    ("cache_hit", "build", "runs"),
    [
        # A hit skips the build: both consumers must still run.
        ("true", "skipped", True),
        # A miss: neither runs before the build succeeds, or when it fails.
        ("false", "skipped", False),
        ("false", "failure", False),
        ("false", "success", True),
    ],
    ids=["hit-build-skipped", "miss-build-pending", "miss-build-failed", "miss-build-passed"],
)
def test_the_binary_consumers_run_on_a_hit_and_after_a_successful_build(
    cache_hit, build, runs
):
    outputs = {"docs"}
    state = {
        **steps_passed("fast-checks"),
        "steps.binary.outputs.cache-hit": cache_hit,
        "steps.build.outcome": build,
    }
    assert {
        name: evaluate(job_step("fast-checks", name)["if"], outputs, extra=state)
        for name in CONSUMERS
    } == dict.fromkeys(CONSUMERS, runs)


def run_fallback_build(script: str, tmp: Path) -> Path:
    """Run a build step's `run` script with a stub `cargo`; return the runner temp dir.

    The stub writes an executable at target/debug/slopvac, as `cargo build -p slopvac` does.
    """
    stub_dir = tmp / "stub"
    stub_dir.mkdir()
    stub = stub_dir / "cargo"
    stub.write_text(
        "#!/bin/sh\n"
        "mkdir -p target/debug && printf '#!/bin/sh\\n' > target/debug/slopvac"
        " && chmod 0755 target/debug/slopvac\n"
    )
    stub.chmod(0o755)
    work, runner_temp = tmp / "work", tmp / "runner-temp"
    work.mkdir()
    runner_temp.mkdir()
    env = {
        "PATH": f"{stub_dir}:{os.environ['PATH']}",
        "RUNNER_TEMP": str(runner_temp),
        "HOME": str(tmp),
    }
    subprocess.run(
        ["bash", "-eo", "pipefail", "-c", script],
        cwd=work,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    return runner_temp


def fallback_builds() -> list:
    """The three fallback build steps, each with the binary restore step of its job."""
    jobs = [
        (JOBS["fast-checks"]["steps"], "docs: build the slopvac binary"),
        (load("markdown-audit.yml")["jobs"]["warm-cache"]["steps"], "Build the slopvac binary"),
        (
            load("markdown-audit.yml")["jobs"]["inventory-and-audit"]["steps"],
            "Build the slopvac binary",
        ),
    ]
    found = []
    for position, (steps, build_name) in enumerate(jobs):
        (build,) = [s for s in steps if s.get("name") == build_name]
        # fast-checks also restores pinact's aqua registry (tests/test_aqua_registry_cache.py).
        (restore,) = [
            s
            for s in steps
            if s.get("uses", "").startswith("actions/cache/restore@")
            and "slopvac-bin" in s["with"]["path"]
        ]
        found.append(pytest.param(build, restore, id=f"build-{position}"))
    return found


def restore_path(runner_temp: Path, step: dict) -> Path:
    declared = step["with"]["path"]
    assert declared.startswith("${{ runner.temp }}/")
    return runner_temp / declared.removeprefix("${{ runner.temp }}/")


@pytest.mark.parametrize(("build", "restore"), fallback_builds())
def test_a_fallback_build_leaves_an_executable_where_the_restore_reads_it(
    build, restore, tmp_path
):
    runner_temp = run_fallback_build(build["run"], tmp_path)
    binary = restore_path(runner_temp, restore)
    assert binary.is_file()
    assert os.access(binary, os.X_OK)


@pytest.mark.parametrize(("build", "restore"), fallback_builds())
def test_a_fallback_build_without_the_copy_leaves_no_binary(build, restore, tmp_path):
    # The check above must be able to fail: the same script without its `install` line
    # builds into target/ and leaves nothing at the restore path.
    lines = build["run"].splitlines()
    kept = [line for line in lines if not line.lstrip().startswith("install ")]
    assert len(kept) == len(lines) - 1
    runner_temp = run_fallback_build("\n".join(kept), tmp_path)
    assert not restore_path(runner_temp, restore).exists()


def test_the_main_writer_saves_the_binary_at_the_path_the_prose_gate_restores():
    jobs = load("markdown-audit.yml")["jobs"]
    for job, uses in [
        ("warm-cache", "actions/cache/restore@"),
        ("warm-cache", "actions/cache/save@"),
        ("inventory-and-audit", "actions/cache/restore@"),
    ]:
        (step,) = [s for s in jobs[job]["steps"] if s.get("uses", "").startswith(uses)]
        assert step["with"]["path"] == PROSE_BIN, (job, uses)
    for job in ("warm-cache", "inventory-and-audit"):
        (build,) = [s for s in jobs[job]["steps"] if s.get("name") == "Build the slopvac binary"]
        assert build["run"].rstrip().endswith(
            'target/debug/slopvac "$RUNNER_TEMP/slopvac-bin/slopvac"'
        )
    (audit,) = [s for s in jobs["inventory-and-audit"]["steps"] if "slopvac-bin" in s.get("with", {})]
    assert audit["with"]["slopvac-bin"] == PROSE_BIN


@pytest.mark.parametrize("path", ["docs/new-guide.md", "docs/design/x.md", "README.md"])
def test_any_markdown_change_routes_to_the_docs_class(path):
    # The prose job lints the whole `docs` tree, so a new doc must reach it.
    assert in_class("docs", path)


@pytest.mark.parametrize(
    "path",
    [
        "packages/slopvac-plugin-ts/src/plugin.ts",
        "packages/slopvac-plugin-ts/src/errors.ts",
        "packages/slopvac-plugin-ts/src/protocol.ts",
        "packages/slopvac-plugin-ts/tsconfig.json",
        "packages/slopvac-plugin-ts/tsconfig.dts.json",
        "packages/slopvac-plugin-ts/package.json",
        "packages/slopvac-plugin-ts/scripts/gen-dts.mjs",
        "packages/slopvac-plugin-ts/api/plugin.d.ts",
        "packages/slopvac-plugin-ts/api/protocol.d.ts",
    ],
)
def test_every_input_and_output_of_the_typescript_declarations_routes_to_the_drift_job(
    path,
):
    assert in_class("generated", path)
    assert in_class("generated", path, "removed")


@pytest.mark.parametrize(
    "path",
    [
        "scripts/contract/convert_rules_v2_to_v3.py",
        "scripts/contract/v3_rule_overrides.json",
        "scripts/contract/v3_added_rules.json",
        "docs/contract/compat/removed-rules.toml",
        "tests/fixtures/rules-2x/ai-residue.yml",
        "crates/slopvac-plugin-loader/core/categories/ai-residue.json",
    ],
)
def test_every_input_and_output_of_the_core_categories_routes_to_the_drift_job(path):
    # scripts/generated.py's core-categories entry: a PR that changes only one of them must
    # still run the regeneration.
    assert in_class("generated", path)
    assert in_class("generated", path, "removed")


def test_the_generated_landing_facts_route_to_the_drift_job_and_the_docs_site():
    # scripts/generated.py writes this file from the Rust registries; a hand edit must reach
    # the drift check, and the site reads it.
    path = "scripts/docs/landing-facts.json"
    assert in_class("generated", path)
    assert in_class("generated", path, "removed")
    assert in_class("docs-site", path)


def test_the_generated_error_codes_file_routes_to_rust():
    # `task generated` regenerates the file from the message registry in the Rust job.
    assert in_class("rust", "docs/reference/error-codes.json")


def test_the_generated_rules_reference_routes_to_rust():
    # crates/slopvac/tests/it/reference.rs compares the committed file in the Rust job.
    assert in_class("rust", "docs/reference/rules.md")


def test_the_generated_codes_file_routes_to_rust_and_the_docs_site():
    # `task generated` regenerates the file in the Rust job, and the site reads it.
    path = "docs/reference/plugin-protocol-codes.json"
    assert in_class("rust", path)
    assert in_class("docs-site", path)


def test_a_shared_test_fixture_outside_crates_routes_to_rust():
    # test-support/child_writer.rs is included by integration targets and by a unit test of
    # slopvac. A change to only that file must run the Rust checks that build the fixtures.
    assert in_class("rust", "test-support/child_writer.rs")


@pytest.mark.parametrize(
    "path",
    [
        "schemas/v3/tagger.schema.json",
        "schemas/v3/conformance/blocklist/invalid/cases.toml",
    ],
)
def test_schema_changes_route_to_rust(path):
    # Rust crates load the schema files and the corpus, so a schema-only change must run Rust CI.
    assert in_class("rust", path)


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-engine/tests/fixtures/x.json",
        "crates/slopvac-rules/tests/fixtures/x.json",
        "crates/slopvac-plugin-loader/core/categories/x.json",
    ],
)
def test_fixtures_read_by_contract_tests_run_the_full_suite(path):
    assert "test-contracts" in lanes_for([path])


@pytest.mark.parametrize(
    "path", ["crates/slopvac/src/main.rs", "crates/slopvac-config/src/lib.rs"]
)
def test_a_cli_crate_change_runs_the_binary_backed_lane(path):
    # The CLI crates hold behaviour that the Python contracts drive through the binary.
    assert "test-contracts" in lanes_for([path])


def test_a_download_script_change_runs_the_tooling_lane():
    # tests/test_ci_tool_downloads.py reads scripts/*.sh.
    assert lanes_for(["scripts/install_release_archive.sh"]) == {"test-tools"}


@pytest.mark.parametrize(
    "path", ["Taskfile.yml", "mise.toml", "mise.lock", "scripts/task/lint.sh"]
)
def test_a_taskfile_or_task_pin_change_runs_the_tooling_lane(path):
    # tests/test_taskfile*.py run the pinned Task against Taskfile.yml in that lane.
    assert "test-tools" in lanes_for([path])


def test_the_tooling_lane_installs_pinned_task_and_fails_without_it():
    job = JOBS["test-tools"]
    assert job["env"]["SLOPVAC_REQUIRE_TASK"] == "1"
    step = next(s for s in job["steps"] if s.get("name") == "Install Task")
    assert step["with"]["install_args"] == "task"  # mise.toml holds the version pin


def test_the_task_pin_has_a_checksum_for_every_ci_platform_in_the_lock_file():
    # `mise install --locked task` rejects a pin that mise.lock lacks.
    pin = tomllib.loads((ROOT / "mise.toml").read_text("utf-8"))["tools"]["task"]
    entries = tomllib.loads((ROOT / "mise.lock").read_text("utf-8"))["tools"]["task"]
    entry = next(e for e in entries if e["version"] == pin)
    platforms = {
        k.removeprefix("platforms."): v
        for k, v in entry.items()
        if k.startswith("platforms.")
    }
    assert set(platforms) == {"linux-x64", "linux-arm64", "macos-arm64"}
    assert all(v["checksum"].startswith("sha256:") for v in platforms.values())


@pytest.mark.parametrize(
    "path",
    [
        "crates/slopvac-report/src/lib.rs",
        "crates/slopvac-engine/src/lib.rs",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
    ],
)
def test_a_change_to_the_binary_sources_runs_the_real_binary_suites(path):
    outputs = classes_of([path])
    assert {"code", "action"} <= outputs
    assert "test-contracts" in lanes_for([path])
    assert evaluate(JOBS["action-contract"]["if"], outputs) is True


def test_a_change_to_the_action_alone_runs_its_contract_tests():
    # tests/test_action_v3.py reads action.yml, so the binary-backed lane must run.
    outputs = classes_of(["action.yml"])
    assert {"code", "action"} <= outputs
    assert "test-contracts" in lanes_for(["action.yml"])
    assert evaluate(JOBS["action-contract"]["if"], outputs) is True


@pytest.mark.parametrize("path", ["README.md", "docs/design/x.md"])
def test_prose_only_changes_skip_the_action_contract_job(path):
    assert evaluate(JOBS["action-contract"]["if"], classes_of([path])) is False


def test_the_contracts_job_builds_the_binary_before_it_runs_the_suites():
    steps = JOBS["pytest"]["steps"]
    build = job_step("pytest", "Build the slopvac binary")
    lane = job_step("pytest", "Run the contracts pytest lane")
    assert build["run"] == "cargo build --locked -p slopvac"
    assert lane["env"]["SLOPVAC_BIN"].endswith("/target/debug/slopvac")
    assert "SLOPVAC_BIN" not in JOBS["pytest"]["env"]
    assert steps.index(build) < steps.index(lane)
    # The lane waits for the build.
    failed = {**steps_passed("pytest"), f"steps.{build['id']}.outcome": "failure"}
    assert not evaluate(lane["if"], {"force_all"}, extra=failed)


@pytest.mark.parametrize(
    ("job", "name"),
    [("pytest", "Run the sdk pytest lane"), ("test-tools", "Run the tools pytest lane")],
)
def test_the_lanes_without_a_binary_fail_a_test_that_needs_one(job, name):
    # With no binary built, SLOPVAC_REQUIRE_BIN turns a skip into a failure. The SDK lane
    # shares its job with the contracts build, so it runs before that build.
    steps = JOBS[job]["steps"]
    lane = job_step(job, name)
    env = {**JOBS[job].get("env", {}), **lane.get("env", {})}
    assert env["SLOPVAC_REQUIRE_BIN"] == "1"
    assert "SLOPVAC_BIN" not in env
    builds = [i for i, s in enumerate(steps) if "cargo build" in s.get("run", "")]
    assert all(i > steps.index(lane) for i in builds)


@pytest.mark.parametrize(
    ("job", "workflow"),
    [
        ("docs-site", "docs-site.yml"),
        ("action-contract", "action-test.yml"),
    ],
)
def test_folded_job_calls_its_workflow_with_read_only_token(job, workflow):
    call = JOBS[job]
    assert call["uses"] == f"./.github/workflows/{workflow}"
    assert call["permissions"] == {"contents": "read"}


# --- workflow triggers and permissions ---------------------------------------


@pytest.mark.parametrize("workflow", ["docs-site.yml", "action-test.yml"])
def test_folded_workflow_has_no_standalone_pr_or_push_trigger(workflow):
    triggers = load(workflow)["on"]
    assert "workflow_call" in triggers
    assert not {"pull_request", "pull_request_target", "push"} & set(triggers)


def test_pages_permissions_exist_only_on_the_main_deploy_job():
    holders = []
    for name in ("docs-site.yml", "docs-deploy.yml"):
        for job_name, job in load(name)["jobs"].items():
            perms = job.get("permissions") or {}
            if "pages" in perms or "id-token" in perms:
                holders.append((name, job_name, job["if"]))
    assert len(holders) == 1
    name, job_name, condition = holders[0]
    assert (name, job_name) == ("docs-deploy.yml", "deploy")
    assert "github.ref == 'refs/heads/main'" in condition


def test_docs_deploy_runs_on_pushes_to_main():
    assert load("docs-deploy.yml")["on"]["push"]["branches"] == ["main"]


def test_docs_deploy_never_runs_on_a_tag_push():
    # The site goes live with 3.0.0 by a push to main; no release or candidate tag publishes it.
    assert "tags" not in load("docs-deploy.yml")["on"]["push"]


@pytest.mark.parametrize(
    ("ref", "deploys"),
    [
        ("refs/heads/main", True),
        ("refs/tags/v3.0.0", False),
        ("refs/tags/rc/v3.0.0-rc.11", False),
        ("refs/heads/docs/landing-page", False),
        ("refs/pull/1/merge", False),
    ],
)
def test_the_pages_deploy_job_runs_on_main_only(ref, deploys):
    condition = load("docs-deploy.yml")["jobs"]["deploy"]["if"]
    assert evaluate_expr(condition, {"github.ref": ref}) is deploys


def test_docs_deploy_never_runs_on_pull_requests():
    assert "pull_request" not in load("docs-deploy.yml")["on"]


# --- the Tests gate ---------------------------------------------------------

GATE = JOBS["ci-gate"]
PLAN_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "plan")
FLAG_ENV = {
    "FORCE_ALL": "force_all",
    "CODE": "code",
    "PY_SDK": "py-sdk",
    "PY_TOOLS": "py-tools",
    "PY_CONTRACTS": "py-contracts",
    "RUST": "rust",
    "FUZZ_LOCKS": "fuzz-locks",
    "GENERATED": "generated",
    "ACTION": "action",
    "LINT": "lint",
    "DOCS": "docs",
    "DOCS_SITE": "docs-site",
    "DIAGRAM_ADAPTER": "diagram-adapter",
    "PLUGINS": "plugins",
    "A11Y": "a11y",
    "ACCURACY": "accuracy",
}
# The gated jobs that run on every pull request, merge group and dispatch, whatever the diff.
ALWAYS = {
    "fast-checks",
    "static-checks",
    "hygiene",
}
SCANS = {"static-checks", "hygiene"}
# Gated jobs that run on one event only, whatever the classification.
EVENT_ONLY = {
    "codeql": "workflow_dispatch",
    "heavy": "workflow_dispatch",
    "rust-cache-warm": "push",
}
# Gated jobs that the changed files route on every event, forced or not: the OS-surface legs
# (scripts/ci/os_surface.py; tests/test_ci_os_surface.py checks their routing).
DIFF_ROUTED = {"rust-os"}
# Gated jobs that only their own path class routes: a forced run does not select them. A dispatch
# has no diff, so it skips them, and the heavy tier runs the accuracy ratchet there.
CLASS_ROUTED = {"accuracy"}


def every_suite(event: str) -> set[str]:
    """The gated jobs a forced run selects on `event`."""
    jobs = set(PLAN_KEYS) - DIFF_ROUTED - CLASS_ROUTED
    jobs -= {job for job, only in EVENT_ONLY.items() if only != event}
    return jobs


def plan_env(
    flags: set[str],
    event: str,
    scope: tuple[str, str, str] = ("all", "--workspace", "--workspace"),
) -> dict[str, str]:
    """The environment of the `plan` step when the classification set `flags`."""
    env = {k: "true" if v in flags else "false" for k, v in FLAG_ENV.items()}
    env["EVENT_NAME"] = event
    env["RUST_SCOPE"], env["RUST_MODIFIED"], env["RUST_AFFECTED"] = scope
    return env


def plan_for(
    flags: set[str],
    event: str = "pull_request",
    scope: tuple[str, str, str] = ("all", "--workspace", "--workspace"),
) -> tuple[dict | None, str]:
    """The plan the `changes` job writes when the classification set `flags`."""
    return run_plan(plan_env(flags, event, scope))


def selected(flags: set[str], event: str = "pull_request") -> set[str]:
    plan, printed = plan_for(flags, event)
    assert plan is not None, printed
    return {job for job, runs in plan.items() if runs}


def selected_lanes(flags: set[str], event: str = "pull_request") -> set[str]:
    """The pytest lanes whose `changes` output the plan writes as true."""
    written, printed = run_plan_outputs(
        plan_env(flags, event, ("all", "--workspace", "--workspace"))
    )
    assert written is not None, printed
    return {lane for lane in LANES if written[lane] == "true"}


def test_the_plan_step_passes_every_flag_and_the_scope():
    declared = set(FLAG_ENV) | {
        "EVENT_NAME",
        "RUST_SCOPE",
        "RUST_MODIFIED",
        "RUST_AFFECTED",
        "RUST_TESTS_MODE",
        "RUST_TESTS_FILTER",
        "RUST_TESTS_PACKAGES",
        "OS_LEGS",
    }
    assert set(PLAN_STEP["env"]) == declared
    assert PLAN_STEP["env"]["OS_LEGS"] == "${{ steps.os.outputs.os_legs }}"
    for output in ("mode", "filter", "packages"):
        assert PLAN_STEP["env"][f"RUST_TESTS_{output.upper()}"] == (
            "${{ steps.tests.outputs.rust_tests_" + output + " }}"
        )
    for key, output in FLAG_ENV.items():
        if key != "FORCE_ALL":
            assert PLAN_STEP["env"][key] == "${{ steps.filter.outputs." + output + " }}"
    assert PLAN_STEP["env"]["FORCE_ALL"] == "${{ steps.force.outputs.force_all }}"
    assert PLAN_STEP["run"] == "python3 scripts/ci/ci_plan.py"
    assert JOBS["changes"]["outputs"]["plan"] == "${{ steps.plan.outputs.plan }}"
    assert JOBS["changes"]["outputs"]["heavy"] == "${{ steps.plan.outputs.heavy }}"
    assert JOBS["changes"]["outputs"]["stages"] == "${{ steps.plan.outputs.stages }}"
    for output in (
        "test-sdk",
        "test-tools",
        "test-contracts",
        "rust_parts",
        "rust_profile",
        "rust-os",
    ):
        assert (
            JOBS["changes"]["outputs"][output]
            == "${{ steps.plan.outputs." + output + " }}"
        )


def test_ci_gate_reads_the_plan_of_the_changes_job():
    # The shared ci-gate fails unless `changes` succeeded and every gated job ran or
    # skipped as its plan says; a draft fails it too (ci-workflows docs/ci-gate.md).
    assert GATE["uses"].startswith(SHARED + "ci-gate.yml@")
    assert GATE["with"] == {
        "needs": "${{ toJSON(needs) }}",
        "plan": "${{ needs.changes.outputs.plan }}",
        "planner": "changes",
        "stages": "${{ needs.changes.outputs.stages }}",
        # The verdict job folds the heavy tier's verdict (BaseLoader: strings).
        "heavy-gate": "true",
        # The title is checked in the gate; ci-gate-carry re-checks it on a body edit.
        "pr-title": "true",
        "pr-title-scope-pattern": r"[^()\s]+",
    }
    assert GATE["permissions"] == {}


def test_the_plan_names_every_gated_job():
    plan, printed = plan_for({"force_all"})
    assert plan is not None, printed
    assert set(plan) == PLAN_KEYS


LANES = {"test-sdk", "test-tools", "test-contracts"}
# Plan outputs that a job or step condition reads as its own `changes` output: the heavy
# tier, the OS-surface legs and the pytest lanes (`test-tools` is also a plan key; the other
# two are parts of the `pytest` job).
PLAN_OUTPUTS = {"heavy", "rust-os", *LANES}
RUST_JOBS = {
    "rust-static",
    "rust",
    "rust-doctests",
    "rust-build-checks",
}


@pytest.mark.parametrize(
    ("flags", "jobs"),
    [
        (set(), set()),
        ({"docs-site"}, {"docs-site"}),
        ({"action"}, {"action-contract"}),
        ({"diagram-adapter"}, {"pytest"}),
        # The plugin checks are steps of fast-checks, which always runs.
        ({"plugins"}, set()),
        ({"a11y"}, {"a11y"}),
        ({"accuracy"}, {"accuracy"}),
        # The fuzz-lock check, the generated files, the lint suites and the Markdown audit
        # are parts of fast-checks, which always runs.
        ({"fuzz-locks"}, set()),
        ({"generated"}, set()),
        ({"docs"}, set()),
        ({"lint"}, set()),
        ({"rust"}, RUST_JOBS),
        ({"code"}, {"pytest", "test-tools"}),
        ({"py-sdk"}, {"pytest"}),
        ({"py-tools"}, {"test-tools"}),
        ({"py-contracts"}, {"pytest"}),
        ({"code", "py-tools"}, {"test-tools"}),
    ],
)
def test_the_plan_selects_the_jobs_of_each_matched_class(flags, jobs):
    assert selected(flags) == ALWAYS | jobs


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "workflow_dispatch"])
def test_a_forced_run_selects_every_gated_job_of_its_event(event):
    assert selected({"force_all"}, event) == every_suite(event)
    for job, only in EVENT_ONLY.items():
        assert (job in selected({"force_all"}, event)) is (event == only)


FLAG_SETS = [
    set(),
    {"force_all"},
    *({flag} for flag in FLAG_ENV.values() if flag != "force_all"),
]


# The plan and each job's own `if:` must agree, or ci-gate fails a run that did what its
# conditions said. Neither reads the other, so this checks every gated job on the events
# the gate runs on (a push runs no gate).
@pytest.mark.parametrize("event", ["pull_request", "merge_group", "workflow_dispatch"])
@pytest.mark.parametrize("flags", FLAG_SETS, ids=lambda f: ",".join(sorted(f)) or "none")
@pytest.mark.parametrize(
    "os_legs", ["[]", '[{"name":"linux-arm64"}]'], ids=["no-os-legs", "os-legs"]
)
def test_the_plan_agrees_with_every_gated_job_condition(flags, event, os_legs):
    written, printed = run_plan_outputs(plan_env(flags, event) | {"OS_LEGS": os_legs})
    assert written is not None, printed
    plan = json.loads(written["plan"])
    # The `heavy` job and the pytest lanes read the plan's own outputs.
    outputs = flags | {key for key in PLAN_OUTPUTS if written[key] == "true"}
    for job, runs in plan.items():
        assert evaluate(JOBS[job]["if"], outputs, event) is runs, job


def plan_outputs_file(env: dict[str, str]) -> dict[str, str]:
    """The `key=value` lines ci_plan.py writes to GITHUB_OUTPUT for `env`."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        env = {**env, "GITHUB_OUTPUT": str(out)}
        env["RUST_TESTS_MODE"] = unnarrowed_mode(env)
        subprocess.run(
            [sys.executable, str(ROOT / "scripts" / "ci" / "ci_plan.py")],
            env={**os.environ, **env},
            capture_output=True,
            check=True,
        )
        lines = out.read_text().splitlines()
    return dict(line.split("=", 1) for line in lines if "=" in line)


# The expected values are written out, not derived from the plan: a planner that always
# answered false would let ci-gate accept skipped OS jobs.
@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize(
    ("os_legs", "runs"),
    [("[]", False), ("", False), ('[{"name":"linux-arm64"}]', True)],
    ids=["empty-matrix", "no-matrix", "one-leg"],
)
def test_rust_os_runs_exactly_when_the_os_matrix_has_a_leg(event, os_legs, runs):
    env = plan_env(set(), event) | {"OS_LEGS": os_legs}
    plan, printed = run_plan(env)
    assert plan is not None, printed
    assert plan["rust-os"] is runs
    # The output the `rust-os` job condition reads (`needs.changes.outputs['rust-os']`).
    assert plan_outputs_file(env)["rust-os"] == ("true" if runs else "false")
    assert "needs.changes.outputs['rust-os'] == 'true'" in JOBS["rust-os"]["if"]


# --- the heavy tier ----------------------------------------------------------


def heavy_output(event: str) -> str:
    """The `heavy` line ci_plan.py writes to GITHUB_OUTPUT."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        env = {k: "false" for k in FLAG_ENV}
        env |= {
            "EVENT_NAME": event,
            "RUST_SCOPE": "all",
            "RUST_MODIFIED": "--workspace",
            "RUST_AFFECTED": "--workspace",
            "GITHUB_OUTPUT": str(out),
        }
        env["RUST_TESTS_MODE"] = unnarrowed_mode(env)
        subprocess.run(
            [sys.executable, str(ROOT / "scripts" / "ci" / "ci_plan.py")],
            env={**os.environ, **env},
            capture_output=True,
            check=True,
        )
        (line,) = [e for e in out.read_text().splitlines() if e.startswith("heavy=")]
    return line.removeprefix("heavy=")


@pytest.mark.parametrize(
    ("event", "runs"),
    [
        ("pull_request", False),
        ("merge_group", False),
        ("workflow_dispatch", True),
    ],
)
def test_the_heavy_tier_runs_on_a_dispatch_only(event, runs):
    # A pull request and the merge queue never run it; nightly.yml calls it on its schedule.
    plan, printed = plan_for({"force_all"}, event)
    assert plan is not None, printed
    assert plan["heavy"] is runs
    assert heavy_output(event) == ("true" if runs else "false")


def test_the_heavy_job_calls_heavy_yml_when_the_plan_says_so():
    job = JOBS["heavy"]
    assert job["uses"] == "./.github/workflows/heavy.yml"
    assert set(job["needs"]) == {"changes"} | FAST_KEYS
    assert job["permissions"] == {"contents": "read"}
    for runs in (True, False):
        context = {
            "needs.changes.outputs.heavy": "true" if runs else "false",
            "github.event_name": "pull_request",
        }
        assert evaluate_expr(job["if"], context) is runs
    # A failed fast job skips the heavy tier even when the plan calls it.
    context = {"needs.changes.outputs.heavy": "true", "github.event_name": "pull_request"}
    assert evaluate_expr(job["if"], context, status="failure") is False


def test_the_scans_leave_the_schedule_to_nightly_yml():
    # test.yml has no schedule: its queue entries and dispatches run the scans (a push does not),
    # and the nightly scans live in nightly.yml alone.
    assert "schedule" not in TEST["on"]
    assert selected({"force_all"}, "workflow_dispatch") & SCANS == SCANS
    nightly = load("nightly.yml")
    assert set(nightly["on"]) == {"schedule", "workflow_dispatch"}
    # nightly.yml calls the same one-job static-checks block, in full mode, and its SARIF
    # uploads read the part outputs.
    assert nightly["jobs"]["static-checks"]["with"]["supply-chain-mode"] == "full"
    assert JOBS["static-checks"]["uses"].startswith(SHARED)
    assert JOBS["static-checks"]["uses"].split("@")[0].endswith("/static-checks.yml")
    assert not {"supply-chain", "workflow-security"} & set(JOBS)
    assert nightly["jobs"]["static-checks"]["uses"] == JOBS["static-checks"]["uses"]
    assert nightly["jobs"]["codeql"]["uses"].startswith(SHARED)


def test_the_nightly_scanners_are_one_static_checks_call():
    # Merge 1: zizmor, supply-chain, security and the secrets scan were three nightly jobs.
    jobs = load("nightly.yml")["jobs"]
    assert not {"supply-chain", "security", "secrets-scan"} & set(jobs)
    for part in ("supply-chain", "security", "secrets-scan"):
        upload = jobs[f"sarif-{part}"]
        assert upload["needs"] == "static-checks"
        key = f"needs.static-checks.outputs.{part}-sarif"
        # The upload runs only when the part reported a SARIF file.
        assert evaluate_expr(upload["if"], {key: "true"}) is True
        assert evaluate_expr(upload["if"], {key: "false"}) is False
        assert evaluate_expr(upload["if"], {}) is False


def test_the_secret_history_scan_is_a_part_of_static_checks_not_a_job_of_its_own():
    # ci-workflows v3.10.1 runs the secrets scan first in static-checks, so a timeout in the
    # supply-chain or security part no longer hides it. The separate job is gone.
    assert "secrets-scan" not in JOBS
    assert JOBS["static-checks"]["with"]["secrets-scan"] == "true"
    assert (
        "secrets-scan" not in PLAN_KEYS and "secrets-scan" not in JOBS["ci-gate"]["needs"]
    )


@pytest.mark.parametrize(
    ("event", "mode"),
    [("pull_request", "auto"), ("merge_group", "full"), ("workflow_dispatch", "full")],
)
def test_the_queue_and_a_dispatch_audit_the_whole_tree(event, mode):
    # A pull request audits what its diff touches; the queue and a dispatch audit every
    # lockfile and manifest, whatever the group changed.
    expression = JOBS["static-checks"]["with"]["supply-chain-mode"]
    assert expression_value(expression, {"github.event_name": event}) == mode


# --- cancelled runs -----------------------------------------------------------

# The gate job runs in every run, cancelled or not.
ALWAYS_RUN = {"ci-gate"}
CANCEL_EVENTS = ["pull_request", "workflow_dispatch", "push"]
# Every other job whose condition names a status function replaces the implicit
# `success()`, so its own condition must stop it in a cancelled run.
STATUS_FUNCTION = re.compile(r"\b(?:always|cancelled|success|failure)\(\)")
CANCEL_GUARDED = sorted(
    j
    for j in JOBS
    if j not in ALWAYS_RUN and STATUS_FUNCTION.search(str(JOBS[j].get("if", "")))
)


def eligible(job: str, event: str, status: str) -> bool:
    """Evaluate the job's real `if` with `force_all` set and the run in `status`."""
    expr = TERM.sub("'true' == 'true'", " ".join(str(JOBS[job]["if"]).split()))
    context = {
        "github.event_name": event,
        "needs.changes.result": "success",
        "needs.changes.outputs.rust_tests_mode": "all",
    }
    return evaluate_expr(expr, context, status=status)


def test_the_cancel_guard_covers_the_slow_jobs():
    assert {
        "rust-static",
        "rust",
        "pytest",
        "test-tools",
        "rust-build-checks",
        "docs-site",
    } <= set(CANCEL_GUARDED)


@pytest.mark.parametrize("job", CANCEL_GUARDED)
def test_a_job_that_guards_on_cancelled_runs_until_the_run_is_cancelled(job):
    events = [e for e in CANCEL_EVENTS if eligible(job, e, "success")]
    assert events, f"{job} is never eligible in a live run"
    for event in events:
        assert not eligible(job, event, "cancelled")


@pytest.mark.parametrize("lane", sorted(LANES))
def test_every_pytest_lane_fails_when_it_runs_as_root(lane):
    # The permission-refusal tests skip under root, and a skip passes. The guard must come
    # before pytest, run whenever the lane does, and reject uid 0.
    job = "test-tools" if lane == "test-tools" else "pytest"
    steps = JOBS[job]["steps"]
    names = [step.get("name") for step in steps]
    guard = steps[names.index("Check that the job does not run as root")]
    pytest_step = steps[names.index(f"Run the {lane.removeprefix('test-')} pytest lane")]
    assert names.index(guard["name"]) < names.index(pytest_step["name"])
    if job == "test-tools":
        assert guard["if"] == pytest_step["if"]
    else:
        # In the job with parts the lane runs only after the guard passed.
        passed = steps_passed(job)
        for event in ("pull_request", "merge_group", "schedule"):
            outputs = {"force_all"}
            assert evaluate(pytest_step["if"], outputs, event, extra=passed)
            assert evaluate(guard["if"], outputs, event, extra=passed)
            failed = {**passed, f"steps.{guard['id']}.outcome": "failure"}
            assert not evaluate(pytest_step["if"], outputs, event, extra=failed)
    assert 'test "$(id -u)" -ne 0' in guard["run"]


# --- draft pull requests ----------------------------------------------------


def test_a_draft_runs_no_suite_and_still_reaches_the_gate():
    # `changes` skips a draft, so no gated job runs; ci-gate runs anyway
    # (`always()`) and fail a draft by themselves (ci-workflows docs/ci-gate.md).
    assert not evaluate_expr(
        JOBS["changes"]["if"], {"github.event.pull_request.draft": True}
    )
    assert evaluate_expr(
        JOBS["changes"]["if"], {"github.event.pull_request.draft": False}
    )
    assert "always()" in GATE["if"]


# A skipped job reports success to branch protection, so the required checks
# must run on a draft to fail it. Only a push to main skips them: no branch
# protection applies there, and the queue run already passed the gates.
# The main ruleset requires `ci-gate / verdict`: the `verdict` job of the ci-gate call.
CHECKS = {"ci-gate": "ci-gate"}
GATED_EVENTS = [
    {"github.event_name": "pull_request", "github.event.action": action}
    for action in ("opened", "synchronize", "reopened", "ready_for_review")
] + [
    {"github.event_name": "pull_request", "github.event.pull_request.draft": True},
    {"github.event_name": "merge_group"},
    {"github.event_name": "workflow_dispatch"},
    {"github.event_name": "schedule"},
]


@pytest.mark.parametrize("job", sorted(CHECKS))
@pytest.mark.parametrize("context", GATED_EVENTS)
def test_required_checks_are_never_skipped(job, context):
    assert evaluate_expr(JOBS[job]["if"], context) is True


@pytest.mark.parametrize("job", sorted(CHECKS))
def test_no_gate_runs_on_a_push(job):
    assert evaluate_expr(JOBS[job]["if"], {"github.event_name": "push"}) is False


# --- full suite on the queue and main ---------------------------------------

FORCE_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "force")
# `heavy` is no diff-routed suite: it runs on a dispatch and the `ci:heavy` label only.
ROUTED_JOBS = sorted(
    PLAN_KEYS - ALWAYS - DIFF_ROUTED - CLASS_ROUTED - {"codeql", "heavy", "rust-cache-warm"}
)


def force_all_for(event: str, routing_changed: bool, tmp_path: Path) -> str:
    out = tmp_path / "output"
    out.touch()
    env = {
        **os.environ,
        "EVENT_NAME": event,
        "ROUTING_CHANGED": "true" if routing_changed else "false",
        "GITHUB_OUTPUT": str(out),
    }
    subprocess.run(["bash", "-c", FORCE_STEP["run"]], env=env, check=True)
    return out.read_text().strip()


def test_changes_job_exposes_the_forced_flag_not_the_raw_routing_filter():
    assert JOBS["changes"]["outputs"]["force_all"] == (
        "${{ steps.force.outputs.force_all }}"
    )


@pytest.mark.parametrize(
    ("event", "routing_changed", "expected"),
    [
        ("merge_group", False, "force_all=true"),
        ("push", False, "force_all=true"),
        ("schedule", False, "force_all=true"),
        ("workflow_dispatch", False, "force_all=true"),
        ("pull_request", True, "force_all=true"),
        ("pull_request", False, "force_all=false"),
    ],
)
def test_force_all_is_set_for_the_queue_main_and_routing_edits(
    event, routing_changed, expected, tmp_path
):
    assert force_all_for(event, routing_changed, tmp_path) == expected


@pytest.mark.parametrize("job", ROUTED_JOBS)
def test_every_routed_job_runs_on_the_queue_with_no_class_matched(job, tmp_path):
    forced = force_all_for("merge_group", False, tmp_path) == "force_all=true"
    outputs = {"force_all"} if forced else set()
    assert evaluate(JOBS[job]["if"], outputs, "merge_group") is True


# These jobs warm a cache that only main saves; the merge-group run already tested the
# same tree, and the nightly run scans main, so every other routed job skips on push.
PUSH_JOBS = {
    "pytest",
    "rust-static",
    "rust-cache-warm",
    "rust-build-checks",
    "action-contract",
    "docs-site",
}
# The jobs whose steps hold a suite: the push jobs, the tooling lane, the archive shards and
# the doctests job. The last two skip a push; rust-cache-warm only compiles there, and the
# `pytest` job only builds the binary.
SUITE_JOBS = PUSH_JOBS | {"test-tools", "rust", "rust-doctests"}


@pytest.mark.parametrize("job", ROUTED_JOBS)
def test_main_push_runs_only_the_cache_warming_jobs(job, tmp_path):
    forced = force_all_for("push", False, tmp_path) == "force_all=true"
    outputs = {"force_all"} if forced else set()
    assert evaluate(JOBS[job]["if"], outputs, "push") is (job in PUSH_JOBS)


# build-tree-tests.sh runs `cargo nextest run` with the step's scope.
SUITE_COMMAND = re.compile(
    r"\bpytest\b|\bcargo (?:nextest run|test)\b|\bscripts/ci/build-tree-tests\.sh\b"
)


def steps_of(job: str) -> list[tuple[str, str, dict]]:
    """(workflow, job id, step) for the job, following a `uses: ./.github/workflows/x.yml` call."""
    uses = JOBS[job].get("uses", "")
    if not uses:
        return [("test.yml", job, step) for step in JOBS[job]["steps"]]
    name = Path(uses).name
    return [
        (name, job_id, step)
        for job_id, body in load(name)["jobs"].items()
        for step in body.get("steps", [])
    ]


def step_runs_on(
    step: dict,
    event: str,
    leg: str | None = None,
    row: dict | None = None,
    job: str | None = None,
) -> bool:
    """Whether the step runs in a forced run whose earlier steps passed."""
    if "if" not in step:
        return True
    passed = steps_passed(job) if job is not None and "steps" in JOBS.get(job, {}) else {}
    return evaluate(step["if"], {"force_all"}, event, leg, row, extra=passed)


def discovered_suites(jobs: set[str] = PUSH_JOBS) -> list[tuple[str, str, dict]]:
    return [
        (workflow, job_id, step)
        for job in sorted(jobs)
        for workflow, job_id, step in steps_of(job)
        if runs_a_suite(step.get("run", ""))
    ]


def runs_a_suite(run: str) -> bool:
    """Whether a `run:` block holds a test command; a `--no-run` build runs no test."""
    lines = re.sub(r"\\\n", " ", run).splitlines()
    return any(SUITE_COMMAND.search(line) and "--no-run" not in line for line in lines)


def rust_rows(event: str, job_id: str) -> list[dict | None]:
    # The rows of the `rust` job come from its `part` axis for this event. A push plans no
    # shards, and the job's condition skips it there.
    if job_id == "rust" and event == "push":
        assert evaluate(JOBS["rust"]["if"], {"force_all", "rust"}, "push") is False
        return []
    if job_id == "rust":
        axis = " ".join(JOBS["rust"]["strategy"]["matrix"]["part"].split())
        inner = re.fullmatch(r"\$\{\{ fromJSON\((.*)\) \}\}", axis)
        assert inner, axis
        template = "${{ " + inner.group(1) + " }}"
        written, printed = run_plan_outputs(plan_env({"force_all"}, event))
        planned = written["rust_parts"] if written else ""
        context = {
            "github.event_name": event,
            "needs.changes.outputs.rust_parts": planned,
        }
        parts = json.loads(str(expression_value(template, context)))
        return [{"part": str(part)} for part in parts]
    return [None]


def running_suites(event: str) -> list[tuple[str, str, str, str | None, str | None]]:
    """(workflow, job id, step name, leg, partition) of each suite step that runs.

    Each matrix row is evaluated on its own, with its `part` and `parts`. A list, so a
    step that appears twice shows up twice.
    """
    return [
        (
            workflow,
            job_id,
            step["name"],
            row.get("name") if row else None,
            row.get("part") if row else None,
        )
        for workflow, job_id, step in discovered_suites(SUITE_JOBS)
        # A test.yml job whose own condition skips this event runs none of its steps.
        if workflow != "test.yml"
        or "if" not in JOBS[job_id]
        or evaluate(JOBS[job_id]["if"], {"force_all"}, event)
        for row in rust_rows(event, job_id)
        if step_runs_on(
            step,
            event,
            row.get("name") if row else None,
            row,
            job_id if workflow == "test.yml" else None,
        )
    ]


# Every suite a pull request and the queue must run, listed by hand. Deleting a suite
# step, or adding one that is not listed here, fails the inventory test.
REQUIRED_SUITES = {
    ("test.yml", "pytest", "Run the sdk pytest lane"),
    ("test.yml", "test-tools", "Run the tools pytest lane"),
    ("test.yml", "pytest", "Run the contracts pytest lane"),
    ("test.yml", "pytest", "Run the live diagram adapter test"),
    ("test.yml", "rust", "Test"),
    ("test.yml", "rust-doctests", "Doctests"),
    ("test.yml", "rust-doctests", "Test the binaries that need the build tree"),
    ("test.yml", "rust-static", "No-hand-json checker tests"),
    ("test.yml", "rust-static", "User-text-literal coverage tests"),
    ("docs-site.yml", "build", "Test the generator"),
    ("docs-site.yml", "build", "Run the host tests that gate the recipe guide"),
    ("docs-site.yml", "build", "Run the docs scenarios"),
    ("docs-site.yml", "theme", "Test the default theme in a browser"),
}


def test_the_jobs_that_run_on_push_hold_exactly_the_listed_suites():
    # Only the `pytest` job's contracts build runs on a push, to warm its cache; its suite steps, the tooling lane, the Rust shards and the doctests job skip it.
    on_push = {
        suite
        for suite in REQUIRED_SUITES
        if suite[0] != "test.yml" or suite[1] in PUSH_JOBS
    }
    found = [(w, j, step["name"]) for w, j, step in discovered_suites()]
    assert len(found) == len(on_push)
    assert set(found) == on_push


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "schedule"])
def test_every_suite_step_runs_on_a_pull_request_the_queue_and_nightly(event):
    expected = {
        (workflow, job_id, name, row and row.get("name"), row and row.get("part"))
        for workflow, job_id, name in REQUIRED_SUITES
        for row in rust_rows(event, job_id)
    }
    running = running_suites(event)
    assert len(running) == len(expected)
    assert set(running) == expected


def test_a_push_to_main_runs_no_suite():
    # The merge-group run tested the tree.
    assert running_suites("push") == []


@pytest.mark.parametrize(
    ("condition", "leg", "runs"),
    [
        (
            "github.event_name != 'push' || matrix.name == 'macos-arm64'",
            "macos-arm64",
            True,
        ),
        (
            "github.event_name != 'push' || matrix.name == 'macos-arm64'",
            "linux-x64",
            False,
        ),
        # Actions compares strings case-insensitively, so this spelling still matches.
        (
            "github.event_name != 'push' || matrix.name == 'Linux-X64'",
            "linux-x64",
            True,
        ),
        (
            "github.event_name != 'push' || matrix.name == 'MACOS-ARM64'",
            "macos-arm64",
            True,
        ),
    ],
)
def test_a_step_condition_matches_a_leg_name_in_any_case(condition, leg, runs):
    assert step_runs_on({"if": condition}, "push", leg) is runs


def warm_up_step(job: str, name: str) -> dict:
    (step,) = [step for _, _, step in steps_of(job) if step["name"] == name]
    return step


def test_a_push_to_main_compiles_the_rust_tests_it_does_not_run():
    step, _ = nextest_step("rust-cache-warm", "--no-run")
    assert step_runs_on(step, "push") is True


@pytest.mark.parametrize(
    ("job", "step_name"),
    [
        ("pytest", "Build the slopvac binary"),
        ("docs-site", "Build the site"),
    ],
)
def test_a_push_to_main_keeps_the_other_cache_warming_builds(job, step_name):
    assert step_runs_on(warm_up_step(job, step_name), "push", job=job) is True


@pytest.mark.parametrize("event", ["merge_group", "push", "workflow_dispatch"])
def test_gate_expects_every_suite_to_succeed_on_the_queue_and_main(event, tmp_path):
    forced = force_all_for(event, False, tmp_path) == "force_all=true"
    assert forced
    assert selected({"force_all"}, event) == every_suite(event)


# --- Rust scope in the plan ------------------------------------------------

SCOPED = ("scoped", "-p slopvac-fs", "-p slopvac -p slopvac-fs")


@pytest.mark.parametrize(
    ("flags", "event", "scope"),
    [
        ({"rust"}, "pull_request", SCOPED),
        ({"rust"}, "pull_request", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "merge_group", ("all", "--workspace", "--workspace")),
        ({"rust", "force_all"}, "push", ("all", "--workspace", "--workspace")),
    ],
)
def test_the_plan_accepts_the_scopes_each_event_may_use(flags, event, scope):
    plan, printed = plan_for(flags, event, scope)
    assert plan is not None, printed
    assert all(plan[job] for job in RUST_JOBS)


@pytest.mark.parametrize(
    ("flags", "event", "scope", "message"),
    [
        # A queue or main run must never test less than the whole workspace.
        ({"rust", "force_all"}, "merge_group", SCOPED, "scoped where the whole"),
        ({"rust", "force_all"}, "push", SCOPED, "scoped where the whole"),
        ({"rust"}, "push", SCOPED, "scoped where the whole"),
        # A routing edit forces everything even on a pull request.
        ({"rust", "force_all"}, "pull_request", SCOPED, "scoped where the whole"),
        # Scope outputs that are missing or contradict each other fail the gate.
        ({"rust"}, "pull_request", ("", "", ""), "expected all or scoped"),
        (
            {"rust"},
            "pull_request",
            ("all", "-p slopvac-fs", "-p slopvac-fs"),
            "arguments are not --workspace",
        ),
        (
            {"rust"},
            "pull_request",
            ("scoped", "--workspace", "-p slopvac-fs"),
            "scoped where the whole",
        ),
    ],
)
def test_the_plan_fails_a_scope_that_narrows_what_must_run_in_full(
    flags, event, scope, message
):
    # A failed plan fails `changes`, and ci-gate fails a run whose planner failed.
    plan, printed = plan_for(flags, event, scope)
    assert plan is None
    assert message in printed


# --- the Rust jobs take their scope from the changes job ---------------------


def step_runs(job: str) -> str:
    return "\n".join(s.get("run", "") for s in JOBS[job]["steps"])


def test_rust_static_reads_its_scope_from_the_changes_job():
    assert (
        JOBS["rust-static"]["env"]["RUST_MODIFIED"]
        == "${{ needs.changes.outputs.rust_modified }}"
    )
    assert "$RUST_MODIFIED" in step_runs("rust-static")


@pytest.mark.parametrize(
    ("job", "users"),
    [
        ("rust-cache-warm", ["Build the test binaries"]),
        ("rust-doctests", ["Doctests", "Test the binaries that need the build tree"]),
        # The shards build and run the packages of the test selection instead.
        ("rust", []),
    ],
)
def test_the_rust_test_jobs_read_their_scope_on_the_steps_that_use_it(job, users):
    # Not on the job: rust-cache hashes RUST_* variables into its key, so a scoped run would
    # miss the cache that a `--workspace` run on main saved.
    assert "RUST_AFFECTED" not in JOBS[job].get("env", {})
    # build-tree-tests.sh reads RUST_AFFECTED from its step's environment.
    found = [
        s
        for s in JOBS[job]["steps"]
        if "$RUST_AFFECTED" in s.get("run", "") or BUILD_TREE_SCRIPT in s.get("run", "")
    ]
    assert [s["name"] for s in found] == users
    for step in found:
        assert (
            step["env"]["RUST_AFFECTED"] == "${{ needs.changes.outputs.rust_affected }}"
        )
    for step in JOBS[job]["steps"]:
        if step.get("uses", "").startswith("Swatinem/rust-cache@"):
            assert not step.get("env")


def nextest_config() -> dict:
    return tomllib.loads((ROOT / ".config" / "nextest.toml").read_text())


# --- every Rust shard restores the warm cache and builds for itself ----------


def steps_using(job: str, action: str) -> list[dict]:
    return [s for s in JOBS[job]["steps"] if s.get("uses", "").startswith(action + "@")]


def test_no_job_builds_uploads_or_downloads_a_test_archive():
    for job, body in JOBS.items():
        for step in body.get("steps", []):
            assert "nextest archive" not in step.get("run", ""), job
            assert "--archive-file" not in step.get("run", ""), job
            assert "nextest-archive" not in str(step.get("with", {})), job
    assert steps_using("rust", "actions/download-artifact") == []
    # The only upload a shard makes is its JUnit report.
    names = [s["with"]["name"] for s in steps_using("rust", "actions/upload-artifact")]
    assert names == ["junit-linux-x64-shard-${{ matrix.part }}"]


def cache_step_runs_on(step: dict, event: str) -> bool:
    """Whether a step is eligible: no falsy step `if` (a bare `false` included)."""
    if "if" not in step:
        return True
    return evaluate(str(step["if"]).lower(), set(), event)


def nextest_step(job: str, *flags: str) -> tuple[dict, list[str]]:
    """The step of `job` whose cargo nextest command carries `flags`, found by command."""
    found = [
        (step, command)
        for step in JOBS[job]["steps"]
        for command in commands(step.get("run", ""))
        if command[:3] == ["cargo", "nextest", "run"] and all(f in command for f in flags)
    ]
    assert len(found) == 1, (job, flags)
    return found[0]


def test_every_shard_restores_the_warm_cache_and_builds_for_itself():
    shard = JOBS["rust"]
    # No dependency on a build job: the shard needs only the plan.
    assert needs_of("rust") == ["changes"]
    (cache,) = steps_using("rust", "Swatinem/rust-cache")
    assert cache["with"]["shared-key"] == "linux-x64"
    # The cache key hashes these, so the shard sets what the warm-up job sets.
    for key in ("CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_DEV_STRIP"):
        assert shard["env"][key] == JOBS["rust-cache-warm"]["env"][key]
    test, command = nextest_step("rust", "--partition")
    # The restore must execute, and before the step that runs the tests.
    for event in ("pull_request", "merge_group"):
        assert cache_step_runs_on(cache, event) is True
        assert cache_step_runs_on(test, event) is True
    assert shard["steps"].index(cache) < shard["steps"].index(test)
    assert "--archive-file" not in command
    assert "$packages" in command and "--locked" in command
    assert command[command.index("--partition") + 1] == "hash:$PART/$PARTS"
    assert command[command.index("--profile") + 1] == "$PROFILE"


def test_exactly_one_job_saves_the_rust_cache_on_a_push_to_main():
    savers = []
    for job, body in JOBS.items():
        for step in body.get("steps", []):
            if step.get("uses", "").startswith("Swatinem/rust-cache@"):
                if (
                    step["with"].get("shared-key") == "linux-x64"
                    and step["with"]["save-if"] != "false"
                ):
                    # A saver that is declared but never executes saves nothing.
                    assert cache_step_runs_on(step, "push") is True, job
                    savers.append(job)
    assert savers == ["rust-cache-warm"]
    # It runs on a push only; the shards and the merge groups restore without saving.
    assert evaluate(JOBS["rust-cache-warm"]["if"], {"force_all"}, "push") is True
    assert evaluate(JOBS["rust-cache-warm"]["if"], {"force_all"}, "merge_group") is False
    assert evaluate(JOBS["rust"]["if"], {"force_all"}, "push") is False


_filter_spec = importlib.util.spec_from_file_location(
    "rust_test_filter", ROOT / "scripts" / "ci" / "rust_test_filter.py"
)
assert _filter_spec and _filter_spec.loader
rust_test_filter = importlib.util.module_from_spec(_filter_spec)
sys.modules.setdefault(_filter_spec.name, rust_test_filter)
_filter_spec.loader.exec_module(rust_test_filter)
WORKSPACE = json.loads((ROOT / "tests" / "fixtures" / "ci-workspace.json").read_text())
CRATE_MAP = WORKSPACE["crates"]
GRAPH = WORKSPACE["dependencies"]
SELECTION_OUTPUTS = ("rust_tests_mode", "rust_tests_filter", "rust_tests_packages")


def test_the_selection_reads_the_gate_and_feeds_the_plan_and_the_shards():
    (select,) = [s for s in JOBS["changes"]["steps"] if s.get("id") == "tests"]
    assert select["run"] == "python3 scripts/ci/rust_test_filter.py"
    assert select["env"]["FORCE_ALL"] == "${{ steps.force.outputs.force_all }}"
    assert select["env"]["RUST_GATE"] == "${{ steps.filter.outputs.rust }}"
    for output in SELECTION_OUTPUTS:
        assert (
            JOBS["changes"]["outputs"][output]
            == "${{ steps.tests.outputs." + output + " }}"
        )
    env = JOBS["rust"]["env"]
    assert env["TESTS_MODE"] == "${{ needs.changes.outputs.rust_tests_mode }}"
    assert env["TESTS_FILTER"] == "${{ needs.changes.outputs.rust_tests_filter }}"
    assert env["TESTS_PACKAGES"] == "${{ needs.changes.outputs.rust_tests_packages }}"


# Records each cargo invocation as its arguments and an END line; runs nothing.
RECORDING_CARGO_CALLS = """#!/usr/bin/env bash
printf '%s\\n' "$@" END >> "$CARGO_ARGS"
"""


def shard_test_run(
    mode: str, selection: str, packages: str = ""
) -> tuple[int, list[list[str]]]:
    """Run the shard's Test step with a recording cargo; return its exit and each call."""
    (step,) = [s for s in JOBS["rust"]["steps"] if s.get("name") == "Test"]
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        (root / "bin").mkdir()
        cargo = root / "bin" / "cargo"
        cargo.write_text(RECORDING_CARGO_CALLS)
        cargo.chmod(0o755)
        args = root / "args"
        env = {
            **os.environ,
            "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "BUILD_TREE_TESTS": TEST["env"]["BUILD_TREE_TESTS"],
            "PROFILE": "ci-pr",
            "PART": "2",
            "PARTS": "6",
            "TESTS_MODE": mode,
            "TESTS_FILTER": selection,
            "TESTS_PACKAGES": packages,
        }
        # The shell GitHub runs a `run:` block in on Linux.
        result = subprocess.run(
            ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step["run"]],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        calls: list[list[str]] = [[]]
        for word in args.read_text().splitlines() if args.exists() else []:
            if word == "END":
                calls.append([])
            else:
                calls[-1].append(word)
    return result.returncode, calls[:-1]


@pytest.mark.parametrize(
    ("mode", "selection", "packages", "scope", "filterset"),
    [
        ("all", "", "", ["--workspace"], "not ({tree})"),
        ("filtered", "rdeps(=slopvac-update) | rdeps(=slopvac-office)",
         "-p slopvac -p slopvac-office -p slopvac-update",
         ["-p", "slopvac", "-p", "slopvac-office", "-p", "slopvac-update"],
         "(rdeps(=slopvac-update) | rdeps(=slopvac-office)) & not ({tree})"),
    ],
)  # fmt: skip
def test_a_shard_builds_and_runs_only_the_selected_tests(
    mode, selection, packages, scope, filterset
):
    code, calls = shard_test_run(mode, selection, packages)
    assert code == 0
    expr = filterset.format(tree=TEST["env"]["BUILD_TREE_TESTS"])
    # The build compiles only what the run can match, with the run's filterset.
    assert calls == [
        ["nextest", "run", "--no-run", *scope, "--locked", "-E", expr],
        ["nextest", "run", *scope, "--locked", "-E", expr,
         "--profile", "ci-pr", "--no-tests=pass", "--partition", "hash:2/6"],
    ]  # fmt: skip


@pytest.mark.parametrize(
    ("mode", "packages"),
    [
        ("none", ""),
        ("", ""),
        ("everything", ""),
        ("filtered", ""),
        ("filtered", "--workspace x"),
    ],
)
def test_a_shard_refuses_a_selection_it_does_not_know(mode, packages):
    # A shard never runs for `none`: its job condition skips it. Any other mode, and a
    # filtered selection without its packages, fails the step before cargo runs, so an
    # unexpected value cannot pass as an empty run or build the wrong set.
    code, calls = shard_test_run(mode, "rdeps(=a)", packages)
    assert code != 0
    assert calls == []


def selection_jobs() -> dict[str, dict]:
    """The Rust shards, with `changes` as their only producer."""
    jobs = {"changes": {}}
    for name in ("rust",):
        job = JOBS[name]
        jobs[name] = {"needs": job["needs"], "if": job["if"]}
    return jobs


@pytest.mark.parametrize(
    ("changes", "mode"),
    [
        # The toolchain pins and a new root file open the gate and run every test.
        ([("mise.lock", "modified")], "all"),
        ([("mise.toml", "modified")], "all"),
        ([("new-root-file.toml", "added")], "all"),
        # The reviewed mixed case: a schema source change beside its contract.
        (
            [
                ("crates/slopvac-schemas/src/lib.rs", "modified"),
                ("docs/contract/lint-report.md", "modified"),
            ],
            "all",
        ),
        ([("crates/slopvac-update/src/lock.rs", "modified")], "filtered"),
        # The gate stays closed where it was: docs and Python only.
        ([("docs/guide/start.md", "modified")], "none"),
        ([("README.md", "modified")], "none"),
        ([("tests/test_style_presets.py", "modified")], "none"),
    ],
)
def test_the_selection_decides_whether_the_rust_test_jobs_run(changes, mode):
    paths = [path for path, _ in changes]
    classes = {
        k for k in CLASSES for path, status in changes if in_class(k, path, status)
    }
    selection = rust_test_filter.select(
        "pull_request", False, "rust" in classes, paths, CRATE_MAP, GRAPH
    )
    assert selection.mode == mode
    env = plan_env(classes, "pull_request")
    env["RUST_TESTS_MODE"] = selection.mode
    env["RUST_TESTS_FILTER"] = selection.filterset
    env["RUST_TESTS_PACKAGES"] = selection.cargo_packages
    plan, printed = run_plan(env)
    assert plan is not None, printed
    runs = mode != "none"
    assert plan["rust"] is runs
    # The jobs see only the selection's outputs, so they act on that one decision.
    outputs = {"changes": {"rust_tests_mode": selection.mode,
                           "rust_tests_filter": selection.filterset,
                           "rust_tests_packages": selection.cargo_packages}}  # fmt: skip
    ran = run_jobs(selection_jobs(), {"github.event_name": "pull_request"}, outputs)
    assert ran - {"changes"} == ({"rust"} if runs else set())


@pytest.mark.parametrize(
    ("env", "mode"),
    [
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "false", "RUST": "false"}, "none"),
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "true", "RUST": "false"}, "all"),
        ({"EVENT_NAME": "pull_request", "FORCE_ALL": "false", "RUST": "true"}, "all"),
        ({"EVENT_NAME": "merge_group", "FORCE_ALL": "false", "RUST": "false"}, "all"),
    ],
)
def test_the_test_helpers_write_the_mode_the_selection_writes(env, mode):
    # The plan helpers fill in RUST_TESTS_MODE for the flags; it must be the script's.
    assert unnarrowed_mode(env) == mode
    selection = rust_test_filter.select(
        env["EVENT_NAME"],
        env["FORCE_ALL"] == "true",
        env["RUST"] == "true",
        [],
        CRATE_MAP,
        GRAPH,
    )
    assert selection.mode == mode


@pytest.mark.parametrize(
    ("event", "force_all", "rust", "mode", "accepted"),
    [
        ("pull_request", "false", "true", "filtered", True),
        ("pull_request", "false", "true", "all", True),
        ("pull_request", "false", "false", "none", True),
        # The selection and the path class disagree: the jobs would skip what the gate
        # opened, or run what it closed.
        ("pull_request", "false", "true", "none", False),
        ("pull_request", "false", "false", "all", False),
        ("pull_request", "false", "true", "", False),
        ("pull_request", "true", "true", "filtered", False),
        ("pull_request", "true", "false", "none", False),
        ("merge_group", "true", "true", "filtered", False),
        ("merge_group", "true", "true", "none", False),
        ("merge_group", "true", "true", "all", True),
        ("workflow_dispatch", "true", "true", "filtered", False),
        ("schedule", "true", "true", "filtered", False),
    ],
)
def test_only_a_pull_request_narrows_the_rust_tests(
    event, force_all, rust, mode, accepted
):
    # A push to main runs no plan and no shard; rust-cache-warm only builds there.
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": event,
            "FORCE_ALL": force_all,
            "RUST": rust,
            "RUST_SCOPE": "all",
            "RUST_MODIFIED": "--workspace",
            "RUST_AFFECTED": "--workspace",
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=slopvac-text)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": "-p slopvac-text" if mode == "filtered" else "",
        }
    )
    assert (written is not None) is accepted, printed


@pytest.mark.parametrize(
    ("mode", "packages", "accepted"),
    [
        ("filtered", "-p slopvac-text", True),
        # A filtered shard without its packages would build nothing it can name.
        ("filtered", "", False),
        ("filtered", "--workspace", False),
        ("all", "-p slopvac-text", False),
    ],
)
def test_the_plan_refuses_packages_that_disagree_with_the_selection(
    mode, packages, accepted
):
    written, printed = run_plan_outputs(
        {
            "EVENT_NAME": "pull_request",
            "FORCE_ALL": "false",
            "RUST": "true",
            "RUST_SCOPE": "scoped",
            "RUST_MODIFIED": "-p slopvac-text",
            "RUST_AFFECTED": "-p slopvac-text",
            "RUST_TESTS_MODE": mode,
            "RUST_TESTS_FILTER": "rdeps(=slopvac-text)" if mode == "filtered" else "",
            "RUST_TESTS_PACKAGES": packages,
        }
    )
    assert (written is not None) is accepted, printed


def test_the_shards_and_the_doctests_job_split_the_profile_selection():
    # The shards run the profile's selection without the binaries that need the build
    # tree; rust-doctests runs exactly those. Together they run what the profile selects.
    # The warm-up build compiles the workspace and selects no test, so it has no filter.
    _, warm = nextest_step("rust-cache-warm", "--no-run")
    assert "-E" not in warm
    # Every selection a shard builds and runs leaves out the build-tree binaries.
    build_tree = TEST["env"]["BUILD_TREE_TESTS"]
    for mode, selection in (("all", ""), ("filtered", "rdeps(=slopvac-update)")):
        code, runs = shard_test_run(mode, selection, "-p slopvac-update -p slopvac")
        assert code == 0
        for args in runs:
            assert args[args.index("-E") + 1].endswith(f"not ({build_tree})")
    _, shard = nextest_step("rust", "--partition")
    (step,) = [
        s
        for s in JOBS["rust-doctests"]["steps"]
        if s.get("name") == "Test the binaries that need the build tree"
    ]
    assert commands(step["run"]) == [["bash", BUILD_TREE_SCRIPT, "$PROFILE"]]
    assert step["env"]["RUST_AFFECTED"] == "${{ needs.changes.outputs.rust_affected }}"
    assert shard[shard.index("--profile") + 1] == "$PROFILE"
    run = build_tree_run("--workspace").cargo
    assert run is not None
    assert run[run.index("-E") + 1] == TEST["env"]["BUILD_TREE_TESTS"]
    assert run[run.index("--profile") + 1] == "ci-pr"
    # The examples that a setup script builds are in the set the doctests job runs.
    build_tree = TEST["env"]["BUILD_TREE_TESTS"]
    for assignment in nextest_config()["profile"]["ci"]["scripts"]:
        assert assignment["filter"].split(" & ")[0] in build_tree


def test_the_doctests_job_installs_uv_before_the_build_tree_tests():
    # slopvac-plugin::conformance runs the Python conformance suite on a uv environment built
    # from uv.lock, and it fails when uv is missing. The step is the rust job's uv step,
    # pin and inputs alike.
    steps = JOBS["rust-doctests"]["steps"]
    names = [s.get("name") for s in steps]
    uv = steps[names.index("Install uv for the plugin conformance suite")]
    (shard_uv,) = [
        s
        for s in JOBS["rust"]["steps"]
        if s.get("uses", "").startswith("astral-sh/setup-uv@")
    ]
    assert (uv["uses"], uv["with"]) == (shard_uv["uses"], shard_uv["with"])
    assert names.index(uv["name"]) < names.index(
        "Test the binaries that need the build tree"
    )


BUILD_TREE_SCRIPT = "scripts/ci/build-tree-tests.sh"

# The binaries in BUILD_TREE_TESTS, as (package, test target).
BUILD_TREE_BINARIES = {
    ("slopvac-engine", "it"),
    ("slopvac-terms", "reference_example"),
    ("slopvac-messages", "ui"),
    ("slopvac-comments", "it"),
    ("slopvac-plugin", "conformance"),
    ("slopvac-plugin-py", "conformance"),
    ("slopvac-plugins", "it"),
    ("slopvac", "it"),
}

RECORDING_CARGO = """#!/usr/bin/env bash
printf '%s\\n' "$@" > "$CARGO_ARGS"
"""


@dataclass
class BuildTreeRun:
    returncode: int
    stdout: str
    stderr: str
    cargo: list[str] | None


def build_tree_run(affected: str) -> BuildTreeRun:
    """Run the build-tree script with a cargo that records its arguments and builds nothing."""
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        (root / "bin").mkdir()
        cargo = root / "bin" / "cargo"
        cargo.write_text(RECORDING_CARGO)
        cargo.chmod(0o755)
        args = root / "args"
        env = {
            **os.environ,
            "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "CARGO_ARGS": str(args),
            "RUST_AFFECTED": affected,
            "BUILD_TREE_TESTS": TEST["env"]["BUILD_TREE_TESTS"],
        }
        result = subprocess.run(
            ["bash", str(ROOT / BUILD_TREE_SCRIPT), "ci-pr"],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        recorded = args.read_text().splitlines() if args.exists() else None
    return BuildTreeRun(result.returncode, result.stdout, result.stderr, recorded)


def cargo_targets(argv: list[str]) -> set[tuple[str, str]]:
    """The (package, test target) pairs cargo builds for a `nextest run` argument list.

    cargo builds every test target of the selected packages unless a target selector
    names some; -E only filters what nextest runs. So the arguments before the first
    other option must be `-p PACKAGE --test TARGET` pairs and nothing else."""
    assert argv[:2] == ["nextest", "run"], argv
    selectors = argv[2 : argv.index("--locked")]
    assert len(selectors) % 4 == 0, selectors
    pairs = set()
    for i in range(0, len(selectors), 4):
        flag, package, test_flag, test = selectors[i : i + 4]
        assert (flag, test_flag) == ("-p", "--test"), selectors
        pairs.add((package, test))
    rest = argv[argv.index("--locked") :]
    for option in (
        "--workspace",
        "-p",
        "--package",
        "--tests",
        "--all-targets",
        "--lib",
        "--bins",
    ):
        assert option not in rest, rest
    return pairs


def test_build_tree_binaries_match_the_filter_and_exist():
    named = set(
        re.findall(r"binary_id\(([^:)]+)::([^)]+)\)", TEST["env"]["BUILD_TREE_TESTS"])
    )
    assert named == BUILD_TREE_BINARIES
    for package, test in BUILD_TREE_BINARIES:
        tests = ROOT / "crates" / package / "tests"
        assert (tests / f"{test}.rs").is_file() or (tests / test / "main.rs").is_file()


def test_build_tree_modules_are_declared_in_their_binary():
    # A term that narrows a binary to a module, `binary_id(P::T) & test(/^M::/)` or
    # `test(=M::...)`, selects nothing once M moves: the binary's root must declare `mod M;`.
    scoped = re.findall(
        r"binary_id\(([^:)]+)::([^)]+)\)\s*&\s*test\((?:=|/\^)(\w+)::",
        TEST["env"]["BUILD_TREE_TESTS"],
    )
    assert ("slopvac-comments", "it", "scanners") in scoped
    for package, test, module in scoped:
        root = (ROOT / "crates" / package / "tests" / test / "main.rs").read_text()
        assert re.search(rf"^mod {module};$", root, re.MULTILINE), (package, test, module)


@pytest.mark.parametrize(
    ("affected", "expected"),
    [
        ("--workspace", BUILD_TREE_BINARIES),
        (
            "-p slopvac-terms -p slopvac",
            {("slopvac-terms", "reference_example"), ("slopvac", "it")},
        ),
        (
            "-p slopvac-messages -p slopvac-comments -p slopvac-cli",
            {("slopvac-messages", "ui"), ("slopvac-comments", "it")},
        ),
    ],
)
def test_the_build_tree_step_builds_only_the_affected_build_tree_targets(
    affected, expected
):
    run = build_tree_run(affected)
    assert run.returncode == 0, run.stderr
    assert run.cargo is not None
    assert cargo_targets(run.cargo) == expected


def test_the_build_tree_step_builds_nothing_without_an_affected_build_tree_package():
    run = build_tree_run("-p slopvac-cli -p slopvac-lsp")
    assert run.returncode == 0, run.stderr
    assert run.cargo is None


@pytest.mark.parametrize("affected", ["-p", "slopvac-terms", "-p slopvac-terms --tests"])
def test_the_build_tree_step_rejects_a_malformed_scope(affected):
    run = build_tree_run(affected)
    assert run.returncode == 2
    assert run.cargo is None


def test_a_change_to_the_build_tree_script_selects_the_rust_job():
    assert "rust" in classes_of([BUILD_TREE_SCRIPT])


# The examples each setup script builds, in config order: (package, test file, the test that
# needs them or None for the whole binary, examples).
PLUGIN_OTHER_EXAMPLES = (
    "extractor",
    "fixer",
    "provider",
    "recipe",
    "reporter",
    "scorer",
    "tagger",
)
# Crates whose integration tests are one binary, `it`, with a module per former test file.
CONSOLIDATED = {"slopvac", "slopvac-engine", "slopvac-plugins"}

EXAMPLE_SETUPS = [
    (
        "slopvac-plugin",
        "conformance",
        "the_binary_extractor_example_passes_the_referee",
        ("binary_extractor",),
    ),
    (
        "slopvac-plugin",
        "conformance",
        "every_other_example_passes_the_referee",
        PLUGIN_OTHER_EXAMPLES,
    ),
    ("slopvac-engine", "diagram_eval_example", None, ("diagram_eval",)),
    ("slopvac-terms", "reference_example", None, ("slopvac_terms_reference",)),
]

# The tests that run the Python SDK as installed: the setup script builds the repository's uv
# environment, with the SDK's native module, before the first of them starts.
PY_ENV_SETUP = "build-plugin-py-env"
PY_ENV_TESTS = (
    "binary_id(slopvac-plugin-py::conformance) | (binary_id(slopvac-plugins::it) & test(/^sdk_hooks::/)) | "
    "(binary_id(slopvac::it) & test(/^managed_python::live_/)) | "
    "(binary_id(slopvac-plugins::it) & "
    "test(=trust::unix_only::the_python_sdk_example_tags_through_the_host_behind_the_trust_gate))"
)


def example_assignments(config: dict) -> list[dict]:
    """The setup assignments that build examples, in config order."""
    return [a for a in config["profile"]["ci"]["scripts"] if a["setup"] != PY_ENV_SETUP]


def test_the_sdk_environment_setup_runs_for_every_test_of_the_installed_sdk():
    config = nextest_config()
    (assignment,) = [
        a for a in config["profile"]["ci"]["scripts"] if a["setup"] == PY_ENV_SETUP
    ]
    assert assignment["filter"] == PY_ENV_TESTS
    command = shlex.split(config["scripts"]["setup"][PY_ENV_SETUP]["command"])
    assert command == ["bash", "scripts/ci/build-plugin-py-env.sh"]
    script = (ROOT / command[1]).read_text()
    assert "exec uv sync --locked --extra dev --all-packages" in script
    # Each of those tests runs where the build tree is, never in a shard.
    build_tree = TEST["env"]["BUILD_TREE_TESTS"]
    for term in re.findall(r"binary_id\([^)]*\)", PY_ENV_TESTS):
        assert term in build_tree
    trust_case = "the_python_sdk_example_tags_through_the_host_behind_the_trust_gate"
    assert (
        f"fn {trust_case}()"
        in (ROOT / "crates/slopvac-plugins/tests/it/trust.rs").read_text()
    )
    assert f"test(=trust::unix_only::{trust_case})" in build_tree


def example_source_and_filter(package, test_file, test):
    """The test source file and the nextest filter that select an example consumer.

    A consolidated crate holds the file as a module of its `it` binary.
    """
    tests = ROOT / "crates" / package / "tests"
    if package not in CONSOLIDATED:
        selected = f"binary_id({package}::{test_file})"
        return tests / f"{test_file}.rs", (
            selected if test is None else f"{selected} & test(={test})"
        )
    selected = f"binary_id({package}::it) & test(/^{test_file}::/)"
    if test is not None:
        selected = f"binary_id({package}::it) & test(={test_file}::{test})"
    return tests / "it" / f"{test_file}.rs", selected


def test_each_example_has_its_own_binary_filtered_setup_script():
    # The shards build no example in a step; a setup script per example set builds it once per
    # run, and only when a selected test needs it, so no test pays for the compile.
    for job in ("rust", "rust-doctests"):
        assert "Build the examples" not in [s.get("name") for s in JOBS[job]["steps"]]
    config = nextest_config()
    assert config["experimental"] == ["setup-scripts"]
    assignments = example_assignments(config)
    assert len(assignments) == len(EXAMPLE_SETUPS)
    for assignment, (package, test_file, test, built) in zip(assignments, EXAMPLE_SETUPS):
        command = config["scripts"]["setup"][assignment["setup"]]["command"]
        assert shlex.split(command)[:3] == [
            "bash",
            "scripts/ci/build-examples.sh",
            package,
        ]
        assert tuple(shlex.split(command)[3:]) == built
        source, selected = example_source_and_filter(package, test_file, test)
        if test is not None:
            assert f"fn {test}()" in source.read_text()
        assert assignment["filter"] in (selected, f"({selected})")
        for example in built:
            assert list(ROOT.glob(f"crates/{package}/examples/{example}.rs"))
        assert source.is_file()


@pytest.mark.parametrize(
    "script", ["scripts/ci/build-examples.sh", "scripts/ci/build-plugin-py-env.sh"]
)
def test_a_change_to_a_setup_script_selects_the_rust_job(script):
    assert "rust" in classes_of([script])


STUB_CARGO = """#!/usr/bin/env bash
if [ "${1:-}" = build ]; then
  echo "$*" >> "$BUILD_LOG"
  exit "${BUILD_EXIT:-0}"
fi
exec "$REAL_CARGO" "$@"
"""

# Each fixture test appends its name to $EXEC_LOG, so a case can prove which tests ran.
FIXTURE_TEST = (
    "#[test]\nfn {name}() {{\n"
    '    if let Ok(p) = std::env::var("EXEC_LOG") {{\n'
    "        use std::io::Write;\n"
    "        let mut f = std::fs::OpenOptions::new().append(true).create(true).open(p).unwrap();\n"
    '        writeln!(f, "{{}}", module_path!()).unwrap();\n'
    "    }}\n}}\n"
)

# Fixture test binaries per crate: the example consumers, the page-only reference binary
# and an unrelated one.
FIXTURE_FILES = {
    "slopvac-engine": {
        "diagram_eval_example": "it",
        "unrelated": "it",
    },
    "slopvac-terms": {
        "reference_example": "it",
        "reference": "every_builtin_term_appears_with_its_variants_and_mode",
        "unrelated": "it",
    },
    "slopvac-plugin": {
        "conformance": (
            "the_binary_extractor_example_passes_the_referee",
            "every_other_example_passes_the_referee",
        ),
    },
}


class NextestFixture:
    """A two-crate fixture workspace, compiled once, run many times with a recording stub."""

    def __init__(self, root: Path, real_cargo: str):
        self.root = root
        self.real_cargo = real_cargo
        self.work = root / "work"
        self.runs = 0

    def run(self, selection: str, build_exit: int = 0):
        """Return the finished process, the `cargo build` lines the setup scripts ran and
        the module paths of the tests that executed. Every call has its own logs."""
        self.runs += 1
        log = self.root / f"builds-{self.runs}.log"
        executed = self.root / f"executed-{self.runs}.log"
        log.touch()
        executed.touch()
        env = {
            **os.environ,
            "PATH": f"{self.root / 'bin'}{os.pathsep}{os.environ['PATH']}",
            "REAL_CARGO": self.real_cargo,
            "BUILD_LOG": str(log),
            "EXEC_LOG": str(executed),
            "BUILD_EXIT": str(build_exit),
            "CARGO_TARGET_DIR": str(self.root / "target"),
        }
        env.pop("CARGO", None)
        result = subprocess.run(
            [
                "cargo",
                "nextest",
                "run",
                "--profile",
                "ci",
                "--no-tests",
                "fail",
                "-E",
                selection,
            ],
            cwd=self.work,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        return result, log.read_text().splitlines(), executed.read_text().splitlines()


def build_nextest_fixture(root: Path, real_cargo: str) -> NextestFixture:
    work = root / "work"
    for package, files in FIXTURE_FILES.items():
        crate = work / "crates" / package
        (crate / "tests").mkdir(parents=True)
        (crate / "src").mkdir()
        (crate / "src" / "lib.rs").write_text("")
        (crate / "Cargo.toml").write_text(
            f'[package]\nname = "{package}"\nversion = "0.0.0"\nedition = "2021"\n'
        )
        tests = crate / "tests" / "it" if package in CONSOLIDATED else crate / "tests"
        tests.mkdir(parents=True, exist_ok=True)
        if package in CONSOLIDATED:
            (tests / "main.rs").write_text("".join(f"mod {f};\n" for f in files))
        for test_file, names in files.items():
            names = (names,) if isinstance(names, str) else names
            body = "".join(FIXTURE_TEST.format(name=name) for name in names)
            (tests / f"{test_file}.rs").write_text(body)
    (work / "Cargo.toml").write_text(
        '[workspace]\nresolver = "2"\nmembers = ["crates/*"]\n'
    )
    (work / ".config").mkdir()
    # Only the example wiring of the real config: its other filters name binaries the fixture
    # does not have, and nextest rejects a filter that matches no binary.
    config = nextest_config()
    lines = ['experimental = ["setup-scripts"]']
    for name, script in config["scripts"]["setup"].items():
        if name == PY_ENV_SETUP:
            continue
        lines += [f"[scripts.setup.{name}]", f"command = {json.dumps(script['command'])}"]
    for assignment in example_assignments(config):
        lines += [
            "[[profile.ci.scripts]]",
            f"filter = {json.dumps(assignment['filter'])}",
            f"setup = {json.dumps(assignment['setup'])}",
        ]
    (work / ".config" / "nextest.toml").write_text("\n".join(lines) + "\n")
    (work / "scripts" / "ci").mkdir(parents=True)
    shutil.copy(ROOT / "scripts" / "ci" / "build-examples.sh", work / "scripts" / "ci")
    (root / "bin").mkdir()
    stub = root / "bin" / "cargo"
    stub.write_text(STUB_CARGO)
    stub.chmod(0o755)
    fixture = NextestFixture(root, real_cargo)
    # Compile every test binary once; the cases below only run them.
    warm = fixture.run("all()")[0]
    assert warm.returncode == 0, warm.stderr
    return fixture


def require_nextest() -> str:
    """Return the cargo path; skip when nextest is optional and missing, fail when required."""
    real_cargo = shutil.which("cargo")
    probe = (
        subprocess.run(
            [real_cargo, "nextest", "--version"],
            capture_output=True,
            text=True,
            check=False,
        )
        if real_cargo
        else None
    )
    if probe is None or probe.returncode:
        detail = "cargo is not on PATH" if probe is None else probe.stderr.strip()
        if os.environ.get("SLOPVAC_REQUIRE_NEXTEST"):
            pytest.fail(
                f"SLOPVAC_REQUIRE_NEXTEST is set but cargo-nextest is unusable: {detail}"
            )
        pytest.skip("cargo-nextest is not installed")
    assert real_cargo is not None
    return real_cargo


@pytest.fixture(scope="module")
def nextest_fixture(tmp_path_factory):
    return build_nextest_fixture(
        tmp_path_factory.mktemp("nextest-fixture"), require_nextest()
    )


def test_a_missing_nextest_fails_when_it_is_required(monkeypatch, tmp_path):
    # A cargo that has no nextest subcommand: the fixture must fail, not skip, in CI.
    fake = tmp_path / "cargo"
    fake.write_text("#!/bin/sh\necho 'error: no such command: nextest' >&2\nexit 101\n")
    fake.chmod(0o755)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setenv("SLOPVAC_REQUIRE_NEXTEST", "1")
    with pytest.raises(pytest.fail.Exception, match="no such command: nextest"):
        require_nextest()
    monkeypatch.delenv("SLOPVAC_REQUIRE_NEXTEST")
    with pytest.raises(pytest.skip.Exception):
        require_nextest()


def test_nextest_builds_only_the_examples_the_selected_tests_need(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "binary_id(slopvac-terms::reference_example)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == ["build --locked -p slopvac-terms --example slopvac_terms_reference"]
    assert executed == ["reference_example"]


def test_nextest_builds_no_example_for_the_page_only_terms_tests(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "test(=every_builtin_term_appears_with_its_variants_and_mode)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == []
    assert executed == ["reference"]


def test_nextest_builds_every_example_once_when_all_are_selected(nextest_fixture):
    result, builds, _executed = nextest_fixture.run("all()")
    assert result.returncode == 0, result.stderr
    assert sorted(builds) == [
        "build --locked -p slopvac-engine --example diagram_eval",
        "build --locked -p slopvac-plugin --example binary_extractor",
        "build --locked -p slopvac-plugin "
        + " ".join(f"--example {e}" for e in PLUGIN_OTHER_EXAMPLES),
        "build --locked -p slopvac-terms --example slopvac_terms_reference",
    ]


def test_nextest_builds_only_the_binary_extractor_for_the_pull_request_conformance_case(
    nextest_fixture,
):
    result, builds, executed = nextest_fixture.run(
        "test(=the_binary_extractor_example_passes_the_referee)"
    )
    assert result.returncode == 0, result.stderr
    assert builds == ["build --locked -p slopvac-plugin --example binary_extractor"]
    assert executed == ["conformance"]


def test_nextest_builds_no_example_when_no_selected_test_needs_one(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "(binary_id(slopvac-engine::it) & test(/^unrelated::/))"
    )
    assert result.returncode == 0, result.stderr
    assert builds == []
    assert executed == ["it::unrelated"]


def test_a_failing_example_build_fails_the_run_and_runs_no_test(nextest_fixture):
    result, builds, executed = nextest_fixture.run(
        "(binary_id(slopvac-engine::it) & test(/^diagram_eval_example::/))", build_exit=1
    )
    assert result.returncode != 0
    assert builds == ["build --locked -p slopvac-engine --example diagram_eval"]
    assert executed == []


# --- inputs the Rust crates embed or read from outside crates/ ----------------

INCLUDE = re.compile(
    r"include_(?:str|bytes)!\(\s*"
    r'(?:"(?P<plain>[^"]+)"'
    r'|concat!\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,\s*"(?P<tail>[^"]+)"\s*,?\s*\))',
)
PARENT_LITERAL = re.compile(r'"(?P<path>(?:\.\./)+[\w./-]+)"')
MODULE_PATH = re.compile(r'#\[path\s*=\s*"(?P<path>[^"]+)"')


def crate_sources() -> list[Path]:
    listed = subprocess.run(
        ["git", "ls-files", "--", "crates/*.rs"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()
    return [ROOT / name for name in listed]


def crate_of(source: Path) -> Path:
    return ROOT / "crates" / source.relative_to(ROOT / "crates").parts[0]


def _included(source: Path, crate: Path) -> list[Path]:
    """The targets of `include_str!`/`include_bytes!` in a source."""
    return [
        source.parent / m["plain"] if m["plain"] else crate / m["tail"].lstrip("/")
        for m in INCLUDE.finditer(source.read_text(encoding="utf-8"))
    ]


def _in_repository(resolved: list[Path]) -> set[str]:
    found = set()
    for path in resolved:
        normal = Path(os.path.normpath(path))
        if normal != ROOT and normal.exists():
            found.add(normal.relative_to(ROOT).as_posix())
    return found


def named_paths(source: Path, crate: Path | None = None) -> set[str]:
    """The repository paths that a Rust source embeds or reads by a relative literal.

    `include_str!`/`include_bytes!` resolve against the including file; other `../` literals
    (manifest-dir reads in tests and build scripts) resolve against `crate`, the crate
    directory, which a source outside crates/ must be given.
    """
    crate = crate or crate_of(source)
    text = source.read_text(encoding="utf-8")
    literals = [crate / m["path"] for m in PARENT_LITERAL.finditer(text)]
    return _in_repository(_included(source, crate) + literals)


def compiled_paths(source: Path, crate: Path) -> set[str]:
    """The repository paths that compiling a Rust source reads: what it includes and the
    module files it names by `#[path]`."""
    text = source.read_text(encoding="utf-8")
    modules = [source.parent / m["path"] for m in MODULE_PATH.finditer(text)]
    return _in_repository(_included(source, crate) + modules)


def embedded_inputs() -> set[str]:
    """Repository paths outside crates/ that a crate source embeds or reads (`named_paths`)."""
    return {
        path
        for source in crate_sources()
        for path in named_paths(source)
        if not path.startswith("crates/")
    }


def covered(patterns: list[str], path: str) -> bool:
    # A directory is covered when a file inside it is.
    probe = f"{path}/x" if (ROOT / path).is_dir() else path
    return any(glob_to_regex(p).match(probe) for p in globs(patterns))


def test_the_scan_finds_the_known_embedded_inputs():
    # Guards the scanner itself: a broken regex would make the routing tests vacuous.
    assert {
        "keys/slopvac-release.pub",
        "docs/contract/compat/profiles/legacy-strict.toml",
        "tests/fixtures/blocklist.toml",
        "tests/fixtures/workflow-escape-vectors.json",
        "docs/site.toml",
        "docs/reference/error-codes.lock",
        "Cargo.lock",
    } <= embedded_inputs()


@pytest.mark.parametrize("path", sorted(embedded_inputs()))
def test_every_input_a_crate_embeds_routes_to_rust(path):
    assert covered(CLASSES["rust"], path)


# The root manifest and lockfile are scoped by cargo-delta itself, by design.
SCOPED_BY_DELTA = {"Cargo.toml", "Cargo.lock"}


@pytest.mark.parametrize("path", sorted(embedded_inputs() - SCOPED_BY_DELTA))
def test_every_input_a_crate_embeds_trips_a_cargo_delta_wire(path):
    wires = tomllib.loads((ROOT / ".github" / "cargo-delta.toml").read_text())[
        "trip_wire_patterns"
    ]
    # cargo-delta follows include macros inside crates only, so outside paths need a wire.
    assert covered(wires, path)


@pytest.mark.parametrize(
    "path",
    [
        ".cargo/config.toml",
        "docs/contract/compat/dispositions.toml",
        "docs/contract/compat/removed-rules.toml",
        "tests/fixtures/rules-2x/prose-craft.yml",
        "tests/golden/v3/inputs/regression/issues/x.md",
        "docs/reference/cli.md",
        "docs/migrate-2-to-3.md",
        "docs/model-recommendations.md",
        "packages/slopvac-plugin/pyproject.toml",
        "scripts/revocation_list.py",
        "tests/golden/v3/inputs.toml",
        "evals/corpus/x.md",
        ".github/ISSUE_TEMPLATE/bug.yml",
    ],
)
def test_files_the_crate_tests_read_by_path_route_to_rust(path):
    # Reads built from CARGO_MANIFEST_DIR or a repository root are not include macros.
    assert in_class("rust", path)


# --- the prime prose gate --------------------------------------------------

PRIME_GATE_SCRIPT = "scripts/ci/gate_prime_prose.sh"
OPERATORS = {"&&", "||", ";", "|", "&"}
# A redirect does not start a command, so its words stay with the command they follow.
REDIRECTS = {"<", ">", ">>", "<<", "<<<"}


# The commands the gate tests look for: a line that names one must use readable syntax.
WATCHED = re.compile(r"cargo\s+build|gate_prime_prose")


_OPERATOR_CHARS = ";&|<>()"
_HIDDEN = str.maketrans({c: chr(0xE000 + i) for i, c in enumerate(_OPERATOR_CHARS)})
_SHOWN = {ord(v): k for k, v in _HIDDEN.items()}


def _hide_quoted_operators(line: str) -> str:
    """Replace the operator characters inside quotes with private-use characters."""
    out: list[str] = []
    quote = ""
    escaped = False
    for c in line:
        if escaped:
            escaped = False
        elif c == "\\" and quote != "'":
            escaped = True
        elif quote:
            if c == quote:
                quote = ""
        elif c in "'\"":
            quote = c
        out.append(c.translate(_HIDDEN) if quote and c != quote else c)
    return "".join(out)


def _code_part(line: str) -> str:
    """The line up to an unquoted `#` that starts a word, which begins a shell comment."""
    quote = ""
    escaped = False
    for i, c in enumerate(line):
        if escaped:
            escaped = False
        elif c == "\\" and quote != "'":
            escaped = True
        elif quote:
            if c == quote:
                quote = ""
        elif c in "'\"":
            quote = c
        elif c == "#" and (i == 0 or line[i - 1].isspace()):
            return line[:i]
    return line


def simple_commands(line: str) -> list[list[str]]:
    """The commands of one line, or ValueError for syntax that is not a simple command list."""
    line = _code_part(line)
    if "`" in line or "$(" in line:
        raise ValueError(f"unsupported command substitution: {line!r}")
    # A lexer in POSIX mode keeps a word and its quotes together (`"a".bak` is one word),
    # but returns a quoted `&&` the same as a bare one. Hide the operator characters inside
    # quotes first, so only a bare operator ends a command.
    lexer = shlex.shlex(_hide_quoted_operators(line), posix=True, punctuation_chars=True)
    lexer.whitespace_split = True
    found: list[list[str]] = []
    words: list[str] = []
    for raw in [*lexer, ";"]:
        if raw in OPERATORS:
            if words:
                found.append(words)
            words = []
        elif raw and all(c in "();<>|&" for c in raw) and raw not in REDIRECTS:
            raise ValueError(f"unsupported shell syntax {raw!r} in {line!r}")
        else:
            words.append(raw.translate(_SHOWN))
    return found


def commands(run: str) -> list[list[str]]:
    """The commands of a `run:` block, each as its words.

    Comments are dropped, a trailing backslash joins lines, and `&&`, `||`, `;` and `|`
    end a command. An `echo` line is a command named `echo`, so its arguments never read
    as a command of their own.
    A quoted separator is an argument. A line that names `cargo build` or the gate script
    and uses other syntax (a subshell, a substitution) raises `ValueError`.
    """
    found: list[list[str]] = []
    for line in re.sub(r"\\\n", " ", run).splitlines():
        try:
            found.extend(simple_commands(line))
        except ValueError:
            # Other languages inside a step, such as an inline script, are not shell.
            # A line that names a command this gate looks for must be readable.
            if WATCHED.search(line):
                raise
    return found


def runs_script(step: dict) -> bool:
    """True when the step runs the gate script: `bash <script>`, `sh <script>` or `<script>`."""
    for words in commands(step.get("run", "")):
        if words[:2] in (["bash", PRIME_GATE_SCRIPT], ["sh", PRIME_GATE_SCRIPT]):
            return True
        if words[0] == PRIME_GATE_SCRIPT:
            return True
    return False


def builds_the_binary(step: dict) -> bool:
    """True when the step runs `cargo build` for the `slopvac` package."""
    for words in commands(step.get("run", "")):
        if words[:2] != ["cargo", "build"] or "--release" in words:
            continue
        packages = [
            words[i + 1] for i, w in enumerate(words[:-1]) if w in {"-p", "--package"}
        ]
        if "slopvac" in packages:
            return True
    return False


def gate_location() -> tuple[str, dict]:
    """The test.yml job that calls the job whose steps run the gate script, and that job."""
    for name, job in JOBS.items():
        uses = job.get("uses", "")
        if not uses.startswith("./.github/workflows/"):
            continue
        for called in load(uses.rsplit("/", 1)[1])["jobs"].values():
            if any(runs_script(s) for s in called.get("steps", [])):
                return name, called
    pytest.fail(f"no workflow called from test.yml runs {PRIME_GATE_SCRIPT}")


@pytest.mark.parametrize(
    "path",
    [
        # The topics and the messages they render.
        "crates/slopvac-agents/topics/review.md.j2",
        "crates/slopvac-agents/topics/write.md.j2",
        "crates/slopvac-agents/src/messages.rs",
        "crates/slopvac-agents/data/model-evals.json",
        # The command list of the base topic comes from the CLI crate.
        "crates/slopvac/src/owners.rs",
        # The config that `prime` reads, and the schemas that validate it.
        "crates/slopvac-config/src/schema.rs",
        "schemas/v3/config.schema.json",
        "schemas/v3/frontmatter.schema.json",
        "docs/contract/compat/profiles/legacy-normal.toml",
        # The ruleset that lints the rendered text.
        "crates/slopvac-plugin-loader/core/categories/ai-residue.json",
        "crates/slopvac-styles/presets/ste.toml",
        "crates/slopvac-engine/src/lib.rs",
        # The build: PCRE2 linking comes from .cargo/config.toml.
        ".cargo/config.toml",
        "docs/site.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        # The script and the fixture config.
        PRIME_GATE_SCRIPT,
        ".github/action-fixtures/slopvac-v3.toml",
    ],
)
def test_every_input_of_the_rendered_prime_text_runs_the_prime_gate(path):
    name, _ = gate_location()
    assert evaluate(JOBS[name]["if"], classes_of([path])) is True


@pytest.mark.parametrize(
    "path",
    [
        # Each changes the gate or what it renders, so its coverage tests must run too.
        PRIME_GATE_SCRIPT,
        "tests/test_prime_prose_gate.py",
        "crates/slopvac-agents/topics/review.md.j2",
        "crates/slopvac/src/owners.rs",
        ".cargo/config.toml",
        # build.rs of slopvac-report reads docs/site.toml, so it feeds the built binary.
        "docs/site.toml",
        # The contracts job builds the binary with the pinned toolchain this script installs.
        "scripts/ci/install-rust-toolchain.sh",
    ],
)
def test_every_input_of_the_prime_gate_runs_its_coverage_tests(path):
    # tests/test_prime_prose_gate.py runs in the contracts lane, against the built binary
    # (scripts/ci/pytest_lanes.py).
    assert "test-contracts" in lanes_for([path])


@pytest.mark.parametrize(
    ("run", "expected"),
    [
        (
            "cargo build --locked -p slopvac",
            [["cargo", "build", "--locked", "-p", "slopvac"]],
        ),
        ("# cargo build -p slopvac", []),
        ("echo cargo build -p slopvac", [["echo", "cargo", "build", "-p", "slopvac"]]),
        (
            "make && cargo build \\\n  -p slopvac",
            [["make"], ["cargo", "build", "-p", "slopvac"]],
        ),
        ("ls | grep x  # not cargo build", [["ls"], ["grep", "x"]]),
        # A substitution inside a comment is not executed, so it does not make the line unreadable.
        (
            "cargo build --locked -p slopvac # build `slopvac`",
            [["cargo", "build", "--locked", "-p", "slopvac"]],
        ),
        ("cargo build -p slopvac # $(not run)", [["cargo", "build", "-p", "slopvac"]]),
        ("echo 'a # b' $HOME", [["echo", "a # b", "$HOME"]]),
        # A quoted separator is an argument, so the echo never counts as a build.
        (
            'echo "&&" cargo build -p slopvac',
            [["echo", "&&", "cargo", "build", "-p", "slopvac"]],
        ),
        (
            "echo ';' cargo build -p slopvac",
            [["echo", ";", "cargo", "build", "-p", "slopvac"]],
        ),
    ],
)
def test_commands_reads_executable_commands_only(run, expected):
    assert commands(run) == expected


@pytest.mark.parametrize(
    "run",
    [
        "(cargo build -p slopvac)",
        "echo $(cargo build -p slopvac)",
        "echo `cargo build -p slopvac`",
        "cargo build -p slopvac |& tee out.log",
    ],
)
def test_commands_rejects_syntax_it_does_not_read(run):
    with pytest.raises(ValueError, match="unsupported"):
        commands(run)


@pytest.mark.parametrize(
    "run",
    [
        "# cargo build -p slopvac",
        "echo cargo build -p slopvac",
        "cargo build --release -p slopvac",
        "cargo build -p other",
        "cargo check -p slopvac",
    ],
)
def test_only_a_cargo_build_of_the_slopvac_package_builds_the_binary(run):
    assert builds_the_binary({"run": run}) is False
    assert builds_the_binary({"run": "cargo build --locked -p slopvac"}) is True


@pytest.mark.parametrize(
    "run",
    ["# bash scripts/ci/gate_prime_prose.sh", "echo scripts/ci/gate_prime_prose.sh"],
)
def test_a_comment_or_an_echo_does_not_run_the_gate_script(run):
    assert runs_script({"run": run}) is False
    assert runs_script({"run": f"bash {PRIME_GATE_SCRIPT} a b c"}) is True


def test_the_3x_job_runs_the_gate_with_the_binary_it_built():
    _, job = gate_location()
    steps = job["steps"]
    gate = next(i for i, s in enumerate(steps) if runs_script(s))
    builds = [i for i, s in enumerate(steps) if builds_the_binary(s)]
    assert builds
    assert [i for i in builds if i < gate], "no build step runs before the gate"
    # The gate gets that build's output, and the files it names exist.
    run = steps[gate]["run"]
    assert '"$SLOPVAC_BIN"' in run
    assert job["env"]["SLOPVAC_BIN"].endswith("/target/debug/slopvac")
    assert (ROOT / PRIME_GATE_SCRIPT).is_file()
    assert (ROOT / ".github/action-fixtures/slopvac-v3.toml").is_file()
    assert ".github/action-fixtures/slopvac-v3.toml" in run


@pytest.mark.parametrize(
    "path",
    [
        "Cargo.lock",
        "Cargo.toml",
        "crates/frontmatter-spans/Cargo.toml",
        "crates/frontmatter-spans/fuzz/Cargo.lock",
        "fuzz/Cargo.toml",
        "fuzz/seeds/config_load/rv-panic-x",
        "scripts/ci/check_fuzz_locks.py",
    ],
)
def test_fuzz_lock_check_runs_for_the_lock_inputs(path):
    assert "fuzz-locks" in classes_of([path])


def test_a_seed_only_change_runs_the_lock_check_but_no_rust_job():
    # `fuzz/**` is a cargo-delta trip wire, so the rust class must not match it.
    outputs = classes_of(["fuzz/seeds/config_load/rv-panic-x"])
    assert "fuzz-locks" in outputs
    assert "rust" not in outputs


def test_the_fuzz_lock_step_needs_no_rust_cache_or_workspace_build():
    # A fuzz-lock change alone runs fast-checks without a cache restore or a workspace build:
    # only the generated part, the debug binary on a miss and a changed plugin build.
    steps = JOBS["fast-checks"]["steps"]
    builds = [
        s
        for s in steps
        if "rust-cache" in s.get("uses", "")
        or re.search(r"\bcargo (build|run|test|nextest)\b", s.get("run", ""))
    ]
    assert builds
    # The binary restore skips without the `docs` class, and no plugin changed.
    context = {**steps_passed("fast-checks"), "steps.binary.outcome": "skipped"}
    for step in builds:
        assert not evaluate(step["if"], {"fuzz-locks"}, extra=context), step["name"]
    assert part_runs("fast-checks", "Fuzz locks match the workspace lock", {"fuzz-locks"})


@pytest.mark.parametrize(
    "run",
    [
        'bash "scripts/ci/gate_prime_prose.sh".bak a b c',
        "bash 'scripts/ci/gate_prime_prose.sh'.bak a b c",
    ],
)
def test_a_quoted_word_with_a_suffix_is_not_the_gate_script(run):
    assert not runs_script({"run": run})


def test_a_quoted_word_with_a_suffix_is_not_a_build():
    assert not builds_the_binary({"run": 'cargo "build"-p slopvac'})


def test_a_quoted_word_alone_is_still_read():
    assert runs_script({"run": 'bash "scripts/ci/gate_prime_prose.sh" a b c'})
    assert builds_the_binary({"run": 'cargo "build" -p slopvac'})
    assert commands('echo "a && b" ; ls') == [["echo", "a && b"], ["ls"]]


# --- fast and slow stages ----------------------------------------------------
# sjors-agentic/ci-workflows docs/test-tiers.md#stages, without a fast gate job: ci-gate reads
# `stages` to name a slow job a failed fast job skipped. The selected slow jobs start after
# `changes`, in parallel with the static checks. Only the dispatch-only jobs need the fast jobs.
FAST_NEEDERS = {"heavy", "codeql"}
# The cache warm-up job exists on a push to main only; the gate skips on a push.
PUSH_ONLY = {"rust-cache-warm"}

FAST_KEYS = frozenset(
    {
        "fast-checks",
        "rust-static",
        "static-checks",
        "hygiene",
    }
)
SLOW_KEYS = frozenset(
    {
        "rust-cache-warm",
        "rust",
        "rust-doctests",
        "pytest",
        "test-tools",
        "rust-build-checks",
        "docs-site",
        "a11y",
        "accuracy",
        "action-contract",
        "codeql",
        "rust-os",
        "heavy",
    }
)
CI_WORKFLOWS_V3_10_1 = "e88509901a94a20ed66b45d4e8c72f76304d3209"
STAGE_EVENTS = ["pull_request", "merge_group", "workflow_dispatch", "schedule", "push"]


def load_ci_plan():
    spec = importlib.util.spec_from_file_location(
        "ci_plan", ROOT / "scripts" / "ci" / "ci_plan.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def stages_written(flags: set[str], event: str) -> tuple[dict, dict]:
    """The `plan` and `stages` outputs of ci_plan.py, parsed."""
    written, printed = run_plan_outputs(plan_env(flags, event))
    assert written is not None, printed
    return json.loads(written["plan"]), json.loads(written["stages"])


def test_the_fast_and_slow_keys_cover_the_plan_exactly():
    assert FAST_KEYS | SLOW_KEYS == PLAN_KEYS
    assert not FAST_KEYS & SLOW_KEYS


def test_ci_plan_marks_exactly_the_listed_keys_fast():
    assert load_ci_plan().FAST == FAST_KEYS


def test_ci_plan_stages_names_each_key_by_its_stage():
    stages = load_ci_plan().stages
    assert stages({"fast-checks": False, "rust": True, "heavy": False}) == {
        "fast-checks": "fast",
        "rust": "slow",
        "heavy": "slow",
    }


@pytest.mark.parametrize("event", STAGE_EVENTS)
@pytest.mark.parametrize("flags", [set(), {"force_all"}], ids=["none", "force_all"])
def test_the_stages_output_names_every_plan_key_fast_or_slow(flags, event):
    plan, stages = stages_written(flags, event)
    assert set(stages) == set(plan)
    assert set(stages.values()) == {"fast", "slow"}
    assert {job for job, stage in stages.items() if stage == "fast"} == FAST_KEYS
    assert {job for job, stage in stages.items() if stage == "slow"} == set(
        plan
    ) - FAST_KEYS


def test_the_stages_do_not_depend_on_what_the_plan_selects():
    assert (
        stages_written(set(), "pull_request")[1]
        == stages_written({"force_all"}, "merge_group")[1]
    )


def test_the_plan_and_stages_are_written_side_by_side():
    written, printed = run_plan_outputs(plan_env({"force_all"}, "pull_request"))
    assert written is not None, printed
    assert set(written) == {
        "plan",
        "stages",
        "heavy",
        "rust-os",
        *LANES,
        "rust_parts",
        "rust_parts_total",
        "rust_profile",
    }
    assert written["stages"] == json.dumps(
        json.loads(written["stages"]), separators=(",", ":"), sort_keys=True
    )


def needs_of(name: str) -> list[str]:
    needs = JOBS[name].get("needs", [])
    return [needs] if isinstance(needs, str) else list(needs)


def ancestors(name: str) -> set[str]:
    found: set[str] = set()
    pending = needs_of(name)
    while pending:
        need = pending.pop()
        if need not in found:
            found.add(need)
            pending += needs_of(need)
    return found


def test_no_fast_gate_job_is_left():
    assert "fast-gate" not in JOBS
    assert not any("fast-gate" in needs_of(job) for job in JOBS)


def test_ci_gate_needs_every_plan_key_and_the_planner():
    assert len(GATE_NEEDS) == len(set(GATE_NEEDS))
    # PLAN_KEYS comes from GATE_NEEDS, so compare with the plan the script writes.
    plan, printed = plan_for({"force_all"})
    assert plan is not None, printed
    assert set(GATE_NEEDS) == set(plan) | {"changes"}


def test_ci_gate_is_the_shared_workflow_at_the_v3_5_1_pin_and_reads_the_stages():
    assert GATE["uses"] == SHARED + "ci-gate.yml@" + CI_WORKFLOWS_V3_10_1
    assert GATE["with"]["stages"] == "${{ needs.changes.outputs.stages }}"
    assert "stage" not in GATE["with"]
    assert "stage-gate" not in GATE["with"]


def test_every_ci_workflows_call_in_test_yml_uses_the_v3_5_1_pin():
    calls = {
        n: j["uses"] for n, j in JOBS.items() if j.get("uses", "").startswith(SHARED)
    }
    assert calls
    assert {uses.split("@")[1] for uses in calls.values()} == {CI_WORKFLOWS_V3_10_1}


@pytest.mark.parametrize("job", sorted(FAST_KEYS))
def test_a_fast_job_needs_only_the_planner(job):
    assert needs_of(job) == ["changes"]


@pytest.mark.parametrize("job", sorted(SLOW_KEYS - FAST_NEEDERS - PUSH_ONLY))
def test_a_selected_slow_job_starts_right_after_the_planner(job):
    assert needs_of(job) == ["changes"]


@pytest.mark.parametrize("job", sorted(FAST_NEEDERS))
def test_a_dispatch_only_job_needs_every_fast_job_and_none_may_fail(job):
    needs = needs_of(job)
    assert len(needs) == len(set(needs))
    assert set(needs) == {"changes"} | FAST_KEYS
    condition = " ".join(str(JOBS[job]["if"]).split())
    assert "!cancelled() && !failure()" in condition


# Whole-workflow scenarios: every test.yml job with its real `needs` and `if`, run by the
# shared simulator. Class outputs are all true, so each job's own class never skips it.
# The `heavy` output follows the planner: a dispatch only.
BRACKET = re.compile(r"\['([\w-]+)'\]")
ALL_CLASSES = dict.fromkeys(FLAG_ENV.values(), "true")
GATES = {"ci-gate"}
HEAVY_TIER = {"heavy"}


def graph(
    event: str,
    *,
    draft: bool = False,
    fail: frozenset[str] = frozenset(),
) -> set[str]:
    """The test.yml jobs that run on `event`, when every job that runs succeeds but `fail`.

    A skipped job exposes no outputs, so a skipped `changes` is null to its readers.
    """
    context: dict[str, object] = {"github.event_name": event}
    if event == "pull_request":
        context["github.event.pull_request.draft"] = draft
    jobs = {
        name: {
            "needs": job.get("needs", []),
            **({"if": BRACKET.sub(r".\1", job["if"])} if "if" in job else {}),
        }
        for name, job in JOBS.items()
    }
    heavy = event == "workflow_dispatch"
    changes = {
        **ALL_CLASSES,
        "heavy": "true" if heavy else "false",
        **dict.fromkeys(LANES, "true"),
        "rust-os": "true",
        "rust_tests_mode": "all",
    }
    outputs = {"changes": changes}
    return run_jobs(jobs, context, outputs, fail=fail)


FAST_ON = [
    (event, job)
    for event in ("pull_request", "merge_group")
    for job in sorted(FAST_KEYS & graph(event))
]


def test_every_fast_job_runs_on_a_pull_request_and_in_the_queue():
    assert FAST_KEYS & graph("pull_request") == FAST_KEYS
    assert FAST_KEYS & graph("merge_group") == FAST_KEYS


@pytest.mark.parametrize("event", ["pull_request", "merge_group", "workflow_dispatch"])
def test_every_selected_slow_job_runs_and_the_dispatch_only_jobs_on_a_dispatch(event):
    ran = graph(event)
    assert SLOW_KEYS - FAST_NEEDERS - PUSH_ONLY <= ran
    assert (FAST_NEEDERS <= ran) is (event == "workflow_dispatch")


@pytest.mark.parametrize(("event", "failed"), FAST_ON)
def test_a_failed_fast_job_holds_back_only_the_dispatch_only_jobs(event, failed):
    before = graph(event)
    ran = graph(event, fail=frozenset({failed}))
    assert failed in ran
    assert SLOW_KEYS - FAST_NEEDERS - PUSH_ONLY <= ran
    assert not ran & FAST_NEEDERS
    # ci-gate and the required contexts still report, so the failure is seen at once.
    assert GATES <= ran
    assert before & FAST_KEYS == ran & FAST_KEYS


@pytest.mark.parametrize("failed", sorted(FAST_KEYS))
def test_a_failed_fast_job_skips_the_heavy_tier_and_codeql_on_a_dispatch(failed):
    assert FAST_NEEDERS <= graph("workflow_dispatch")
    assert not graph("workflow_dispatch", fail=frozenset({failed})) & FAST_NEEDERS


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_a_failed_slow_job_leaves_the_other_slow_jobs_running(event):
    ran = graph(event, fail=frozenset({"rust"}))
    assert SLOW_KEYS - FAST_NEEDERS - PUSH_ONLY <= ran


def test_a_draft_runs_only_the_gate():
    # `changes` skips a draft, so the gate fails, and nothing else runs.
    assert graph("pull_request", draft=True) == GATES


# A push to main runs no gate: the slow jobs that warm the caches there still run.
def test_a_push_to_main_runs_no_gate_and_still_warms_the_caches():
    ran = graph("push")
    assert not ran & GATES
    assert ran & PLAN_KEYS == PUSH_JOBS
    assert not ran & {"heavy", "codeql"}


# A push runs no gate, so the two cache-warming jobs that read only `changes` test its
# result themselves: `changes` can write force_all before a later step fails.
@pytest.mark.parametrize("job", ["action-contract", "docs-site"])
def test_a_push_whose_changes_job_failed_skips_the_jobs_that_need_only_changes(job):
    assert job in graph("push")
    assert job not in graph("push", fail=frozenset({"changes"}))


def test_the_validation_plugins_job_installs_a_uv_managed_python_before_the_managed_packs():
    # The offline installer of managed::<pack> refuses the runner's system Python.
    steps = load("validation-plugins.yml")["jobs"]["validation-plugins"]["steps"]
    runs = [str(s.get("run", "")) for s in steps]
    install = next(
        i for i, run in enumerate(runs) if run.startswith("uv python install ")
    )
    nextest = next(i for i, run in enumerate(runs) if "--test it" in run)
    assert install < nextest


def test_the_validation_plugins_job_puts_uv_in_a_trusted_directory_before_the_managed_packs():
    # The managed runtime trusts only an owner-only directory on PATH; setup-uv's is not one.
    steps = load("validation-plugins.yml")["jobs"]["validation-plugins"]["steps"]
    uses = [str(s.get("uses", "")) for s in steps]
    names = [s.get("name") for s in steps]
    runs = [str(s.get("run", "")) for s in steps]
    active = [
        [
            line.strip()
            for line in run.splitlines()
            if line.strip() and not line.strip().startswith("#")
        ]
        for run in runs
    ]
    setup = [i for i, u in enumerate(uses) if u.startswith("astral-sh/setup-uv@")]
    copy = [i for i, n in enumerate(names) if n == "Put uv in a trusted directory"]
    nextest = [i for i, run in enumerate(runs) if "--test it" in run]
    assert len(setup) == len(copy) == len(nextest) == 1
    assert setup[0] < copy[0] < nextest[0]
    assert active[copy[0]] == [
        'install -d -m 0755 "$HOME/.local/bin"',
        'install -m 0755 "$(command -v uv)" "$HOME/.local/bin/uv"',
        'echo "$HOME/.local/bin" >> "$GITHUB_PATH"',
    ]


def test_the_managed_python_is_the_one_every_python_pack_requests():
    # Offline, `uv python find` accepts only a managed interpreter that matches the pack's own
    # request, so installing another version leaves managed::<pack> with sync-failed.
    packs = (ROOT / "examples/validation-plugins/python").glob("*/slopvac-plugin.toml")
    wanted = {tomllib.loads(p.read_text())["plugin"]["python"] for p in packs}
    steps = load("validation-plugins.yml")["jobs"]["validation-plugins"]["steps"]
    installed = [
        shlex.split(str(s["run"]))[3:]
        for s in steps
        if str(s.get("run", "")).startswith("uv python install ")
    ]
    assert len(wanted) == 1
    assert installed == [sorted(wanted)]


# The gate trust tests need the built binary, so they live in tests/contract (the contracts
# lane). Here only the routing that reaches them and the gate's input are checked.
TRUST_INPUTS = [
    ".slopvac/ci-trust.txt",
    ".slopvac/plugins.lock",
    ".slopvac/terms.toml",
    "plugins/terms/slopvac-plugin.toml",
]


@pytest.mark.parametrize("path", TRUST_INPUTS)
def test_a_change_to_the_trust_inputs_runs_the_trust_tests_and_the_prose_gate(path):
    outputs = classes_of([path])
    assert "py-contracts" in outputs
    assert "docs" in outputs
    assert "docs-site" in outputs


def test_a_terms_config_only_change_reaches_both_prose_gates():
    outputs = classes_of([".slopvac/terms.toml"])
    assert part_runs("fast-checks", "prose: scope the prose gate", outputs) is True
    assert "docs-site" in outputs


def test_the_prose_gate_gets_its_pin_from_the_one_reader_and_not_from_the_workflow():
    # The behaviour (what the lint receives, and a refusal of a bad pin) runs the real step in
    # tests/test_docs_scope.py. Here: the pin is not hard-coded, and the step calls the reader.
    steps = JOBS["fast-checks"]["steps"]
    step = next(s for s in steps if s.get("name") == "prose: gate this repo's own docs")
    assert "SLOPVAC_TRUST" not in step.get("env", {})
    code = [ln for ln in step["run"].splitlines() if not ln.lstrip().startswith("#")]
    assert any("scripts/ci/terms_trust.py --print-validated" in ln for ln in code)
    assert not any("tr -d" in ln for ln in code)


def test_a_root_config_change_runs_the_contracts_lane():
    # The contract tests read slopvac.toml for the audit routing and the trust pin.
    assert "py-contracts" in classes_of(["slopvac.toml"])


def test_a_measuring_shim_change_runs_the_lane_that_compiles_it():
    # tests/test_binary_bench.py, in the contracts lane, compiles scripts/perf/maxrss.c.
    assert "py-contracts" in classes_of(["scripts/perf/maxrss.c"])


# What the hygiene job does on each event: whether the plan selects it, whether the job's own
# `if` lets it run, and the mode the shared workflow gets. A pull request is ratcheted against
# its base; the queue and a dispatch judge every finding; a push to main skips the job.
HYGIENE_EVENTS = {
    "pull_request": (True, True, "auto"),
    "merge_group": (True, True, "full"),
    "workflow_dispatch": (True, True, "full"),
    "push": (True, False, None),
}


@pytest.mark.parametrize("event", sorted(HYGIENE_EVENTS))
def test_hygiene_runs_the_mode_each_event_needs(event):
    planned, runs, mode = HYGIENE_EVENTS[event]
    plan, printed = plan_for(set(), event)
    assert plan is not None, printed
    assert bool(plan["hygiene"]) is planned
    job = JOBS["hygiene"]
    context = {"github.event_name": event}
    assert evaluate_expr(job["if"], context) is runs
    if runs:
        assert expression_value(job["with"]["mode"], context) == mode


def test_a_go_tables_generator_change_runs_its_complexity_step():
    # The Go lizard step needs both the lint and the complexity class.
    outputs = classes_of(["crates/slopvac-pos/tools/unicode_tables.go"])
    assert "lint" in outputs
    assert "complexity" in outputs


# Paths whose change alters what scripts/dist_generate.sh produces: dist's config and
# manifests, the patcher with its pins and callee workflows, the installers that fetch dist,
# and the locked environment the patcher runs in.
RELEASE_WORKFLOW_INPUTS = [
    ".github/workflows/release.yml",
    ".github/workflows/release-provenance.yml",
    "dist-workspace.toml",
    "Cargo.toml",
    "Cargo.lock",
    "crates/slopvac/Cargo.toml",
    "scripts/dist_generate.sh",
    "scripts/check_release_workflow.sh",
    "scripts/patch_release_workflow.py",
    "scripts/release_workflow_pins.json",
    "scripts/install_cargo_dist.sh",
    "scripts/install_release_archive.sh",
    "pyproject.toml",
    "uv.lock",
]


@pytest.mark.parametrize("path", RELEASE_WORKFLOW_INPUTS)
def test_a_generator_input_runs_the_release_workflow_check(path):
    outputs = classes_of([path])
    assert part_runs("fast-checks", "release-workflow: install dist", outputs) is True
    assert (
        part_runs("fast-checks", "release-workflow: regenerate and compare", outputs)
        is True
    )


CHECK = ROOT / "scripts" / "check_release_workflow.sh"
GENERATED = {
    ".github/workflows/release.yml": "name: release\n",
    "scripts/release_workflow_pins.json": "{}\n",
    "dist-workspace.toml": "[dist]\n",
}


def _git(cwd: Path, *args: str) -> None:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"]
    subprocess.run(
        ["git", *identity, *args], cwd=cwd, env=env, check=True, capture_output=True
    )


def _release_repo(tmp_path: Path) -> tuple[Path, Path]:
    """A committed repository and a stand-in generator that rewrites the three files."""
    repo = tmp_path / "repo"
    for name, text in GENERATED.items():
        (repo / name).parent.mkdir(parents=True, exist_ok=True)
        (repo / name).write_text(text)
    _git(repo, "init", "-q")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "-m", "base")
    generator = tmp_path / "generate.sh"
    # Like the real generator, write each file back with a trailing newline, creating it when
    # it is missing.
    body = "".join(
        f"mkdir -p $(dirname {name}); printf '%s\\n' {text.strip()!r} > {name}\n"
        for name, text in GENERATED.items()
    )
    generator.write_text("#!/usr/bin/env bash\nset -e\n" + body)
    return repo, generator


def _worktrees(repo: Path) -> int:
    out = subprocess.run(
        ["git", "worktree", "list", "--porcelain"],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return out.count("worktree ")


def _run_check(repo: Path, generator: Path) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, "DIST_GENERATE": str(generator)}
    return subprocess.run(
        ["bash", str(CHECK)],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_release_workflow_check_passes_on_a_clean_tree(tmp_path):
    repo, generator = _release_repo(tmp_path)
    assert _run_check(repo, generator).returncode == 0


@pytest.mark.parametrize("name", sorted(GENERATED))
def test_the_release_workflow_check_fails_on_a_modified_committed_file(tmp_path, name):
    repo, generator = _release_repo(tmp_path)
    (repo / name).write_text("hand edited\n")
    _git(repo, "commit", "-q", "-am", "edit")
    assert _run_check(repo, generator).returncode != 0


@pytest.mark.parametrize("name", sorted(GENERATED))
def test_the_release_workflow_check_fails_when_a_generated_file_is_deleted_in_a_commit(
    tmp_path, name
):
    repo, generator = _release_repo(tmp_path)
    _git(repo, "rm", "-q", name)
    _git(repo, "commit", "-q", "-m", "delete")
    result = _run_check(repo, generator)
    assert result.returncode != 0
    assert f"{name} is not committed" in result.stderr
    # The generator never ran in this tree, so it did not recreate the file as untracked.
    assert not (repo / name).exists()


def test_the_release_workflow_check_leaves_an_unstaged_edit_alone(tmp_path):
    repo, generator = _release_repo(tmp_path)
    workflow = repo / ".github/workflows/release.yml"
    workflow.write_text("name: unstaged edit\n")
    result = _run_check(repo, generator)
    # The edit is not committed, so the committed file still matches the generator.
    assert result.returncode == 0
    assert workflow.read_text() == "name: unstaged edit\n"
    assert _worktrees(repo) == 1


def test_the_release_workflow_compare_step_runs_the_check_script():
    compare = job_step("fast-checks", "release-workflow: regenerate and compare")
    assert compare["run"] == "bash scripts/check_release_workflow.sh"
    assert job_step("fast-checks", "release-workflow: install dist")["run"] == (
        "bash scripts/install_cargo_dist.sh"
    )


def test_the_release_workflow_check_needs_no_secret_and_holds_only_read_permissions():
    workflow = load("test.yml")
    assert set(workflow["permissions"].values()) == {"read"}
    assert "permissions" not in workflow["jobs"]["fast-checks"]
    for name in (
        "release-workflow: install dist",
        "release-workflow: regenerate and compare",
    ):
        step = job_step("fast-checks", name)
        assert "secrets." not in str(step)


# --- ci-gate-carry: metadata-only events carry the verdict (ci-workflows docs/ci-gate-carry.md) ---

CARRY = JOBS["ci-gate-carry"]
PR = {
    "github.event_name": "pull_request",
    "github.head_ref": "feature/x",
    "github.repository": "slopvac/slopvac",
    "github.event.pull_request.head.repo.full_name": "slopvac/slopvac",
}
FORK = {"github.event.pull_request.head.repo.full_name": "someone/slopvac"}
# The pull_request events the doc lists, and whether each is metadata-only (carried).
CARRY_EVENTS = {
    "body edit": ({"github.event.action": "edited"}, True),
    "label": (
        {"github.event.action": "labeled", "github.event.label.name": "documentation"},
        True,
    ),
    # The pinned carry fails every `unlabeled` event, so a removed label runs for real.
    "label removed": (
        {"github.event.action": "unlabeled", "github.event.label.name": "documentation"},
        False,
    ),
    "ci:heavy label added": (
        {"github.event.action": "labeled", "github.event.label.name": "ci:heavy"},
        False,
    ),
    "no-hand-json-growth added": (
        {"github.event.action": "labeled", "github.event.label.name": "no-hand-json-growth"},
        False,
    ),
    "no-hand-json-growth removed": (
        {"github.event.action": "unlabeled", "github.event.label.name": "no-hand-json-growth"},
        False,
    ),
    "ci:heavy label removed": (
        {"github.event.action": "unlabeled", "github.event.label.name": "ci:heavy"},
        False,
    ),
    "similar label": (
        {"github.event.action": "labeled", "github.event.label.name": "no-hand-json-growth-2"},
        True,
    ),
    "reopened": ({"github.event.action": "reopened"}, False),
    "ready_for_review": ({"github.event.action": "ready_for_review"}, False),
    "converted_to_draft": ({"github.event.action": "converted_to_draft"}, False),
    "release PR label": (
        {
            "github.event.action": "labeled",
            "github.event.label.name": "documentation",
            "github.head_ref": "release-please--branches--main",
        },
        False,
    ),
    "title edit": (
        {"github.event.action": "edited", "github.event.changes.title": {"from": "old"}},
        False,
    ),
    "base edit": (
        {"github.event.action": "edited", "github.event.changes.base": {"ref": {}}},
        False,
    ),
    "synchronize": ({"github.event.action": "synchronize"}, False),
    "opened": ({"github.event.action": "opened"}, False),
    "ci:heavy label": (
        {"github.event.action": "labeled", "github.event.label.name": "ci:heavy"},
        False,
    ),
    "draft body edit": (
        {"github.event.action": "edited", "github.event.pull_request.draft": True},
        True,
    ),
    "release PR body edit": (
        {"github.event.action": "edited", "github.head_ref": "release-please--branches--main"},
        False,
    ),
    # A fork PR runs for real: the pinned carry cannot find a fork's run (callee_rejects).
    "fork body edit": ({"github.event.action": "edited", **FORK}, False),
    "fork label": (
        {"github.event.action": "labeled", "github.event.label.name": "documentation", **FORK},
        False,
    ),
}


def carry_context(extra: dict) -> dict:
    return {**PR, **extra}


CARRY_FIXTURE = ROOT / "tests" / "fixtures" / "ci-gate-carry.e88509901a94a20ed66b45d4e8c72f76304d3209.txt"


@functools.cache
def carry_fixture() -> dict:
    """The pinned carry's input defaults and event validator, from the offline excerpt in
    `CARRY_FIXTURE` (ci-workflows ci-gate-carry.yml): the SHA in its header, the `inputs` block and
    the code of `not_metadata_only` and `is_release_pr`."""
    text = CARRY_FIXTURE.read_text(encoding="utf-8")
    header = text.splitlines()[0]
    (inputs_text, code) = re.split(r"^## validator\n", text.split("## inputs\n", 1)[1], flags=re.MULTILINE)
    scope = {"Any": object, "glob_match": lambda pattern, name: fnmatch.fnmatchcase(name, pattern)}
    body = [line for line in code.splitlines() if not line.startswith("from ciwf.")]  # glob_match is in scope
    exec("from __future__ import annotations\n" + "\n".join(body), scope)
    inputs = yaml.safe_load(inputs_text)
    sha = re.findall(r"\b[0-9a-f]{40}\b", header)
    return {"sha": sha[0] if sha else "", "inputs": inputs, "check": scope["not_metadata_only"]}


def carry_effective_inputs() -> dict:
    """What the called workflow sees: each input default, overridden by what the caller passes in
    `with`. A caller value that is an expression (the bot login var) is unknown here and reads blank."""
    inputs = {name: spec.get("default", "") for name, spec in carry_fixture()["inputs"].items()}
    for name, value in CARRY.get("with", {}).items():
        inputs[name] = "" if "${{" in str(value) else value
    return inputs


def callee_rejects(context: dict) -> str:
    """Why the pinned carry fails this event, or "" when it carries it. Runs the vendored
    `not_metadata_only` (ci-workflows ci-gate-carry.yml at e88509901, lines 131-157) on the payload
    the context describes, with the effective inputs: it keys the PRESENCE of `changes.title` and
    `changes.base`, and a `labeled` event named `heavy-label` (default `ci:heavy`) fails. Its lookup
    (`candidates` and `look`, lines 170-209) lists runs in GITHUB_REPOSITORY and filters them by
    head_repository, and fails a run that names no PR, which a fork PR's run does not, so a fork
    PR cannot carry."""
    if context.get("github.event.pull_request.head.repo.full_name") != context.get("github.repository"):
        return "the lookup finds no run of a fork PR that names the PR"
    effective = carry_effective_inputs()
    payload = {
        "action": context.get("github.event.action"),
        "pull_request": {"head": {"ref": context.get("github.head_ref", "")}},
        "changes": {k: v for k in ("title", "base") if (v := context.get(f"github.event.changes.{k}")) is not None},
    }
    if "github.event.label.name" in context:
        payload["label"] = {"name": context["github.event.label.name"]}
    return carry_fixture()["check"](
        context.get("github.event_name", ""),
        payload,
        bot_login=effective["bot-login"],
        release_pr_head_ref=effective["release-pr-head-ref"],
        heavy_label=effective["heavy-label"],
    )


def carry_event_sweep() -> list[dict]:
    """Every pull_request event test.yml subscribes to, crossed with the labels and edits that
    decide the route. GitHub names a label on every `labeled` and `unlabeled` event."""
    labels = ["documentation", "ci:heavy", "no-hand-json-growth"]
    changes = [
        {},
        {"github.event.changes.title": {"from": "old"}},
        {"github.event.changes.base": {"ref": {}}},
        {"github.event.changes.title": {}},
    ]
    return [
        {**PR, "github.event.action": action, "github.event.label.name": label, **change, **head}
        for action in TEST["on"]["pull_request"]["types"]
        for label in labels
        for change in changes
        for head in [{}, FORK]
    ]


def test_the_carry_fixture_is_the_sha_test_yml_pins():
    # A new pin forces a refresh of the fixture: its excerpt is the pinned workflow or it is stale.
    pin = CARRY["uses"].rsplit("@", 1)[1]
    assert (CARRY["uses"].split("@")[0], carry_fixture()["sha"]) == (
        "sjors-agentic/ci-workflows/.github/workflows/ci-gate-carry.yml",
        pin,
    )
    assert len(pin) == 40


def test_the_callee_default_makes_a_ci_heavy_label_addition_fail_the_carry():
    # The caller omits `heavy-label`, so the callee default applies.
    assert "heavy-label" not in CARRY.get("with", {})
    assert carry_effective_inputs()["heavy-label"] == "ci:heavy"
    heavy = {**PR, "github.event.action": "labeled", "github.event.label.name": "ci:heavy"}
    assert callee_rejects(heavy) == "the label is ci:heavy, which starts the heavy tier"
    # The control: the validator copy rejects it directly, whatever the caller's `if` does.
    assert callee_rejects({**heavy, "github.event.label.name": "documentation"}) == ""


def test_the_callee_keys_the_presence_of_a_title_or_base_change_not_its_truth():
    empty_title = {**PR, "github.event.action": "edited", "github.event.changes.title": {}}
    assert callee_rejects(empty_title) == "the edit changes the title"
    assert not evaluate_expr(CARRY["if"], empty_title, status="success")


def test_no_event_that_reaches_the_carry_is_one_the_pinned_carry_fails():
    # Selecting the carry job does not prove it can carry: the called workflow re-validates
    # the event and fails the required check on one it does not accept.
    sweep = carry_event_sweep()
    assert {"edited", "labeled", "unlabeled"} <= {c["github.event.action"] for c in sweep}
    assert any(callee_rejects(c).startswith("the lookup") for c in sweep)
    carried = [c for c in sweep if evaluate_expr(CARRY["if"], c, status="success")]
    assert carried, "the sweep must reach the carry at least once"
    assert [(c, callee_rejects(c)) for c in carried if callee_rejects(c)] == []


@pytest.mark.parametrize("case", CARRY_EVENTS)
def test_exactly_one_of_the_two_gate_jobs_runs_per_pull_request_event(case):
    extra, carried = CARRY_EVENTS[case]
    context = carry_context(extra)
    real = evaluate_expr(GATE["if"], context, status="success")
    carry = evaluate_expr(CARRY["if"], context, status="success")
    assert (real, carry) == (not carried, carried)


@pytest.mark.parametrize("case", CARRY_EVENTS)
def test_a_metadata_event_skips_every_job_but_the_carry(case):
    extra, carried = CARRY_EVENTS[case]
    jobs = {
        name: {**job, **({"if": BRACKET.sub(r".\1", job["if"])} if "if" in job else {})}
        for name, job in JOBS.items()
    }
    ran = run_jobs(jobs, carry_context(extra), {})
    assert ("ci-gate-carry" in ran) is carried
    assert ("ci-gate" in ran) is not carried
    assert ("changes" in ran) is not carried
    if carried:
        assert ran == {"ci-gate-carry"}


@pytest.mark.parametrize("event", ["merge_group", "workflow_dispatch"])
def test_the_carry_never_runs_off_a_pull_request(event):
    assert not evaluate_expr(CARRY["if"], {"github.event_name": event})
    assert evaluate_expr(GATE["if"], {"github.event_name": event}, status="success")


def test_both_gate_jobs_report_as_ci_gate():
    # The merge queue requires `ci-gate / verdict`: the called workflow's `verdict` job under
    # the caller job name. The real job has no `name`, so it reports under its id.
    assert CARRY["name"] == "ci-gate"
    assert JOBS["ci-gate"].get("name", "ci-gate") == "ci-gate"
    assert CARRY["uses"] == SHARED + "ci-gate-carry.yml@" + CI_WORKFLOWS_V3_10_1


def test_the_carry_job_holds_exactly_actions_and_pull_requests_read():
    assert CARRY["permissions"] == {"actions": "read", "pull-requests": "read"}
    assert GATE["permissions"] == {}


def test_the_gate_jobs_check_the_title_with_the_same_inputs():
    assert GATE["with"]["pr-title"] == CARRY["with"]["pr-title"] == "true"
    assert {k: v for k, v in GATE["with"].items() if k.startswith("pr-title")} == CARRY["with"]


def test_a_carry_event_gets_a_concurrency_group_of_its_own_run_that_is_never_cancelled():
    group = TEST["concurrency"]["group"]
    cancel = TEST["concurrency"]["cancel-in-progress"]
    body_edit = {**PR, "github.event.action": "edited", "github.event.pull_request.number": 7}
    first = render(group, {**body_edit, "github.run_id": 11})
    second = render(group, {**body_edit, "github.run_id": 12})
    assert first == "ci-pr-7-carry-11" and second == "ci-pr-7-carry-12"
    assert render(cancel, body_edit) == "false"
    # A code run keeps the pull request's group, and a newer push cancels the older run.
    push = {**body_edit, "github.event.action": "synchronize", "github.run_id": 13}
    assert render(group, push) == "ci-pr-7"
    assert render(cancel, push) == "true"


def test_a_nextest_config_change_runs_the_tier_tests_in_both_lanes():
    # tests/test_nextest_tiers.py reads the tiers in the tools lane;
    # tests/contract/test_nextest_tier_membership.py lists them with nextest in the contracts lane.
    assert {"py-tools", "py-contracts"} <= classes_of([".config/nextest.toml"])


@pytest.mark.parametrize(
    ("report", "code"),
    [
        ("test result: ok. 3 passed; 0 failed; 0 ignored", 0),
        ("test result: ok. 0 passed; 0 failed; 0 ignored", 1),
        ("", 1),
    ],
    ids=["tests-ran", "no-test-ran", "no-report"],
)
def test_the_fuzz_crate_step_fails_when_no_unit_test_runs(tmp_path, report, code):
    # `cargo test` passes on a crate with no test, so the step itself must fail then, as
    # nextest's `--no-tests=fail` does. A fake cargo prints `report` for the test command.
    fake = tmp_path / "cargo"
    fake.write_text(
        f'#!/bin/sh\n[ "$1" = test ] && printf "%s\\n" "{report}"\nexit 0\n', encoding="utf-8"
    )
    fake.chmod(0o755)
    script = job_step("fast-checks", "Fuzz crate fmt, clippy and unit tests")["run"]
    done = subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={"PATH": f"{tmp_path}:/usr/bin:/bin", "RUNNER_TEMP": str(tmp_path)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert (done.returncode != 0) == bool(code)


def _vale_mentions(node: object) -> list[str]:
    """Every string under `node` that names Vale as a word (vale_parity does not count)."""
    if isinstance(node, dict):
        return [hit for key, value in node.items() for hit in _vale_mentions([key, value])]
    if isinstance(node, list):
        return [hit for item in node for hit in _vale_mentions(item)]
    if isinstance(node, str) and re.search(r"(?<![\w-])vale(?![\w-])", node, re.IGNORECASE):
        return [node]
    return []


@pytest.mark.parametrize(
    "workflow", sorted(p.name for p in (ROOT / ".github" / "workflows").glob("*.yml"))
)
def test_no_workflow_installs_caches_or_waits_for_vale(workflow):
    # The 2.x reference was the last consumer of the pinned Vale. A failed download must not
    # block a release or keep the contract tests from running.
    jobs = yaml.safe_load((ROOT / ".github" / "workflows" / workflow).read_text())["jobs"]
    found = {
        f"{job_id}: {hit}"
        for job_id, job in jobs.items()
        for hit in _vale_mentions([job.get("needs"), job.get("env"), job.get("steps", [])])
    }
    assert not found


def _generated_entry(name: str):
    spec = importlib.util.spec_from_file_location(
        "generated_for_routing", ROOT / "scripts" / "generated.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module  # dataclasses resolve their module by name
    spec.loader.exec_module(module)
    return next(e for e in module.ENTRIES if e.name == name)


# What scripts/contract/compat_matrix.py reads and writes: a change to any of them can make
# matrix.json or matrix.md drift.
COMPAT_MATRIX_PATHS = (
    "docs/contract/compat/sources/click-2x.json",
    "docs/contract/compat/sources/action-2x.yml",
    "docs/contract/compat/dispositions.toml",
    "docs/contract/compat/pending.toml",
    "docs/contract/compat/matrix.json",
    "docs/contract/compat/matrix.md",
    "scripts/contract/compat_matrix.py",
    "scripts/contract/rust_markers.py",
    "scripts/release_gate.py",
    "action.yml",
    ".pre-commit-hooks.yaml",
    "pyproject.toml",
    "crates/slopvac/tests/it/cli_run_bytes.rs",
    "tests/contract/test_compat_matrix.py",
)


@pytest.mark.parametrize("path", COMPAT_MATRIX_PATHS)
def test_a_compat_matrix_input_or_output_runs_the_generated_drift_check(path):
    assert in_class("generated", path)


@pytest.mark.parametrize("path", COMPAT_MATRIX_PATHS)
def test_a_compat_matrix_input_or_output_wakes_the_pre_push_filter(path):
    entry = _generated_entry("compat-matrix")
    assert any(
        path == p or path.startswith(p.rstrip("/") + "/")
        for p in (*entry.inputs, *entry.outputs)
    )


# --- the offline accuracy gate --------------------------------------------------

# The crate whose `it` test binary holds the ratchet; accuracy.yml runs it with `-p`.
ACCURACY_CRATE = "slopvac-engine"
# The fixtures that integration targets share by `#[path]`. The nextest filter selects the test
# that runs, not the modules that compile: the whole `it` binary builds, with its crate's
# tests/ directory and these.
TEST_SUPPORT = "test-support"
# Files that only a dependency's unit tests embed: the ratchet builds that crate as a library,
# without `cfg(test)`, so its build never reads them.
DEPENDENCY_UNIT_TEST_INPUTS = {"docs/guides/diagram-rules.md"}
# The modules of that binary whose code the ratchet runs; the others only compile.
RATCHET_SOURCES = tuple(
    f"crates/{ACCURACY_CRATE}/tests/it/{name}"
    for name in ("main.rs", "common/", "accuracy.rs", "accuracy/")
)
# The directories of a crate that no library target builds from.
NOT_LIBRARY = ("tests/", "benches/", "examples/", "proptest-regressions/")
# What accuracy.yml's job reads besides the crates and the files they name: the workspace
# manifest and lock, the toolchain pin and its installer, and the cargo and nextest config.
ACCURACY_BUILD_INPUTS = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/config.toml",
    ".config/nextest.toml",
    "scripts/ci/install-rust-toolchain.sh",
    ".github/workflows/accuracy.yml",
]
CARGO_METADATA = json.loads(
    subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
)


def accuracy_crates() -> dict[str, Path]:
    """The workspace crates the ratchet's test binary builds, by name, with their directories.

    The ratchet's crate brings its dev-dependencies; every crate brings its normal and build
    dependencies. A workspace dependency is one with a `path` in cargo metadata.
    """
    packages = {p["name"]: p for p in CARGO_METADATA["packages"]}
    seen: set[str] = set()
    todo = [ACCURACY_CRATE]
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        seen.add(name)
        todo += [
            dep["name"]
            for dep in packages[name]["dependencies"]
            if "path" in dep and (dep["kind"] != "dev" or name == ACCURACY_CRATE)
        ]
    return {name: Path(packages[name]["manifest_path"]).parent for name in seen}


def tracked_under(directory: str) -> list[str]:
    return subprocess.run(
        ["git", "ls-files", "--", directory],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.split()


def accuracy_crate_files(name: str, directory: Path) -> list[str]:
    """The tracked files of a crate that the ratchet's build reads: its library, its build
    script and its manifest, and for the ratchet's crate everything its test binary builds."""
    crate = directory.relative_to(ROOT).as_posix()
    tracked = tracked_under(crate)
    if name != ACCURACY_CRATE:
        return [p for p in tracked if not p.removeprefix(f"{crate}/").startswith(NOT_LIBRARY)]
    not_built = tuple(d for d in NOT_LIBRARY if d != "tests/")
    built = [p for p in tracked if not p.removeprefix(f"{crate}/").startswith(not_built)]
    return built + tracked_under(TEST_SUPPORT)


def accuracy_source_inputs(path: str, crate: Path) -> set[str]:
    """What the accuracy job reads because of one source. A module that only compiles gives
    its compile-time inputs; a file its tests read at run time is not one."""
    compiled = compiled_paths(ROOT / path, crate)
    test_module = path.startswith(f"crates/{ACCURACY_CRATE}/tests/it/")
    if test_module and not path.startswith(RATCHET_SOURCES):
        return compiled
    return compiled | named_paths(ROOT / path, crate)


ACCURACY_CRATE_DIRS = dict(sorted(accuracy_crates().items()))
ACCURACY_CRATE_FILES = {
    name: accuracy_crate_files(name, directory) for name, directory in ACCURACY_CRATE_DIRS.items()
}
ACCURACY_NAMED_PATHS = sorted(
    {
        named
        for name, files in ACCURACY_CRATE_FILES.items()
        for path in files
        if path.endswith(".rs")
        for named in accuracy_source_inputs(path, ACCURACY_CRATE_DIRS[name])
    }
    - DEPENDENCY_UNIT_TEST_INPUTS
)


def test_the_accuracy_closure_holds_the_crates_the_ratchet_is_known_to_build():
    # Guards the walk itself: a broken walk would make the coverage tests below vacuous.
    assert {
        "slopvac-engine",
        "slopvac-rules",
        "slopvac-parse",
        "slopvac-text",
        "slopvac-config",
        "slopvac-model",
    } <= set(ACCURACY_CRATE_FILES)
    assert "slopvac-agents" not in ACCURACY_CRATE_FILES
    assert {
        "evals",
        "crates/slopvac-plugin-loader/core/categories",
        "crates/slopvac-engine/tests/fixtures/deflated-paragraphs.docx",
        "test-support/child_writer.rs",
    } <= set(ACCURACY_NAMED_PATHS)
    assert {
        "crates/slopvac-engine/tests/it/accuracy.rs",
        "crates/slopvac-engine/tests/it/diff_scope.rs",
        "test-support/child_writer.rs",
    } <= set(ACCURACY_CRATE_FILES[ACCURACY_CRATE])


# A new workspace dependency of a crate in the closure adds its files here, so the class must
# cover it before the change can pass.
@pytest.mark.parametrize("name", sorted(ACCURACY_CRATE_FILES))
def test_every_crate_the_accuracy_ratchet_builds_routes_to_the_accuracy_gate(name):
    assert [f for f in ACCURACY_CRATE_FILES[name] if not in_class("accuracy", f)] == []


@pytest.mark.parametrize("path", ACCURACY_NAMED_PATHS)
def test_every_path_the_accuracy_ratchet_reads_routes_to_the_accuracy_gate(path):
    assert covered(CLASSES["accuracy"], path)


@pytest.mark.parametrize("path", ACCURACY_BUILD_INPUTS)
def test_every_build_input_of_the_accuracy_job_routes_to_the_accuracy_gate(path):
    assert in_class("accuracy", path)


BOOTSTRAP_STEP = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "bootstrap")
ROUTING_FILES = yaml.safe_load(BOOTSTRAP_STEP["with"]["filters"])["force_all"]


@functools.cache
def accuracy_forced(event: str, routing_changed: bool) -> bool:
    with tempfile.TemporaryDirectory() as out:
        return force_all_for(event, routing_changed, Path(out)) == "force_all=true"


def accuracy_routed(paths: list[str], event: str) -> tuple[bool, bool]:
    """Whether the `accuracy` job runs and whether the plan requires it, for a change to
    `paths` on `event`, with `force_all` from the `changes` job's own force step."""
    routing_changed = any(p in ROUTING_FILES for p in paths)
    forced = accuracy_forced(event, routing_changed)
    outputs = classes_of(paths) | ({"force_all"} if forced else set())
    runs = evaluate(JOBS["accuracy"]["if"], outputs, event)
    return runs, "accuracy" in selected(outputs, event)


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize(
    ("path", "routed"),
    [
        ("crates/slopvac-plugin-loader/core/categories/ai-tells-agentic.json", True),
        ("crates/slopvac-rules/src/lib.rs", True),
        ("crates/slopvac-engine/src/matching.rs", True),
        ("crates/slopvac-engine/src/lint/casing.rs", True),
        ("crates/slopvac-engine/src/prepare.rs", True),
        ("crates/slopvac-engine/src/settings.rs", True),
        ("crates/slopvac-engine/tests/it/accuracy.rs", True),
        # Other modules of the `it` binary and what they embed: they compile with the ratchet.
        ("crates/slopvac-engine/tests/it/fix.rs", True),
        ("crates/slopvac-engine/tests/it/binary.rs", True),
        ("crates/slopvac-engine/tests/fixtures/deflated-paragraphs.docx", True),
        ("test-support/child_writer.rs", True),
        ("crates/slopvac-parse/src/align.rs", True),
        ("crates/slopvac-text/src/lib.rs", True),
        ("Cargo.lock", True),
        ("evals/baselines/rust.json", True),
        ("scripts/contract/v3_rule_overrides.json", True),
        ("scripts/contract/convert_rules_v2_to_v3.py", True),
        ("docs/engineering.md", False),
        # Only a unit test of slopvac-diagrams embeds it.
        ("docs/guides/diagram-rules.md", False),
        ("README.md", False),
        ("crates/slopvac-engine/benches/lint.rs", False),
        ("crates/slopvac-agents/src/block.rs", False),
        ("crates/slopvac/src/bounded.rs", False),
        # A routing edit forces every other suite; the accuracy gate still follows its class.
        (".github/ci-paths.yml", False),
    ],
)
def test_the_accuracy_job_and_the_plan_follow_the_accuracy_class(path, routed, event):
    assert accuracy_routed([path], event) == (routed, routed)


def test_a_dispatch_leaves_the_accuracy_ratchet_to_the_heavy_tier():
    # heavy.yml's linux-x64 legs run the `nightly` profile, which holds the ratchet.
    assert accuracy_routed([], "workflow_dispatch") == (False, False)
    assert "heavy" in selected({"force_all"}, "workflow_dispatch")


def test_the_accuracy_job_calls_the_accuracy_workflow_and_the_gate_needs_it():
    job = load("test.yml")["jobs"]["accuracy"]
    assert job["uses"] == "./.github/workflows/accuracy.yml"
    assert "accuracy" in load("test.yml")["jobs"]["ci-gate"]["needs"]


# ---- vendored crates: [patch.crates-io] path copies under vendor/ -------------------
#
# Cargo.toml selects a vendored copy of a crates.io crate with [patch.crates-io], so the
# copy's sources are a build input of every binary, outside crates/. The pcre2-sys path is
# the sibling copy of #1846; the globs match it before the directory exists.
VENDORED_SOURCES = [
    "vendor/markdown/src/to_mdast.rs",
    "vendor/pcre2-sys/upstream/src/pcre2_compile.c",
]
# The writers and readers of the debug binary that the prose gate and the audit run.
DEBUG_BINARY_KEYS = [
    ("test.yml", "fast-checks", "actions/cache/restore@"),
    ("markdown-audit.yml", "warm-cache", "actions/cache/restore@"),
    ("markdown-audit.yml", "warm-cache", "actions/cache/save@"),
    ("markdown-audit.yml", "inventory-and-audit", "actions/cache/restore@"),
]


def _is_vendored(root: Path, source: str) -> bool:
    """Whether the `[patch]` path `source` is a directory below `vendor/`, both as written with
    `..` collapsed and where its symlinks lead."""
    vendor = root.resolve() / "vendor"
    written = Path(os.path.normpath(root.resolve() / source))
    return vendor in written.parents and vendor in written.resolve().parents


@pytest.mark.parametrize(
    ("source", "vendored"),
    [
        ("vendor/copy", True),
        ("vendor/../outside", False),  # resolves beside vendor/
        ("vendor/out-link", False),  # a symlink that leaves vendor/
        ("in-link", False),  # written outside vendor/, so an edit of the link is unrouted
        ("vendor", False),
    ],
)
def test_a_patch_source_is_vendored_only_where_it_resolves(tmp_path, source, vendored):
    (tmp_path / "vendor" / "copy").mkdir(parents=True)
    (tmp_path / "outside").mkdir()
    (tmp_path / "vendor" / "out-link").symlink_to(tmp_path / "outside")
    (tmp_path / "in-link").symlink_to(tmp_path / "vendor" / "copy")
    assert _is_vendored(tmp_path, source) is vendored


def test_every_patched_crate_is_a_copy_under_vendor():
    # The routing below covers `vendor/**`, so a patch outside it would build unrouted.
    patches = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["patch"]
    paths = [spec["path"] for table in patches.values() for spec in table.values()]
    assert paths
    assert all(_is_vendored(ROOT, path) for path in paths), paths


@pytest.mark.parametrize("path", VENDORED_SOURCES)
def test_a_vendored_source_change_runs_every_rust_test(path):
    # A pull request that edits only the copy must reach the Rust shards, and they must run
    # the whole suite: the copy is no workspace crate's sources.
    flags = {klass for klass in CLASSES if in_class(klass, path)}
    assert RUST_JOBS <= selected(flags)
    workspace = json.loads((ROOT / "tests" / "fixtures" / "ci-workspace.json").read_text())
    spec = importlib.util.spec_from_file_location(
        "rust_test_filter", ROOT / "scripts" / "ci" / "rust_test_filter.py"
    )
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    selection = module.select(
        "pull_request", False, "rust" in flags, [path], workspace["crates"], workspace["dependencies"]
    )
    assert selection.mode == "all"


@pytest.mark.parametrize("path", VENDORED_SOURCES)
def test_a_vendored_source_trips_a_cargo_delta_wire(path):
    wires = tomllib.loads((ROOT / ".github" / "cargo-delta.toml").read_text())["trip_wire_patterns"]
    assert covered(wires, path)


@pytest.mark.parametrize("path", VENDORED_SOURCES)
def test_a_vendored_source_routes_to_every_class_that_builds_the_binary(path):
    # A class that lists the cargo config builds the binary, so it reads the copy too.
    builders = [klass for klass, entries in CLASSES.items() if ".cargo/**" in globs(entries)]
    assert {"rust", "code", "action", "docs-site"} <= set(builders)
    assert [klass for klass in builders if not in_class(klass, path)] == []


@pytest.mark.parametrize("path", VENDORED_SOURCES)
@pytest.mark.parametrize(("workflow", "job", "uses"), DEBUG_BINARY_KEYS)
def test_a_vendored_source_is_hashed_in_the_debug_binary_key(workflow, job, uses, path):
    # tests/test_docs_scope.py holds the readers to the writer's key; a glob that matches the
    # file makes `hashFiles` and so the key change with the file's bytes.
    steps = load(workflow)["jobs"][job]["steps"]
    (step,) = [
        s
        for s in steps
        if s.get("uses", "").startswith(uses) and "slopvac-bin" in s["with"]["path"]
    ]
    key = step["with"]["key"]
    (arguments,) = re.findall(r"hashFiles\(([^)]*)\)", key)
    assert covered(re.findall(r"'([^']+)'", arguments), path)


@pytest.mark.parametrize("path", VENDORED_SOURCES)
@pytest.mark.parametrize("workflow", ["markdown-audit.yml", "docs-deploy.yml"])
def test_a_vendored_source_push_to_main_runs_the_binary_writer(workflow, path):
    # markdown-audit.yml saves the debug binary and docs-deploy.yml builds the site with it.
    assert covered(load(workflow)["on"]["push"]["paths"], path)
