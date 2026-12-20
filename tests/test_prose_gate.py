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
        'for arg in "$@"; do printf "%s\\0" "$arg" >> calls.log; done\n'
        'printf "==\\0" >> calls.log\n'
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
    """Read the stub's log: NUL after each argument, a lone `==` word ends a call.

    An argument may hold a newline, so the log is split on NUL and never on lines.
    """
    calls: list[list[str]] = [[]]
    log = (tmp_path / "calls.log").read_bytes().decode("utf-8")
    for word in log.split("\0")[:-1]:
        if word == "==":
            calls.append([])
        else:
            calls[-1].append(word)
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


def _sarif(name: str, *uris: str) -> str:
    """A one-run SARIF report with one result per uri."""
    results = [
        {
            "ruleId": "r",
            "message": {"text": "m"},
            "locations": [{"physicalLocation": {"artifactLocation": {"uri": uri}}}],
        }
        for uri in uris
    ]
    run = {"tool": {"driver": {"name": name}}, "results": results}
    return json.dumps({"version": "2.1.0", "runs": [run]})


SARIF_DOCS = _sarif("docs")
SARIF_CONFIG = _sarif("config")


CONFIG_PATH = "crates/slopvac/templates/slopvac.toml"
CORPUS = (
    "README.md",
    "docs/a.md",
    "docs/b.md",
    "docs/img.png",
    "packages/slopvac-lint/docs/c.md",
    "packages/slopvac-lint/README.md",
    "notes.md",
    CONFIG_PATH,
)


def _git(repo: Path, *args: str) -> str:
    # Isolated from the user's git configuration: no signer, hooks or aliases.
    home = repo.parent / "git-home"
    return subprocess.run(
        [
            "git",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            *args,
        ],
        cwd=repo,
        check=True,
        capture_output=True,
        text=True,
        env={
            **os.environ,
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "HOME": str(home),
        },
    ).stdout.strip()


def _touch(repo: Path, names: tuple[str, ...], text: str) -> None:
    for name in names:
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def _commit(repo: Path, message: str) -> None:
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "--allow-empty", "-m", message)


def _make_pr_repo(
    repo: Path,
    changed: tuple[str, ...],
    main_changed: tuple[str, ...] = (),
    shape: str = "plain",
) -> None:
    """Leave `repo` on the merge commit a `pull_request` run checks out.

    HEAD^1 is the main tip, HEAD^2 the PR head. `plain` merges a PR branch that
    forked from the base, after main moved by `main_changed`. `merged-main` first
    merges the advanced main into the PR branch. `unrelated` joins two histories
    with no merge base. `no-merge` stays on one commit, a run that is no merge commit.
    """
    _git(repo, "init", "-q", "-b", "main")
    _touch(repo, (*CORPUS, *changed, *main_changed), "base\n")
    # The stub lives under the untracked target/ directory.
    (repo / ".gitignore").write_text("target/\nrunner/\ncalls.log\n", encoding="utf-8")
    _commit(repo, "base")
    if shape == "no-merge":
        _touch(repo, changed, "changed\n")
        _commit(repo, "pr")
        return
    if shape == "unrelated":
        _git(repo, "checkout", "-q", "--orphan", "pr")
        _touch(repo, ("orphan.md", *changed), "changed\n")
        _commit(repo, "pr")
        _git(repo, "checkout", "-q", "main")
        _git(
            repo,
            "merge",
            "-q",
            "--no-ff",
            "--allow-unrelated-histories",
            "-X",
            "theirs",
            "-m",
            "merge",
            "pr",
        )
        return
    _git(repo, "checkout", "-q", "-b", "pr")
    _touch(repo, changed, "changed\n")
    _commit(repo, "pr")
    _git(repo, "checkout", "-q", "main")
    _touch(repo, main_changed, "main\n")
    _commit(repo, "main moves")
    if shape == "merged-main":
        _git(repo, "checkout", "-q", "pr")
        _git(repo, "merge", "-q", "--no-ff", "-m", "sync", "main")
        _touch(repo, ("docs/b.md",), "changed again\n")
        _commit(repo, "pr more")
        _git(repo, "checkout", "-q", "main")
        _touch(repo, ("notes.md",), "main again\n")
        _commit(repo, "main moves again")
    _git(repo, "merge", "-q", "--no-ff", "-m", "merge", "pr")


def _out(tmp_path: Path) -> Path:
    return tmp_path / "runner" / "reviewdog-out"


