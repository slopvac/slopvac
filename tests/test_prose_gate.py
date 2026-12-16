"""The repository's prose gate: the `prose` job's exit handling and the SARIF it exports.

`lint.yml` runs the 3.x binary on the repository's own docs. Two properties keep that
gate honest:

* The gate step ends with the binary's own exit code, so exit 1 (a gate failed) and exit 2
  (the run was incomplete or the invocation was invalid) both fail the step. Exit 2 is
  never a pass. The step scripts run here against a stub binary, so no build is needed.
* `reviewdog.yml` reads the exported SARIF with `-f=sarif`. The properties it relies on
  are checked against the real binary's output.

Expected values come from the exit-code contract (0 pass, 1 gate failed, 2 incomplete)
and from SARIF 2.1.0, not from the binary's current output.
"""

from __future__ import annotations

import copy
import json
import os
import re
import shutil
import subprocess
from pathlib import Path
from urllib.parse import unquote

import pytest
import yaml
from real_binary import ROOT

pytest_plugins = ["real_binary"]  # the real-binary fixtures

LINT = ROOT / ".github" / "workflows" / "lint.yml"
GATE = "Gate this repo's own docs"
EXPORT = "Export prose findings"
FILE_SET = (
    "README.md",
    "packages/slopvac-lint/README.md",
    "docs",
    "packages/slopvac-lint/docs",
)


def _prose_job() -> dict:
    return yaml.safe_load(LINT.read_text(encoding="utf-8"))["jobs"]["prose"]


def _step(job: dict, name: str) -> dict:
    (step,) = [s for s in job["steps"] if s.get("name") == name]
    return step


# ---- the gate step -----------------------------------------------------------------


def _gate_problems(job: dict) -> list[str]:
    """Return the Actions settings and script text that can let a failing status through.

    The shell behaviour itself, including the final exit statement, is owned by the
    subprocess test below, which runs the step's real `run:` text.
    """
    step = _step(job, GATE)
    script = step["run"]
    problems = []
    # The key itself is the problem, whatever its value: an expression can turn it on.
    if "continue-on-error" in step or "continue-on-error" in job:
        problems.append("continue-on-error is present")
    if re.search(r"\|\|\s*(true|:)(\s|$)", script) or re.search(r"\bset\s+\+e\b", script):
        problems.append("the script swallows the status")
    piped = re.search(r"(?<!\|)\|(?!\|)", script) is not None
    if piped and not re.search(
        r"set\s+-\w*o\s+pipefail|set\s+-\w*\s*-o\s+pipefail", script
    ):
        problems.append("a pipe runs without pipefail")
    return problems


def _mutated(mutate) -> dict:
    job = copy.deepcopy(_prose_job())
    mutate(job, _step(job, GATE))
    return job


def _swallow(job, step):
    step["run"] = step["run"].replace("|| status=$?", "|| true")


def _continue_on(where: str, value):
    def mutate(job, step):
        {"step": step, "job": job}[where]["continue-on-error"] = value

    return mutate


def _no_exit(job, step):
    step["run"] = step["run"].replace('exit "$status"', "")


def _set_plus_e(job, step):
    step["run"] = "set +e\n" + step["run"]


def _pipe_without_pipefail(job, step):
    run = step["run"].replace("set -uo pipefail", "set -u")
    step["run"] = run.replace("\n", " | cat\n", 1)


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(_swallow, id="or-true"),
        pytest.param(_set_plus_e, id="set-plus-e"),
        pytest.param(_pipe_without_pipefail, id="pipe-without-pipefail"),
    ],
)
def test_a_gate_that_swallows_the_exit_code_is_reported(mutate) -> None:
    assert _gate_problems(_mutated(mutate)) != []


@pytest.mark.parametrize("where", ["step", "job"])
@pytest.mark.parametrize(
    "value",
    [True, "true", "${{ true }}", "${{ inputs.anything }}", False],
    ids=["true", "string-true", "expression-true", "expression-input", "false"],
)
def test_any_continue_on_error_key_is_reported(where, value) -> None:
    assert _gate_problems(_mutated(_continue_on(where, value))) != []


def test_the_gate_step_keeps_the_exit_code() -> None:
    assert _gate_problems(_prose_job()) == []


