"""Host-test gates and the plugin recipe guide.

A recipe section exists only when the host tests that prove it passed. The tests build small
JUnit reports and assert on page keys and gate ids, never on prose. The full-site case builds
the real site (module scope, as in ``test_site_pipeline``) and reads the llms files.
"""

from __future__ import annotations

import re
import sys
from collections.abc import Sequence
from pathlib import Path
from xml.sax.saxutils import quoteattr

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import host_gates
import recipe_pages
import scenarios

GATES = host_gates.load_gates()
ALL = scenarios.load_all()


def _junit(
    path: Path,
    passed: Sequence[str] = (),
    failed: Sequence[str] = (),
    skipped: Sequence[str] = (),
) -> Path:
    def case(test: str, child: str = "") -> str:
        classname, _, name = test.rpartition("::")
        return f"<testcase classname={quoteattr(classname)} name={quoteattr(name)}>{child}</testcase>"

    cases = [case(t) for t in passed]
    cases += [case(t, "<failure/>") for t in failed]
    cases += [case(t, "<skipped/>") for t in skipped]
    path.write_text(
        f'<testsuites><testsuite name="s">{"".join(cases)}</testsuite></testsuites>'
    )
    return path


def _all_tests() -> list[str]:
    return [t for tests in GATES.values() for t in tests]


# --- the gate ---------------------------------------------------------------------


def test_no_report_opens_no_gate() -> None:
    assert host_gates.open_gates(GATES, None) == frozenset()


def test_a_gate_opens_when_every_host_test_passed(tmp_path: Path) -> None:
    report = _junit(tmp_path / "r.xml", passed=_all_tests())
    assert host_gates.open_gates(GATES, report) == frozenset(GATES)


@pytest.mark.parametrize("how", ["failed", "skipped", "missing"])
def test_a_gate_stays_shut_unless_every_host_test_passed(
    tmp_path: Path, how: str
) -> None:
    """The red run for the gate: one bad test shuts only the gate that names it."""
    apply_tests = GATES["recipe-apply"]
    bad = apply_tests[0]
    rest = [t for t in _all_tests() if t != bad]
    report = _junit(
        tmp_path / "r.xml",
        passed=rest,
        failed=[bad] if how == "failed" else [],
        skipped=[bad] if how == "skipped" else [],
    )
    assert host_gates.open_gates(GATES, report) == frozenset(GATES) - {"recipe-apply"}


def test_the_report_comes_from_the_environment() -> None:
    assert host_gates.report_from_env({}) is None
    assert host_gates.report_from_env({host_gates.ENV_REPORT: "/x/r.xml"}) == Path(
        "/x/r.xml"
    )


def test_each_gate_names_host_tests_that_exist() -> None:
    """A gate that names a test no longer in the tree would never open."""
    for gate, tests in GATES.items():
        for test in tests:
            binary, _, name = test.rpartition("::")
            source = (
                ROOT
                / "crates"
                / "slopvac"
                / "tests"
                / f"{binary.removeprefix('slopvac::')}.rs"
            )
            assert re.search(rf"\bfn {re.escape(name)}\b", source.read_text()), (
                gate,
                test,
            )


def test_each_gate_belongs_to_a_scenario_of_the_recipe_page() -> None:
    gated = {s.gate for s in ALL.values() if s.gate}
    assert gated == set(GATES) == {ALL[sid].gate for sid in recipe_pages.SECTIONS}


# --- the page ---------------------------------------------------------------------


def test_the_page_has_one_section_per_open_gate() -> None:
    assert recipe_pages.generate_recipe_pages(ALL, set()) == {}
    for gate in GATES:
        page = recipe_pages.generate_recipe_pages(ALL, {gate})[recipe_pages.PAGE]
        titles = [
            ALL[sid].title for sid in recipe_pages.SECTIONS if ALL[sid].gate == gate
        ]
        others = [
            ALL[sid].title for sid in recipe_pages.SECTIONS if ALL[sid].gate != gate
        ]
        assert all(f"## {t}\n" in page for t in titles)
        assert not any(f"## {t}\n" in page for t in others)


# --- the scenario keys ------------------------------------------------------------


def _load(tmp_path: Path, extra: str) -> scenarios.Scenario:
    path = tmp_path / "x.toml"
    path.write_text(
        'id = "x"\ntitle = "T"\n' + extra + '\n[files]\n"a.py" = "print()"\n\n'
        '[[steps]]\nname = "s"\nargv = ["lint"]\nexit = 0\n'
    )
    return scenarios.load_scenario(path)


def test_scenario_keys_are_checked(tmp_path: Path) -> None:
    assert (
        _load(tmp_path, 'executable = ["a.py"]\nhost_network = true\ngate = "g"').gate
        == "g"
    )
    for extra in (
        'executable = ["missing.py"]',
        "host_network = true",
        'gate = "g"\nexample = true',
    ):
        with pytest.raises(SystemExit):
            _load(tmp_path, extra)


def test_an_executable_file_gets_the_execute_bit(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen: dict[str, int] = {}

    def fake_run(argv, cwd, **_):
        import subprocess

        seen["mode"] = (Path(cwd) / "a.py").stat().st_mode & 0o111
        return subprocess.CompletedProcess(argv, 0, "", "")

    monkeypatch.setattr(scenarios.subprocess, "run", fake_run)
    scenario = _load(tmp_path, 'executable = ["a.py"]\nhost_network = true')
    scenarios.run_scenario(scenario, Path("/bin/true"), tmp_path)
    assert seen["mode"] == 0o111


# --- the site and the llms files --------------------------------------------------


@pytest.fixture(scope="module")
def site_obj():
    return build_site.load_site()


def _build(site_obj, report: Path | None):
    return build_site.build(site_obj, host_tests_junit=report)


def _mentions(pages: dict[str, str], sid: str) -> dict[str, bool]:
    title = ALL[sid].title
    return {
        "page": recipe_pages.PAGE in pages,
        "llms-full": f"## {title}\n" in pages["llms-full.txt"],
        "llms": recipe_pages.PAGE.removesuffix(".md").removeprefix("guides/")
        in pages["llms.txt"],
    }


def test_llms_files_omit_a_recipe_section_whose_host_test_has_not_passed(
    site_obj, tmp_path: Path
) -> None:
    preview, apply_ = ALL["recipe-preview-check"], ALL["recipe-apply"]
    only_preview = _junit(tmp_path / "p.xml", passed=list(GATES[preview.gate]))
    everything = _junit(tmp_path / "a.xml", passed=_all_tests())

    none = _build(site_obj, None)
    part = _build(site_obj, only_preview)
    full = _build(site_obj, everything)

    assert not any(_mentions(none, "recipe-preview-check").values())
    assert _mentions(part, "recipe-preview-check")["llms-full"]
    assert not _mentions(part, "recipe-apply")["llms-full"]
    assert f"## {apply_.title}\n" not in part[recipe_pages.PAGE]
    assert all(_mentions(full, "recipe-apply").values())
    assert all(_mentions(full, "recipe-preview-check").values())
