"""Run the curated docs scenarios against the freshly built binary.

The scenarios are argv fixtures under ``tests/docs/scenarios``. Each runs in a fresh
directory with an isolated home and an allowlisted environment. The tests assert exit
codes, parsed report fields and file inventories, never CLI text.

Runtime: each scenario takes about 0.5 to 1.5 s with the debug binary, because every step
starts a real process under an empty network namespace. PR-justified: the guides render
these same fixtures, so a PR that touches a rendered command or the docs pipeline must
fail here before merge, and no cheaper check proves that a rendered command still runs.
"""

from __future__ import annotations

import subprocess
import sys
from collections.abc import Callable
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import scenarios

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

ALL = scenarios.load_all()


def test_there_are_scenarios() -> None:
    assert {"quick-start", "agent-setup", "agent-integration"} <= ALL.keys()


@pytest.mark.parametrize("name", sorted(ALL))
def test_scenario_runs_as_recorded(name: str, slopvac_binary: Path, tmp_path: Path) -> None:  # noqa: F811
    scenario = ALL[name]
    results = scenarios.run_scenario(scenario, slopvac_binary, tmp_path)
    assert scenarios.check_scenario(scenario, results) == []


def test_a_wrong_expectation_is_reported() -> None:
    """The red run: a fixture that lies about the exit code or a field fails the check."""
    step = scenarios.Step(
        name="Lint", argv=("lint",), exit=0, parse="json", expect={"summary.passed": True}
    )
    result = scenarios.StepResult(1, "", {"summary": {"passed": False}}, ())
    assert scenarios.check_step(step, result) == [
        "Lint: exit 1, expected 0",
        "Lint: summary.passed is False, expected True",
    ]


class _Launches:
    """Replaces ``subprocess.run`` and records every step launch; the probe may fail."""

    def __init__(self) -> None:
        self.probe_ok = True
        self.egress_open = False  # whether an external connect would succeed
        self.steps: list[dict] = []
        self.on_step: Callable[[str], None] | None = None

    def __call__(self, argv, **kwargs):
        if list(argv)[-1] == "true":
            return subprocess.CompletedProcess(argv, 0 if self.probe_ok else 1, "", "")
        self.steps.append({"argv": list(argv), **kwargs})
        if self.on_step is not None:
            self.on_step(kwargs["cwd"])
        return subprocess.CompletedProcess(argv, 0, "", "")


@pytest.fixture
def launches(monkeypatch: pytest.MonkeyPatch) -> _Launches:
    monkeypatch.setattr(scenarios, "_NETWORK_DENIED", None, raising=False)
    monkeypatch.delenv("SLOPVAC_DOCS_ALLOW_NETWORK", raising=False)
    monkeypatch.delenv(scenarios.EGRESS_ENV, raising=False)
    fake = _Launches()
    monkeypatch.setattr(scenarios.subprocess, "run", fake)
    monkeypatch.setattr(scenarios, "_external_connect_succeeds", lambda: fake.egress_open)
    return fake


def _one_step(files: dict[str, str] | None = None) -> scenarios.Scenario:
    step = scenarios.Step(name="s", argv=("lint",), exit=0)
    return scenarios.Scenario("x", "t", "", False, (), files or {}, (step,))