def _run_gate(script: str, tmp_path: Path, code: int) -> int:
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(f"#!/bin/sh\nexit {code}\n", encoding="utf-8")
    stub.chmod(0o755)
    return subprocess.run(
        ["bash", "-c", script], cwd=tmp_path, check=False, capture_output=True
    ).returncode


@pytest.mark.parametrize("code", [0, 1, 2], ids=["pass", "gate-failed", "incomplete"])
def test_the_gate_step_exits_with_the_binary_exit_code(tmp_path, code) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_gate(script, tmp_path, code) == code


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(_swallow, id="or-true"),
        pytest.param(_no_exit, id="exit-removed"),
    ],
)
def test_a_swallowing_script_lets_exit_2_pass(tmp_path, mutate) -> None:
    script = _step(_mutated(mutate), GATE)["run"]
    assert _run_gate(script, tmp_path, 2) != 2


def _run_two(script: str, tmp_path: Path, docs: int, config: int) -> int:
    """Run a step against a stub that exits `config` in code-comments mode, else `docs`."""
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(
        "#!/bin/sh\n"
        'for arg in "$@"; do printf "%s\\n" "$arg" >> calls.log; done\n'
        'echo "==" >> calls.log\n'
        'for arg in "$@"; do\n'
        '  if [ "$arg" = "--mode" ]; then exit ' + str(config) + "; fi\n"
        "done\n"
        f"exit {docs}\n",
        encoding="utf-8",
    )
    stub.chmod(0o755)
    return subprocess.run(
        ["bash", "-c", script], cwd=tmp_path, check=False, capture_output=True
    ).returncode


@pytest.mark.parametrize(
    ("docs", "config", "expected"),
    [
        pytest.param(0, 0, 0, id="both-pass"),
        pytest.param(0, 1, 1, id="config-failed"),
        pytest.param(1, 0, 1, id="docs-failed"),
        pytest.param(0, 2, 2, id="config-incomplete"),
        pytest.param(2, 0, 2, id="docs-incomplete"),
        pytest.param(1, 2, 2, id="docs-failed-config-incomplete"),
        pytest.param(2, 1, 2, id="docs-incomplete-config-failed"),
    ],
)
def test_the_gate_step_exits_with_the_higher_of_the_two_runs(
    tmp_path, docs, config, expected
) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_two(script, tmp_path, docs, config) == expected


def _recorded_calls(tmp_path: Path) -> list[list[str]]:
    """Read the stub's log: one argument per line, `==` after each invocation."""
    calls: list[list[str]] = [[]]
    for line in (tmp_path / "calls.log").read_text(encoding="utf-8").splitlines():
        if line == "==":
            calls.append([])
        else:
            calls[-1].append(line)
    assert calls.pop() == []
    return calls


def test_the_gate_step_lints_the_docs_and_the_starter_config(tmp_path) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_two(script, tmp_path, 0, 0) == 0
    calls = _recorded_calls(tmp_path)
    assert len(calls) == 2
    assert sorted(calls) == sorted(
        [
            ["lint", *FILE_SET],
            ["lint", "--mode", "code-comments", "crates/slopvac/templates/slopvac.toml"],
        ]
    )


# ---- the findings export -----------------------------------------------------------

SARIF_DOCS = (
    '{"version":"2.1.0","runs":[{"tool":{"driver":{"name":"docs"}},"results":[]}]}'
)
SARIF_CONFIG = (
    '{"version":"2.1.0","runs":[{"tool":{"driver":{"name":"config"}},"results":[]}]}'
)


CONFIG_PATH = "crates/slopvac/templates/slopvac.toml"


def _git(repo: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-c", "user.email=t@example.com", "-c", "user.name=t", *args],
        cwd=repo,
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()


def _make_pr_repo(repo: Path, changed: tuple[str, ...]) -> str:
    """Create a repo whose base commit holds a corpus, then a PR commit editing `changed`."""
    corpus = (
        "README.md",
        "docs/a.md",
        "docs/b.md",
        "docs/img.png",
        "packages/slopvac-lint/docs/c.md",
        "packages/slopvac-lint/README.md",
        "notes.md",
        CONFIG_PATH,
    )
    _git(repo, "init", "-q")
    for name in (*corpus, *changed):
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("base\n", encoding="utf-8")
    # The stub lives under the untracked target/ directory.
    (repo / ".gitignore").write_text(
        "target/\nreviewdog-out/\ncalls.log\n", encoding="utf-8"
    )
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "-m", "base")
    base = _git(repo, "rev-parse", "HEAD")
    for name in changed:
        (repo / name).write_text("changed\n", encoding="utf-8")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "--allow-empty", "-m", "pr")
    return base


