from __future__ import annotations

import importlib.util
import json
import os
import re
import signal
import stat
import subprocess
import sys
import tomllib
from pathlib import Path
from subprocess import CompletedProcess
from typing import Any, cast
from unittest.mock import patch

import pytest
import yaml
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

pytest_plugins = ["real_binary"]  # the real-binary fixtures

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "action_v3.py"
ACTION = ROOT / "action.yml"
SCHEMAS = ROOT / "schemas" / "v3"
SPEC = importlib.util.spec_from_file_location("action_v3", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
action = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = action
SPEC.loader.exec_module(action)

# The escaper is one shared module that `action_v3.py` imports.
sys.path.insert(0, str(ROOT / "scripts"))
import workflow_escape  # noqa: E402

PR = {
    "EVENT_NAME": "pull_request",
    "HEAD_REPO": "o/r",
    "BASE_REPO": "o/r",
    "ACTOR": "dev",
}
FORK = {**PR, "HEAD_REPO": "fork/r"}
PUSH = {"EVENT_NAME": "push"}


@pytest.mark.parametrize(
    ("env", "expected"),
    [
        (PR, ("github-pr-review", True)),
        (FORK, ("github-pr-annotations", False)),
        ({**PR, "ACTOR": "dependabot[bot]"}, ("github-pr-annotations", False)),
        ({**PR, "ACTOR": "renovate[bot]"}, ("github-pr-annotations", False)),
        ({**PR, "HEAD_REPO": ""}, ("github-pr-annotations", False)),
        ({**PR, "REPORTER": "annotations"}, ("github-pr-annotations", False)),
        ({**FORK, "REPORTER": "review"}, ("github-pr-annotations", False)),
        ({**PR, "REPORTER": "none"}, ("none", False)),
        (PUSH, ("github-check", False)),
    ],
)
def test_reporter_choice(env, expected):
    assert action.choose_reporter(env) == expected


def test_unknown_reporter_is_an_error():
    with pytest.raises(action.ActionError, match="reporter must be"):
        action.choose_reporter({**PR, "REPORTER": "slack"})


FORMATS = ["json", "rdjsonl", "sarif", "codeclimate"]


# A process double for what the real binary cannot be told to do: die from a
# signal, exit 70, exit 1 from `plugins sync` (the real command exits 0 or 2)
# and log the exact argv it received. It writes no report content; every test of report
# content runs the real binary (see real_binary.py).
PROCESS_DOUBLE = """#!/usr/bin/env python3
import json, os, signal, sys

args = sys.argv[1:]
if args == ["--version"]:
    print(os.environ.get("FAKE_VERSION", ""))
    sys.exit(int(os.environ.get("FAKE_EXIT_VERSION", "0")))
if os.environ.get("FAKE_LOG"):
    with open(os.environ["FAKE_LOG"], "a", encoding="utf-8") as handle:
        handle.write(json.dumps(args) + "\\n")
if os.environ.get("FAKE_SHOW_GITHUB_ACTIONS"):
    sys.stderr.write("GITHUB_ACTIONS=" + os.environ.get("GITHUB_ACTIONS", "") + "\\n")
if os.environ.get("FAKE_SHOW_RELAYED"):
    relayed = os.environ.get("SLOPVAC_STDERR_RELAYED", "")
    sys.stderr.write("SLOPVAC_STDERR_RELAYED=" + relayed + "\\n")
if os.environ.get("FAKE_STDERR"):
    sys.stderr.buffer.write(os.environ["FAKE_STDERR"].encode("utf-8", "surrogateescape"))
if "plugins" in args and "sync" in args:
    sys.exit(int(os.environ.get("FAKE_EXIT_SYNC", "0")))
fmt = args[args.index("--format") + 1]
with open(args[args.index("--out") + 1], "w", encoding="utf-8") as handle:
    handle.write("{}\\n")
if os.environ.get("FAKE_SIGNAL_" + fmt.upper()):
    os.kill(os.getpid(), signal.Signals(int(os.environ["FAKE_SIGNAL_" + fmt.upper()])))
sys.exit(int(os.environ.get("FAKE_EXIT_" + fmt.upper(), "1")))
"""


@pytest.fixture
def binary(tmp_path):
    """The process double, with every format exiting 0 unless a test says otherwise."""
    target = tmp_path / "slopvac"
    target.write_text(PROCESS_DOUBLE, encoding="utf-8")
    target.chmod(target.stat().st_mode | stat.S_IXUSR)
    return target


@pytest.fixture
def run(tmp_path, binary):
    paths = tmp_path / "paths"
    paths.write_bytes(b"docs/a.md\0docs/b c.md\0--odd.md\0")
    github_output = tmp_path / "out"
    base = {
        "BINARY": str(binary),
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_WORKSPACE": str(tmp_path),
        "GITHUB_OUTPUT": str(github_output),
        "FAKE_LOG": str(tmp_path / "log"),
        "SARIF_FILE": str(tmp_path / "x.sarif"),
        "CODECLIMATE_FILE": str(tmp_path / "x.json"),
        **{f"FAKE_EXIT_{fmt.upper()}": "0" for fmt in FORMATS},
    }

    def go(**extra):
        (tmp_path / "log").unlink(missing_ok=True)
        github_output.unlink(missing_ok=True)
        code = action.lint({**base, **extra})
        log = [
            json.loads(line)
            for line in (tmp_path / "log").read_text(encoding="utf-8").splitlines()
        ]
        outputs = dict(
            line.split("=", 1)
            for line in github_output.read_text(encoding="utf-8").splitlines()
        )
        return code, log, outputs

    return go


def _format(argv):
    return argv[argv.index("--format") + 1]


def test_each_report_is_rendered_and_arguments_stay_whole(run, tmp_path):
    _, log, outputs = run(FAKE_EXIT_JSON="1")
    assert [_format(argv) for argv in log] == FORMATS
    for argv in log:
        assert argv[: argv.index("--format")] == ["--offline", "lint"]
        assert argv[argv.index("--") :] == [
            "--",
            "docs/a.md",
            "docs/b c.md",
            "--odd.md",
        ]
    assert outputs["sarif-file"] == str(tmp_path / "x.sarif")


@pytest.mark.parametrize(
    "env", [{}, {"OFFLINE": "false"}], ids=["default", "env-override"]
)
def test_every_lint_invocation_is_offline(run, env):
    _, log, _ = run(**env)
    assert len(log) == len(FORMATS)
    assert all(argv[0] == "--offline" for argv in log)


def test_default_report_destinations_land_in_the_workspace_not_the_runner_temp(
    tmp_path, binary
):
    workspace, temp = tmp_path / "ws", tmp_path / "tmp"
    workspace.mkdir()
    temp.mkdir()
    paths = tmp_path / "paths"
    paths.write_bytes(b"a.md\0")
    github_output = tmp_path / "out"
    env = {
        "BINARY": str(binary),
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(temp),
        "GITHUB_WORKSPACE": str(workspace),
        "GITHUB_OUTPUT": str(github_output),
        "FAKE_LOG": str(tmp_path / "log"),
        **{f"FAKE_EXIT_{fmt.upper()}": "0" for fmt in FORMATS},
    }
    assert action.lint(env) == 0
    assert (workspace / "slopvac.rdjsonl").is_file()
    assert (workspace / "slopvac.sarif").is_file()
    assert (workspace / "slopvac-codeclimate.json").is_file()
    assert (temp / "slopvac-report.json").is_file()
    assert not (temp / "slopvac.rdjsonl").exists()


def test_rdjsonl_is_written_to_a_nested_workspace_path(real_run):
    target = real_run.workspace / "reports" / "sub" / "slopvac.rdjsonl"
    code, outputs = real_run(
        "slop.md", RDJSONL_FILE="reports/sub/slopvac.rdjsonl", FAIL_ON_FINDINGS="false"
    )
    assert code == 0
    assert outputs["rdjsonl-file"] == str(target)
    first = json.loads(target.read_text(encoding="utf-8").splitlines()[0])
    assert first["source"] == {"name": "slopvac"}


def test_rdjsonl_survives_a_findings_failure_at_the_requested_path(run, tmp_path):
    target = tmp_path / "findings" / "findings.rdjsonl"
    code, _, _ = run(RDJSONL_FILE=str(target), FAKE_EXIT_JSON="1")
    assert code == 1
    assert target.is_file()


@pytest.mark.parametrize("variable", ["RDJSONL_FILE", "SARIF_FILE", "CODECLIMATE_FILE"])
@pytest.mark.parametrize("escape", ["../outside.out", "/etc/slopvac.out"])
def test_report_destinations_outside_the_workspace_are_refused(
    tmp_path, binary, variable, escape
):
    workspace = tmp_path / "ws"
    workspace.mkdir()
    paths = tmp_path / "paths"
    paths.write_bytes(b"a.md\0")
    env = {
        "BINARY": str(binary),
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_WORKSPACE": str(workspace),
        "FAKE_LOG": str(tmp_path / "log"),
        variable: escape,
    }
    with pytest.raises(action.ActionError, match="outside the workspace"):
        action.lint(env)
    assert not (tmp_path / "log").exists()
    assert not (tmp_path / "outside.out").exists()


@pytest.mark.parametrize("where", ["file", "directory"])
def test_report_destinations_through_a_symlink_are_refused(tmp_path, where):
    workspace = tmp_path / "ws"
    (workspace / "real").mkdir(parents=True)
    victim = tmp_path / "victim"
    victim.write_text("keep", encoding="utf-8")
    (workspace / "link-file").symlink_to(victim)
    (workspace / "link-dir").symlink_to(workspace / "real")
    raw = "link-file" if where == "file" else "link-dir/slopvac.rdjsonl"
    with pytest.raises(action.ActionError, match="symlink"):
        action.workspace_path(raw, {"GITHUB_WORKSPACE": str(workspace)})
    assert victim.read_text(encoding="utf-8") == "keep"


def test_a_symlinked_workspace_is_refused(tmp_path):
    (tmp_path / "real").mkdir()
    (tmp_path / "ws").symlink_to(tmp_path / "real")
    with pytest.raises(action.ActionError, match="symlink"):
        action.workspace_path("a.rdjsonl", {"GITHUB_WORKSPACE": str(tmp_path / "ws")})


def test_a_relative_destination_is_taken_from_the_workspace(tmp_path):
    resolved = action.workspace_path(
        "findings/../out/slopvac.rdjsonl", {"GITHUB_WORKSPACE": str(tmp_path)}
    )
    assert resolved == tmp_path.resolve() / "out" / "slopvac.rdjsonl"


def test_the_lint_step_receives_the_rdjsonl_input():
    action_yml = yaml.safe_load(ACTION.read_text(encoding="utf-8"))
    assert action_yml["inputs"]["rdjsonl-file"]["default"]
    assert _step("Lint")["env"]["RDJSONL_FILE"] == "${{ inputs.rdjsonl-file }}"


def _fork_template_steps():
    doc = (ROOT / "docs" / "ci" / "github-action.md").read_text(encoding="utf-8")
    blocks = re.findall(r"```yaml\n(.*?)```", doc, re.DOTALL)
    template = next(b for b in blocks if "slopvac-findings" in b)
    workflow = yaml.safe_load(template.replace("# .github", "#"))
    return workflow["jobs"]["lint"]["steps"]


def test_fork_template_uploads_the_report_path_it_asks_the_action_to_write():
    steps = _fork_template_steps()
    written = next(s for s in steps if s.get("id") == "slopvac")["with"]["rdjsonl-file"]
    upload = next(s for s in steps if "upload-artifact" in s.get("uses", ""))
    assert upload["if"] == f"${{{{ !cancelled() && hashFiles('{written}') != '' }}}}"
    assert Path(written).parent.as_posix() == upload["with"]["path"]


def test_reports_can_be_switched_off(run):
    _, log, _ = run(SARIF="false", CODECLIMATE="false")
    assert [_format(argv) for argv in log] == ["json", "rdjsonl"]


def test_threshold_flags_reach_every_run(run):
    _, log, _ = run(MIN_SCORE="80", MAX_PER_100="2.5", CONFIG="ci/slopvac.toml")
    expected = ["--config", "ci/slopvac.toml", "--min-score", "80"]
    expected += ["--max-per-100-words", "2.5"]
    for argv in log:
        start = argv.index("--config")
        assert argv[start : start + 6] == expected


@pytest.mark.parametrize(
    ("env", "code"),
    [
        ({"FAKE_EXIT_JSON": "1"}, 1),
        ({"FAKE_EXIT_JSON": "1", "FAIL_ON_FINDINGS": "false"}, 0),
        ({"FAKE_EXIT_RDJSONL": "1"}, 0),
        ({}, 0),
    ],
)
def test_findings_exit_is_the_only_softened_verdict(run, env, code):
    assert run(**env)[0] == code


CRASHES = [
    pytest.param({"EXIT": "2"}, id="exit-2"),
    pytest.param({"EXIT": "3"}, id="exit-3"),
    pytest.param({"EXIT": "70"}, id="exit-70"),
    pytest.param({"SIGNAL": str(int(signal.SIGKILL))}, id="killed-by-signal"),
]


@pytest.mark.parametrize("fail_on_findings", ["true", "false"])
@pytest.mark.parametrize("crash", CRASHES)
@pytest.mark.parametrize("fmt", FORMATS)
def test_an_unexpected_end_fails_from_every_invocation(
    run, fmt, crash, fail_on_findings
):
    env = {f"FAKE_{kind}_{fmt.upper()}": value for kind, value in crash.items()}
    code, log, _ = run(FAIL_ON_FINDINGS=fail_on_findings, **env)
    assert code == 2
    assert [_format(argv) for argv in log] == FORMATS  # the other reports still ran


def test_no_targets_passes_without_running_the_binary(tmp_path):
    paths = tmp_path / "paths"
    paths.write_bytes(b"")
    out = tmp_path / "out"
    code = action.lint(
        {"PATH_LIST": str(paths), "GITHUB_OUTPUT": str(out), "BINARY": "/nonexistent"}
    )
    assert (code, out.read_text(encoding="utf-8")) == (
        0,
        "score=100\nfindings=0\nerrors=0\nwarnings=0\nsuggestions=0\n"
        "passed=true\ndocuments=0\nwords=0\nper-100-words=0\n",
    )


# ---- binary stderr never reaches the job log as a workflow command -----------

# A target path with a newline reaches the binary's stderr verbatim. Expected
# values are worked out by hand from GitHub's workflow-command rules: `::`
# becomes %3A%3A, `%` becomes %25, `##[` is neutralised, a bell is shown as
# \u{7}, and each line stays a line.
HOSTILE_STDERR = (
    "cannot read a.md\n::error::x %0A\n::set-output name=p::1\n##[group]g\a\n"
)
ESCAPED_STDERR = (
    "cannot read a.md\n"
    "%3A%3Aerror%3A%3Ax %250A\n"
    "%3A%3Aset-output name=p%3A%3A1\n"
    "\\u{23}#[group]g\\u{7}\n"
)


VECTORS = json.loads(
    (ROOT / "tests" / "fixtures" / "workflow-escape-vectors.json").read_text(
        encoding="utf-8"
    )
)["workflow_data"]


@pytest.mark.parametrize(
    ("text", "expected"),
    [pytest.param(v["input"], v["expected"], id=v["name"]) for v in VECTORS],
)
def test_the_escaper_agrees_with_slopvac_sanitize_on_the_shared_vectors(text, expected):
    assert workflow_escape.escape_workflow_data(text) == expected
    assert action.escape_workflow_data is workflow_escape.escape_workflow_data


def _assert_no_workflow_command(text):
    assert not [ln for ln in text.splitlines() if ln.lstrip().startswith("::")]


def test_lint_stderr_is_escaped_before_it_reaches_the_job_log(run, capfd):
    run(FAKE_STDERR=HOSTILE_STDERR)
    err = capfd.readouterr().err
    _assert_no_workflow_command(err)
    # one copy per report format: the four runs each emit the same text
    assert err == ESCAPED_STDERR * len(FORMATS)


def test_sync_stderr_is_escaped_before_it_reaches_the_job_log(sync, capfd):
    sync(locked=True, FAKE_STDERR=HOSTILE_STDERR)
    err = capfd.readouterr().err
    _assert_no_workflow_command(err)
    assert err == ESCAPED_STDERR


# Only LF ends a record. NEL, LS, FS and the like stay in their line, shown as
# the visible escape that names them; CRLF loses its CR, a lone CR is escaped.
SEPARATOR_STDERR = "cannot read a\x85b\u2028c\x1cd.md\r\nnext\rline\n"
SEPARATOR_SHOWN = "cannot read a\\u{85}b\\u{2028}c\\u{1c}d.md\nnext%0Dline\n"


def test_lint_stderr_keeps_unicode_separators_in_their_line(run, capfd):
    run(FAKE_STDERR=SEPARATOR_STDERR)
    assert capfd.readouterr().err == SEPARATOR_SHOWN * len(FORMATS)


def test_sync_stderr_keeps_unicode_separators_in_their_line(sync, capfd):
    sync(locked=True, FAKE_STDERR=SEPARATOR_STDERR)
    assert capfd.readouterr().err == SEPARATOR_SHOWN


def test_stderr_that_is_not_utf8_is_shown_not_dropped(sync, capfd):
    sync(locked=True, FAKE_STDERR="bad \udcff byte\n")
    assert capfd.readouterr().err == "bad \ufffd byte\n"


# ---- a binary that escapes its own stderr ------------------------------------

# From 3.0.0-rc.3 the binary escapes its stderr when GITHUB_ACTIONS is set
# (slopvac-8l4.12.62), so the Action passes that stderr through and does not
# escape it a second time. Any other answer to `--version` keeps the relay.
ESCAPING = "slopvac 3.0.0-rc.3"


@pytest.mark.parametrize(
    ("printed", "exit_code", "escapes"),
    [
        ("slopvac 3.0.0-rc.3", 0, True),
        ("slopvac 3.0.0-rc.10", 0, True),  # rc numbers compare as numbers
        ("slopvac 3.0.0", 0, True),  # the final release follows its candidates
        ("slopvac 3.0.1", 0, True),
        ("slopvac 4.0.0-rc.1", 0, True),
        ("Python 3.11.9\nslopvac 3.1.0", 0, True),  # a noise line first
        ("slopvac 3.0.0-rc.2", 0, False),
        ("slopvac 3.0.0-rc.1", 0, False),
        ("slopvac 2.99.0", 0, False),
        ("slopvac 0.0.0", 0, False),  # a build from a checkout
        ("slopvac, version 3.0.0rc3", 0, False),  # the 2.x package format
        ("slopvac 3.0.0-beta.4", 0, False),  # another prerelease form
        ("slopvac 3.0.0-rc.3+local", 0, False),
        ("slopvac 3.0.0-rc.3 extra", 0, False),
        ("tool slopvac 3.0.0", 0, False),
        ("", 0, False),
        ("slopvac 3.0.0-rc.3", 1, False),  # a failed run
    ],
)
def test_only_a_release_that_escapes_its_stderr_passes_the_gate(
    binary, printed, exit_code, escapes
):
    env = {"FAKE_VERSION": printed, "FAKE_EXIT_VERSION": str(exit_code)}
    assert action.escapes_stderr(str(binary), env) is escapes


def test_a_binary_that_does_not_start_fails_the_gate(tmp_path):
    assert action.escapes_stderr(str(tmp_path / "missing"), {}) is False


# What a binary that escapes its own stderr prints for HOSTILE_STDERR.
SELF_ESCAPED = ESCAPED_STDERR


def test_lint_passes_self_escaped_stderr_through_once(run, capfd):
    run(FAKE_VERSION=ESCAPING, FAKE_STDERR=SELF_ESCAPED)
    err = capfd.readouterr().err
    _assert_no_workflow_command(err)
    assert "%2525" not in err
    assert err == SELF_ESCAPED * len(FORMATS)


def test_sync_passes_self_escaped_stderr_through_once(sync, capfd):
    sync(locked=True, FAKE_VERSION=ESCAPING, FAKE_STDERR=SELF_ESCAPED)
    assert capfd.readouterr().err == SELF_ESCAPED


def test_a_binary_that_passes_the_gate_runs_with_github_actions_set(
    run, capfd, monkeypatch
):
    monkeypatch.delenv("GITHUB_ACTIONS", raising=False)
    run(FAKE_VERSION=ESCAPING, FAKE_SHOW_GITHUB_ACTIONS="1")
    assert capfd.readouterr().err == "GITHUB_ACTIONS=true\n" * len(FORMATS)


@pytest.mark.parametrize("version", ["slopvac 3.0.0-rc.2", "", "slopvac 0.0.0"])
def test_an_older_binary_keeps_the_relay(run, capfd, version):
    run(FAKE_VERSION=version, FAKE_STDERR=HOSTILE_STDERR)
    assert capfd.readouterr().err == ESCAPED_STDERR * len(FORMATS)


# A binary that fails the gate but escapes its own stderr, such as a build from a
# checkout (0.0.0), would have its text escaped twice. So the relay tells every
# binary it runs to write raw stderr, and the binary that passes the gate is told
# nothing of the kind, even when the step environment sets it.
@pytest.mark.parametrize("version", ["slopvac 0.0.0", "slopvac 3.0.0-rc.2", ""])
def test_the_relay_asks_the_binary_for_raw_stderr(run, sync, capfd, version):
    run(FAKE_VERSION=version, FAKE_SHOW_RELAYED="1")
    assert capfd.readouterr().err == "SLOPVAC_STDERR_RELAYED=1\n" * len(FORMATS)
    sync(locked=True, FAKE_VERSION=version, FAKE_SHOW_RELAYED="1")
    assert capfd.readouterr().err == "SLOPVAC_STDERR_RELAYED=1\n"


def test_a_binary_that_passes_the_gate_is_not_told_its_stderr_is_relayed(
    run, sync, capfd, monkeypatch
):
    monkeypatch.setenv("SLOPVAC_STDERR_RELAYED", "1")
    run(FAKE_VERSION=ESCAPING, FAKE_SHOW_RELAYED="1", SLOPVAC_STDERR_RELAYED="1")
    assert capfd.readouterr().err == "SLOPVAC_STDERR_RELAYED=\n" * len(FORMATS)
    sync(locked=True, FAKE_VERSION=ESCAPING, FAKE_SHOW_RELAYED="1")
    assert capfd.readouterr().err == "SLOPVAC_STDERR_RELAYED=\n"


# ---- plugins sync ------------------------------------------------------------

# A lockfile the real command accepts offline: schema 3, no entries.
EMPTY_LOCK = "schema_version = 3\nplugins = []\n"


@pytest.fixture
def sync(tmp_path, binary):
    lock = tmp_path / ".slopvac" / "plugins.lock"

    def go(*, locked: bool, **extra):
        if locked:
            lock.parent.mkdir(exist_ok=True)
            lock.write_text(EMPTY_LOCK, encoding="utf-8")
        log = tmp_path / "log"
        log.unlink(missing_ok=True)
        env = {"BINARY": str(binary), "FAKE_LOG": str(log), "LOCKFILE": str(lock)}
        code = action.sync({**env, **extra})
        calls = (
            [json.loads(x) for x in log.read_text(encoding="utf-8").splitlines()]
            if log.exists()
            else []
        )
        return code, calls

    return go


def test_a_lockfile_syncs_packs(sync, binary):
    assert sync(locked=True) == (0, [["plugins", "sync"]])


def test_no_lockfile_means_no_sync(sync):
    assert sync(locked=False) == (0, [])


@pytest.mark.parametrize("status", ["1", "2", "70"])
def test_a_failed_sync_fails_the_action(sync, status):
    assert sync(locked=True, FAKE_EXIT_SYNC=status)[0] == 2


@pytest.fixture
def real_sync(tmp_path, monkeypatch, slopvac_binary):
    """Run the Action's ``sync`` against the real binary in a throwaway project.

    The project has its own config, so the repository's 2.x ``slopvac.toml`` is
    never the nearest one, and the plugin store and state sit under ``tmp_path``.
    The binary path is made absolute before the ``chdir``, so a relative
    ``SLOPVAC_BIN`` cannot resolve against the project.
    """
    binary_path = Path(slopvac_binary).resolve()
    project = tmp_path / "project"
    (project / ".slopvac").mkdir(parents=True)
    (project / "slopvac.toml").write_text("schema_version = 3\n", encoding="utf-8")
    monkeypatch.chdir(project)
    env = {
        "BINARY": str(binary_path),
        "HOME": str(tmp_path / "home"),
        "XDG_DATA_HOME": str(tmp_path / "data"),
        "XDG_STATE_HOME": str(tmp_path / "state"),
        "XDG_CACHE_HOME": str(tmp_path / "cache"),
    }
    for name in ("CI", "LOCKFILE"):
        monkeypatch.delenv(name, raising=False)

    def go(lock_text: str | None, config: str | None = None, **extra: str) -> int:
        if config is not None:
            (project / "slopvac.toml").write_text(config, encoding="utf-8")
        if lock_text is not None:
            (project / ".slopvac" / "plugins.lock").write_text(lock_text, encoding="utf-8")
        return action.sync({**env, **extra})

    return go


def test_real_sync_accepts_a_lockfile_with_no_plugins(real_sync, capfd):
    assert real_sync(EMPTY_LOCK) == 0
    captured = capfd.readouterr()
    assert captured.err == ""
    assert "::error" not in captured.out


def test_real_sync_without_a_lockfile_skips_with_a_notice(real_sync, capfd):
    assert real_sync(None) == 0
    assert capfd.readouterr().out == (
        "::notice title=slopvac::no .slopvac/plugins.lock; skipping plugins sync\n"
    )


# A config that names a plugin the lockfile does not list. Only CI checks the
# config against the lock (policies.md, section 1.4: CI runs from the lockfile).
CONFIG_WITH_PLUGIN = (
    'schema_version = 3\n\n[[plugins]]\nid = "acme-demo"\nsource = "ghcr.io/acme/demo"\n'
)


def test_real_sync_outside_ci_does_not_compare_the_config_with_the_lock(real_sync):
    assert real_sync(EMPTY_LOCK, config=CONFIG_WITH_PLUGIN) == 0


def test_real_sync_under_ci_fails_when_the_config_outgrew_the_lock(real_sync, capfd):
    assert real_sync(EMPTY_LOCK, config=CONFIG_WITH_PLUGIN, CI="true") == 2
    captured = capfd.readouterr()
    assert captured.err.startswith("error[lock-mismatch]:")
    assert captured.out == "::error title=slopvac::plugins sync failed (status 2)\n"


def test_real_sync_fails_the_action_on_a_lockfile_the_command_refuses(real_sync, capfd):
    assert real_sync("not a lockfile") == 2
    captured = capfd.readouterr()
    assert captured.err.startswith("error[plugins-lock-invalid]:")
    assert captured.out == "::error title=slopvac::plugins sync failed (status 2)\n"


def _steps():
    return yaml.safe_load(ACTION.read_text(encoding="utf-8"))["runs"]["steps"]


def test_sync_is_a_named_step_before_the_lint_step():
    names = [step["name"] for step in _steps()]
    assert names.index("Sync plugins") < names.index("Lint")
    sync_step = _steps()[names.index("Sync plugins")]
    assert sync_step["run"].endswith('action_v3.py" sync')
    assert "continue-on-error" not in sync_step


# ---- reviewdog ---------------------------------------------------------------

RD_FAKE = """#!/usr/bin/env python3
import json, os, sys
reporter = [a for a in sys.argv if a.startswith("-reporter=")][0].split("=", 1)[1]
with open(os.environ["RD_LOG"], "a") as log:
    log.write(json.dumps({"argv": sys.argv[1:], "stdin": sys.stdin.read()}) + "\\n")
sys.exit(1 if reporter in os.environ.get("RD_FAIL", "").split(",") else 0)
"""


@pytest.fixture
def report(tmp_path):
    reviewdog = tmp_path / "reviewdog"
    reviewdog.write_text(RD_FAKE, encoding="utf-8")
    reviewdog.chmod(reviewdog.stat().st_mode | stat.S_IXUSR)
    rdjsonl = tmp_path / "slopvac.rdjsonl"
    rdjsonl.write_text('{"message": "m"}\n', encoding="utf-8")
    log = tmp_path / "rd.log"

    def go(env, **extra):
        log.unlink(missing_ok=True)
        base = {
            "REVIEWDOG": str(reviewdog),
            "RDJSONL": str(rdjsonl),
            "RD_LOG": str(log),
        }
        code = action.report({**env, **base, **extra})
        calls = (
            [json.loads(x) for x in log.read_text(encoding="utf-8").splitlines()]
            if log.exists()
            else []
        )
        return (
            code,
            [
                next(a for a in c["argv"] if a.startswith("-reporter="))[10:]
                for c in calls
            ],
            calls,
        )

    return go


@pytest.mark.parametrize(
    ("env", "fail", "attempts"),
    [
        pytest.param(PR, "", ["github-pr-review"], id="writable-same-repo"),
        pytest.param(
            PR,
            "github-pr-review",
            ["github-pr-review", "github-pr-annotations"],
            id="read-only-same-repo",
        ),
        pytest.param(FORK, "", ["github-pr-annotations"], id="fork"),
        pytest.param(
            FORK, "github-pr-annotations", ["github-pr-annotations"], id="fork-failing"
        ),
        pytest.param(PUSH, "", ["github-check"], id="push"),
        pytest.param(
            PR,
            "github-pr-review,github-pr-annotations",
            ["github-pr-review", "github-pr-annotations"],
            id="both-fail",
        ),
        pytest.param({**PR, "REPORTER": "none"}, "", [], id="none"),
    ],
)
def test_reporter_attempts_never_gate(report, env, fail, attempts):
    code, seen, _ = report(env, RD_FAIL=fail)
    assert (code, seen) == (0, attempts)


def test_reviewdog_reads_the_rdjsonl_report(report):
    _, _, calls = report(PR)
    assert calls[0]["argv"][0] == "-f=rdjsonl"
    assert calls[0]["stdin"] == '{"message": "m"}\n'


def test_a_missing_reviewdog_only_warns(report, capsys):
    code, _, _ = report(PR, REVIEWDOG="/nonexistent/reviewdog")
    assert code == 0
    assert "::warning" in capsys.readouterr().out


def test_the_fallback_is_logged(report, capsys):
    report(PR, RD_FAIL="github-pr-review")
    assert "falling back to github-pr-annotations" in capsys.readouterr().out


def test_a_missing_report_file_only_warns(report):
    code, seen, _ = report(PR, RDJSONL="/nonexistent.rdjsonl")
    assert (code, seen) == (0, [])


def test_reviewdog_install_failure_does_not_fail_the_action():
    install = next(s for s in _steps() if s["name"] == "Install reviewdog")
    assert install["continue-on-error"] is True


# ---- the real binary: reports are contract-valid and reach their consumers ----


@pytest.fixture
def real_run(slop_project, slopvac_binary, tmp_path, monkeypatch):
    """Run ``action.lint`` with the real binary on documents of ``slop_project``."""
    monkeypatch.chdir(slop_project)
    workspace = tmp_path / "ws"
    workspace.mkdir()

    def go(*documents, **extra):
        paths = tmp_path / "paths"
        paths.write_bytes("".join(f"{d}\0" for d in documents).encode())
        github_output = tmp_path / "out"
        github_output.unlink(missing_ok=True)
        env = {
            "BINARY": str(slopvac_binary),
            "PATH_LIST": str(paths),
            "RUNNER_TEMP": str(tmp_path),
            "GITHUB_WORKSPACE": str(workspace),
            "GITHUB_OUTPUT": str(github_output),
            **extra,
        }
        code = action.lint(env)
        outputs = dict(
            line.split("=", 1)
            for line in github_output.read_text(encoding="utf-8").splitlines()
        )
        return code, outputs

    cast(Any, go).workspace = workspace
    return go


@pytest.fixture
def reports(real_run):
    code, outputs = real_run("slop.md")
    assert code == 1
    return outputs, {
        fmt: Path(outputs[f"{fmt}-file"]).read_text(encoding="utf-8") for fmt in FORMATS
    }


def test_a_sloppy_document_fails_the_gate_with_the_json_summary(reports):
    outputs, texts = reports
    summary = json.loads(texts["json"])["summary"]
    assert summary["passed"] is False
    assert summary["findings"] == int(outputs["findings"]) > 0
    assert outputs["passed"] == "false"


@pytest.mark.parametrize("document", ["slop.md", "clean.md"])
def test_the_action_forwards_the_score_of_the_json_summary(real_run, document):
    _, outputs = real_run(document, FAIL_ON_FINDINGS="false")
    report = json.loads(Path(outputs["json-file"]).read_text(encoding="utf-8"))
    assert float(outputs["score"]) == report["summary"]["score"]


@pytest.mark.parametrize(
    ("document", "env", "gate_passed", "expected"),
    [
        pytest.param(
            "clean.md",
            lambda ws: {"SARIF_FILE": str(ws / "blocked")},
            True,
            (action.INCOMPLETE, "false"),
            id="renderer-failure",
        ),
        pytest.param(
            "clean.md",
            lambda ws: {"REPORT_JSON": str(ws / "blocked")},
            None,
            (action.INCOMPLETE, "false"),
            id="no-json-report",
        ),
        pytest.param(
            "clean.md", lambda ws: {}, True, (action.OK, "true"), id="clean-run"
        ),
        pytest.param(
            "slop.md",
            lambda ws: {"FAIL_ON_FINDINGS": "false"},
            False,
            (action.OK, "false"),
            id="findings-not-failing",
        ),
    ],
)
def test_passed_is_true_only_for_a_complete_run_that_met_every_threshold(
    real_run, document, env, gate_passed, expected
):
    # A directory at a report destination: the binary cannot save that report and exits 2.
    (real_run.workspace / "blocked").mkdir()
    code, outputs = real_run(document, **env(real_run.workspace))
    report = outputs.get("json-file")
    gate = json.loads(Path(report).read_text(encoding="utf-8")) if report else None
    assert (gate["summary"]["passed"] if gate else None) is gate_passed
    assert (code, outputs.get("passed")) == expected


def test_every_format_reports_the_same_number_of_findings(reports):
    outputs, texts = reports
    (run_,) = json.loads(texts["sarif"])["runs"]
    counts = {
        "json": int(outputs["findings"]),
        "rdjsonl": len(texts["rdjsonl"].splitlines()),
        "sarif": len(run_["results"]),
        "codeclimate": len(json.loads(texts["codeclimate"])),
    }
    assert set(counts.values()) == {counts["json"]}


def test_the_json_report_matches_the_lint_report_schema(reports):
    schemas = [json.loads(p.read_text("utf-8")) for p in SCHEMAS.glob("*.schema.json")]
    registry = Registry().with_resources(
        [(s["$id"], Resource.from_contents(s)) for s in schemas]
    )
    schema = json.loads((SCHEMAS / "lint-report.schema.json").read_text("utf-8"))
    errors = list(
        Draft202012Validator(schema, registry=registry).iter_errors(
            json.loads(reports[1]["json"])
        )
    )
    assert errors == []


# "This groundbreaking solution ...": the promotional phrase spans columns 6-29
# of line 1 of the sloppy fixture, counted by hand from the text.
PROMOTION_RANGE = {"start": {"line": 1, "column": 6}, "end": {"line": 1, "column": 29}}


def test_the_rdjsonl_report_is_what_reviewdog_reads(reports):
    diagnostics = [json.loads(line) for line in reports[1]["rdjsonl"].splitlines()]
    assert diagnostics
    for diagnostic in diagnostics:
        assert diagnostic["source"] == {"name": "slopvac"}
        assert diagnostic["severity"] in {"ERROR", "WARNING", "INFO"}
        assert diagnostic["location"]["path"] == "slop.md"
        assert diagnostic["message"] and diagnostic["code"]["value"]
    promoted = next(
        d for d in diagnostics if d["code"]["value"].startswith("core:prose-promotion.")
    )
    assert promoted["location"]["range"] == PROMOTION_RANGE


def test_the_sarif_report_is_what_code_scanning_reads(reports):
    sarif = json.loads(reports[1]["sarif"])
    assert sarif["version"] == "2.1.0"
    (run_,) = sarif["runs"]
    assert run_["tool"]["driver"]["name"] == "slopvac"
    promoted = next(
        r for r in run_["results"] if r["ruleId"].startswith("core:prose-promotion.")
    )
    assert promoted["locations"][0]["physicalLocation"] == {
        "artifactLocation": {"uri": "slop.md"},
        "region": {"startLine": 1, "startColumn": 6, "endLine": 1, "endColumn": 29},
    }


def test_the_codeclimate_report_is_an_issue_array(reports):
    issues = json.loads(reports[1]["codeclimate"])
    assert issues
    for issue in issues:
        assert issue["type"] == "issue"
        assert issue["location"]["path"] == "slop.md"
        assert re.fullmatch(r"[0-9a-f]{16}", issue["fingerprint"])


@pytest.mark.parametrize(
    ("env", "reporters"),
    [
        pytest.param(PR, ["github-pr-review"], id="same-repo"),
        pytest.param(FORK, ["github-pr-annotations"], id="fork"),
    ],
)
def test_reviewdog_receives_the_real_rdjsonl_on_same_repo_and_fork_prs(
    report, reports, env, reporters
):
    rdjsonl = reports[1]["rdjsonl"]
    _, seen, calls = report(env, RDJSONL=reports[0]["rdjsonl-file"])
    assert seen == reporters
    assert calls[0]["stdin"] == rdjsonl


def _step(name):
    return next(s for s in _steps() if s["name"] == name)


def test_sarif_upload_reads_the_lint_output_with_the_category():
    upload = _step("Upload SARIF to code scanning")
    assert upload["with"] == {
        "sarif_file": "${{ steps.lint.outputs.sarif-file }}",
        "category": "${{ inputs.sarif-category }}",
    }


def test_codeclimate_artifact_reads_the_lint_output():
    upload = _step("Upload the Code Climate report")
    assert upload["with"]["path"] == "${{ steps.lint.outputs.codeclimate-file }}"


def test_reviewdog_reads_the_lint_rdjsonl_output():
    assert (
        _step("Report with reviewdog")["env"]["RDJSONL"]
        == "${{ steps.lint.outputs.rdjsonl-file }}"
    )


def test_expressions_reach_scripts_only_through_env_and_actions_are_pinned():
    for step in _steps():
        assert "${{" not in step.get("run", ""), step["name"]
        if "uses" in step and not step["uses"].startswith("./"):
            assert re.search(r"@[0-9a-f]{40}$", step["uses"]), step["uses"]


GUIDANCE = "set `version: 3.0.0`"


def _run_version_check(tmp_path, printed, exit_code=0, noise=""):
    """Run the "Check the slopvac version" step against a fake binary.

    ``printed`` goes to stdout and ``noise`` to stderr.
    """
    fake = tmp_path / "slopvac"
    fake.write_text(
        f"#!/bin/sh\ncat <<'EOF_OUT'\n{printed}\nEOF_OUT\n"
        f"cat >&2 <<'EOF_ERR'\n{noise}\nEOF_ERR\nexit {exit_code}\n",
        encoding="utf-8",
    )
    fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
    step = _step("Check the slopvac version")
    assert step["shell"] == "bash"
    return subprocess.run(
        ["bash", "-c", step["run"]],
        env={"PATH": os.environ["PATH"], "BINARY": str(fake)},
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize(
    ("printed", "noise"),
    [
        ("slopvac 3.0.0-rc.1", ""),  # the Rust CLI (clap), semver prerelease
        ("slopvac 3.0.0", ""),
        ("slopvac 3.1.0", ""),
        ("slopvac 10.0.2", ""),
        ("slopvac, version 3.0.0rc1", ""),  # click's format, PEP 440 prerelease
        ("slopvac, version 3.2.0", ""),
        ("slopvac 3.0.0", "Python 2.7.18 warning: something"),  # stderr is ignored
        ("Python 3.11.9\nslopvac 3.0.0", ""),  # a noise line before the version line
    ],
)
def test_version_check_accepts_3_or_later(tmp_path, printed, noise):
    result = _run_version_check(tmp_path, printed, noise=noise)
    assert result.returncode == 0, result.stdout


@pytest.mark.parametrize(
    ("printed", "noise", "found"),
    [
        ("slopvac, version 2.18.1", "", "2.18.1"),  # click's format, the 2.x package
        ("slopvac 0.9.4", "", "0.9.4"),
        ("Python 3.11.9\nslopvac, version 2.18.1", "", "2.18.1"),
        ("2026.11.20\nslopvac, version 2.18.1", "", "2.18.1"),
        ("slopvac, version 2.18.1", "Python 3.11.9", "2.18.1"),
    ],
)
def test_version_check_refuses_older_than_3(tmp_path, printed, noise, found):
    result = _run_version_check(tmp_path, printed, noise=noise)
    assert result.returncode != 0
    assert result.stdout.startswith("::error::")
    assert f"slopvac {found} is older than 3.0" in result.stdout
    assert GUIDANCE in result.stdout


@pytest.mark.parametrize(
    ("printed", "noise", "code"),
    [
        ("garbage", "", 0),
        ("", "", 0),
        ("slopvac 3.0.0", "", 1),
        ("v3", "", 0),
        ("Python 3.11.9", "", 0),  # a version that is not slopvac's
        ("2026.11.20", "", 0),  # a date
        ("", "slopvac 3.0.0", 0),  # the version only on stderr
        ("tool slopvac 3.0.0", "", 0),  # the slopvac line is not anchored
        ("slopvac 3.0.0 extra words", "", 0),
    ],
)
def test_version_check_fails_closed_on_unreadable_output(
    tmp_path, printed, noise, code
):
    result = _run_version_check(tmp_path, printed, exit_code=code, noise=noise)
    assert result.returncode != 0
    assert result.stdout.startswith("::error::")
    assert GUIDANCE in result.stdout


def test_version_check_never_echoes_binary_output_into_the_annotation(tmp_path):
    result = _run_version_check(tmp_path, "::set-output name=x::y %0A")
    assert "set-output" not in result.stdout


def test_version_check_sits_between_install_and_the_first_use_of_the_binary():
    steps = _steps()
    names = [s["name"] for s in steps]
    check = names.index("Check the slopvac version")
    install = names.index("Install slopvac")
    first_use = next(
        i
        for i, s in enumerate(steps)
        if "BINARY" in s.get("env", {}) and s["name"] != "Check the slopvac version"
    )
    assert install < check < first_use
    assert steps[check]["if"] == steps[install]["if"]


def test_input_paths_keep_a_quoted_path_with_spaces_whole():
    assert action.parse_input_paths('README.md "docs/release notes.md"') == [
        "README.md",
        "docs/release notes.md",
    ]


def test_changed_only_without_pull_request_base_fails_closed(tmp_path, capsys):
    env = {"CHANGED_ONLY": "true", "INPUT_PATHS": ".", "RUNNER_TEMP": str(tmp_path)}
    assert action.resolve_targets(env) == 1
    assert "requires" in capsys.readouterr().out
    assert not (tmp_path / "slopvac-paths").exists()


def test_changed_only_resolves_exact_base_and_prose_paths(tmp_path):
    env = {
        "CHANGED_ONLY": "true",
        "INPUT_PATHS": "ignored.md",
        "BASE_SHA": "abc123",
        "RUNNER_TEMP": str(tmp_path),
    }
    calls: list[list[str]] = []

    def fake_run(command, **kwargs):
        calls.append(command)
        if command[:3] == ["git", "cat-file", "-e"]:
            return CompletedProcess(command, 0, stdout="", stderr="")
        if command[:2] == ["git", "rev-parse"]:  # HEAD is not a merge
            return CompletedProcess(command, 1, stdout=b"", stderr=b"")
        return CompletedProcess(
            command, 0, stdout=b"docs/release notes.md\0", stderr=b""
        )

    with patch("action_v3.subprocess.run", side_effect=fake_run):
        assert action.resolve_targets(env) == 0

    assert calls[0] == ["git", "cat-file", "-e", "abc123^{commit}"]
    assert "abc123...HEAD" in calls[-1]
    assert "--" in calls[-1]
    assert action._read_paths(tmp_path / "slopvac-paths") == ["docs/release notes.md"]


def test_changed_only_missing_merge_base_fails_closed(tmp_path, capsys):
    env = {
        "CHANGED_ONLY": "true",
        "INPUT_PATHS": ".",
        "BASE_SHA": "missing",
        "RUNNER_TEMP": str(tmp_path),
    }

    def missing_base(command, **kwargs):
        return CompletedProcess(command, 128, stdout=b"", stderr=b"missing object")

    with patch("action_v3.subprocess.run", side_effect=missing_base):
        assert action.resolve_targets(env) == 1
    assert "merge base" in capsys.readouterr().out


def _git(repo, *args):
    # Isolated from the user's git configuration: no signer, hooks or aliases.
    home = Path(repo).parent / "git-home"
    done = subprocess.run(
        [
            "git",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
            str(repo),
            *args,
        ],
        check=True,
        capture_output=True,
        text=True,
        env={
            **os.environ,
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "HOME": str(home),
            "GIT_AUTHOR_NAME": "t",
            "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t",
            "GIT_COMMITTER_EMAIL": "t@example.com",
        },
    )
    return done.stdout.strip()


def _commit(repo, name, text):
    (repo / name).write_text(text, encoding="utf-8")
    _git(repo, "add", name)
    _git(repo, "commit", "-q", "-m", f"add {name}")
    return _git(repo, "rev-parse", "HEAD")


def _pull_request_checkout(tmp_path):
    """A repo shaped like a `pull_request` checkout of a PR with a stale base.

    ``stale`` is the base sha the event carries. Main moved on by one commit
    (``main.md``) after the PR branched. ``merge_ref`` merges the PR into that
    newer main (what GitHub checks out by default); ``pr_head`` is the PR tip.
    ``origin`` is the repo itself, so ``git fetch origin main`` works offline.
    """
    repo = tmp_path / "repo"
    repo.mkdir()
    _git(repo, "init", "-q", "-b", "main")
    _git(repo, "remote", "add", "origin", str(repo))
    stale = _commit(repo, "base.md", "base\n")
    _git(repo, "checkout", "-q", "-b", "pr")
    pr_head = _commit(repo, "pr.md", "pr\n")
    _git(repo, "checkout", "-q", "main")
    _commit(repo, "main.md", "newer on main\n")
    _git(repo, "checkout", "-q", "--detach", "main")
    _git(repo, "merge", "-q", "--no-ff", "-m", "merge ref", "pr")
    merge_ref = _git(repo, "rev-parse", "HEAD")
    return repo, stale, pr_head, merge_ref


def _changed(tmp_path, repo, stale, *, environ=None, **extra):
    env = {
        "CHANGED_ONLY": "true",
        "BASE_SHA": stale,
        "BASE_REF": "main",
        "RUNNER_TEMP": str(tmp_path),
        **extra,
    }
    with pytest.MonkeyPatch.context() as isolated:
        _isolate_git(isolated, tmp_path)
        for key, value in (environ or {}).items():
            isolated.setenv(key, value)
        code = action.resolve_targets(env)
    return code, action._read_paths(tmp_path / "slopvac-paths") if code == 0 else None


def test_changed_only_on_the_default_merge_ref_ignores_newer_base_changes(
    tmp_path, monkeypatch
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    monkeypatch.chdir(repo)
    got = _changed(
        tmp_path,
        repo,
        stale,
        GITHUB_SHA=merge_ref,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request",
    )
    assert got == (0, ["pr.md"])


def test_changed_only_on_a_pr_head_that_merged_the_base_keeps_the_prs_files(
    tmp_path, monkeypatch
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    # The author merged main into the PR branch; the workflow checks out that head.
    _git(repo, "checkout", "-q", "pr")
    _git(repo, "merge", "-q", "--no-ff", "-m", "merge main", "main")
    _git(repo, "checkout", "-q", "--detach", "pr")
    head = _git(repo, "rev-parse", "HEAD")
    monkeypatch.chdir(repo)
    got = _changed(tmp_path, repo, stale, GITHUB_SHA=merge_ref, PR_HEAD_SHA=head)
    assert got == (0, ["pr.md"])


def test_changed_only_on_a_non_merge_pr_head_lists_the_prs_files(
    tmp_path, monkeypatch
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    _git(repo, "checkout", "-q", "--detach", "pr")
    monkeypatch.chdir(repo)
    got = _changed(tmp_path, repo, stale, GITHUB_SHA=merge_ref, PR_HEAD_SHA=pr_head)
    assert got == (0, ["pr.md"])


def _target_event_checkout(tmp_path):
    """A repo shaped like a `pull_request_target` run for a PR branched from ``stale``.

    GITHUB_SHA is the base branch tip, not a merge commit. ``main`` moved on
    by one commit (``main.md``) after the PR branched.
    """
    repo, stale, pr_head, _merge_ref = _pull_request_checkout(tmp_path)
    tip = _git(repo, "rev-parse", "main")
    return repo, stale, pr_head, tip


def test_a_base_only_checkout_under_pull_request_target_is_refused(
    tmp_path, monkeypatch, capsys
):
    repo, stale, pr_head, tip = _target_event_checkout(tmp_path)
    # The default checkout of this event: the base tip, without the PR commits.
    _git(repo, "checkout", "-q", "--detach", "main")
    _git(repo, "branch", "-q", "-D", "pr")
    _git(repo, "reflog", "expire", "--expire=now", "--all")
    _git(repo, "gc", "-q", "--prune=now")
    monkeypatch.chdir(repo)
    got = _changed(
        tmp_path,
        repo,
        stale,
        GITHUB_SHA=tip,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got == (1, None)
    out = capsys.readouterr().out
    assert out.startswith("::error ")
    assert "does not contain the pull request head" in out
    assert "Pull requests from forks" in out
    assert "\n" not in out.strip()


def test_a_head_checkout_under_pull_request_target_lists_the_prs_files(
    tmp_path, monkeypatch
):
    repo, _stale, pr_head, _tip = _target_event_checkout(tmp_path)
    # The base branch advances again; the author merges its tip into the PR.
    # GitHub sets GITHUB_SHA to that tip and the event base sha to it as well,
    # so the tip's first parent (the old range) lies before a base-only file.
    _git(repo, "checkout", "-q", "main")
    tip = _commit(repo, "later.md", "base only\n")
    _git(repo, "checkout", "-q", "--detach", "pr")
    _git(repo, "merge", "-q", "--no-ff", "-m", "merge main", tip)
    head = _git(repo, "rev-parse", "HEAD")
    monkeypatch.chdir(repo)
    got = _changed(
        tmp_path,
        repo,
        tip,
        GITHUB_SHA=tip,
        PR_HEAD_SHA=head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got == (0, ["pr.md"])


def _isolate_git(monkeypatch, tmp_path):
    """Run the Action under test without ambient git settings or lazy-fetch opt-out."""
    home = tmp_path / "action-home"
    home.mkdir(exist_ok=True)
    monkeypatch.delenv("GIT_NO_LAZY_FETCH", raising=False)
    monkeypatch.delenv("GIT_CONFIG", raising=False)
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "/dev/null")
    monkeypatch.setenv("GIT_CONFIG_NOSYSTEM", "1")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("GIT_ALLOW_PROTOCOL", "file")


def _partial_clone_missing_head(tmp_path):
    """A blob-less clone whose promisor remote alone holds the PR head."""
    origin = tmp_path / "origin.git"
    work = tmp_path / "work"
    work.mkdir()
    _git(work, "init", "-q", "-b", "main")
    base = _commit(work, "base.md", "base\n")
    _git(tmp_path, "init", "-q", "--bare", str(origin))
    _git(origin, "config", "uploadpack.allowFilter", "true")
    _git(origin, "config", "uploadpack.allowAnySHA1InWant", "true")
    _git(work, "push", "-q", str(origin), "main")
    clone = tmp_path / "clone"
    _git(tmp_path, "clone", "-q", "--filter=blob:none", f"file://{origin}", str(clone))
    # The PR head exists only on the promisor remote.
    _git(work, "checkout", "-q", "-b", "pr")
    pr_head = _commit(work, "pr.md", "pr\n")
    _git(work, "push", "-q", str(origin), "pr")
    return clone, base, pr_head


def _fetch_events(trace):
    events = [json.loads(line) for line in trace.read_text().splitlines()]
    return [
        e
        for e in events
        if e.get("event") == "child_start" and "fetch" in e.get("argv", [])
    ]


def test_the_ancestry_probe_never_fetches_a_head_missing_from_a_partial_clone(
    tmp_path, monkeypatch, capsys
):
    monkeypatch.setattr(action, "_git_version_text", lambda: "git version 2.45.0")
    clone, base, pr_head = _partial_clone_missing_head(tmp_path)
    trace = tmp_path / "trace2.json"
    monkeypatch.setenv("GIT_TRACE2_EVENT", str(trace))
    monkeypatch.chdir(clone)
    got = _changed(
        tmp_path,
        clone,
        base,
        GITHUB_SHA=base,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got == (1, None)
    assert "does not contain the pull request head" in capsys.readouterr().out
    assert _fetch_events(trace) == []
    absent = subprocess.run(
        ["git", "--no-lazy-fetch", "cat-file", "-e", f"{pr_head}^{{commit}}"],
        check=False,
    )
    assert absent.returncode != 0


@pytest.mark.parametrize(
    "version", ["git version 2.44.0", "git version 2.30.2", "", "garbage"]
)
def test_a_partial_clone_on_git_older_than_2_45_is_refused_before_any_lookup(
    tmp_path, monkeypatch, capsys, version
):
    monkeypatch.setattr(action, "_git_version_text", lambda: version)
    clone, base, pr_head = _partial_clone_missing_head(tmp_path)
    trace = tmp_path / "trace2.json"
    monkeypatch.setenv("GIT_TRACE2_EVENT", str(trace))
    monkeypatch.chdir(clone)
    got = _changed(
        tmp_path,
        clone,
        base,
        GITHUB_SHA=base,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got == (1, None)
    out = capsys.readouterr().out
    assert out.startswith("::error ")
    assert "Git 2.45 or later" in out
    assert "\n" not in out.strip()
    assert _fetch_events(trace) == []
    assert "cat-file" not in trace.read_text()


def _config_text(clone):
    return (clone / ".git" / "config").read_text(encoding="utf-8")


def _clear_partial_keys(clone):
    for key in (
        "remote.origin.promisor",
        "remote.origin.partialclonefilter",
        "extensions.partialclone",
    ):
        try:
            _git(clone, "config", "--unset-all", key)
        except subprocess.CalledProcessError as err:
            assert err.returncode == 5  # the key was not set


def _set_partial_keys(clone, how):
    if how == "real":
        return
    _clear_partial_keys(clone)
    if how == "filter-only":
        _git(clone, "config", "remote.origin.partialclonefilter", "blob:none")
    elif how == "bare-key":
        path = clone / ".git" / "config"
        path.write_text(_config_text(clone) + '[remote "origin"]\n\tpromisor\n')
    elif how == "unreadable-config":
        path = clone / ".git" / "config"
        path.write_text(_config_text(clone) + "[remote\n")
    else:
        _git(clone, "config", "remote.origin.promisor", how)


OLD_GIT_PARTIAL_CASES = [
    pytest.param("yes", {}, id="promisor-yes"),
    pytest.param("on", {}, id="promisor-on"),
    pytest.param("1", {}, id="promisor-1"),
    pytest.param("bare-key", {}, id="promisor-bare-key"),
    pytest.param("false", {}, id="promisor-false-accepted-limit"),
    pytest.param("filter-only", {}, id="partialclonefilter-only"),
    pytest.param("real", {"GIT_CONFIG": "EMPTY"}, id="git-config-env-redirect"),
    pytest.param("unreadable-config", {}, id="config-read-fails"),
]


@pytest.mark.parametrize(("how", "environ"), OLD_GIT_PARTIAL_CASES)
def test_any_partial_clone_key_on_git_2_44_is_refused_before_any_lookup(
    tmp_path, monkeypatch, capsys, how, environ
):
    monkeypatch.setattr(action, "_git_version_text", lambda: "git version 2.44.0")
    clone, base, pr_head = _partial_clone_missing_head(tmp_path)
    _set_partial_keys(clone, how)
    environ = {
        key: str(tmp_path / "empty-config") if value == "EMPTY" else value
        for key, value in environ.items()
    }
    if "GIT_CONFIG" in environ:
        (tmp_path / "empty-config").write_text("")
    trace = tmp_path / "trace2.json"
    environ["GIT_TRACE2_EVENT"] = str(trace)
    monkeypatch.chdir(clone)
    got = _changed(
        tmp_path,
        clone,
        base,
        environ=environ,
        GITHUB_SHA=base,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got == (1, None)
    out = capsys.readouterr().out
    assert out.startswith("::error ")
    assert "Git 2.45 or later" in out
    assert "cat-file" not in (trace.read_text() if trace.exists() else "")
    assert _fetch_events(trace) == [] if trace.exists() else True


def test_a_mixed_case_partial_clone_key_is_found(tmp_path, monkeypatch):
    clone, _base, _head = _partial_clone_missing_head(tmp_path)
    _clear_partial_keys(clone)
    path = clone / ".git" / "config"
    path.write_text(_config_text(clone) + '[Remote "origin"]\n\tPromisor = yes\n')
    monkeypatch.chdir(clone)
    assert action._is_partial_clone() is True


def test_a_clone_without_any_partial_key_is_not_partial(tmp_path, monkeypatch):
    repo, *_ = _pull_request_checkout(tmp_path)
    monkeypatch.chdir(repo)
    assert action._is_partial_clone() is False


def test_a_full_clone_probes_the_head_even_on_old_git(tmp_path, monkeypatch):
    monkeypatch.setattr(action, "_git_version_text", lambda: "git version 2.30.2")
    repo, _stale, pr_head, tip = _target_event_checkout(tmp_path)
    _git(repo, "checkout", "-q", "--detach", "pr")
    monkeypatch.chdir(repo)
    got = _changed(
        tmp_path,
        repo,
        tip,
        GITHUB_SHA=tip,
        PR_HEAD_SHA=pr_head,
        GITHUB_EVENT_NAME="pull_request_target",
    )
    assert got[0] == 0


@pytest.mark.parametrize(
    ("text", "parsed"),
    [
        ("git version 2.45.1.windows.1", (2, 45)),
        ("git version 2.39.5 (Apple Git-154)", (2, 39)),
        ("git version 10.0.0", (10, 0)),
        ("nonsense", (0, 0)),
    ],
)
def test_git_version_parsing(text, parsed):
    assert action._git_version(text) == parsed


def _bare_origin(tmp_path, repo, merge_ref):
    """A bare mirror of ``repo`` that serves ``merge_ref`` by SHA, like GitHub."""
    _git(repo, "update-ref", "refs/pull/1/merge", merge_ref)
    bare = tmp_path / "origin.git"
    _git(tmp_path, "clone", "-q", "--mirror", str(repo), str(bare))
    _git(bare, "config", "uploadpack.allowAnySHA1InWant", "true")
    return bare


def test_changed_only_fetches_a_missing_merge_commit_by_sha(tmp_path, monkeypatch):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    _git(repo, "checkout", "-q", "pr")
    _git(repo, "merge", "-q", "--no-ff", "-m", "merge main", "main")
    head = _git(repo, "rev-parse", "HEAD")
    bare = _bare_origin(tmp_path, repo, merge_ref)
    work = tmp_path / "work"
    _git(tmp_path, "clone", "-q", "--single-branch", "-b", "pr", f"file://{bare}", str(work))
    probe = subprocess.run(
        ["git", "-C", str(work), "cat-file", "-e", f"{merge_ref}^{{commit}}"],
        check=False,
    )
    assert probe.returncode != 0
    monkeypatch.chdir(work)
    got = _changed(tmp_path, work, stale, GITHUB_SHA=merge_ref, PR_HEAD_SHA=head)
    assert got == (0, ["pr.md"])


def test_changed_only_uses_the_snapshot_after_the_base_moved_past_the_head(
    tmp_path, monkeypatch
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    _git(repo, "checkout", "-q", "main")
    _git(repo, "merge", "-q", "--no-ff", "-m", "land the pr", "pr")
    _git(repo, "checkout", "-q", "--detach", pr_head)
    monkeypatch.chdir(repo)
    got = _changed(tmp_path, repo, stale, GITHUB_SHA=merge_ref, PR_HEAD_SHA=pr_head)
    assert got == (0, ["pr.md"])


def test_changed_only_fails_when_the_merge_commit_cannot_be_fetched(
    tmp_path, monkeypatch, capsys
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    _git(repo, "checkout", "-q", "--detach", "pr")
    _git(repo, "update-ref", "-d", "refs/heads/main")
    _git(repo, "reflog", "expire", "--expire=now", "--all")
    _git(repo, "gc", "-q", "--prune=now")
    _git(repo, "remote", "set-url", "origin", str(tmp_path / "no-such-origin"))
    monkeypatch.chdir(repo)
    got = _changed(tmp_path, repo, stale, GITHUB_SHA=merge_ref, PR_HEAD_SHA=pr_head)
    assert got == (1, None)
    assert "fetch-depth: 0" in capsys.readouterr().out


def test_changed_only_on_a_push_event_diffs_against_the_base_sha(
    tmp_path, monkeypatch
):
    repo, stale, pr_head, merge_ref = _pull_request_checkout(tmp_path)
    _git(repo, "checkout", "-q", "--detach", "pr")
    monkeypatch.chdir(repo)
    got = _changed(tmp_path, repo, stale, GITHUB_SHA=pr_head)
    assert got == (0, ["pr.md"])


def test_an_incomplete_lint_shows_the_binary_reason_in_the_job_log(
    tmp_path, monkeypatch, slopvac_binary, capfd
):
    project = tmp_path / "project"
    project.mkdir()
    (project / "slopvac.toml").write_text(
        'schema_version = 3\nprofile = "nope"\n', encoding="utf-8"
    )
    (project / "a.md").write_text("hello\n", encoding="utf-8")
    paths = tmp_path / "paths"
    paths.write_bytes(b"a.md\0")
    monkeypatch.chdir(project)
    env = {
        "BINARY": str(slopvac_binary),
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_WORKSPACE": str(project),
        "GITHUB_OUTPUT": str(tmp_path / "out"),
    }
    assert action.lint(env) == action.INCOMPLETE
    captured = capfd.readouterr()
    assert "config-invalid-value" in captured.err
    assert "`nope` is not an accepted value" in captured.err
    assert "::error title=slopvac::json run ended abnormally (status 2)" in captured.out


# (file name, the line the log must show). Worked out from the workflow-command
# grammar: the runner acts on `::` and `##[` anywhere in a line, so both must go,
# along with `%`, CR and LF, which would otherwise end or forge a command.
HOSTILE_NAMES = [
    ("a.md\n::error::forged.md", "a.md%0A%3A%3Aerror%3A%3Aforged.md"),
    ("a.md\r::add-mask::secret.md", "a.md%0D%3A%3Aadd-mask%3A%3Asecret.md"),
    ("::stop-commands::tok.md", "%3A%3Astop-commands%3A%3Atok.md"),
    ("mid::dle.md", "mid%3A%3Adle.md"),
    ("##[add-mask]x.md", "\\u{23}#[add-mask]x.md"),
    ("100%0A.md", "100%250A.md"),
    ("a\rb.md", "a%0Db.md"),
    ("a\nb.md", "a%0Ab.md"),
    ("bell\x07esc\x1b.md", "bell\\u{7}esc\\u{1b}.md"),
]


def _changed_file(name):
    def fake_run(command, **kwargs):
        if command[:3] == ["git", "cat-file", "-e"]:
            return CompletedProcess(command, 0, stdout="", stderr="")
        return CompletedProcess(command, 0, stdout=name.encode() + b"\0", stderr=b"")

    return fake_run


@pytest.mark.parametrize(("name", "logged"), HOSTILE_NAMES)
def test_changed_file_names_are_escaped_in_log_output(tmp_path, capsys, name, logged):
    env = {"CHANGED_ONLY": "true", "BASE_SHA": "abc123", "RUNNER_TEMP": str(tmp_path)}
    with patch("action_v3.subprocess.run", side_effect=_changed_file(name)):
        assert action.resolve_targets(env) == 0

    lines = capsys.readouterr().out.splitlines()
    assert lines == [f"- {logged}"]
    assert not any("::" in line or "##[" in line for line in lines)


@pytest.mark.parametrize(("name", "logged"), HOSTILE_NAMES)
def test_resolved_target_names_reach_the_linter_unchanged(run, tmp_path, name, logged):
    resolve_env = {
        "CHANGED_ONLY": "true",
        "BASE_SHA": "abc123",
        "RUNNER_TEMP": str(tmp_path),
    }
    with patch("action_v3.subprocess.run", side_effect=_changed_file(name)):
        assert action.resolve_targets(resolve_env) == 0

    code, log, _ = run(PATH_LIST=str(tmp_path / "slopvac-paths"))

    assert code == 0
    assert log
    assert all(argv[-1] == name for argv in log)


# ---- every message the script prints is one escaped workflow command ---------

# LF would end the command and let the next line start another; a literal `%0A`
# would decode to LF at the runner unless `%` is escaped; `::` and `##[` start a
# command anywhere in a line.
INJECTION = "a\n%0A::warning::x\n##[error]x"


def _assert_one_command(captured, kind):
    """The grammar: ``::<kind> <props>::<data>`` on one line, nothing else.

    A command line holds exactly two ``::`` (the property and data separators)
    and the runner reads no other command, so no ``::`` or ``##[`` may remain in
    the data, and stderr (a relay) may hold neither at all.
    """
    lines = captured.out.splitlines()
    assert len(lines) == 1
    assert lines[0].startswith(f"::{kind} title=slopvac::")
    assert lines[0].count("::") == 2
    assert "%250A" in lines[0]  # the literal %0A in the input, now inert
    assert "##[" not in captured.out + captured.err
    assert "::" not in captured.err


def test_an_action_error_message_is_escaped(monkeypatch, capfd):
    monkeypatch.setenv("PATH_LIST", f"/nonexistent/{INJECTION}")
    assert action.main(["action_v3.py", "lint"]) == 2
    _assert_one_command(capfd.readouterr(), "error")


def test_a_notice_message_is_escaped(capfd):
    # The full payload is a valid POSIX file name: only "/" and NUL are barred.
    assert action.sync({"LOCKFILE": f"/nonexistent/{INJECTION}"}) == 0
    _assert_one_command(capfd.readouterr(), "notice")


def test_the_reviewdog_unavailable_warning_is_escaped(report, capfd):
    report(PR, REVIEWDOG=f"/nonexistent/{INJECTION}")
    _assert_one_command(capfd.readouterr(), "warning")


def test_the_fallback_warning_is_escaped(report, monkeypatch, capfd):
    monkeypatch.setattr(action, "REVIEW", INJECTION)
    monkeypatch.setattr(action, "choose_reporter", lambda env: (INJECTION, True))
    code, seen, _ = report(PR, RD_FAIL=INJECTION)
    assert (code, seen) == (0, [INJECTION, "github-pr-annotations"])
    _assert_one_command(capfd.readouterr(), "warning")


def test_git_diff_stderr_is_escaped(tmp_path, capfd):
    env = {"CHANGED_ONLY": "true", "BASE_SHA": "abc123", "RUNNER_TEMP": str(tmp_path)}

    def fake_run(command, **kwargs):
        if command[:2] == ["git", "diff"]:
            return CompletedProcess(command, 128, stdout=b"", stderr=INJECTION.encode())
        return CompletedProcess(command, 0, stdout="", stderr="")

    with patch("action_v3.subprocess.run", side_effect=fake_run):
        assert action.resolve_targets(env) == 1
    captured = capfd.readouterr()
    assert captured.out.splitlines() == [
        "::error title=slopvac::could not determine changed prose files"
    ]
    assert captured.err == "a\n%250A%3A%3Awarning%3A%3Ax\n\\u{23}#[error]x\n"


DISPOSITIONS = ROOT / "docs" / "contract" / "compat" / "dispositions.toml"
REFUSE_STEP = "Refuse removed 2.x inputs"


def _removed_inputs():
    rows = tomllib.loads(DISPOSITIONS.read_text(encoding="utf-8"))
    return sorted(
        key.removeprefix("action:input:")
        for key, row in rows.items()
        if key.startswith("action:input:") and row["disposition"] == "remove"
    )


def _refuse(**inputs):
    """Run the refusal step's script with the given inputs set, as the runner would."""
    step = _step(REFUSE_STEP)
    declared = yaml.safe_load(ACTION.read_text(encoding="utf-8"))["inputs"]
    # An omitted input reaches the step as its declared default.
    env = {}
    for var, marker in step["env"].items():
        name = marker.removeprefix("${{ inputs.").removesuffix(" }}")
        env[var] = declared[name]["default"]
    for name, value in inputs.items():
        marker = "${{ inputs." + name.replace("_", "-") + " }}"
        (var,) = [k for k, v in step["env"].items() if v == marker]
        env[var] = value
    return subprocess.run(
        ["bash", "-c", step["run"]], env=env, capture_output=True, text=True, check=False
    )


def test_the_declared_removed_inputs_match_the_contract_dispositions():
    declared = {
        name
        for name, spec in yaml.safe_load(ACTION.read_text(encoding="utf-8"))[
            "inputs"
        ].items()
        if spec["description"].startswith("Removed in 3.0")
    }
    assert declared == set(_removed_inputs())


def test_the_refusal_step_runs_before_anything_installs():
    assert _steps()[0]["name"] == REFUSE_STEP


# The replacement each removed input's message names. Other removed inputs have none.
REPLACEMENT = {
    "annotate": "'reporter'",
    "upload-sarif": "'sarif: false'",
    "source": "'binary'",
}


@pytest.mark.parametrize("name", _removed_inputs())
def test_a_removed_input_fails_with_exit_2_and_guidance(name):
    done = _refuse(**{name.replace("-", "_"): "x"})
    assert done.returncode == 2
    assert f"the input '{name}' was removed in 3.0" in done.stdout
    assert "docs/migrate-2-to-3.md#6-removed-in-30" in done.stdout
    if name in REPLACEMENT:
        assert REPLACEMENT[name] in done.stdout


def test_no_removed_input_set_passes_the_refusal_step():
    assert _refuse().returncode == 0


@pytest.mark.parametrize("name", _removed_inputs())
@pytest.mark.parametrize("value", ["", "false", "true", " "], ids=["empty", "false", "true", "blank"])
def test_a_removed_input_set_to_any_value_is_refused(name, value):
    """An explicit empty value or a literal `false` is a use of the input, not an omission."""
    done = _refuse(**{name.replace("-", "_"): value})
    assert done.returncode == 2
    assert f"the input '{name}' was removed in 3.0" in done.stdout


@pytest.mark.parametrize("name", _removed_inputs())
def test_a_removed_input_set_to_the_reserved_sentinel_counts_as_omitted(name):
    """`<removed in 3.0>` is reserved: it is the default, so setting it equals omitting it."""
    done = _refuse(**{name.replace("-", "_"): "<removed in 3.0>"})
    assert done.returncode == 0
    assert done.stdout == ""


@pytest.mark.parametrize(
    "refusal",
    [
        pytest.param(
            ({"SARIF": "true", "SARIF_FILE": "/outside.sarif"}, "is outside the workspace"),
            id="report-outside-workspace",
        ),
        pytest.param(
            ({"SARIF": "true", "SARIF_FILE": "link/x.sarif"}, "goes through a symlink"),
            id="report-through-symlink",
        ),
        pytest.param(
            ({"PATH_LIST_BYTES": b"a.md"}, "target path list is not NUL-terminated"),
            id="paths-not-nul-terminated",
        ),
    ],
)
def test_a_refused_lint_writes_passed_false_through_the_cli(
    tmp_path, monkeypatch, capsys, refusal
):
    refusal, reason = refusal
    workspace = tmp_path / "ws"
    workspace.mkdir()
    (workspace / "link").symlink_to(tmp_path)
    paths = tmp_path / "paths"
    paths.write_bytes(refusal.get("PATH_LIST_BYTES", b"a.md\0"))
    out = tmp_path / "out"
    env = {
        "BINARY": "/nonexistent",
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_WORKSPACE": str(workspace),
        "GITHUB_OUTPUT": str(out),
        **{k: v for k, v in refusal.items() if k != "PATH_LIST_BYTES"},
    }
    for key, value in env.items():
        monkeypatch.setenv(key, value)
    assert action.main(["action_v3.py", "lint"]) == action.INCOMPLETE
    assert out.read_text(encoding="utf-8") == "passed=false\n"
    annotation = capsys.readouterr().out
    assert "::error title=slopvac::" in annotation
    assert reason in annotation


def test_an_unwritable_output_sink_keeps_the_refusal_and_exit_2(
    tmp_path, monkeypatch, capsys
):
    paths = tmp_path / "paths"
    paths.write_bytes(b"a.md")
    sink = tmp_path / "sink"
    sink.mkdir()
    for key, value in {
        "PATH_LIST": str(paths),
        "GITHUB_OUTPUT": str(sink),
        "RUNNER_TEMP": str(tmp_path),
    }.items():
        monkeypatch.setenv(key, value)
    assert action.main(["action_v3.py", "lint"]) == action.INCOMPLETE
    captured = capsys.readouterr()
    assert "::error title=slopvac::" in captured.out
    # The original refusal reaches the user, not a generic one about the output sink.
    assert "target path list is not NUL-terminated" in captured.out
    assert "IsADirectoryError" in captured.err
    assert str(sink) not in captured.err


def test_a_renderer_failure_with_an_unwritable_sink_still_exits_2(
    tmp_path, binary, capsys
):
    paths = tmp_path / "paths"
    paths.write_bytes(b"a.md\0")
    sink = tmp_path / "sink"
    sink.mkdir()
    env = {
        "BINARY": str(binary),
        "PATH_LIST": str(paths),
        "RUNNER_TEMP": str(tmp_path),
        "GITHUB_WORKSPACE": str(tmp_path),
        "GITHUB_OUTPUT": str(sink),
        "SARIF_FILE": str(tmp_path / "x.sarif"),
        "CODECLIMATE_FILE": str(tmp_path / "x.json"),
        "FAKE_LOG": str(tmp_path / "log"),
        **{f"FAKE_EXIT_{fmt.upper()}": "0" for fmt in FORMATS},
        "FAKE_EXIT_SARIF": "2",
    }
    assert action.lint(env) == action.INCOMPLETE
    captured = capsys.readouterr()
    assert "sarif run ended abnormally (status 2)" in captured.out
    assert "IsADirectoryError" in captured.err
    assert str(sink) not in captured.err