def _run_export(
    tmp_path: Path,
    docs: tuple[int, str | None],
    config: tuple[int, str | None],
    budget: int | None = None,
    changed: tuple[str, ...] = ("docs/a.md", CONFIG_PATH),
    main_changed: tuple[str, ...] = (),
    shape: str = "plain",
    path_prefix: Path | None = None,
) -> subprocess.CompletedProcess:
    """Run the export step against a stub that exits with a code and writes a report.

    A report of None means the run leaves no file, and "" means a zero-byte file.
    """
    binary = tmp_path / "target" / "debug" / "slopvac"
    binary.parent.mkdir(parents=True)
    binary.write_text(
        "#!/bin/sh\n"
        'for arg in "$@"; do printf "%s\\0" "$arg" >> calls.log; done\n'
        'printf "==\\0" >> calls.log\n'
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
    binary.chmod(0o755)
    _make_pr_repo(tmp_path, changed, main_changed, shape)
    runner = tmp_path / "runner"
    runner.mkdir(exist_ok=True)
    env = {**os.environ, "PR_NUMBER": "7", "RUNNER_TEMP": str(runner)}
    if path_prefix is not None:
        env["PATH"] = f"{path_prefix}{os.pathsep}{env['PATH']}"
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
    merged = json.loads((_out(tmp_path) / "findings.sarif").read_text("utf-8"))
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
    assert not (_out(tmp_path) / "findings.sarif").exists()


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
    text = (_out(tmp_path) / "findings.sarif").read_text("utf-8")
    assert text.count("\n") == 1


@pytest.mark.usefixtures("require_jq")
def test_the_export_lints_what_the_gate_lints(tmp_path) -> None:
    export_dir = tmp_path / "export"
    export_dir.mkdir()
    exported = _run_export(export_dir, (2, None), (2, None), changed=("docs/a.md",))
    assert exported.returncode == 0, exported.stderr.decode()
    docs_call, config_call = _recorded_calls(export_dir)
    assert docs_call[:5] == ["lint", *FILE_SET]
    assert docs_call[5:7] == ["--format", "sarif"]
    assert config_call[:4] == ["lint", "--mode", "code-comments", CONFIG_PATH]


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
    related = result.get("relatedLocations", [])
    if not isinstance(related, list):
        problems.append(f"{where}: relatedLocations is not a list")
        related = []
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
        pytest.param(
            lambda s: _result_with(s, relatedLocations=False),
            id="related-locations-not-a-list",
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


def _uris(tmp_path: Path) -> list[list[str]]:
    """The file of each result in each run of the exported report."""
    merged = json.loads((_out(tmp_path) / "findings.sarif").read_text("utf-8"))
    return [
        sorted(
            r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            for r in run["results"]
        )
        for run in merged["runs"]
    ]


def _filtered(tmp_path: Path, changed, docs_uris, config_uris=(), **kwargs):
    result = _run_export(
        tmp_path,
        (1, _sarif("docs", *docs_uris)),
        (1, _sarif("config", *config_uris)),
        changed=changed,
        **kwargs,
    )
    assert result.returncode == 0, result.stderr.decode()
    return _uris(tmp_path)


ALL_DOCS = ("docs/a.md", "docs/b.md", "docs/x.mdx", "docs/y.rst", "README.md")


@pytest.mark.usefixtures("require_jq")
def test_the_export_keeps_only_results_in_changed_files(tmp_path) -> None:
    changed = ("docs/a.md", "docs/x.mdx", "docs/y.rst", "notes.md", CONFIG_PATH)
    assert _filtered(tmp_path, changed, ALL_DOCS, (CONFIG_PATH,)) == [
        ["docs/a.md", "docs/x.mdx", "docs/y.rst"],
        [CONFIG_PATH],
    ]


@pytest.mark.usefixtures("require_jq")
def test_the_export_drops_the_starter_config_results_when_it_did_not_change(
    tmp_path,
) -> None:
    assert _filtered(tmp_path, ("docs/a.md",), ("docs/a.md",), (CONFIG_PATH,)) == [
        ["docs/a.md"],
        [],
    ]


@pytest.mark.usefixtures("require_jq")
def test_the_export_keeps_the_other_fields_of_each_run(tmp_path) -> None:
    _filtered(tmp_path, ("docs/a.md",), ("docs/a.md", "docs/b.md"))
    merged = json.loads((_out(tmp_path) / "findings.sarif").read_text("utf-8"))
    assert merged["version"] == "2.1.0"
    assert merged["runs"][0]["tool"] == {"driver": {"name": "docs"}}


@pytest.mark.usefixtures("require_jq")
def test_the_export_writes_an_empty_report_when_nothing_matches(tmp_path) -> None:
    assert _filtered(tmp_path, ("notes.md",), ALL_DOCS) == [[], []]
    assert (_out(tmp_path) / "pr-number").read_text("utf-8") == "7\n"


@pytest.mark.usefixtures("require_jq")
def test_the_export_handles_file_names_with_spaces_and_newlines(tmp_path) -> None:
    # SARIF URIs are percent-encoded: the names in the changed list must match them.
    names = ("docs/with space.md", "docs/new\nline.md", "docs/é#.md")
    uris = ("docs/with%20space.md", "docs/new%0Aline.md", "docs/%C3%A9%23.md")
    assert _filtered(tmp_path, names, (*uris, "docs/a.md")) == [sorted(uris), []]


@pytest.mark.usefixtures("require_jq")
def test_a_main_merged_into_the_pr_selects_only_the_pr_files(tmp_path) -> None:
    # main changed README.md before the sync merge and notes.md after the PR head; the
    # PR itself changed a.md, then b.md after the sync.
    got = _filtered(
        tmp_path,
        ("docs/a.md",),
        ("docs/a.md", "docs/b.md", "notes.md", "README.md"),
        main_changed=("README.md",),
        shape="merged-main",
    )
    assert got == [["docs/a.md", "docs/b.md"], []]


@pytest.mark.usefixtures("require_jq")
def test_a_main_that_advanced_after_the_pr_opened_is_not_selected(tmp_path) -> None:
    got = _filtered(
        tmp_path,
        ("docs/a.md",),
        ("docs/a.md", "docs/b.md"),
        main_changed=("docs/b.md",),
    )
    assert got == [["docs/a.md"], []]


@pytest.mark.usefixtures("require_jq")
def test_a_failing_diff_fails_the_export_step(tmp_path) -> None:
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), shape="unrelated")
    assert result.returncode != 0
    assert not (_out(tmp_path) / "findings.sarif").exists()