def _run_export(
    tmp_path: Path,
    docs: tuple[int, str | None],
    config: tuple[int, str | None],
    budget: int | None = None,
    changed: tuple[str, ...] = ("docs/a.md", CONFIG_PATH),
) -> subprocess.CompletedProcess:
    """Run the export step against a stub that exits with a code and writes a report.

    A report of None means the run leaves no file, and "" means a zero-byte file.
    """
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(
        "#!/bin/sh\n"
        'for arg in "$@"; do printf "%s\\n" "$arg" >> calls.log; done\n'
        'echo "==" >> calls.log\n'
        "out=\n"
        "code=$DOCS_CODE\n"
        "set_body=${DOCS_SARIF+x}\n"
        "body=${DOCS_SARIF-}\n"
        'while [ "$#" -gt 0 ]; do\n'
        "  case $1 in\n"
        "    --out) out=$2; shift ;;\n"
        "    --mode) code=$CONFIG_CODE; set_body=${CONFIG_SARIF+x}; body=${CONFIG_SARIF-} ;;\n"
        "  esac\n"
        "  shift\n"
        "done\n"
        'if [ -n "$set_body" ]; then printf %s "$body" > "$out"; fi\n'
        'exit "$code"\n',
        encoding="utf-8",
    )
    stub.chmod(0o755)
    env = {**os.environ, "PR_NUMBER": "7", "BASE_SHA": _make_pr_repo(tmp_path, changed)}
    for prefix, (code, body) in (("DOCS", docs), ("CONFIG", config)):
        env[f"{prefix}_CODE"] = str(code)
        env.pop(f"{prefix}_SARIF", None)
        if body is not None:
            env[f"{prefix}_SARIF"] = body
    script = _step(_prose_job(), EXPORT)["run"]
    if budget is not None:
        script = re.sub(
            r"^(\s*budget=)\d+$", rf"\g<1>{budget}", script, flags=re.MULTILINE
        )
    return subprocess.run(
        ["bash", "-c", script], cwd=tmp_path, env=env, check=False, capture_output=True
    )


def _merged_runs(tmp_path: Path) -> list[str]:
    merged = json.loads(
        (tmp_path / "reviewdog-out" / "findings.sarif").read_text("utf-8")
    )
    assert merged["version"] == "2.1.0"
    return [run["tool"]["driver"]["name"] for run in merged["runs"]]


def _require_jq() -> None:
    """Skip when jq is missing outside CI. CI runners ship jq, so there it must be found."""
    if shutil.which("jq") is None:
        if os.environ.get("CI"):
            pytest.fail("jq is not installed, and the CI runner is expected to ship it")
        pytest.skip("jq is not installed")


@pytest.fixture
def require_jq() -> None:
    _require_jq()


@pytest.mark.usefixtures("require_jq")
@pytest.mark.parametrize(
    ("docs", "config", "expected"),
    [
        pytest.param((1, SARIF_DOCS), (1, SARIF_CONFIG), ["docs", "config"], id="both"),
        pytest.param(
            (0, SARIF_DOCS), (0, SARIF_CONFIG), ["docs", "config"], id="both-clean"
        ),
        pytest.param((1, SARIF_DOCS), (2, None), ["docs"], id="config-no-file"),
        pytest.param((2, None), (1, SARIF_CONFIG), ["config"], id="docs-no-file"),
        pytest.param((1, SARIF_DOCS), (0, ""), ["docs"], id="config-zero-byte-file"),
        pytest.param((0, ""), (1, SARIF_CONFIG), ["config"], id="docs-zero-byte-file"),
        pytest.param(
            (2, SARIF_DOCS), (1, SARIF_CONFIG), ["config"], id="docs-exit-2-partial"
        ),
        pytest.param(
            (1, SARIF_DOCS), (2, SARIF_CONFIG), ["docs"], id="config-exit-2-partial"
        ),
    ],
)
def test_the_export_merges_the_reports_that_exist(
    tmp_path, docs, config, expected
) -> None:
    result = _run_export(tmp_path, docs, config)
    assert result.returncode == 0, result.stderr.decode()
    assert _merged_runs(tmp_path) == expected