def test_a_step_launches_under_a_network_namespace_with_the_allowlisted_env(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("GITHUB_TOKEN", "secret")
    scenarios.run_scenario(_one_step(), Path("/bin/slopvac"), tmp_path)
    (launch,) = launches.steps
    assert launch["argv"] == ["unshare", "-rn", "/bin/slopvac", "--offline", "lint"]
    env = launch["env"]
    assert set(env) == {
        "PATH", "HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
        "XDG_STATE_HOME", "SLOPVAC_BIN", "SLOPVAC_OFFLINE", "SLOPVAC_NO_UPDATE_CHECK",
        "NO_COLOR", "LC_ALL",
    }
    assert env["SLOPVAC_BIN"] == "/bin/slopvac"


def test_a_failed_namespace_probe_fails_the_job_and_launches_nothing(
    launches: _Launches, tmp_path: Path
) -> None:
    launches.probe_ok = False
    with pytest.raises(SystemExit, match="network namespace"):
        scenarios.run_scenario(_one_step(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_the_development_opt_out_runs_on_the_host_network(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    launches.probe_ok = False
    monkeypatch.setenv("SLOPVAC_DOCS_ALLOW_NETWORK", "1")
    scenarios.run_scenario(_one_step(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps[0]["argv"][0] == "/bin/slopvac"


def _plugin_scenario() -> scenarios.Scenario:
    step = scenarios.Step(name="s", argv=("lint",), exit=0)
    return scenarios.Scenario(
        "x", "t", "", False, (), {"plugin": "#!/usr/bin/python3\n"}, (step,), ("plugin",)
    )


def test_a_plugin_scenario_without_an_egress_deny_is_refused_and_launches_nothing(
    launches: _Launches, tmp_path: Path
) -> None:
    with pytest.raises(SystemExit, match="egress deny"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_the_development_opt_out_does_not_lift_the_egress_deny_of_a_plugin_scenario(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("SLOPVAC_DOCS_ALLOW_NETWORK", "1")
    with pytest.raises(SystemExit, match="egress deny"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_a_claimed_egress_deny_that_the_probe_disproves_launches_nothing(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv(scenarios.EGRESS_ENV, "1")
    launches.egress_open = True
    with pytest.raises(SystemExit, match="not active"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_a_plugin_scenario_runs_offline_without_a_namespace_once_egress_is_denied(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A user namespace breaks the UID mapping of a plugin, so the deny is outside the step."""
    monkeypatch.setenv(scenarios.EGRESS_ENV, "1")
    launches.probe_ok = False  # `unshare` is unusable here; a plugin scenario never asks for it
    scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    (launch,) = launches.steps
    assert launch["argv"] == ["/bin/slopvac", "--offline", "lint"]


def test_a_binary_fixture_is_copied_byte_for_byte(launches: _Launches, tmp_path: Path) -> None:
    seen: dict[str, bytes] = {}
    launches.on_step = lambda cwd: seen.update(bytes=(Path(cwd) / "sub" / "n.docx").read_bytes())
    step = scenarios.Step(name="s", argv=("lint",), exit=0)
    scenario = scenarios.Scenario(
        "x", "t", "", False, (), {}, (step,), binary_files={"sub/n.docx": "synthetic.docx"}
    )
    scenarios.run_scenario(scenario, Path("/bin/slopvac"), tmp_path)
    assert seen["bytes"] == (scenarios.FIXTURES_DIR / "synthetic.docx").read_bytes()
    assert seen["bytes"][:2] == b"PK"


@pytest.mark.parametrize(
    "fixture", ["missing.docx", "../scenarios/../test_scenarios.py", "/etc/hostname"]
)
def test_a_binary_fixture_outside_the_fixtures_directory_is_refused(
    fixture: str, tmp_path: Path
) -> None:
    path = tmp_path / "x.toml"
    path.write_text(
        f'id = "x"\ntitle = "t"\n[binary_files]\n"a.bin" = "{fixture}"\n'
        '[[steps]]\nname = "n"\nargv = []\nexit = 0\n'
    )
    with pytest.raises(SystemExit, match="binary fixture"):
        scenarios.load_scenario(path)


def test_an_ancestor_config_does_not_reach_a_scenario(
    slopvac_binary: Path,  # noqa: F811
    tmp_path: Path,
) -> None:
    """A broken ``slopvac.toml`` above the work directory would exit 2 if it leaked in."""
    (tmp_path / "slopvac.toml").write_text("this is = not [valid toml\n")
    step = scenarios.Step(name="Lint", argv=("lint", "a.md"), exit=0)
    scenario = scenarios.Scenario("x", "t", "", False, (), {"a.md": "Plain text.\n"}, (step,))
    results = scenarios.run_scenario(scenario, slopvac_binary, tmp_path)
    assert scenarios.check_scenario(scenario, results) == []


@pytest.mark.parametrize("name", ["../escape.md", "sub/../../escape.md", "/tmp/escape.md"])
def test_a_fixture_file_outside_the_work_directory_is_refused(
    name: str, launches: _Launches, tmp_path: Path
) -> None:
    with pytest.raises(SystemExit, match="stays inside"):
        scenarios.run_scenario(_one_step({name: "x"}), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []
    assert not (tmp_path / "escape.md").exists()


def test_unknown_fixture_keys_are_refused(tmp_path: Path) -> None:
    path = tmp_path / "x.toml"
    path.write_text('id = "x"\ntitle = "t"\nbogus = 1\n[[steps]]\nname = "n"\nargv = []\nexit = 0\n')
    with pytest.raises(SystemExit, match="bogus"):
        scenarios.load_scenario(path)