@pytest.mark.usefixtures("require_jq")
def test_a_failing_count_of_changed_files_fails_the_export_step(tmp_path) -> None:
    real_jq = shutil.which("jq")
    stub = tmp_path / "stub-bin"
    stub.mkdir()
    jq = stub / "jq"
    jq.write_text(
        f'#!/bin/sh\n[ "$1" = length ] && exit 3\nexec "{real_jq}" "$@"\n',
        encoding="utf-8",
    )
    jq.chmod(0o755)
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), path_prefix=stub)
    assert result.returncode != 0
    assert not (_out(tmp_path) / "findings.sarif").exists()


@pytest.mark.usefixtures("require_jq")
def test_a_run_that_is_not_a_merge_commit_fails_with_a_clear_error(tmp_path) -> None:
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG), shape="no-merge")
    assert result.returncode != 0
    assert "not a merge commit" in result.stdout.decode() + result.stderr.decode()


@pytest.mark.usefixtures("require_jq")
def test_an_existing_output_directory_fails_the_export_step(tmp_path) -> None:
    stale = _out(tmp_path)
    stale.mkdir(parents=True)
    (stale / "findings.sarif").write_text("stale", encoding="utf-8")
    result = _run_export(tmp_path, (1, SARIF_DOCS), (1, SARIF_CONFIG))
    assert result.returncode != 0
    assert (stale / "findings.sarif").read_text("utf-8") == "stale"
    assert "fresh directory" in result.stdout.decode() + result.stderr.decode()


UPLOAD = "Upload prose findings"


def _upload_condition() -> str:
    job = _prose_job()
    assert _step(job, EXPORT)["id"] == "export-prose"
    return _step(job, UPLOAD)["if"]


def _conjuncts(condition: str) -> list[str]:
    """The operands of a condition that is a plain `&&` chain wrapped in `${{ }}`."""
    match = re.fullmatch(r"\$\{\{\s*(.*?)\s*\}\}", condition.strip(), flags=re.S)
    assert match, f"not a single ${{{{ }}}} expression: {condition!r}"
    body = match.group(1)
    assert "||" not in body and "(" not in body.replace("!cancelled()", ""), body
    return [clause.strip() for clause in body.split("&&")]


def test_the_upload_runs_only_after_a_successful_export() -> None:
    # The export runs under !cancelled(), so its outcome can be success after the gate
    # failed; the upload must depend on the export alone, never on the gate step.
    assert sorted(_conjuncts(_upload_condition())) == sorted(
        [
            "!cancelled()",
            "github.event_name == 'pull_request'",
            "steps.export-prose.outcome == 'success'",
        ]
    )