@pytest.mark.usefixtures("require_jq")
@pytest.mark.parametrize(
    ("docs", "config"),
    [
        pytest.param((2, None), (2, None), id="no-files"),
        pytest.param((2, SARIF_DOCS), (2, SARIF_CONFIG), id="both-exit-2-partial"),
        pytest.param((0, ""), (0, ""), id="zero-byte-files"),
    ],
)
def test_the_export_step_passes_and_writes_nothing_without_a_usable_report(
    tmp_path, docs, config
) -> None:
    result = _run_export(tmp_path, docs, config)
    assert result.returncode == 0, result.stderr.decode()
    assert not (tmp_path / "reviewdog-out" / "findings.sarif").exists()


@pytest.mark.usefixtures("require_jq")
def test_a_report_that_jq_cannot_read_fails_the_export_step(tmp_path) -> None:
    result = _run_export(tmp_path, (1, "not json"), (1, SARIF_CONFIG))
    assert result.returncode != 0


@pytest.mark.parametrize(
    ("ci", "outcome"),
    [
        pytest.param("1", pytest.fail.Exception, id="in-ci-it-fails"),
        pytest.param(None, pytest.skip.Exception, id="outside-ci-it-skips"),
    ],
)
def test_a_missing_jq_fails_in_ci_and_skips_elsewhere(
    monkeypatch, tmp_path, ci, outcome
) -> None:
    monkeypatch.setenv("PATH", str(tmp_path))
    if ci is None:
        monkeypatch.delenv("CI", raising=False)
    else:
        monkeypatch.setenv("CI", ci)
    with pytest.raises(outcome):
        _require_jq()


REVIEWDOG = ROOT / ".github" / "workflows" / "reviewdog.yml"


def _consumer_cap() -> int:
    """The expanded-size cap the prose consumer (`comment` / `Fetch findings`) enforces."""
    job = yaml.safe_load(REVIEWDOG.read_text(encoding="utf-8"))["jobs"]["comment"]
    return int(_step(job, "Fetch findings")["env"]["MAX_ARCHIVE_BYTES"])


def _budget() -> int:
    match = re.search(
        r"^\s*budget=(\d+)$", _step(_prose_job(), EXPORT)["run"], re.MULTILINE
    )
    assert match is not None, "the export step must set a size budget"
    return int(match.group(1))


def test_the_export_budget_is_below_the_consumer_cap() -> None:
    assert 0 < _budget() <= _consumer_cap()


def test_the_export_merges_compactly() -> None:
    assert re.search(r"\bjq\s+-c\s+-s\b", _step(_prose_job(), EXPORT)["run"])


@pytest.mark.usefixtures("require_jq")
@pytest.mark.parametrize(("budget", "ok"), [(10_000, True), (100, False)])
def test_the_export_step_fails_loudly_over_the_budget(tmp_path, budget, ok) -> None:
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), budget=budget)
    assert (result.returncode == 0) is ok
    if not ok:
        assert "budget" in result.stdout.decode() + result.stderr.decode()


@pytest.mark.usefixtures("require_jq")
def test_the_merged_report_is_one_line(tmp_path) -> None:
    assert _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG)).returncode == 0
    text = (tmp_path / "reviewdog-out" / "findings.sarif").read_text("utf-8")
    assert text.count("\n") == 1


def _targets(call: list[str]) -> tuple[str, ...]:
    """The Markdown targets of a recorded `lint` call: the words before the first option."""
    assert call[0] == "lint"
    rest = call[1:]
    end = next((i for i, word in enumerate(rest) if word.startswith("-")), len(rest))
    return tuple(rest[:end])


