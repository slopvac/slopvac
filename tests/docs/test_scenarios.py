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

import dataclasses
import sys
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


def test_a_wrong_expectation_is_reported(slopvac_binary: Path, tmp_path: Path) -> None:  # noqa: F811
    """The red run: a fixture that lies about the exit code or a field fails the check."""
    scenario = ALL["quick-start"]
    bad_steps = tuple(
        dataclasses.replace(s, exit=0, expect={"summary.passed": True}) if s.name == "Lint the note" else s
        for s in scenario.steps
    )
    bad = dataclasses.replace(scenario, steps=bad_steps)
    problems = scenarios.check_scenario(bad, scenarios.run_scenario(bad, slopvac_binary, tmp_path))
    assert any("exit 1, expected 0" in p for p in problems)
    assert any("summary.passed" in p for p in problems)


def test_environment_is_allowlisted(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("GITHUB_TOKEN", "secret")
    env = scenarios.scenario_env(tmp_path, Path("/bin/slopvac"))
    assert set(env) == {
        "PATH", "HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
        "XDG_STATE_HOME", "SLOPVAC_BIN", "SLOPVAC_OFFLINE", "SLOPVAC_NO_UPDATE_CHECK",
        "NO_COLOR", "LC_ALL",
    }
    assert env["SLOPVAC_BIN"] == "/bin/slopvac"
    assert env["HOME"] == str(tmp_path)


def test_unknown_fixture_keys_are_refused(tmp_path: Path) -> None:
    path = tmp_path / "x.toml"
    path.write_text('id = "x"\ntitle = "t"\nbogus = 1\n[[steps]]\nname = "n"\nargv = []\nexit = 0\n')
    with pytest.raises(SystemExit, match="bogus"):
        scenarios.load_scenario(path)


def test_network_is_denied_when_a_namespace_is_required(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(scenarios, "_NETWORK_PREFIX", [])
    with pytest.raises(SystemExit, match="network namespace"):
        scenarios.network_prefix(required=True)