def test_the_export_runs_under_cancelled_on_pull_requests_only() -> None:
    job = _prose_job()
    assert sorted(_conjuncts(_step(job, EXPORT)["if"])) == sorted(
        ["!cancelled()", "github.event_name == 'pull_request'"]
    )


def test_the_artifact_is_uploaded_from_the_directory_the_export_writes() -> None:
    step = _step(_prose_job(), UPLOAD)
    assert step["with"]["path"].splitlines() == [
        "${{ runner.temp }}/reviewdog-out/pr-number",
        "${{ runner.temp }}/reviewdog-out/findings.sarif",
    ]
    assert step["with"]["name"] == "reviewdog-prose"
    assert 'out="$RUNNER_TEMP/reviewdog-out"' in _step(_prose_job(), EXPORT)["run"]


def test_the_prose_checkout_has_the_history_the_export_diff_needs() -> None:
    checkout = _prose_job()["steps"][0]
    assert checkout["with"]["fetch-depth"] == 0


# ---- the export against the real binary ----------------------------------------------

SLOP = "It is important to note that we leverage a robust, seamless solution.\n"
ENV = {"SLOPVAC_NO_UPDATE_CHECK": "1", "SLOPVAC_OFFLINE": "1"}


def _result_files(sarif_path: Path) -> list[str]:
    sarif = json.loads(sarif_path.read_text("utf-8"))
    return sorted(
        {
            r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            for run in sarif["runs"]
            for r in run["results"]
        }
    )


def _real_export(tmp_path: Path, binary: Path, files: dict[str, str]) -> list[str]:
    """Run the export step with the real binary; return the files that have results."""
    (tmp_path / "slopvac.toml").write_text(
        (ROOT / "slopvac.toml").read_text("utf-8"), encoding="utf-8"
    )
    target = tmp_path / "target" / "debug"
    target.mkdir(parents=True)
    (target / "slopvac").symlink_to(binary)
    _git(tmp_path, "init", "-q", "-b", "main")
    (tmp_path / ".gitignore").write_text("target/\nrunner/\n*.sarif\n", encoding="utf-8")
    _touch(tmp_path, ("README.md", "packages/slopvac-lint/README.md"), "ok\n")
    _touch(tmp_path, ("docs/ok.md", "packages/slopvac-lint/docs/ok.md"), "ok\n")
    _touch(tmp_path, (CONFIG_PATH,), (ROOT / CONFIG_PATH).read_text("utf-8"))
    _commit(tmp_path, "base")
    _git(tmp_path, "checkout", "-q", "-b", "pr")
    for name, text in files.items():
        _touch(tmp_path, (name,), text)
    _commit(tmp_path, "pr")
    _git(tmp_path, "checkout", "-q", "main")
    _git(tmp_path, "merge", "-q", "--no-ff", "-m", "merge", "pr")
    runner = tmp_path / "runner"
    runner.mkdir()
    env = {**os.environ, **ENV, "PR_NUMBER": "7", "RUNNER_TEMP": str(runner)}
    script = _step(_prose_job(), EXPORT)["run"]
    result = subprocess.run(
        ["bash", "-c", script], cwd=tmp_path, env=env, check=False, capture_output=True
    )
    assert result.returncode == 0, result.stderr.decode() + result.stdout.decode()
    return _result_files(_out(tmp_path) / "findings.sarif")


@pytest.mark.usefixtures("require_jq")
def test_the_real_export_keeps_every_changed_file_the_gate_walk_lints(
    slopvac_binary, tmp_path
) -> None:
    files = {
        "docs/changed.md": SLOP,
        "docs/changed.mdx": SLOP,
        "docs/CHANGED.MARKDOWN": SLOP,
        "docs/notes.txt": SLOP,
        "docs/with space.md": SLOP,
    }
    got = _real_export(tmp_path, slopvac_binary, files)
    assert {"docs/changed.md", "docs/with%20space.md"} <= set(got)
    # Everything the gate's own walk reports for these files survives the filter: no
    # extension is dropped by a pattern of the export.
    subprocess.run(
        [str(slopvac_binary), "lint", "docs", "--format", "sarif", "--out", "w.sarif"],
        cwd=tmp_path,
        env={**os.environ, **ENV},
        check=False,
        capture_output=True,
    )
    assert got == _result_files(tmp_path / "w.sarif")


@pytest.mark.usefixtures("require_jq")
def test_the_real_export_drops_walk_skipped_files(slopvac_binary, tmp_path) -> None:
    files = {"docs/changed.md": SLOP, "docs/vendor/skipped.md": SLOP}
    got = _real_export(tmp_path, slopvac_binary, files)
    assert "docs/changed.md" in got
    assert "docs/vendor/skipped.md" not in got