def test_the_export_lints_a_subset_of_the_gate_files(tmp_path) -> None:
    job = _prose_job()
    gate_dir, export_dir = tmp_path / "gate", tmp_path / "export"
    gate_dir.mkdir()
    export_dir.mkdir()
    assert _run_two(_step(job, GATE)["run"], gate_dir, 0, 0) == 0
    changed = ("README.md", "docs/a.md", "packages/slopvac-lint/docs/c.md", "notes.md")
    exported = _run_export(export_dir, (2, None), (2, None), changed=changed)
    assert exported.returncode == 0, exported.stderr.decode()
    (gate_call,) = [c for c in _recorded_calls(gate_dir) if "--mode" not in c]
    (export_call,) = [c for c in _recorded_calls(export_dir) if "--mode" not in c]
    assert _targets(gate_call) == FILE_SET
    files = _targets(export_call)
    assert sorted(files) == ["README.md", "docs/a.md", "packages/slopvac-lint/docs/c.md"]


# ---- the SARIF reviewdog reads ------------------------------------------------------

LEVELS = {"error", "warning", "note", "none"}
FIXTURE = ".github/action-fixtures/slop-laden.md"


def _uri_problem(uri: object) -> str | None:
    if not isinstance(uri, str) or not uri:
        return "uri is empty"
    decoded = unquote(uri)
    if re.match(r"^[A-Za-z][A-Za-z0-9+.-]*:", decoded):
        return "uri has a scheme or a drive letter"
    if decoded.startswith(("/", "\\", "./")):
        return "uri is absolute or starts with ./"
    if ".." in decoded.split("/"):
        return "uri has a .. segment"
    if "<external>" in decoded:
        return "uri names <external>"
    if uri != FIXTURE:
        return f"uri {uri!r} is not the fixture"
    return None


def _sarif_problems(sarif: dict) -> list[str]:
    problems = []
    if sarif.get("version") != "2.1.0":
        problems.append("version is not 2.1.0")
    runs = sarif.get("runs")
    if not isinstance(runs, list) or not runs:
        return [*problems, "no runs"]
    total = 0
    for r, run in enumerate(runs):
        results = run.get("results") if isinstance(run, dict) else None
        if not isinstance(results, list):
            problems.append(f"run {r}: results is not a list")
            continue
        total += len(results)
        for i, result in enumerate(results):
            problems.extend(_result_problems(f"run {r} result {i}", result))
    if total == 0:
        problems.append("no results in any run")
    return problems


def _result_problems(where: str, result: dict) -> list[str]:
    problems = []
    if not isinstance(result.get("ruleId"), str) or not result["ruleId"]:
        problems.append(f"{where}: ruleId")
    if result.get("level") not in LEVELS:
        problems.append(f"{where}: level")
    text = (result.get("message") or {}).get("text")
    if not isinstance(text, str) or not text:
        problems.append(f"{where}: message.text")
    locations = result.get("locations")
    if not isinstance(locations, list) or not locations:
        problems.append(f"{where}: locations is missing or empty")
        locations = []
    # reviewdog reads every entry of `locations`, and carries `relatedLocations` into
    # the diagnostic with their paths, so both lists get the same checks.
    related = result.get("relatedLocations") or []
    for kind, entries in (("locations", locations), ("relatedLocations", related)):
        for n, entry in enumerate(entries):
            problems.extend(_location_problems(f"{where} {kind}[{n}]", entry))
    return problems


def _location_problems(where: str, location: dict) -> list[str]:
    try:
        physical = location["physicalLocation"]
        uri = physical["artifactLocation"]["uri"]
        region = physical["region"]
    except (KeyError, TypeError):
        return [f"{where}: no physical location"]
    problems = []
    if (problem := _uri_problem(uri)) is not None:
        problems.append(f"{where}: {problem}")
    line = region.get("startLine")
    if type(line) is not int or line < 1:
        problems.append(f"{where}: startLine")
    if "startColumn" in region:
        column = region["startColumn"]
        if type(column) is not int or column < 1:
            problems.append(f"{where}: startColumn")
    return problems


def _first(sarif: dict, key_path: list, value) -> dict:
    sarif = copy.deepcopy(sarif)
    node = sarif["runs"][0]["results"][0]
    for key in key_path[:-1]:
        node = node[key]
    node[key_path[-1]] = value
    return sarif


_LOC = ["locations", 0, "physicalLocation"]
_URI = _LOC + ["artifactLocation", "uri"]


