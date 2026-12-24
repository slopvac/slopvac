"""Host-test gates and the plugin recipe guide.

A recipe section exists only when the host tests that prove it passed. The tests build small
JUnit reports and assert on page keys and gate ids, never on prose. The full-site case builds
the real site (module scope, as in ``test_site_pipeline``) and reads the llms files.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from collections.abc import Sequence
from pathlib import Path
from xml.sax.saxutils import quoteattr

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import egress
import host_gates
import recipe_pages
import scenarios
from fake_firewall import FakeFirewall

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

GATES = host_gates.load_gates()
ALL = scenarios.load_all()
NEXTEST_REPORT = ROOT / "tests" / "docs" / "fixtures" / "nextest-junit.xml"


def _junit(
    path: Path,
    passed: Sequence[host_gates.HostTest] = (),
    failed: Sequence[host_gates.HostTest] = (),
    skipped: Sequence[host_gates.HostTest] = (),
) -> Path:
    def case(test: host_gates.HostTest, child: str = "") -> str:
        classname, name = test
        return f"<testcase classname={quoteattr(classname)} name={quoteattr(name)}>{child}</testcase>"

    cases = [case(t) for t in passed]
    cases += [case(t, "<failure/>") for t in failed]
    cases += [case(t, "<skipped/>") for t in skipped]
    path.write_text(
        f'<testsuites><testsuite name="s">{"".join(cases)}</testsuite></testsuites>'
    )
    return path


def _all_tests() -> list[host_gates.HostTest]:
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


def test_a_genuine_nextest_report_opens_every_gate() -> None:
    """The fixture is the ci-profile JUnit of the six gate tests, as nextest wrote it."""
    assert host_gates.open_gates(GATES, NEXTEST_REPORT) == frozenset(GATES)


def test_a_genuine_nextest_failure_shuts_its_gate(tmp_path: Path) -> None:
    text = NEXTEST_REPORT.read_text()
    broken = text.replace(
        'name="hooks_s5_write::check_writes_nothing" classname="slopvac::it" time="0"/>',
        'name="hooks_s5_write::check_writes_nothing" classname="slopvac::it" time="0">'
        '<failure message="boom"/></testcase>',
    )
    assert broken != text
    report = tmp_path / "junit.xml"
    report.write_text(broken)
    assert host_gates.open_gates(GATES, report) == frozenset(GATES) - {
        "recipe-preview-check"
    }


@pytest.mark.parametrize("first", ["pass", "fail", "skip"])
@pytest.mark.parametrize("second", ["pass", "fail", "skip"])
def test_one_test_reported_twice_aborts_the_build_whatever_the_records(
    tmp_path: Path, first: str, second: str
) -> None:
    child = {"pass": "", "fail": "<failure/>", "skip": "<skipped/>"}
    cases = "".join(
        f'<testcase classname="slopvac::it" name="hooks_s5_write::check_writes_nothing">{child[k]}</testcase>'
        for k in (first, second)
    )
    report = tmp_path / "r.xml"
    report.write_text(f"<testsuites><testsuite>{cases}</testsuite></testsuites>")
    with pytest.raises(SystemExit, match="more than once"):
        host_gates.open_gates(GATES, report)


@pytest.mark.parametrize("content", [None, "", "<testsuites><testsuite>"])
def test_an_unreadable_or_malformed_report_aborts_instead_of_opening_nothing(
    tmp_path: Path, content: str | None
) -> None:
    report = tmp_path / "r.xml"
    if content is not None:
        report.write_text(content)
    with pytest.raises(SystemExit, match="host-test report"):
        host_gates.open_gates(GATES, report)


def test_the_report_comes_from_the_environment() -> None:
    assert host_gates.report_from_env({}) is None
    assert host_gates.report_from_env({host_gates.ENV_REPORT: "/x/r.xml"}) == Path(
        "/x/r.xml"
    )


def test_the_ci_filter_selects_exactly_the_gate_tests() -> None:
    expression = host_gates.nextest_filter(GATES)
    assert expression.count("test(=") == len(_all_tests())
    for test in _all_tests():
        assert f"(binary_id({test.binary}) & test(={test.name}))" in expression


def test_the_ci_filter_keeps_the_binary_id_and_the_test_name_apart(tmp_path: Path) -> None:
    """A library unit test has a one-part binary id; a nested test name holds `::` itself."""
    gates = tmp_path / "gates.toml"
    gates.write_text(
        '[gate.g.tests]\n"slopvac" = ["top", "config::tests::nested"]\n'
        '"slopvac::it" = ["cli::nested::case"]\n"slopvac::bin/slopvac" = ["main_case"]\n',
        encoding="utf-8",
    )
    loaded = host_gates.load_gates(gates)
    assert loaded == {
        "g": (
            host_gates.HostTest("slopvac", "top"),
            host_gates.HostTest("slopvac", "config::tests::nested"),
            host_gates.HostTest("slopvac::it", "cli::nested::case"),
            host_gates.HostTest("slopvac::bin/slopvac", "main_case"),
        )
    }
    assert host_gates.nextest_filter(loaded).split(" | ") == [
        "(binary_id(slopvac) & test(=config::tests::nested))",
        "(binary_id(slopvac) & test(=top))",
        "(binary_id(slopvac::bin/slopvac) & test(=main_case))",
        "(binary_id(slopvac::it) & test(=cli::nested::case))",
    ]
    report = tmp_path / "r.xml"
    _junit(report, passed=loaded["g"])
    assert host_gates.open_gates(loaded, report) == {"g"}
    _junit(report, passed=loaded["g"][1:])
    assert host_gates.open_gates(loaded, report) == frozenset()


@pytest.mark.parametrize(
    "body",
    [
        'tests = ["slopvac::it::case"]\n',
        "[gate.g.tests]\n",
        '[gate.g.tests]\n"slopvac::it" = []\n',
        '[gate.g.tests]\n"slopvac::it" = "case"\n',
        '[gate.g.tests]\n"slopvac::it" = [1]\n',
    ],
    ids=["flat-list", "no-binary", "empty-binary", "names-not-a-list", "name-not-a-string"],
)
def test_a_gate_that_does_not_name_tests_by_binary_is_rejected(tmp_path: Path, body: str) -> None:
    gates = tmp_path / "gates.toml"
    gates.write_text(body if body.startswith("[") else "[gate.g]\n" + body, encoding="utf-8")
    with pytest.raises(SystemExit, match="gate g needs"):
        host_gates.load_gates(gates)


def _nextest_list(tests: set[host_gates.HostTest]) -> dict[str, set[str]]:
    argv = ["cargo", "nextest", "list", "--message-format", "json"]
    for crate in sorted({t.binary.split("::", 1)[0] for t in tests}):
        argv += ["-p", crate]
    for binary in sorted({t.binary for t in tests}):
        _, _, target = binary.partition("::")
        kind, _, name = target.rpartition("/")
        argv += ["--lib"] if not target else [f"--{kind or 'test'}", name]
    done = subprocess.run(
        argv, cwd=ROOT, capture_output=True, text=True, check=True, timeout=900
    )
    listing = json.loads(done.stdout)["rust-suites"]
    return {
        f"{binary_id}": set(suite["testcases"]) for binary_id, suite in listing.items()
    }


@pytest.mark.skipif(
    shutil.which("cargo-nextest") is None
    and os.environ.get("SLOPVAC_REQUIRE_NEXTEST") != "1",
    reason="cargo-nextest is not installed (CI sets SLOPVAC_REQUIRE_NEXTEST=1)",
)
def test_each_gate_names_host_tests_that_nextest_lists() -> None:
    """A gate that names a test nextest does not list would never open."""
    listed = _nextest_list({t for tests in GATES.values() for t in tests})
    for gate, tests in GATES.items():
        for test in tests:
            assert test.name in listed.get(test.binary, set()), (gate, test)


@pytest.mark.parametrize("sid", recipe_pages.SECTIONS)
def test_each_recipe_section_is_gated_by_the_gate_of_its_own_name(sid: str) -> None:
    assert ALL[sid].gate == sid
    assert sid in GATES


def test_every_gate_has_a_section_and_no_other_scenario_is_gated() -> None:
    assert (
        {s.id for s in ALL.values() if s.gate} == set(recipe_pages.SECTIONS) == set(GATES)
    )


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


@pytest.mark.parametrize(
    ("extra", "reason"),
    [
        ('executable = ["missing.py"]', "names no input file"),
        ('gate = "g"\nexample = true', "not an example"),
        ("host_network = true", "unknown key"),
    ],
)
def test_a_bad_scenario_key_is_refused_for_its_reason(
    tmp_path: Path, extra: str, reason: str
) -> None:
    with pytest.raises(SystemExit, match=reason):
        _load(tmp_path, extra)


def test_the_gate_and_executable_keys_load(tmp_path: Path) -> None:
    loaded = _load(tmp_path, 'executable = ["a.py"]\ngate = "g"')
    assert (loaded.gate, loaded.executable) == ("g", ("a.py",))


def test_an_executable_file_gets_the_execute_bit_and_runs_offline_with_no_namespace(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen: dict[str, object] = {}

    def fake_run(argv, cwd, **_):
        seen["mode"] = (Path(cwd) / "a.py").stat().st_mode & 0o111
        seen["argv"] = list(argv)
        return subprocess.CompletedProcess(argv, 0, "", "")

    firewall = FakeFirewall(other=fake_run)
    monkeypatch.setattr(scenarios.subprocess, "run", firewall)
    monkeypatch.setattr(
        egress.shutil, "which", lambda tool, path=None: f"/usr/sbin/{tool}"
    )
    monkeypatch.setattr(egress, "external_open", lambda: [])
    egress.install(os.getuid())
    scenario = _load(tmp_path, 'executable = ["a.py"]')
    scenarios.run_scenario(scenario, Path("/bin/true"), tmp_path)
    assert seen["mode"] == 0o111
    assert seen["argv"] == ["/bin/true", "--offline", "lint"]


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


def test_the_environment_report_reaches_the_real_build(
    site_obj, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv(host_gates.ENV_REPORT, str(NEXTEST_REPORT))
    pages = build_site.build(site_obj)
    assert recipe_pages.PAGE in pages
    for sid in recipe_pages.SECTIONS:
        assert f"## {ALL[sid].title}\n" in pages[recipe_pages.PAGE]


def test_the_option_names_the_report_that_main_passes_to_the_build(
    site_obj, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    seen: dict[str, Path | None] = {}

    def fake_build(site, *args, host_tests_junit=None, **kwargs):
        seen["report"] = host_tests_junit
        return {}

    monkeypatch.setattr(build_site, "build", fake_build)
    out = tmp_path / "out"
    assert (
        build_site.main(["--out", str(out), "--host-tests-junit", str(NEXTEST_REPORT)])
        == 0
    )
    assert seen["report"] == NEXTEST_REPORT
    build_site.main(
        ["--out", str(out), "--plugins-dir", str(tmp_path), "--host-tests-junit", "r.xml"]
    )
    assert seen["report"] == Path("r.xml")
    build_site.main(["--out", str(out)])
    assert seen["report"] is None


def test_a_guide_cannot_embed_a_gated_scenario_on_the_default_build_path(
    site_obj, tmp_path: Path
) -> None:
    """Without this, a guide would publish a gated section with no report."""
    guides = tmp_path / "guides"
    guides.mkdir()
    (guides / "sneak.md").write_text(
        "# Sneak\n\nA guide.\n\n<!-- embed: scenario/recipe-apply -->\n"
    )
    with pytest.raises(SystemExit, match="unknown embed 'scenario/recipe-apply'"):
        build_site.build(site_obj, guides_dir=guides)


def test_the_default_embeds_hold_the_ungated_scenarios_only(slopvac_binary: Path) -> None:  # noqa: F811
    embeds = build_site.guide_embeds(slopvac_binary)
    for sid, s in ALL.items():
        assert (f"scenario/{sid}" in embeds) == (not s.gate), sid


def test_llms_files_omit_a_recipe_section_whose_host_test_has_not_passed(
    site_obj, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    # CI exports a passing report before pytest runs; the report-free build must not read it.
    monkeypatch.delenv(host_gates.ENV_REPORT, raising=False)
    preview, apply_ = ALL["recipe-preview-check"], ALL["recipe-apply"]
    only_preview = _junit(tmp_path / "p.xml", passed=list(GATES[preview.gate]))

    none = _build(site_obj, None)
    part = _build(site_obj, only_preview)

    assert not any(_mentions(none, "recipe-preview-check").values())
    assert _mentions(part, "recipe-preview-check")["llms-full"]
    assert not _mentions(part, "recipe-apply")["llms-full"]
    assert f"## {apply_.title}\n" not in part[recipe_pages.PAGE]
