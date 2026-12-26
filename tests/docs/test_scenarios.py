"""Run the curated docs scenarios against the freshly built binary.

The scenarios are argv fixtures under ``tests/docs/scenarios``. Each runs in a fresh
directory with an isolated home and an allowlisted environment. The tests assert exit
codes, parsed report fields and file inventories, never CLI text.

Runtime: each scenario takes about 0.4 to 1.5 s with the debug binary, because every step
starts a real process under an empty network namespace. PR-justified: the guides render
these same fixtures, so a PR that touches a rendered command or the docs pipeline must
fail here before merge, and no cheaper check proves that a rendered command still runs.
The ``landing`` scenario is the exception: its plugin steps make it one of the two slowest
(1.5 s locally, 2 to 3 s on a runner). A PR runs its two lint steps, the sentence and its
rewrite; the release gate runs the whole scenario once, in the ``real`` fixture of
test_landing.py (``landing_real``), which builds the landing page from it.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Callable
from dataclasses import replace
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import egress
import guide_pages
import landing
import scenarios
from fake_firewall import FakeFirewall

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

ALL = scenarios.load_all()


def test_there_are_scenarios() -> None:
    assert {"quick-start", "agent-setup", "agent-integration"} <= ALL.keys()


# Run in full by the `real` fixture of tests/docs/test_landing.py (landing_real), not on
# every pull request.
RELEASE_GATE_ONLY = {"landing"}


@pytest.mark.parametrize("name", sorted(ALL.keys() - RELEASE_GATE_ONLY))
def test_scenario_runs_as_recorded(name: str, slopvac_binary: Path, tmp_path: Path) -> None:  # noqa: F811
    scenario = ALL[name]
    results = scenarios.run_scenario(scenario, slopvac_binary, tmp_path)
    assert scenarios.check_scenario(scenario, results) == []


def test_the_landing_sentence_and_its_rewrite_run_as_recorded(slopvac_binary: Path, tmp_path: Path) -> None:  # noqa: F811
    scenario = ALL["landing"]
    # By name, so a removed or reordered rewrite step fails here instead of running less.
    wanted = [landing.STEP_BEFORE, landing.STEP_AFTER]
    steps = [s for s in scenario.steps if s.name in wanted]
    assert [s.name for s in steps] == wanted
    lint_steps = replace(scenario, steps=steps)
    results = scenarios.run_scenario(lint_steps, slopvac_binary, tmp_path)
    assert scenarios.check_scenario(lint_steps, results) == []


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
    """Replaces ``subprocess.run`` and records every step launch; the probe may fail.

    Firewall commands go to ``firewall``, a modelled iptables and ip6tables OUTPUT chain.
    """

    def __init__(self) -> None:
        self.probe_ok = True
        self.egress_open = False  # whether an external probe would get through
        self.steps: list[dict] = []
        self.on_step: Callable[[str], None] | None = None
        self.firewall = FakeFirewall(other=self._launch)

    def _launch(self, argv, **kwargs):
        if list(argv)[-1] == "true":
            return subprocess.CompletedProcess(argv, 0 if self.probe_ok else 1, "", "")
        self.steps.append({"argv": list(argv), **kwargs})
        if self.on_step is not None:
            self.on_step(kwargs["cwd"])
        return subprocess.CompletedProcess(argv, 0, "", "")

    def __call__(self, argv, **kwargs):
        return self.firewall(argv, **kwargs)


@pytest.fixture
def launches(monkeypatch: pytest.MonkeyPatch) -> _Launches:
    monkeypatch.setattr(scenarios, "_NETWORK_DENIED", None, raising=False)
    monkeypatch.delenv("SLOPVAC_DOCS_ALLOW_NETWORK", raising=False)
    fake = _Launches()
    monkeypatch.setattr(scenarios.subprocess, "run", fake)
    monkeypatch.setattr(egress.shutil, "which", lambda tool, path=None: f"/usr/sbin/{tool}")
    monkeypatch.setattr(
        egress, "external_open", lambda: ["tcp 1.1.1.1 443"] if fake.egress_open else []
    )
    return fake


def _one_step(files: dict[str, str] | None = None) -> scenarios.Scenario:
    step = scenarios.Step(name="s", argv=("lint",), exit=0)
    return scenarios.Scenario("x", "t", "", False, (), files or {}, (step,))


def test_a_prose_input_is_fenced_to_wrap_and_a_data_input_is_not() -> None:
    scenario = _one_step({"note.md": "One long line.\n", "slopvac.toml": "a = 1\n"})
    fences = [line for line in scenarios.render_inputs(scenario).splitlines() if line.startswith("```")]
    assert fences[0::2] == ["```markdown wrap", "```toml"]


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


def test_an_environment_flag_without_the_rules_does_not_authorize_a_plugin_launch(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The old claim flag and a closed probe are not proof; only the rules are."""
    monkeypatch.setenv("SLOPVAC_DOCS_EGRESS_DENIED", "1")
    with pytest.raises(SystemExit, match="egress deny is not in place"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_a_deny_in_iptables_alone_leaves_ipv6_open_and_launches_nothing(
    launches: _Launches, tmp_path: Path
) -> None:
    egress.install(os.getuid())
    launches.firewall.chains["ip6tables"].clear()
    with pytest.raises(SystemExit, match="ip6tables: missing"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_the_development_opt_out_does_not_lift_the_egress_deny_of_a_plugin_scenario(
    launches: _Launches, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("SLOPVAC_DOCS_ALLOW_NETWORK", "1")
    with pytest.raises(SystemExit, match="egress deny"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_rules_in_place_that_a_probe_contradicts_launch_nothing(
    launches: _Launches, tmp_path: Path
) -> None:
    egress.install(os.getuid())
    launches.egress_open = True
    with pytest.raises(SystemExit, match="not active"):
        scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    assert launches.steps == []


def test_a_plugin_scenario_runs_offline_without_a_namespace_once_the_rules_verify(
    launches: _Launches, tmp_path: Path
) -> None:
    """A user namespace breaks the UID mapping of a plugin, so the deny is outside the step.

    The firewall is modelled (tests/docs/fake_firewall.py); the probe is mocked.
    """
    egress.install(os.getuid())
    launches.probe_ok = False  # `unshare` is unusable here; a plugin scenario never asks for it
    scenarios.run_scenario(_plugin_scenario(), Path("/bin/slopvac"), tmp_path)
    (launch,) = launches.steps
    assert launch["argv"] == ["/bin/slopvac", "--offline", "lint"]
    checked = [c for c in launches.firewall.calls if c[4] == "-C"]
    assert {c[2] for c in checked} == {"iptables", "ip6tables"}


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


def test_two_steps_with_one_embed_name_are_refused(tmp_path: Path) -> None:
    path = tmp_path / "x.toml"
    path.write_text(
        'id = "x"\ntitle = "t"\n'
        '[[steps]]\nname = "Lint it"\nargv = []\nexit = 0\n'
        '[[steps]]\nname = "Lint, it!"\nargv = []\nexit = 0\n'
    )
    with pytest.raises(SystemExit, match="embed name lint-it"):
        scenarios.load_scenario(path)


def _toml_scenario(tmp_path: Path, *names: str) -> scenarios.Scenario:
    steps = "".join(f'[[steps]]\nname = "{n}"\nargv = ["lint", "a.md"]\nexit = 0\n' for n in names)
    path = tmp_path / "x.toml"
    path.write_text(f'id = "x"\ntitle = "t"\n[files]\n"a.md" = "Plain.\\n"\n{steps}')
    return scenarios.load_scenario(path)


def _guide(tmp_path: Path, body: str, loaded: scenarios.Scenario) -> str:
    guides = tmp_path / "guides"
    guides.mkdir()
    (guides / "g.md").write_text(f"# G\n\n{body}\n")
    pages = guide_pages.generate_guides(
        guides, "https://example.com/r", tag="v1",
        embeds=scenarios.scenario_embeds({"x": loaded}), enforce_provenance=False,
    )
    return pages["guides/g.md"]


def test_a_step_named_inputs_cannot_replace_the_input_files(tmp_path: Path) -> None:
    with pytest.raises(SystemExit, match="reserved"):
        _toml_scenario(tmp_path, "Inputs")


def test_a_step_embed_expands_to_that_step_without_its_heading(tmp_path: Path) -> None:
    loaded = _toml_scenario(tmp_path, "Lint the note")
    page = _guide(tmp_path, "<!-- embed: scenario/x/lint-the-note -->", loaded)
    assert "slopvac lint a.md" in page.splitlines()
    assert "Exit code: 0." in page
    assert "### Lint the note" not in page
    assert "embed:" not in page


def test_an_escaped_non_ascii_step_name_registers_what_a_marker_can_name(tmp_path: Path) -> None:
    loaded = _toml_scenario(tmp_path, "Caf\\u00E9 check")
    page = _guide(tmp_path, "<!-- embed: scenario/x/caf-check -->", loaded)
    assert "slopvac lint a.md" in page.splitlines()


def test_a_step_name_without_ascii_letters_or_digits_is_refused(tmp_path: Path) -> None:
    with pytest.raises(SystemExit, match="ASCII"):
        _toml_scenario(tmp_path, "\\u00E9\\u00E8")


@pytest.mark.parametrize(
    "marker",
    [
        "<!-- embed: scenario/x/caf\u00e9-check -->",
        "<!-- embed: scenario/x/lint-the-note --> trailing",
        "<!--embed: scenario/x/lint-the-note-->",
        "<!-- embed: -->",
    ],
)
def test_a_malformed_embed_marker_is_refused_not_kept(tmp_path: Path, marker: str) -> None:
    loaded = _toml_scenario(tmp_path, "Lint the note")
    with pytest.raises(SystemExit, match="embed"):
        _guide(tmp_path, marker, loaded)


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


def _report(*findings: dict) -> dict:
    return {"documents": [{"findings": list(findings)}], "summary": {"errors": len(findings)}}


def _finding(rule: str = "core:a", line: int = 1, column: int = 4) -> dict:
    return {"rule_id": rule, "line": line, "column": column, "matched_text": "delve"}


def _fix_scenario() -> scenarios.Scenario:
    lint = scenarios.Step(name="Lint", argv=("lint",), exit=1, parse="json")
    fix = scenarios.Step(
        name="Fix", argv=("lint", "--fix"), exit=1, parse="json",
        same_findings_as="Lint", leaves_files=True,
    )
    return scenarios.Scenario("x", "t", "", False, (), {}, (lint, fix))


def _two_runs(first: dict, second: dict, changed: tuple[str, ...] = ()) -> list[scenarios.StepResult]:
    return [
        scenarios.StepResult(1, "", first, ("note.md",)),
        scenarios.StepResult(1, "", second, ("note.md",), changed),
    ]


def test_a_fix_run_that_changes_nothing_passes() -> None:
    results = _two_runs(_report(_finding()), _report(_finding()))
    assert scenarios.check_scenario(_fix_scenario(), results) == []


@pytest.mark.parametrize(
    ("second", "changed", "expected"),
    [
        (_report(_finding(column=9)), (), "findings differ"),
        (_report(_finding(), _finding("core:b")), (), "findings differ"),
        (_report(_finding(rule="core:b")), (), "findings differ"),
    ],
)
def test_a_fix_run_that_edits_the_file_or_moves_a_finding_is_reported(
    second: dict, changed: tuple[str, ...], expected: str
) -> None:
    problems = scenarios.check_scenario(_fix_scenario(), _two_runs(_report(_finding()), second, changed))
    assert any(expected in p for p in problems), problems


@pytest.mark.parametrize("raw", ['same_findings_as = "Later"', 'same_findings_as = "Nope"'])
def test_same_findings_must_name_an_earlier_step(tmp_path: Path, raw: str) -> None:
    path = tmp_path / "x.toml"
    path.write_text(
        'id = "x"\ntitle = "t"\n'
        f'[[steps]]\nname = "A"\nargv = []\nexit = 0\nparse = "json"\n{raw}\n'
        '[[steps]]\nname = "Later"\nargv = []\nexit = 0\nparse = "json"\n'
    )
    with pytest.raises(SystemExit, match="earlier step"):
        scenarios.load_scenario(path)


def _rewrite_note(cwd: Path) -> None:
    (Path(cwd) / "note.md").write_bytes(b"new\n")


def _run_with_edit(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, edit: Callable[[Path], None], *, leaves: bool = True,
    files: dict[str, str] | None = None,
) -> tuple[scenarios.Scenario, list[scenarios.StepResult]]:
    """Run the fix scenario with a process double that returns identical lint JSON and calls ``edit``."""
    report = json.dumps(_report(_finding()))

    def fake_run(argv, **kwargs):
        if "--fix" in argv:
            edit(kwargs["cwd"])
        return subprocess.CompletedProcess(argv, 1, report, "")

    monkeypatch.setattr(scenarios, "network_prefix", lambda: [])
    monkeypatch.setattr(scenarios.subprocess, "run", fake_run)
    scenario = _fix_scenario()
    fix = replace(scenario.steps[1], leaves_files=leaves)
    scenario = replace(scenario, files=files or {"note.md": "old\n"}, steps=(scenario.steps[0], fix))
    return scenario, scenarios.run_scenario(scenario, Path("/bin/slopvac"), tmp_path)


def test_a_fix_run_that_rewrites_the_note_is_caught_by_the_runner(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    scenario, results = _run_with_edit(
        monkeypatch, tmp_path, _rewrite_note
    )
    problems = scenarios.check_scenario(scenario, results)
    assert any("Fix: changed note.md" in p for p in problems), problems


def test_a_fix_run_that_leaves_the_note_alone_passes_in_the_runner(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    scenario, results = _run_with_edit(monkeypatch, tmp_path, lambda cwd: None)
    assert scenarios.check_scenario(scenario, results) == []


def test_a_step_that_does_not_ask_for_the_byte_check_is_not_snapshotted(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    _, results = _run_with_edit(
        monkeypatch, tmp_path, _rewrite_note, leaves=False
    )
    assert results[1].changed == ()


def test_the_byte_check_does_not_follow_a_link_out_of_the_work_directory(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    outside = tmp_path / "outside.txt"
    outside.write_bytes(b"secret\n")

    def edit(cwd: Path) -> None:
        outside.write_bytes(b"changed\n")

    def link(cwd: Path) -> None:
        (Path(cwd) / "link.md").symlink_to(outside)

    # The link is made before the step starts: put it in place from the first step's double.
    seen: list[Path] = []
    original_edit = edit

    def both(cwd: Path) -> None:
        original_edit(cwd)
        seen.append(Path(cwd))

    report = json.dumps(_report(_finding()))

    def fake_run(argv, **kwargs):
        if "--fix" in argv:
            both(kwargs["cwd"])
        else:
            link(kwargs["cwd"])
        return subprocess.CompletedProcess(argv, 1, report, "")

    monkeypatch.setattr(scenarios, "network_prefix", lambda: [])
    monkeypatch.setattr(scenarios.subprocess, "run", fake_run)
    results = scenarios.run_scenario(_fix_scenario(), Path("/bin/slopvac"), tmp_path)
    assert results[1].changed == ()


@pytest.mark.parametrize("value", ["0", '"false"', "1"])
def test_leaves_files_must_be_a_toml_boolean(tmp_path: Path, value: str) -> None:
    path = tmp_path / "x.toml"
    path.write_text(f'id = "x"\ntitle = "t"\n[[steps]]\nname = "A"\nargv = []\nexit = 0\nleaves_files = {value}\n')
    with pytest.raises(SystemExit, match="leaves_files must be true or false"):
        scenarios.load_scenario(path)