@pytest.fixture(scope="module")
def exported_sarif(slopvac_binary, tmp_path_factory) -> dict:
    out = tmp_path_factory.mktemp("sarif") / "findings.sarif"
    env = {**os.environ, "SLOPVAC_NO_UPDATE_CHECK": "1", "SLOPVAC_OFFLINE": "1"}
    # Run from the repository root so the paths stay relative, as the job does. The
    # fixture is a committed document that the root config lints and that has findings.
    result = subprocess.run(
        [
            str(slopvac_binary),
            "lint",
            FIXTURE,
            "--format",
            "sarif",
            "--out",
            str(out),
        ],
        cwd=ROOT,
        env=env,
        check=False,
        capture_output=True,
    )
    assert result.returncode == 1, result.stderr.decode()
    return json.loads(out.read_text(encoding="utf-8"))


def test_the_exported_sarif_has_the_shape_reviewdog_reads(exported_sarif) -> None:
    assert exported_sarif["runs"][0]["results"], "the fixture must produce findings"
    assert _sarif_problems(exported_sarif) == []


@pytest.mark.parametrize(
    ("path", "value"),
    [
        pytest.param(_URI, "/abs/slop-laden.md", id="absolute"),
        pytest.param(_URI, "C:/repo/slop-laden.md", id="drive-letter"),
        pytest.param(_URI, "file:///abs/slop-laden.md", id="file-uri"),
        pytest.param(_URI, "https://example.com/" + FIXTURE, id="other-scheme"),
        pytest.param(_URI, "./" + FIXTURE, id="dot-slash"),
        pytest.param(_URI, "../" + FIXTURE, id="parent-segment"),
        pytest.param(_URI, ".github/../" + FIXTURE, id="inner-parent-segment"),
        pytest.param(_URI, "<external>/slop-laden.md", id="external"),
        pytest.param(_URI, "%3Cexternal%3E/slop-laden.md", id="encoded-external"),
        pytest.param(_URI, "%2Fabs/slop-laden.md", id="encoded-absolute"),
        pytest.param(_URI, "README.md", id="another-file"),
        pytest.param(_URI, "", id="empty-uri"),
        pytest.param(_LOC + ["region", "startLine"], 0, id="start-line-zero"),
        pytest.param(_LOC + ["region", "startLine"], "3", id="start-line-string"),
        pytest.param(_LOC + ["region", "startColumn"], 0, id="start-column-zero"),
        pytest.param(["level"], "fatal", id="bad-level"),
        pytest.param(["ruleId"], "", id="empty-rule-id"),
        pytest.param(["message", "text"], "", id="empty-message"),
    ],
)
def test_a_sarif_that_breaks_the_contract_is_reported(
    exported_sarif, path, value
) -> None:
    broken = _first(exported_sarif, path, value)
    assert _sarif_problems(broken) != []


def _with_run(sarif: dict, run: dict) -> dict:
    return {**sarif, "runs": [*sarif["runs"], run]}


def _absolute_second_run(sarif: dict) -> dict:
    result = copy.deepcopy(sarif["runs"][0]["results"][0])
    result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"] = "/abs/x.md"
    return _with_run(sarif, {"results": [result]})


@pytest.mark.parametrize(
    "variant",
    [
        pytest.param(lambda s: {**s, "runs": [{"results": []}]}, id="zero-results"),
        pytest.param(lambda s: {**s, "runs": []}, id="no-runs"),
        pytest.param(
            lambda s: _with_run(s, {"results": [{}]}), id="second-run-malformed"
        ),
        pytest.param(lambda s: _with_run(s, {}), id="second-run-without-results"),
        pytest.param(_absolute_second_run, id="second-run-absolute-uri"),
    ],
)
def test_a_sarif_with_a_bad_or_empty_run_is_reported(exported_sarif, variant) -> None:
    assert _sarif_problems(variant(copy.deepcopy(exported_sarif))) != []


def _location(uri: str) -> dict:
    return {
        "physicalLocation": {
            "artifactLocation": {"uri": uri},
            "region": {"startLine": 1},
        }
    }


