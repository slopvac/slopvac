"""The 2.x Action inputs and outputs that 3.0 preserves (the compat rows `action:input:*` and
`action:output:*`).

Each test runs the Action's own steps from `action.yml`: the `Resolve target paths` and
`Lint` steps, with their `env` rendered from the `with:` inputs and the input defaults, and the
`outputs` values rendered from what the `Lint` step wrote to `GITHUB_OUTPUT`. The real binary
lints, and the assertions read the Action outputs and the reports they point to.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.workflow_expr import render

pytest_plugins = ["real_binary"]  # the real-binary fixtures

ROOT = Path(__file__).resolve().parents[1]
ACTION = yaml.safe_load((ROOT / "action.yml").read_text(encoding="utf-8"))
FIXTURES = ROOT / ".github" / "action-fixtures"
MARKETING = "core:prose-discipline.marketing-lexicon"
# One warning in a long document: it passes the `normal` profile, with a score under 100 and a
# density above 0.5 findings per 100 words.
WARNING = "# Title\n\nIt is important to note that the parser takes a week to write.\n\n" + (
    "The cat sat on the mat. The dog lay by the door.\n\n" * 7
)


def _step(name: str) -> dict[str, Any]:
    return next(s for s in ACTION["runs"]["steps"] if s.get("name") == name)


def _git(repo: Path, *args: str) -> str:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env |= {"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull}
    done = subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.strip()


class Action:
    """Run the Action's target and lint steps in one project with the real binary."""

    def __init__(self, project: Path, temp: Path, binary: Path) -> None:
        self.project, self.temp, self.binary = project, temp, binary

    def _run(self, name: str, context: dict[str, object], output: Path) -> int:
        step = _step(name)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GITHUB_", "RUNNER_"))}
        env |= {k: render(str(v), context) for k, v in step.get("env", {}).items()}
        env |= {
            "GITHUB_OUTPUT": str(output),
            "GITHUB_WORKSPACE": str(self.project),
            "RUNNER_TEMP": str(self.temp),
            "SLOPVAC_NO_UPDATE_CHECK": "1",
        }
        done = subprocess.run(
            ["bash", "-c", render(step["run"], context)],
            cwd=self.project,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        return done.returncode

    @staticmethod
    def _read(output: Path) -> dict[str, str]:
        if not output.exists():
            return {}
        lines = output.read_text(encoding="utf-8").splitlines()
        return dict(line.split("=", 1) for line in lines)

    def __call__(self, event: dict[str, object] | None = None, **inputs: str) -> tuple[int, dict[str, str]]:
        """The `Lint` step's exit code and the Action outputs, for the `with:` ``inputs``.

        An input name takes `_` for `-`; an input not given takes its `action.yml` default.
        """
        # The SARIF and Code Climate renders are off unless a test asks for them: each is
        # one more lint run.
        given = {"sarif": "false", "codeclimate": "false"}
        given |= {k.replace("_", "-"): v for k, v in inputs.items()}
        unknown = set(given) - set(ACTION["inputs"])
        assert not unknown, f"not Action inputs: {unknown}"
        context: dict[str, object] = {
            f"inputs.{name}": given.get(name, spec.get("default", ""))
            for name, spec in ACTION["inputs"].items()
        }
        context |= {
            "inputs.binary": str(self.binary),
            "runner.temp": str(self.temp),
            "github.action_path": str(ROOT),
            "github.event_name": "push",
            **(event or {}),
        }
        for name in ("targets.out", "lint.out"):
            (self.temp / name).unlink(missing_ok=True)
        assert self._run("Resolve target paths", context, self.temp / "targets.out") == 0
        targets = self._read(self.temp / "targets.out")
        context["steps.targets.outputs.list"] = targets["list"]
        code = self._run("Lint", context, self.temp / "lint.out")
        step = {f"steps.lint.outputs.{k}": v for k, v in self._read(self.temp / "lint.out").items()}
        outputs = {name: render(spec["value"], step) for name, spec in ACTION["outputs"].items()}
        return code, outputs


@pytest.fixture
def project(tmp_path: Path) -> Path:
    project = tmp_path / "project"
    project.mkdir()
    (project / "slopvac.toml").write_text('schema_version = 3\nprofile = "normal"\n', encoding="utf-8")
    shutil.copy(FIXTURES / "slop-laden.md", project / "slop.md")
    shutil.copy(FIXTURES / "clean.md", project / "clean.md")
    (project / "warning.md").write_text(WARNING, encoding="utf-8")
    return project


@pytest.fixture
def action(project: Path, tmp_path: Path, slopvac_binary: Path) -> Action:
    temp = tmp_path / "runner-temp"
    temp.mkdir()
    return Action(project, temp, slopvac_binary)


def _report(outputs: dict[str, str]) -> dict[str, Any]:
    return json.loads(Path(outputs["json"]).read_text(encoding="utf-8"))


def _paths(outputs: dict[str, str]) -> list[str]:
    return sorted(d["path"] for d in _report(outputs)["documents"])


def _rule_ids(outputs: dict[str, str]) -> set[str]:
    return {f["rule_id"] for d in _report(outputs)["documents"] for f in d["findings"]}


@pytest.mark.compat("action:input:paths")
def test_paths_names_the_files_and_directories_to_lint(action, project):
    (project / "docs").mkdir()
    shutil.copy(FIXTURES / "clean.md", project / "docs" / "guide.md")
    code, outputs = action(paths="clean.md docs")
    assert (code, _paths(outputs)) == (0, ["clean.md", "docs/guide.md"])
    code, outputs = action(paths="slop.md")
    assert (code, _paths(outputs)) == (1, ["slop.md"])


@pytest.mark.compat("action:input:changed-files-only")
def test_changed_files_only_lints_the_prose_files_the_change_touched(action, project):
    _git(project, "init", "-q")
    _git(project, "add", "-A")
    _git(project, "commit", "-qm", "base")
    base = _git(project, "rev-parse", "HEAD")
    (project / "new.md").write_text("A new page.\n", encoding="utf-8")
    (project / "tool.py").write_text("# leverage\n", encoding="utf-8")
    with (project / "clean.md").open("a", encoding="utf-8") as handle:
        handle.write("\nOne more line.\n")
    _git(project, "add", "-A")
    _git(project, "commit", "-qm", "change")
    event = {"github.event.pull_request.base.sha": base}
    code, outputs = action(event, changed_files_only="true", paths="slop.md")
    assert (code, _paths(outputs)) == (0, ["clean.md", "new.md"])
    code, outputs = action(event, changed_files_only="false", paths="slop.md")
    assert (code, _paths(outputs)) == (1, ["slop.md"])


@pytest.mark.compat("action:input:config")
def test_config_names_the_config_file(action, project):
    (project / "ci.toml").write_text(
        f'schema_version = 3\n\n[rules]\n"{MARKETING}" = "off"\n', encoding="utf-8"
    )
    # Each run rewrites the JSON report, so read it before the next run.
    nearest = _rule_ids(action(paths="slop.md")[1])
    named = _rule_ids(action(paths="slop.md", config="ci.toml")[1])
    assert MARKETING in nearest
    assert named == nearest - {MARKETING}


@pytest.mark.compat("action:input:min-score")
def test_min_score_fails_a_run_below_it(action):
    assert action(paths="warning.md")[0] == 0
    code, outputs = action(paths="warning.md", min_score="100")
    score = _report(outputs)["summary"]["score"]
    assert (code, outputs["passed"]) == (1, "false")
    assert score < 100
    assert action(paths="warning.md", min_score=str(int(score)))[0] == 0


@pytest.mark.compat("action:input:max-per-100-words")
def test_max_per_100_words_fails_a_run_above_it(action):
    code, outputs = action(paths="warning.md")
    density = _report(outputs)["summary"]["per_100_words"]
    assert (code, density > 0.5) == (0, True)
    code, outputs = action(paths="warning.md", max_per_100_words="0.5")
    assert (code, outputs["passed"]) == (1, "false")


@pytest.mark.compat("action:input:fail-on-findings")
def test_fail_on_findings_false_reports_findings_without_failing(action):
    code, outputs = action(paths="slop.md")
    assert (code, outputs["passed"]) == (1, "false")
    code, outputs = action(paths="slop.md", fail_on_findings="false")
    assert (code, outputs["passed"]) == (0, "false")
    assert int(outputs["findings"]) > 0


@pytest.mark.compat("action:input:sarif", "action:input:sarif-file", "action:output:sarif")
def test_sarif_writes_the_report_where_sarif_file_says(action, project):
    code, outputs = action(paths="slop.md", sarif="true", sarif_file="reports/lint.sarif")
    assert code == 1
    assert outputs["sarif"] == str(project / "reports" / "lint.sarif")
    sarif = json.loads(Path(outputs["sarif"]).read_text(encoding="utf-8"))
    assert sarif["version"] == "2.1.0"
    assert len(sarif["runs"][0]["results"]) == int(outputs["findings"])
    code, outputs = action(paths="slop.md", sarif="false", sarif_file="off.sarif")
    assert (code, outputs["sarif"]) == (1, "")
    assert not (project / "off.sarif").exists()


@pytest.mark.compat("action:output:json")
def test_the_json_output_is_the_path_of_a_schema_3_report(action):
    _, outputs = action(paths="slop.md clean.md")
    report = _report(outputs)
    assert report["schema_version"] == 3
    assert sorted(d["path"] for d in report["documents"]) == ["clean.md", "slop.md"]


@pytest.mark.compat(
    "action:output:score",
    "action:output:findings",
    "action:output:errors",
    "action:output:warnings",
    "action:output:suggestions",
    "action:output:passed",
)
@pytest.mark.parametrize(("document", "passed"), [("slop.md", "false"), ("clean.md", "true")])
def test_the_summary_outputs_equal_the_json_summary(action, document, passed):
    _, outputs = action(paths=document)
    summary = _report(outputs)["summary"]
    assert float(outputs["score"]) == summary["score"]
    for key in ("findings", "errors", "warnings", "suggestions"):
        assert int(outputs[key]) == summary[key], key
    assert outputs["passed"] == passed == str(summary["passed"]).lower()


@pytest.mark.compat(
    "action:output:documents", "action:output:words", "action:output:per-100-words"
)
def test_the_size_and_density_outputs_equal_the_json_summary(action):
    _, outputs = action(paths="slop.md warning.md")
    summary = _report(outputs)["summary"]
    assert int(outputs["documents"]) == summary["documents"] == 2
    assert int(outputs["words"]) == summary["words"] > 0
    assert float(outputs["per-100-words"]) == summary["per_100_words"] > 0


@pytest.mark.compat(
    "action:output:score",
    "action:output:findings",
    "action:output:errors",
    "action:output:warnings",
    "action:output:suggestions",
    "action:output:passed",
    "action:output:documents",
    "action:output:words",
    "action:output:per-100-words",
)
def test_no_targets_emit_the_2x_empty_run_outputs(action, project):
    _git(project, "init", "-q")
    _git(project, "add", "-A")
    _git(project, "commit", "-qm", "base")
    base = _git(project, "rev-parse", "HEAD")
    (project / "tool.py").write_text("# leverage\n", encoding="utf-8")
    _git(project, "add", "-A")
    _git(project, "commit", "-qm", "change")
    event = {"github.event.pull_request.base.sha": base}
    code, outputs = action(event, changed_files_only="true")
    assert (code, outputs["passed"]) == (0, "true")
    # 2.x (scripts/action_entry.py in v2.18.1) wrote these values for a run with no targets.
    names = ("score", "findings", "errors", "warnings", "suggestions")
    assert {k: outputs[k] for k in names} == {"score": "100"} | dict.fromkeys(names[1:], "0")
    sizes = {k: outputs[k] for k in ("documents", "words", "per-100-words")}
    assert sizes == dict.fromkeys(sizes, "0")
    assert outputs["json"] == ""
    assert not (action.temp / "slopvac-report.json").exists()


@pytest.mark.compat("action:output:json", "action:output:findings")
def test_a_second_run_that_writes_no_report_exposes_no_earlier_counts(action):
    code, outputs = action(paths="slop.md")
    assert (code, int(outputs["findings"]) > 0) == (1, True)
    # An invalid --min-score ends the JSON run with exit 2 before it writes the report.
    code, outputs = action(paths="slop.md", min_score="abc")
    assert (code, outputs["passed"], outputs["json"]) == (2, "false", "")
    names = ("score", "findings", "errors", "warnings", "suggestions", "documents", "words")
    assert {k: outputs[k] for k in names} == dict.fromkeys(names, "")