def _result_with(sarif: dict, **changes) -> dict:
    sarif = copy.deepcopy(sarif)
    result = sarif["runs"][0]["results"][0]
    for key, value in changes.items():
        if value is _MISSING:
            result.pop(key, None)
        else:
            result[key] = value
    return sarif


_MISSING = object()


@pytest.mark.parametrize(
    "variant",
    [
        pytest.param(
            lambda s: _result_with(
                s, locations=[_location(FIXTURE), _location("/abs/slop-laden.md")]
            ),
            id="valid-first-absolute-second",
        ),
        pytest.param(
            lambda s: _result_with(
                s, locations=[_location(FIXTURE), _location("file:///abs/x.md")]
            ),
            id="valid-first-file-uri-second",
        ),
        pytest.param(lambda s: _result_with(s, locations=[]), id="empty-locations"),
        pytest.param(lambda s: _result_with(s, locations=_MISSING), id="no-locations"),
        pytest.param(
            lambda s: _result_with(s, relatedLocations=[_location("/abs/x.md")]),
            id="related-location-absolute",
        ),
    ],
)
def test_a_result_with_a_bad_or_missing_location_is_reported(
    exported_sarif, variant
) -> None:
    assert _sarif_problems(variant(exported_sarif)) != []


def test_a_result_with_a_valid_related_location_is_accepted(exported_sarif) -> None:
    sarif = _result_with(exported_sarif, relatedLocations=[_location(FIXTURE)])
    assert _sarif_problems(sarif) == []


def test_a_sarif_with_another_version_is_reported(exported_sarif) -> None:
    assert _sarif_problems({**exported_sarif, "version": "2.0.0"}) != []


def _linted(tmp_path: Path) -> list[list[str]]:
    """The argument lists of each stub call, in order."""
    log = tmp_path / "calls.log"
    if not log.exists():
        return []
    calls: list[list[str]] = [[]]
    for line in log.read_text("utf-8").splitlines():
        if line == "==":
            calls.append([])
        else:
            calls[-1].append(line)
    return [c for c in calls if c]


@pytest.mark.usefixtures("require_jq")
def test_the_export_lints_only_the_changed_gate_targets(tmp_path) -> None:
    changed = ("docs/a.md", "packages/slopvac-lint/README.md", "notes.md", "docs/img.png")
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), changed=changed)
    assert result.returncode == 0, result.stderr.decode()
    (call,) = _linted(tmp_path)
    assert sorted(a for a in call if a.endswith(".md")) == [
        "docs/a.md",
        "packages/slopvac-lint/README.md",
    ]
    assert not {"docs", "packages/slopvac-lint/docs", "README.md"} & set(call)
    assert _merged_runs(tmp_path) == ["docs"]


@pytest.mark.usefixtures("require_jq")
def test_the_export_lints_the_starter_config_only_when_it_changed(tmp_path) -> None:
    result = _run_export(
        tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), changed=(CONFIG_PATH,)
    )
    assert result.returncode == 0, result.stderr.decode()
    (call,) = _linted(tmp_path)
    assert call[:3] == ["lint", "--mode", "code-comments"]
    assert _merged_runs(tmp_path) == ["config"]


@pytest.mark.usefixtures("require_jq")
def test_the_export_writes_no_findings_when_no_gate_target_changed(tmp_path) -> None:
    result = _run_export(
        tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), changed=("notes.md",)
    )
    assert result.returncode == 0, result.stderr.decode()
    assert _linted(tmp_path) == []
    assert (tmp_path / "reviewdog-out" / "pr-number").exists()
    assert not (tmp_path / "reviewdog-out" / "findings.sarif").exists()


@pytest.mark.usefixtures("require_jq")
def test_the_export_handles_file_names_with_spaces_and_newlines(tmp_path) -> None:
    changed = ("docs/with space.md", "docs/new\nline.md")
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), changed=changed)
    assert result.returncode == 0, result.stderr.decode()
    (call,) = _linted(tmp_path)
    # git quotes a name with a newline only without -z; with -z it stays whole.
    assert "docs/with space.md" in call
    assert "docs/new\nline.md" in "\n".join(call)


def test_the_prose_checkout_has_the_history_the_export_diff_needs() -> None:
    checkout = _prose_job()["steps"][0]
    assert checkout["with"]["fetch-depth"] == 0
