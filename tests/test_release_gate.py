from __future__ import annotations

import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tomllib
import urllib.parse
from datetime import UTC, datetime, timedelta
from pathlib import Path

import pytest

from tests.workflow_expr import render
from tests.workflow_files import load

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_gate.py"
SPEC = importlib.util.spec_from_file_location("release_gate", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)

NEXTEST = ["cargo", "nextest", "run", "--workspace", "--no-tests=fail", "-E"]


def module_tests(prefix: str) -> str:
    """The gate's filterset for a module prefix, after at most one leading module."""
    return f"test(/^([a-z0-9_]+::)?{prefix}/)"

COMMANDS = {
    "golden": [*NEXTEST, module_tests("golden::")],
    "accuracy": [*NEXTEST, module_tests("accuracy::")],
    "compat-preserve": [*NEXTEST, module_tests("compat::preserve")],
    "compat-preserve-python": ["python3", "-m", "pytest", "-q", "-m", "compat"],
    "conformance": [*NEXTEST, module_tests("conformance::")],
    "conformance-sdk": [
        "python3", "-m", "pytest", "-q", "-m", "conformance", "packages/slopvac-plugin/tests",
    ],
    "html-snapshots": [
        *NEXTEST,
        "package(slopvac-report) & binary(it) & test(/^snapshots_all_formats::(binary_)?html$/)",
    ],
    "conformance-contract": ["python3", "-m", "pytest", "-q", "tests/contract"],
    "migration-e2e": [*NEXTEST, module_tests("migration_e2e::")],
    "perf-budgets": [*NEXTEST, module_tests("perf_budget::")],
    "perf-installed-binary": [
        "python3",
        "scripts/perf/binary_bench.py",
        "run",
        "--binary",
        "target/release/slopvac",
        "--budgets",
        "scripts/perf/binary-budgets.toml",
        "--enforce",
    ],
    "landing-real": [
        "python3", "-m", "pytest", "-q", "-m", "landing_real", "tests/docs/test_landing.py",
    ],
}
TRIPLES = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
]
EVIDENCE_IDS = [
    "security-review",
    *(f"signed-artifacts-{t}" for t in TRIPLES),
    "action-contract",
    "hook-contract",
    "policies-doc",
    "accessibility-manual-pass",
    "release-validation",
]
CANDIDATE_TAG = "rc/v3.0.0-rc.1"
CANDIDATE_SHA = "0123456789abcdef0123456789abcdef01234567"
OTHER_SHA = "fedcba9876543210fedcba9876543210fedcba98"


def issue(bead_id: str, **extra) -> dict:
    return {"id": bead_id, "status": "open", "labels": [], **extra}


def fake_git(tag_sha: str | None = CANDIDATE_SHA, head_sha: str = CANDIDATE_SHA):
    """Answer `git rev-parse`: the candidate tag and HEAD resolve to the given SHAs."""

    def answer(argv):
        rev = argv[-1]
        sha = head_sha if rev == "HEAD" else tag_sha
        if sha is None or argv[1] != "rev-parse":
            return subprocess.CompletedProcess(argv, 1, "", "fatal: bad revision")
        return subprocess.CompletedProcess(argv, 0, sha + "\n", "")

    return answer


def fake_runner(beads: dict[str, list[dict]], command_exit: int = 0, git=None):
    answer_git = git or fake_git()

    def runner(argv):
        if argv[0] == "git":
            return answer_git(argv)
        if argv[0] == "bd":
            label = argv[argv.index("--label") + 1]
            return subprocess.CompletedProcess(
                argv, 0, json.dumps(beads.get(label, [])), ""
            )
        target = junit_path(argv)
        if target is not None and command_exit == 0:
            target.write_text(junit("pass"), encoding="utf-8")
        return subprocess.CompletedProcess(argv, command_exit, "", "boom")

    return runner


def tracker_says(stdout: str, returncode: int = 0):
    def runner(argv):
        return subprocess.CompletedProcess(argv, returncode, stdout, "")

    return runner


def by_id(results):
    return {r.id: r for r in results}


@pytest.fixture(autouse=True)
def tools_installed(monkeypatch):
    """Pretend every tool but `no-such-*` is installed; fake runners decide outcomes."""
    monkeypatch.setattr(
        gate.shutil, "which", lambda name: None if name.startswith("no-such") else name
    )


@pytest.fixture(autouse=True)
def docs_released_passes(monkeypatch):
    """An enforced docs-released item reads the tree of a real git tag, so here it
    passes; tests/test_release_gate_docs.py covers it against tagged repositories."""

    def passes(root, tag, *, candidate, full):
        return gate.Result("docs-released", "User install docs pin no prerelease", "pass", "")

    monkeypatch.setattr(gate, "check_docs_released", passes)


def item_toml(item_id: str, **overrides) -> str:
    fields = {
        "id": item_id,
        "status": "pass",
        "evidence": [f"https://example.com/evidence/{item_id}"],
        "approver": "lead",
        "date": "2026-11-14",
        **overrides,
    }
    lines = []
    for key, value in fields.items():
        if value is None:
            continue
        rendered = value if key == "date" else json.dumps(value)
        lines.append(f"{key} = {rendered}")
    return "[[item]]\n" + "\n".join(lines) + "\n"


def write_evidence(
    path: Path,
    *,
    skip: str = "",
    validation: dict | None = None,
    smoke: dict | None = None,
    **overrides_for_first,
) -> Path:
    """Write a full evidence file; `overrides_for_first` apply to security-review,
    `validation` to release-validation, which records the candidate SHA, and `smoke` to
    the four signed-artifacts records, which record the candidate tag and SHA.
    """
    body = ""
    for item_id in EVIDENCE_IDS:
        if item_id == skip:
            continue
        extra = overrides_for_first if item_id == "security-review" else {}
        if item_id == "release-validation":
            extra = {"candidate": CANDIDATE_SHA, **(validation or {})}
        if item_id.startswith("signed-artifacts-"):
            extra = {
                "candidate_tag": CANDIDATE_TAG,
                "candidate": CANDIDATE_SHA,
                **(smoke or {}),
            }
        body += item_toml(item_id, **extra)
    path.write_text(body, encoding="utf-8")
    return path


@pytest.fixture
def evidence(tmp_path):
    return write_evidence(tmp_path / "release-evidence.toml")


CONFIG = {
    "beads": {"release_label": "release:3.0.0", "allowed_open": ["epic"]},
    "command": [
        {"id": suite, "title": suite, "run": run} for suite, run in COMMANDS.items()
    ],
}


def gate_with(runner, evidence_path, config=CONFIG):
    return gate.run_gate(config, runner, evidence_path, candidate=CANDIDATE_TAG)


def test_clean_state_passes(evidence):
    results = gate_with(fake_runner({}), evidence)
    assert {r.status for r in results} == {"pass"}
    assert gate.exit_code(results) == 0


def test_open_release_bead_fails_but_allowed_one_does_not(evidence):
    beads = {"release:3.0.0": [issue("epic"), issue("b.1")]}
    result = by_id(gate_with(fake_runner(beads), evidence))["release-beads"]
    assert result.status == "fail"
    assert "b.1" in result.evidence and "epic" not in result.evidence


def test_open_stub_fails(evidence):
    results = gate_with(fake_runner({"stub": [issue("s.1")]}), evidence)
    assert by_id(results)["no-stubs"].status == "fail"


@pytest.mark.parametrize(
    ("task", "swap"),
    [
        (issue("t.1", dependencies=[{"id": "s.1"}]), issue("s.1")),
        (issue("t.1", comments=["built against STUB(s.1)"]), issue("s.1")),
        (issue("t.1"), issue("s.1", description="swaps the stub in t.1")),
    ],
)
def test_soft_blocked_with_open_swap_fails(evidence, task, swap):
    beads = {"soft-blocked": [task], "stub": [swap]}
    result = by_id(gate_with(fake_runner(beads), evidence))["soft-blocked"]
    assert (result.status, result.evidence) == ("fail", "t.1 -> s.1")


def test_soft_blocked_id_prefix_is_not_a_match(evidence):
    beads = {
        "soft-blocked": [issue("t.1")],
        "stub": [issue("s.1", description="swaps t.12")],
    }
    results = gate_with(fake_runner(beads), evidence)
    assert by_id(results)["soft-blocked"].status == "pass"


def test_soft_blocked_with_closed_swap_passes(evidence):
    beads = {"soft-blocked": [issue("t.1", comments=["STUB(s.1)"])]}
    results = gate_with(fake_runner(beads), evidence)
    assert by_id(results)["soft-blocked"].status == "pass"


def test_failing_command_fails_the_gate(evidence):
    results = gate_with(fake_runner({}, command_exit=3), evidence)
    assert by_id(results)["golden"].status == "fail"
    assert gate.exit_code(results) == 1


def test_missing_tool_is_incomplete_not_pass(evidence, monkeypatch):
    monkeypatch.setattr(gate.shutil, "which", lambda name: None)
    results = gate_with(fake_runner({}), evidence)
    assert by_id(results)["golden"].status == "incomplete"
    assert gate.exit_code(results) == 2


def test_missing_nextest_is_incomplete_not_fail(cli, evidence, monkeypatch):
    monkeypatch.setattr(
        gate.shutil, "which", lambda name: None if name == "cargo-nextest" else name
    )
    code, rows = cli(evidence)
    statuses = {r["id"]: r["status"] for r in rows}
    assert code == 2
    assert {
        statuses[i]
        for i in ("golden", "migration-e2e", "conformance", "perf-budgets")
    } == {"incomplete"}
    assert "fail" not in statuses.values()


def test_missing_tracker_is_incomplete(evidence):
    def runner(argv):
        raise FileNotFoundError(2, "missing", "bd")

    results = gate.run_gate({}, runner, evidence)
    assert by_id(results)["release-beads"].status == "incomplete"


# --- tracker output validation -------------------------------------------


@pytest.mark.parametrize(
    "stdout",
    [
        "",
        "not json",
        "{}",
        '"[]"',
        "null",
        "[1]",
        "[{}]",
        '[{"id": "a", "status": "open"}]',
        '[{"id": "", "status": "open", "labels": []}]',
        '[{"id": "a", "status": "open", "labels": "stub"}]',
    ],
)
def test_malformed_tracker_output_is_not_a_pass(evidence, stdout):
    results = gate_with(tracker_says(stdout), evidence)
    assert by_id(results)["no-stubs"].status == "incomplete"
    assert gate.exit_code(results) != 0


def test_tracker_failure_is_not_a_pass(evidence):
    results = gate_with(tracker_says("[]", returncode=1), evidence)
    assert by_id(results)["no-stubs"].status == "incomplete"


def test_empty_array_means_no_issues(evidence):
    results = gate_with(tracker_says("[]"), evidence)
    assert by_id(results)["no-stubs"].status == "pass"


# --- suite pinning ---------------------------------------------------------


def config_with(suite: str, run: list[str]) -> dict:
    return {
        "command": [
            {**c, "run": run} if c["id"] == suite else c for c in CONFIG["command"]
        ]
    }


def test_shipped_config_lists_the_required_items():
    config = tomllib.loads(
        (SCRIPT.parent / "release-gate.toml").read_text(encoding="utf-8")
    )
    assert {c["id"]: c["run"] for c in config["command"]} == COMMANDS
    assert gate.check_suites_configured(config).status == "pass"


def test_the_trusted_commands_are_exactly_these():
    assert {k: list(v) for k, v in gate.TRUSTED_COMMANDS.items()} == COMMANDS


def test_a_valid_config_is_accepted():
    assert gate.check_suites_configured(CONFIG).status == "pass"


def test_a_config_missing_a_mandatory_suite_fails():
    config = {"command": [c for c in CONFIG["command"] if c["id"] != "migration-e2e"]}
    result = gate.check_suites_configured(config)
    assert (result.status, "migration-e2e" in result.evidence) == ("fail", True)


@pytest.mark.parametrize(
    "run",
    [
        ["true"],
        ["python3", "-c", "pass"],
        ["no-such-tool-xyz"],
        [],
    ],
)
def test_a_no_op_or_unknown_command_is_rejected(run):
    result = gate.check_suites_configured(config_with("golden", run))
    assert (result.status, "golden" in result.evidence) == ("fail", True)


@pytest.mark.parametrize(
    "run",
    [
        # Missing --no-tests=fail.
        ["cargo", "nextest", "run", "--workspace", "-E", "test(/^golden::/)"],
        # Extra flag that could change what runs.
        [*COMMANDS["golden"], "--run-ignored", "all"],
        # Flags in another order.
        [
            "cargo",
            "nextest",
            "run",
            "--no-tests=fail",
            "--workspace",
            "-E",
            "test(/^golden::/)",
        ],
        # Different subcommand.
        [
            "cargo",
            "nextest",
            "list",
            "--workspace",
            "--no-tests=fail",
            "-E",
            "test(/^golden::/)",
        ],
        # Filter selects another suite.
        [*NEXTEST, "test(/^accuracy::/)"],
        # Negated prefix: the string still contains `golden::`.
        [*NEXTEST, "not test(/^golden::/) | test(/^nothing::/)"],
        # Prefix kept, everything else also selected.
        [*NEXTEST, "test(/^golden::/) | all()"],
        # Different runner.
        ["cargo", "test", "golden::"],
    ],
)
def test_an_alternative_nextest_form_is_rejected(run):
    result = gate.check_suites_configured(config_with("golden", run))
    assert (result.status, "golden" in result.evidence) == ("fail", True)


@pytest.mark.parametrize(
    "run",
    [
        ["python3", "-m", "pytest", "-q", "tests/contract/test_schemas.py"],
        ["python3", "-m", "pytest", "-q", "-k", "nothing", "tests/contract"],
        ["python3", "-m", "pytest", "-q"],
    ],
)
def test_a_narrowed_pytest_command_is_rejected(run):
    result = gate.check_suites_configured(config_with("conformance-contract", run))
    assert result.status == "fail"


def test_the_installed_binary_check_cannot_drop_enforcement():
    run = [a for a in COMMANDS["perf-installed-binary"] if a != "--enforce"]
    result = gate.check_suites_configured(config_with("perf-installed-binary", run))
    assert result.status == "fail"


def test_an_unlisted_extra_command_is_rejected():
    config = {
        "command": [*CONFIG["command"], {"id": "extra", "title": "x", "run": ["true"]}]
    }
    result = gate.check_suites_configured(config)
    assert (result.status, "extra" in result.evidence) == ("fail", True)


@pytest.mark.parametrize("bad_id", [["golden"], 7])
def test_a_non_string_command_id_is_reported_not_raised(evidence, bad_id):
    config = {"command": [*CONFIG["command"], {"id": bad_id, "run": ["true"]}]}
    result = gate.check_suites_configured(config)
    assert (result.status, "must be a string" in result.evidence) == ("fail", True)
    assert gate_with(fake_runner({}), evidence, config)


def test_a_rejected_command_is_never_run(evidence):
    ran = []

    def runner(argv):
        ran.append(argv[0])
        return subprocess.CompletedProcess(argv, 0, "[]", "")

    gate_with(runner, evidence, config_with("golden", ["true"]))
    assert "true" not in ran


def test_commands_run_from_the_repository_root(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    done = gate.run_process([sys.executable, "-c", "import os; print(os.getcwd())"])
    expected = Path(__file__).resolve().parents[1]
    assert Path(done.stdout.strip()).resolve() == expected


@pytest.mark.skipif(
    shutil.which("cargo") is None or shutil.which("cargo-nextest") is None,
    reason="cargo-nextest is not installed",
)
def test_a_suite_that_matches_no_tests_fails_the_gate(tmp_path, monkeypatch):
    """The shipped nextest command, run against a crate with no `golden::` test."""
    monkeypatch.undo()  # use the real shutil.which
    crate = tmp_path / "probe"
    (crate / "src").mkdir(parents=True)
    (crate / "Cargo.toml").write_text(
        '[package]\nname = "probe"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n',
        encoding="utf-8",
    )
    (crate / "src" / "lib.rs").write_text(
        "#[cfg(test)]\nmod other {\n    #[test]\n    fn passes() {}\n}\n",
        encoding="utf-8",
    )
    shipped = tomllib.loads(
        (SCRIPT.parent / "release-gate.toml").read_text(encoding="utf-8")
    )
    entry = next(c for c in shipped["command"] if c["id"] == "golden")

    def in_probe(argv):
        return subprocess.run(
            argv, capture_output=True, text=True, check=False, cwd=crate
        )

    result = gate.check_command(in_probe, entry)
    assert result.status == "fail"


# --- recorded evidence -----------------------------------------------------


def test_every_manual_approval_is_a_mandatory_item():
    assert list(gate.MANDATORY_EVIDENCE) == EVIDENCE_IDS


def test_suites_green_without_an_evidence_file_fails(tmp_path):
    results = gate_with(fake_runner({}), tmp_path / "absent.toml")
    assert gate.exit_code(results) == 1
    assert {r.status for r in results if r.id.startswith("evidence:")} == {"fail"}


def test_a_complete_evidence_file_passes_every_item(evidence):
    results = gate.check_evidence(evidence)
    assert [r.id for r in results] == [f"evidence:{i}" for i in EVIDENCE_IDS]
    assert {r.status for r in results} == {"pass"}


@pytest.mark.parametrize("missing", EVIDENCE_IDS)
def test_a_missing_item_fails_only_that_item(tmp_path, missing):
    path = write_evidence(tmp_path / "e.toml", skip=missing)
    failing = [r.id for r in gate.check_evidence(path) if r.status == "fail"]
    assert failing == [f"evidence:{missing}"]


@pytest.mark.parametrize(
    "override",
    [
        {"status": "pending"},
        {"status": "fail"},
        {"status": "PASS"},
        {"status": None},
        {"evidence": []},
        {"evidence": None},
        {"evidence": ["http://example.com/x"]},
        {"evidence": ["ftp://example.com/x"]},
        {"evidence": ["https://"]},
        {"evidence": ["not a url"]},
        {"evidence": ["https://example.com/ok", "http://example.com/bad"]},
        {"approver": ""},
        {"approver": None},
        {"date": None},
        {"date": '"2026-11-14"'},
    ],
)
def test_an_incomplete_record_is_not_a_pass(tmp_path, override):
    path = write_evidence(tmp_path / "e.toml", **override)
    results = by_id(gate.check_evidence(path))
    assert results["evidence:security-review"].status == "fail"
    assert gate.exit_code(list(results.values())) == 1


def test_an_unknown_key_in_a_record_is_rejected(tmp_path):
    path = write_evidence(tmp_path / "e.toml", notes="looks fine")
    results = by_id(gate.check_evidence(path))
    assert results["evidence-file"].status == "fail"
    assert "notes" in results["evidence-file"].evidence


def test_an_unknown_item_id_is_rejected(tmp_path):
    path = write_evidence(tmp_path / "e.toml")
    path.write_text(path.read_text() + item_toml("made-up"), encoding="utf-8")
    results = by_id(gate.check_evidence(path))
    assert "made-up" in results["evidence-file"].evidence


def test_a_duplicate_item_is_rejected(tmp_path):
    path = write_evidence(tmp_path / "e.toml")
    path.write_text(path.read_text() + item_toml("security-review"), encoding="utf-8")
    results = by_id(gate.check_evidence(path))
    assert "duplicate" in results["evidence-file"].evidence


def test_an_unknown_top_level_key_is_rejected(tmp_path):
    path = write_evidence(tmp_path / "e.toml")
    path.write_text("waived = true\n" + path.read_text(), encoding="utf-8")
    assert by_id(gate.check_evidence(path))["evidence-file"].status == "fail"


def test_a_malformed_evidence_file_fails_every_item(tmp_path):
    path = tmp_path / "e.toml"
    path.write_text("[[item\n", encoding="utf-8")
    results = gate.check_evidence(path)
    assert len(results) == len(EVIDENCE_IDS)
    assert {r.status for r in results} == {"fail"}


def _bare_cr(path: Path) -> Path:
    """End every line with a bare carriage return, which TOML forbids.

    Text-mode reading would turn each one into a newline, so the file would parse.
    """
    path.write_bytes(path.read_bytes().replace(b"\n", b"\r"))
    return path


def _latin1_approver(path: Path) -> Path:
    path.write_bytes(path.read_bytes().replace(b'"lead"', b'"l\xe9ad"', 1))
    return path


@pytest.mark.parametrize("spoil", [_bare_cr, _latin1_approver], ids=["bare-cr", "not-utf8"])
def test_an_evidence_file_read_as_bytes_fails_every_item_when_unusable(tmp_path, spoil):
    path = spoil(write_evidence(tmp_path / "e.toml"))
    results = gate.check_evidence(path)
    assert len(results) == len(EVIDENCE_IDS)
    assert {r.status for r in results} == {"fail"}
    assert all("unusable" in r.evidence for r in results)


@pytest.mark.parametrize("bad_id", ['["security-review"]', "7"])
def test_a_non_string_evidence_id_is_an_evidence_file_failure(tmp_path, bad_id):
    path = write_evidence(tmp_path / "e.toml")
    path.write_text(path.read_text() + f"[[item]]\nid = {bad_id}\n", encoding="utf-8")
    results = by_id(gate.check_evidence(path))
    assert results["evidence-file"].status == "fail"
    assert "must be a string" in results["evidence-file"].evidence
    assert results["evidence:security-review"].status == "pass"


# --- command line ------------------------------------------------------------


# 3 tracker items + suites-configured + compat-pending + 12 commands + 10 approvals.
EXPECTED_IDS = sorted([
    "release-beads", "no-stubs", "soft-blocked", "suites-configured", "compat-pending",
    "docs-released", *COMMANDS, *(f"evidence:{i}" for i in EVIDENCE_IDS),
])


@pytest.fixture
def cli(monkeypatch, capsys):
    """Run `main` with a fake runner; return (exit code, parsed JSON rows)."""

    def run(evidence_path, beads=None, runner=None):
        monkeypatch.setattr(gate, "run_process", runner or fake_runner(beads or {}))
        code = gate.main(
            ["--json", "--evidence", str(evidence_path), "--candidate", CANDIDATE_TAG]
        )
        return code, json.loads(capsys.readouterr().out)

    return run


def test_main_exits_zero_and_lists_every_item(cli, evidence):
    code, rows = cli(evidence)
    assert code == 0
    assert sorted(r["id"] for r in rows) == EXPECTED_IDS
    assert len(rows) == 28
    assert {r["status"] for r in rows} == {"pass"}


def test_main_exits_one_when_the_evidence_file_is_absent(cli, tmp_path):
    code, rows = cli(tmp_path / "absent.toml")
    statuses = {r["id"]: r["status"] for r in rows}
    assert code == 1
    assert statuses["evidence:security-review"] == "fail"
    assert statuses["golden"] == "pass"


def test_main_exits_two_when_only_the_tracker_is_unavailable(cli, evidence):
    def no_bd(argv):
        if argv[0] == "bd":
            raise FileNotFoundError(2, "missing", "bd")
        target = junit_path(argv)
        if target is not None:
            target.write_text(junit("pass"), encoding="utf-8")
        return subprocess.CompletedProcess(argv, 0, "", "")

    code, rows = cli(evidence, runner=no_bd)
    assert code == 2
    assert {r["status"] for r in rows} == {"pass", "incomplete"}


def test_main_forwards_the_evidence_path(cli, tmp_path):
    missing = "hook-contract"
    path = write_evidence(tmp_path / "custom.toml", skip=missing)
    code, rows = cli(path)
    failing = [r["id"] for r in rows if r["status"] == "fail"]
    # The default path does not exist, so only the one skipped item failing
    # shows the custom file was the one read.
    assert (code, failing) == (1, [f"evidence:{missing}"])


def test_main_prints_a_table_by_default(cli, monkeypatch, capsys, evidence):
    _, rows = cli(evidence)
    assert sorted(r["id"] for r in rows) == EXPECTED_IDS
    monkeypatch.setattr(gate, "run_process", fake_runner({}))
    assert (
        gate.main(["--evidence", str(evidence), "--candidate", CANDIDATE_TAG]) == 0
    )
    out = capsys.readouterr().out.splitlines()
    assert out[0] == "| Item | Status | Evidence |"
    table = [[c.strip() for c in row.strip("|").split("|")] for row in out[2:]]
    # One table row per JSON row: the same items in the same order, none dropped.
    assert [row[0] for row in table] == [r["title"] for r in rows]
    assert [row[1].lower() for row in table] == [r["status"] for r in rows]
    assert len(table) == 28


# --- command-only mode -------------------------------------------------------


@pytest.fixture
def commands_only_cli(monkeypatch, capsys, tmp_path):
    """Run `main --commands-only`; return (exit code, rows, argv of every process run).

    The evidence path never exists, so a read of it would show up as failing rows.
    """

    def run(runner=None, config=None):
        calls: list[list[str]] = []
        inner = runner or fake_runner({})

        def recording(argv):
            calls.append(list(argv))
            return inner(argv)

        monkeypatch.setattr(gate, "run_process", recording)
        args = [
            "--json",
            "--commands-only",
            "--evidence",
            str(tmp_path / "absent.toml"),
        ]
        if config is not None:
            path = tmp_path / "gate.toml"
            path.write_text(config, encoding="utf-8")
            args += ["--config", str(path)]
        try:
            code = gate.main(args)
        except SystemExit as err:
            raise AssertionError(
                f"main exited {err.code}: {capsys.readouterr().err}"
            ) from err
        return code, json.loads(capsys.readouterr().out), calls

    return run


def test_commands_only_runs_the_twelve_items_and_nothing_else(commands_only_cli):
    code, rows, _ = commands_only_cli()
    assert code == 0
    assert [r["id"] for r in rows] == ["suites-configured", "compat-pending", "docs-released", *COMMANDS]
    assert {r["status"] for r in rows} == {"pass"}


def test_commands_only_never_runs_the_tracker_or_reads_the_evidence(commands_only_cli):
    _, rows, calls = commands_only_cli()
    assert [c for c in calls if c[0] == "bd"] == []
    # The SDK conformance item adds a JUnit report option to its pinned argv.
    plain = [[a for a in c if not a.startswith("--junitxml=")] for c in calls]
    assert plain == list(COMMANDS.values())
    assert not [r for r in rows if r["id"].startswith("evidence")]


def test_commands_only_exits_one_when_an_item_fails(commands_only_cli):
    code, rows, _ = commands_only_cli(runner=fake_runner({}, command_exit=3))
    assert code == 1
    assert {r["status"] for r in rows if r["id"] in COMMANDS} == {"fail", "incomplete"}
    assert {r["id"] for r in rows if r["status"] == "incomplete"} == {
        "perf-installed-binary"
    }


def test_commands_only_exits_two_when_a_tool_is_missing(commands_only_cli, monkeypatch):
    monkeypatch.setattr(
        gate.shutil, "which", lambda name: None if name == "cargo-nextest" else name
    )
    code, rows, _ = commands_only_cli()
    statuses = {r["id"]: r["status"] for r in rows}
    assert code == 2
    assert statuses["golden"] == "incomplete"
    assert statuses["conformance-contract"] == "pass"
    assert "fail" not in statuses.values()


def test_commands_only_still_rejects_a_tampered_command(commands_only_cli):
    shipped = (gate.REPO_ROOT / "scripts" / "release-gate.toml").read_text("utf-8")
    tampered = shipped.replace(f'"{module_tests("golden::")}"', '"test(/^nothing::/)"')
    assert tampered != shipped
    code, rows, calls = commands_only_cli(config=tampered)
    statuses = {r["id"]: r["status"] for r in rows}
    assert code == 1
    assert statuses["suites-configured"] == "fail"
    assert "golden" not in statuses
    assert not any("test(/^nothing::/)" in c for c in calls)


def test_a_config_with_a_bare_carriage_return_is_refused(monkeypatch, tmp_path):
    """The config is read as bytes, like the pending list and the evidence file."""
    calls: list[list[str]] = []
    monkeypatch.setattr(gate, "run_process", lambda argv: calls.append(list(argv)))
    shipped = (gate.REPO_ROOT / "scripts" / "release-gate.toml").read_bytes()
    config = tmp_path / "gate.toml"
    config.write_bytes(shipped.replace(b"\n", b"\r"))
    with pytest.raises(tomllib.TOMLDecodeError):
        gate.main(["--commands-only", "--config", str(config)])
    assert calls == []


def test_the_help_text_names_the_commands_only_flag(capsys):
    with pytest.raises(SystemExit) as raised:
        gate.main(["--help"])
    assert raised.value.code == 0
    assert "--commands-only" in capsys.readouterr().out


def test_commands_only_exits_one_when_an_item_fails_and_another_is_incomplete(
    commands_only_cli, monkeypatch
):
    monkeypatch.setattr(
        gate.shutil,
        "which",
        lambda name: None if name == "cargo-nextest" else name,
    )

    def pytest_fails(argv):
        code = 3 if argv[:3] == ["python3", "-m", "pytest"] else 0
        return subprocess.CompletedProcess(argv, code, "", "boom")

    code, rows, _ = commands_only_cli(runner=pytest_fails)
    statuses = {r["id"]: r["status"] for r in rows}
    assert statuses["golden"] == "incomplete"
    assert statuses["conformance-contract"] == "fail"
    assert code == 1


# --- compatibility preserve rows ----------------------------------------------

MODES = ["full", "commands-only"]
RC_TAG = "rc/v3.0.0-rc.1"
STABLE_TAG = "v3.0.0"
# Each tag kind the rulings name; None runs without --tag.
ALL_TAGS = [RC_TAG, STABLE_TAG, None]
TAG_IDS = ["rc", "stable", "none"]
COMPAT_PYTHON = COMMANDS["compat-preserve-python"]
PENDING_ROWS = [
    ("action:input:config", "slopvac-8l4.13.6"),
    ("hook:slopvac", "slopvac-8l4.12.1"),
]
# Substrings of the two notices the rulings ask for, compared in lower case.
NO_TAG_NOTICE = "no --tag given"
NO_COMPAT_TEST_NOTICE = "no python test carries the compat marker"


def write_pending(path: Path, rows=PENDING_ROWS) -> Path:
    body = "# Preserve rows that no tagged test proves yet.\n"
    for row_id, owner in rows:
        body += f'\n[[row]]\nid = "{row_id}"\nowner = "{owner}"\n'
    path.write_text(body, encoding="utf-8")
    return path


@pytest.fixture
def run_main(monkeypatch, capsys, tmp_path):
    """Run `main --json` in either mode; return (exit code, rows by id, argv run).

    Full mode reads a complete evidence file and a clean tracker, so only the item under
    test can change the exit code.
    """

    def run(mode, *, tag=None, pending=None, runner=None):
        calls: list[list[str]] = []
        inner = runner or fake_runner({})

        def recording(argv):
            calls.append(list(argv))
            return inner(argv)

        monkeypatch.setattr(gate, "run_process", recording)
        evidence = write_evidence(tmp_path / "release-evidence.toml")
        args = ["--json", "--evidence", str(evidence)]
        if mode == "commands-only":
            args.append("--commands-only")
        else:
            args += ["--candidate", CANDIDATE_TAG]
        if tag is not None:
            args += ["--tag", tag]
        if pending is not None:
            args += ["--pending", str(pending)]
        try:
            code = gate.main(args)
        except SystemExit as err:
            raise AssertionError(
                f"main exited {err.code}: {capsys.readouterr().err}"
            ) from err
        rows = {r["id"]: r for r in json.loads(capsys.readouterr().out)}
        return code, rows, calls

    return run


def junit(*cases: str) -> str:
    """A pytest JUnit report. Each case is `pass`, `skip`, `fail` or `error`."""
    child = {
        "pass": "",
        "skip": '<skipped type="pytest.skip" message="skipped"/>',
        "fail": '<failure message="boom"/>',
        "error": '<error message="boom"/>',
    }
    body = "".join(
        f'<testcase classname="tests.test_x" name="test_{i}">{child[c]}</testcase>'
        for i, c in enumerate(cases)
    )
    totals = (
        f'tests="{len(cases)}" skipped="{cases.count("skip")}" '
        f'failures="{cases.count("fail")}" errors="{cases.count("error")}"'
    )
    return (
        '<?xml version="1.0"?><testsuites>'
        f'<testsuite name="pytest" {totals}>{body}</testsuite></testsuites>'
    )


def junit_path(argv) -> Path | None:
    for arg in argv:
        if arg.startswith("--junitxml="):
            return Path(arg.removeprefix("--junitxml="))
    return None


def compat_python_exits(code: int, report: str | None = None):
    """Run every command with exit 0 except the compat pytest, which exits `code`.

    The compat pytest writes `report` (one passed test by default) where it is asked to.
    """

    def runner(argv):
        if argv[0] == "git":
            return fake_git()(argv)
        if argv[0] == "bd":
            return subprocess.CompletedProcess(argv, 0, "[]", "")
        target = junit_path(argv)
        if list(argv[: len(COMPAT_PYTHON)]) != COMPAT_PYTHON:
            if target is not None:
                target.write_text(junit("pass"), encoding="utf-8")
            return subprocess.CompletedProcess(argv, 0, "", "")
        if target is not None and report != "":
            target.write_text(report or junit("pass"), encoding="utf-8")
        return subprocess.CompletedProcess(argv, code, "", "")

    return runner


@pytest.mark.parametrize("mode", MODES)
def test_both_modes_check_the_pending_list_and_run_the_python_preserve_tests(
    run_main, tmp_path, mode
):
    _, rows, calls = run_main(
        mode, tag=STABLE_TAG, pending=write_pending(tmp_path / "p.toml", [])
    )
    assert {"compat-pending", "compat-preserve-python"} <= set(rows)
    compat = [c for c in calls if c[: len(COMPAT_PYTHON)] == COMPAT_PYTHON]
    assert len(compat) == 1
    appended = compat[0][len(COMPAT_PYTHON) :]
    assert len(appended) == 1 and appended[0].startswith("--junitxml=")


@pytest.mark.parametrize("mode", MODES)
def test_an_rc_tag_passes_and_lists_each_pending_row_with_its_owner(
    run_main, tmp_path, mode
):
    code, rows, _ = run_main(
        mode, tag=RC_TAG, pending=write_pending(tmp_path / "p.toml")
    )
    row = rows["compat-pending"]
    assert (code, row["status"]) == (0, "pass")
    for row_id, owner in PENDING_ROWS:
        assert f"{row_id} ({owner})" in row["evidence"]


@pytest.mark.parametrize("mode", MODES)
def test_a_stable_tag_with_pending_rows_fails(run_main, tmp_path, mode):
    code, rows, _ = run_main(
        mode, tag=STABLE_TAG, pending=write_pending(tmp_path / "p.toml")
    )
    assert (code, rows["compat-pending"]["status"]) == (1, "fail")


@pytest.mark.parametrize("mode", MODES)
def test_a_stable_tag_with_no_pending_rows_passes(run_main, tmp_path, mode):
    code, rows, _ = run_main(
        mode, tag=STABLE_TAG, pending=write_pending(tmp_path / "p.toml", [])
    )
    assert (code, rows["compat-pending"]["status"]) == (0, "pass")


@pytest.mark.parametrize("mode", MODES)
def test_no_tag_passes_lists_the_rows_and_says_no_tag_was_given(
    run_main, tmp_path, mode
):
    code, rows, _ = run_main(mode, pending=write_pending(tmp_path / "p.toml"))
    row = rows["compat-pending"]
    assert (code, row["status"]) == (0, "pass")
    for row_id, owner in PENDING_ROWS:
        assert f"{row_id} ({owner})" in row["evidence"]
    assert NO_TAG_NOTICE in row["evidence"].lower()


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize(
    "tag",
    [
        "",
        "main",
        "3.0.0",
        "v3.0",
        "v03.0.0",
        "rc/v3.0.0",
        "rc/v3.0.0-rc.0",
        "rc/v3.0.0-rc.1x",
        "v3.0.0-rc.1",
        "refs/tags/v3.0.0",
        "v3.0.0\n",
    ],
)
def test_a_tag_of_neither_form_is_incomplete(run_main, tmp_path, mode, tag):
    code, rows, _ = run_main(mode, tag=tag, pending=write_pending(tmp_path / "p.toml"))
    assert (code, rows["compat-pending"]["status"]) == (2, "incomplete")


def _missing(path: Path) -> Path:
    return path


def _directory(path: Path) -> Path:
    path.mkdir()
    return path


def _not_utf8(path: Path) -> Path:
    path.write_bytes(b'[[row]]\nid = "\xff"\nowner = "x"\n')
    return path


def _text(text: str):
    def write(path: Path) -> Path:
        path.write_text(text, encoding="utf-8")
        return path

    return write


def _bytes(data: bytes):
    """Write the bytes as they are, so no newline translation can change them."""

    def write(path: Path) -> Path:
        path.write_bytes(data)
        return path

    return write


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("tag", ALL_TAGS, ids=TAG_IDS)
@pytest.mark.parametrize(
    "make",
    [
        _missing,
        _directory,
        _not_utf8,
        _text("[[row]\nid = 1\n"),
        # TOML forbids a bare carriage return; text-mode reading would turn it into
        # a newline and the list would parse as empty.
        _bytes(b"row = []\r"),
        _text("row = 1\n"),
        _text('[[row]]\nid = "hook:slopvac"\n'),
        _text('[[row]]\nid = 7\nowner = "slopvac-8l4.12.1"\n'),
        # A misspelled top-level key must not read as an empty list.
        _text("rows = []\n"),
        _text('[[rows]]\nid = "hook:slopvac"\nowner = "slopvac-8l4.12.1"\n'),
    ],
    ids=[
        "missing",
        "unreadable",
        "not-utf8",
        "bad-toml",
        "bare-cr",
        "row-not-a-table",
        "row-without-owner",
        "non-string-id",
        "rows-key",
        "rows-table",
    ],
)
def test_an_unusable_pending_list_is_incomplete(run_main, tmp_path, mode, tag, make):
    pending = make(tmp_path / "pending.toml")
    code, rows, _ = run_main(mode, tag=tag, pending=pending)
    assert (code, rows["compat-pending"]["status"]) == (2, "incomplete")


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize(
    ("tag", "make"),
    [("main", lambda p: write_pending(p, [])), (STABLE_TAG, _missing)],
    ids=["tag-of-neither-form", "missing-pending-list"],
)
def test_a_compat_input_error_does_not_outrank_an_unrelated_failure(
    run_main, tmp_path, mode, tag, make
):
    """A failed item exits 1 whatever else is incomplete, the compat inputs included.

    Both exits block publishing, and the evidence row still names the input error.
    """
    code, rows, _ = run_main(
        mode,
        tag=tag,
        pending=make(tmp_path / "pending.toml"),
        runner=compat_python_exits(1),
    )
    assert rows["compat-pending"]["status"] == "incomplete"
    assert (code, rows["compat-preserve-python"]["status"]) == (1, "fail")


def test_main_reads_the_contract_pending_list_by_default(run_main):
    shipped = gate.REPO_ROOT / "docs" / "contract" / "compat" / "pending.toml"
    expected = tomllib.loads(shipped.read_text(encoding="utf-8")).get("row", [])
    _, rows, _ = run_main("commands-only", tag=RC_TAG)
    evidence = rows["compat-pending"]["evidence"]
    listed = {f"{r['id']} ({r['owner']})" for r in expected}
    unlisted = [entry for entry in sorted(listed) if entry not in evidence]
    assert unlisted == []


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("tag", [RC_TAG, None], ids=["rc", "none"])
def test_python_preserve_tests_selecting_none_pass_with_a_notice_before_stable(
    run_main, tmp_path, mode, tag
):
    code, rows, _ = run_main(
        mode,
        tag=tag,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(5),
    )
    row = rows["compat-preserve-python"]
    assert (code, row["status"]) == (0, "pass")
    assert NO_COMPAT_TEST_NOTICE in row["evidence"].lower()


@pytest.mark.parametrize("mode", MODES)
def test_python_preserve_tests_selecting_none_fail_on_a_stable_tag(
    run_main, tmp_path, mode
):
    code, rows, _ = run_main(
        mode,
        tag=STABLE_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(5),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (1, "fail")


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("tag", ALL_TAGS, ids=TAG_IDS)
@pytest.mark.parametrize("exit_code", [1, 2, 4])
def test_a_python_preserve_test_failure_fails_on_every_tag(
    run_main, tmp_path, mode, tag, exit_code
):
    code, rows, _ = run_main(
        mode,
        tag=tag,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(exit_code),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (1, "fail")


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("tag", ALL_TAGS, ids=TAG_IDS)
def test_passing_python_preserve_tests_pass(run_main, tmp_path, mode, tag):
    code, rows, _ = run_main(
        mode,
        tag=tag,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (0, "pass")


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize(
    "report",
    [
        junit("skip"),
        junit("skip", "skip"),
        junit(),
        junit("fail"),
        junit("error", "skip"),
        "",
        "<not xml",
    ],
    ids=["one-skipped", "all-skipped", "no-tests", "failed", "error-and-skip", "no-report", "bad-xml"],
)
def test_a_stable_tag_needs_a_compat_test_that_ran_and_passed(
    run_main, tmp_path, mode, report
):
    code, rows, _ = run_main(
        mode,
        tag=STABLE_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0, report),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (1, "fail")


@pytest.mark.parametrize("mode", MODES)
def test_a_stable_tag_passes_when_one_compat_test_passed_and_others_skipped(
    run_main, tmp_path, mode
):
    code, rows, _ = run_main(
        mode,
        tag=STABLE_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0, junit("skip", "pass")),
    )
    row = rows["compat-preserve-python"]
    assert (code, row["status"]) == (0, "pass")
    assert "python3 -m pytest -q -m compat" in row["evidence"]


def test_a_stable_tag_says_how_many_compat_tests_were_skipped(run_main, tmp_path):
    _, rows, _ = run_main(
        "commands-only",
        tag=STABLE_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0, junit("skip", "skip")),
    )
    assert "2 skipped" in rows["compat-preserve-python"]["evidence"]


@pytest.mark.parametrize("mode", MODES)
@pytest.mark.parametrize("tag", [RC_TAG, None], ids=["rc", "none"])
def test_an_rc_or_untagged_run_keeps_counting_skipped_compat_tests_as_a_pass(
    run_main, tmp_path, mode, tag
):
    code, rows, calls = run_main(
        mode,
        tag=tag,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0, junit("skip")),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (0, "pass")
    assert COMPAT_PYTHON in calls


def test_the_shipped_pytest_command_exits_zero_when_every_compat_test_skips(tmp_path):
    """The finding, run for real: pytest exits 0 and the stable gate must still fail."""
    (tmp_path / "test_skipped.py").write_text(
        "import pytest\n\n@pytest.mark.compat('x')\n@pytest.mark.skip\n"
        "def test_skipped():\n    pass\n"
    )
    entry = {
        "id": "compat-preserve-python",
        "title": "t",
        "run": COMPAT_PYTHON,
    }

    def in_tmp(argv):
        return subprocess.run(
            [sys.executable if a == "python3" else a for a in argv],
            capture_output=True,
            text=True,
            check=False,
            cwd=tmp_path,
        )

    assert in_tmp(COMPAT_PYTHON).returncode == 0
    assert gate.check_command(in_tmp, entry, "stable").status == "fail"
    assert gate.check_command(in_tmp, entry, "rc").status == "pass"


def test_a_report_whose_totals_show_no_executed_test_fails_a_stable_tag(run_main, tmp_path):
    report = (
        '<testsuites><testsuite name="pytest" tests="0" skipped="0" failures="0" errors="0">'
        '<testcase classname="t" name="test_a"/></testsuite></testsuites>'
    )
    code, rows, _ = run_main(
        "commands-only",
        tag=STABLE_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=compat_python_exits(0, report),
    )
    assert (code, rows["compat-preserve-python"]["status"]) == (1, "fail")


def test_pytest_setup_only_run_of_a_compat_test_fails_a_stable_tag(tmp_path):
    """Run for real: `--setup-only` exits 0 and writes an outcome-less testcase."""
    (tmp_path / "test_setup.py").write_text(
        "import pytest\n\n@pytest.mark.compat('x')\ndef test_a():\n    raise SystemExit(9)\n"
    )
    entry = {"id": "compat-preserve-python", "title": "t", "run": COMPAT_PYTHON}

    def in_tmp(argv):
        return subprocess.run(
            [sys.executable if a == "python3" else a for a in argv],
            capture_output=True,
            text=True,
            check=False,
            cwd=tmp_path,
            env={**os.environ, "PYTEST_ADDOPTS": "--setup-only"},
        )

    assert in_tmp(COMPAT_PYTHON).returncode == 0
    result = gate.check_command(in_tmp, entry, "stable")
    assert result.status == "fail"
    assert "no compat test ran and passed" in result.evidence


def test_exit_five_from_another_pytest_item_still_fails(run_main, tmp_path):
    def contract_selects_none(argv):
        if argv[0] == "bd":
            return subprocess.CompletedProcess(argv, 0, "[]", "")
        done = 5 if list(argv) == COMMANDS["conformance-contract"] else 0
        return subprocess.CompletedProcess(argv, done, "", "")

    code, rows, _ = run_main(
        "commands-only",
        tag=RC_TAG,
        pending=write_pending(tmp_path / "p.toml", []),
        runner=contract_selects_none,
    )
    assert (code, rows["conformance-contract"]["status"]) == (1, "fail")


@pytest.mark.parametrize(
    "run",
    [
        ["python3", "-m", "pytest", "-q"],
        ["python3", "-m", "pytest", "-q", "-m", "not compat"],
        ["python3", "-m", "pytest", "-q", "-m", "compat or not compat"],
        [*COMPAT_PYTHON, "tests/contract"],
        [*COMPAT_PYTHON, "-k", "nothing"],
        ["python3", "-m", "pytest", "-m", "compat"],
    ],
)
def test_a_changed_python_preserve_command_is_rejected(run):
    result = gate.check_suites_configured(config_with("compat-preserve-python", run))
    assert result.status == "fail"
    assert "python3 -m pytest -q -m compat" in result.evidence


def test_the_python_preserve_command_exits_five_when_no_test_is_marked(tmp_path):
    """The shipped argv, run with this interpreter on a tree with no `compat` test."""
    (tmp_path / "test_plain.py").write_text("def test_unmarked():\n    pass\n")
    shipped = tomllib.loads(
        (SCRIPT.parent / "release-gate.toml").read_text(encoding="utf-8")
    )
    entry = next(
        (c for c in shipped["command"] if c["id"] == "compat-preserve-python"), None
    )
    assert entry is not None
    assert entry["run"][0] == "python3"
    done = subprocess.run(
        [sys.executable, *entry["run"][1:]],
        capture_output=True,
        text=True,
        check=False,
        cwd=tmp_path,
    )
    assert done.returncode == 5, done.stdout + done.stderr


# --- release-validation approval ---------------------------------------------

RV = "evidence:release-validation"


def rv_row(path, runner, candidate: str | None = CANDIDATE_TAG):
    results = gate.run_gate(CONFIG, runner, path, candidate=candidate)
    return results, by_id(results)[RV]


def test_release_validation_passes_on_the_candidate_commit(evidence):
    results, row = rv_row(evidence, fake_runner({}))
    assert row.status == "pass"
    assert CANDIDATE_SHA in row.evidence and CANDIDATE_TAG in row.evidence
    assert gate.exit_code(results) == 0


def test_release_validation_asks_git_for_the_peeled_tag_commit(evidence):
    calls = []

    def recording(argv):
        calls.append(list(argv))
        return fake_runner({})(argv)

    rv_row(evidence, recording)
    revs = [c[-1] for c in calls if c[0] == "git"]
    assert revs == [f"refs/tags/{CANDIDATE_TAG}^{{commit}}", "HEAD"]


def test_release_validation_without_a_record_fails(tmp_path):
    path = write_evidence(tmp_path / "e.toml", skip="release-validation")
    results, row = rv_row(path, fake_runner({}))
    assert (row.status, row.evidence) == ("fail", "no record")
    assert gate.exit_code(results) == 1


@pytest.mark.parametrize(
    "candidate",
    [None, "", CANDIDATE_SHA[:7], CANDIDATE_SHA[:39], CANDIDATE_SHA + "0", "g" * 40, 7],
)
def test_release_validation_needs_a_full_hex_sha(tmp_path, candidate):
    path = write_evidence(tmp_path / "e.toml", validation={"candidate": candidate})
    results, row = rv_row(path, fake_runner({}))
    assert row.status == "fail"
    assert "40-hex" in row.evidence
    assert gate.exit_code(results) == 1


def test_release_validation_still_needs_the_ordinary_record_fields(tmp_path):
    path = write_evidence(tmp_path / "e.toml", validation={"approver": ""})
    assert rv_row(path, fake_runner({}))[1].status == "fail"


def test_a_sha_that_is_not_the_tag_commit_fails(tmp_path):
    path = write_evidence(tmp_path / "e.toml", validation={"candidate": OTHER_SHA})
    results, row = rv_row(path, fake_runner({}))
    assert row.status == "fail"
    assert CANDIDATE_TAG in row.evidence
    assert gate.exit_code(results) == 1


def test_a_head_that_is_not_the_candidate_fails(evidence):
    runner = fake_runner({}, git=fake_git(head_sha=OTHER_SHA))
    results, row = rv_row(evidence, runner)
    assert row.status == "fail"
    assert "HEAD" in row.evidence
    assert gate.exit_code(results) == 1


def test_without_candidate_the_item_is_incomplete_and_the_gate_exits_two(evidence):
    results, row = rv_row(evidence, fake_runner({}), candidate=None)
    assert (row.status, "--candidate" in row.evidence) == ("incomplete", True)
    assert gate.exit_code(results) == 2


def test_main_without_candidate_exits_two(monkeypatch, capsys, evidence):
    monkeypatch.setattr(gate, "run_process", fake_runner({}))
    code = gate.main(["--json", "--evidence", str(evidence)])
    rows = {r["id"]: r for r in json.loads(capsys.readouterr().out)}
    assert (code, rows[RV]["status"]) == (2, "incomplete")


@pytest.mark.parametrize(
    "tag", ["v3.0.0", "main", "rc/v3.0.0", "rc/v3.0.0-rc.0", "--all", "", " rc/v3.0.0-rc.1"]
)
def test_a_candidate_that_is_not_an_rc_tag_is_incomplete_without_running_git(
    evidence, tag
):
    calls = []

    def recording(argv):
        calls.append(list(argv))
        return fake_runner({})(argv)

    results, row = rv_row(evidence, recording, candidate=tag)
    assert row.status == "incomplete"
    assert [c for c in calls if c[0] == "git"] == []
    assert gate.exit_code(results) == 2


def test_a_tag_that_does_not_resolve_is_incomplete_and_names_no_path(evidence):
    runner = fake_runner({}, git=fake_git(tag_sha=None))
    results, row = rv_row(evidence, runner)
    assert row.status == "incomplete"
    assert CANDIDATE_TAG in row.evidence and "/Users" not in row.evidence
    assert "fatal" not in row.evidence
    assert gate.exit_code(results) == 2


def test_a_missing_git_is_incomplete(evidence):
    def no_git(argv):
        if argv[0] == "git":
            raise FileNotFoundError(2, "missing", "git")
        return fake_runner({})(argv)

    assert rv_row(evidence, no_git)[1].status == "incomplete"


def test_a_failure_outranks_an_incomplete_item(evidence):
    runner = fake_runner({"stub": [issue("s.1")]})
    results, row = rv_row(evidence, runner, candidate=None)
    assert row.status == "incomplete"
    assert by_id(results)["no-stubs"].status == "fail"
    assert gate.exit_code(results) == 1


def test_the_candidate_key_is_rejected_on_every_other_item(tmp_path):
    path = write_evidence(tmp_path / "e.toml", candidate=CANDIDATE_SHA)
    results = by_id(gate.check_evidence(path))
    assert results["evidence-file"].status == "fail"
    assert "item 'security-review': unknown keys candidate" in (
        results["evidence-file"].evidence
    )


# --- signed-artifacts records, tied to the candidate they tested ---------------

SMOKE_ROWS = [f"evidence:signed-artifacts-{t}" for t in TRIPLES]
OTHER_TAG = "rc/v3.0.0-rc.2"


def test_smoke_records_of_another_candidate_do_not_pass(tmp_path):
    # The records of another candidate, such as one recut since, next to a valid release-validation record and a
    # checkout of the promoted one.
    path = write_evidence(
        tmp_path / "e.toml", smoke={"candidate_tag": OTHER_TAG, "candidate": OTHER_SHA}
    )
    results = by_id(gate.run_gate(CONFIG, fake_runner({}), path, candidate=CANDIDATE_TAG))
    assert results[RV].status == "pass"
    for row in SMOKE_ROWS:
        assert results[row].status == "fail"
        assert OTHER_TAG in results[row].evidence
    assert gate.exit_code(list(results.values())) == 1


def test_smoke_records_naming_the_tag_but_another_commit_fail(tmp_path):
    path = write_evidence(tmp_path / "e.toml", smoke={"candidate": OTHER_SHA})
    results = by_id(gate.run_gate(CONFIG, fake_runner({}), path, candidate=CANDIDATE_TAG))
    assert {results[row].status for row in SMOKE_ROWS} == {"fail"}


def test_smoke_records_of_the_promoted_candidate_pass(evidence):
    results = by_id(gate.run_gate(CONFIG, fake_runner({}), evidence, candidate=CANDIDATE_TAG))
    for row in SMOKE_ROWS:
        assert results[row].status == "pass"
        assert CANDIDATE_TAG in results[row].evidence


def test_smoke_records_without_candidate_are_incomplete(evidence):
    results = by_id(gate.run_gate(CONFIG, fake_runner({}), evidence, candidate=None))
    assert {results[row].status for row in SMOKE_ROWS} == {"incomplete"}


@pytest.mark.parametrize(
    "smoke",
    [
        {"candidate_tag": None},
        {"candidate": None},
        {"candidate_tag": "v3.0.0"},
        {"candidate_tag": 7},
        {"candidate": CANDIDATE_SHA[:7]},
    ],
)
def test_a_smoke_record_needs_its_candidate_tag_and_full_sha(tmp_path, smoke):
    path = write_evidence(tmp_path / "e.toml", smoke=smoke)
    results = by_id(gate.check_evidence(path))
    assert {results[row].status for row in SMOKE_ROWS} == {"fail"}


def test_only_smoke_records_take_the_candidate_tag_key(tmp_path):
    path = write_evidence(
        tmp_path / "e.toml", validation={"candidate_tag": CANDIDATE_TAG}
    )
    results = by_id(gate.check_evidence(path))
    assert "item 'release-validation': unknown keys candidate_tag" in (
        results["evidence-file"].evidence
    )


def test_commands_only_ignores_the_approval_and_the_candidate(commands_only_cli):
    code, rows, calls = commands_only_cli()
    assert code == 0
    assert not [r for r in rows if r["id"].startswith("evidence")]
    assert [c for c in calls if c[0] == "git"] == []


def test_the_candidate_option_is_documented_in_the_help(capsys):
    with pytest.raises(SystemExit):
        gate.main(["--help"])
    assert "--candidate" in capsys.readouterr().out


def test_a_real_repository_peels_an_annotated_tag(tmp_path):
    found = shutil.which("git")
    if found is None:
        pytest.skip("git is not installed")
    git: str = found

    def run(*args):
        done = subprocess.run(
            [git, "-C", str(tmp_path), "-c", "user.name=t", "-c", "user.email=t@t", *args],
            capture_output=True,
            text=True,
            check=True,
        )
        return done.stdout.strip()

    run("init", "-q")
    run("commit", "-q", "--allow-empty", "-m", "one")
    commit = run("rev-parse", "HEAD")
    run("tag", "-a", "-m", "candidate", CANDIDATE_TAG)
    tag_object = run("rev-parse", f"refs/tags/{CANDIDATE_TAG}")
    assert tag_object != commit

    def in_repo(argv):
        return subprocess.run(
            [argv[0], "-C", str(tmp_path), *argv[1:]],
            capture_output=True,
            text=True,
            check=False,
        )

    assert gate.check_candidate(in_repo, CANDIDATE_TAG, commit)[0] == "pass"
    assert gate.check_candidate(in_repo, CANDIDATE_TAG, tag_object)[0] == "fail"
    run("commit", "-q", "--allow-empty", "-m", "two")
    assert gate.check_candidate(in_repo, CANDIDATE_TAG, commit)[0] == "fail"


def test_readiness_doc_full_mode_examples_pass_candidate() -> None:
    """Full mode cannot pass without --candidate VALUE, so every example of it must pass it."""
    text = (SCRIPT.parents[1] / "docs" / "release" / "readiness-gate.md").read_text(
        encoding="utf-8"
    )
    fenced = re.findall(r"^```[^\n]*\n(.*?)^```", text, flags=re.S | re.M)
    prose = re.sub(r"^```[^\n]*\n.*?^```", "", text, flags=re.S | re.M)
    snippets = [line for block in fenced for line in block.splitlines()]
    snippets += re.findall(r"`([^`\n]+)`", prose)
    examples = []
    for snippet in snippets:
        argv = shlex.split(snippet, comments=True)
        if argv and argv[0] in {"python3", "python", "uv"} and any(
            a.endswith("release_gate.py") for a in argv
        ):
            examples.append(argv)
    assert len(examples) >= 6, examples
    for argv in examples:
        if "--commands-only" in argv:
            continue
        assert "--candidate" in argv, argv
        value = argv[argv.index("--candidate") + 1 :][:1]
        assert value and not value[0].startswith("-"), argv


def _pinned_bench(tmp_path, binary, path):
    """Run the pinned perf-installed-binary command with `binary` and a PATH of `path`."""
    argv = list(gate.TRUSTED_COMMANDS["perf-installed-binary"])
    argv[argv.index("target/release/slopvac")] = str(binary)
    entry = {"id": "perf-installed-binary", "title": "t", "run": argv}

    def run(command):
        return subprocess.run(
            [sys.executable if a == "python3" else a for a in command],
            capture_output=True,
            text=True,
            check=False,
            cwd=gate.REPO_ROOT,
            env={**os.environ, "PATH": str(path)},
        )

    return gate.check_command(run, entry)


@pytest.mark.skipif(sys.platform != "linux", reason="only Linux builds the shim")
def test_pinned_bench_without_cc_is_incomplete_not_fail(tmp_path):
    empty = tmp_path / "empty-path"
    empty.mkdir()
    binary = tmp_path / "slopvac"
    binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    binary.chmod(0o755)
    result = _pinned_bench(tmp_path, binary, empty)
    assert "exit 3" in result.evidence
    assert result.status == "incomplete"


@pytest.mark.skipif(sys.platform != "linux", reason="only Linux builds the shim")
def test_pinned_bench_with_a_non_executable_binary_and_no_cc_fails(tmp_path):
    empty = tmp_path / "empty-path"
    empty.mkdir()
    binary = tmp_path / "slopvac"
    binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    binary.chmod(0o644)
    result = _pinned_bench(tmp_path, binary, empty)
    assert "exit 2" in result.evidence
    assert result.status == "fail"


@pytest.mark.skipif(sys.platform != "linux", reason="only Linux builds the shim")
def test_pinned_bench_with_an_unlaunchable_binary_and_no_cc_fails(tmp_path):
    empty = tmp_path / "empty-path"
    empty.mkdir()
    binary = tmp_path / "slopvac"
    binary.write_text("exit 0\n", encoding="utf-8")  # executable, no interpreter line
    binary.chmod(0o755)
    result = _pinned_bench(tmp_path, binary, empty)
    assert "exit 2" in result.evidence
    assert result.status == "fail"


@pytest.mark.skipif(sys.platform != "linux", reason="only Linux builds the shim")
def test_pinned_bench_with_a_binary_whose_version_check_fails_and_no_cc_fails(tmp_path):
    empty = tmp_path / "empty-path"
    empty.mkdir()
    binary = tmp_path / "slopvac"
    binary.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
    binary.chmod(0o755)
    result = _pinned_bench(tmp_path, binary, empty)
    assert "exit 2" in result.evidence
    assert result.status == "fail"


def test_pinned_bench_with_a_missing_binary_still_fails(tmp_path):
    result = _pinned_bench(tmp_path, tmp_path / "absent", os.environ["PATH"])
    assert "exit 2" in result.evidence
    assert result.status == "fail"


SDK_ENTRY = {
    "id": "conformance-sdk",
    "title": "Python SDK conformance test",
    "run": COMMANDS["conformance-sdk"],
}


@pytest.mark.parametrize(
    ("code", "report", "status"),
    [
        (0, junit("pass"), "pass"),
        (0, junit("pass", "skip"), "fail"),
        (0, junit("skip"), "fail"),
        (0, junit(), "fail"),
        (5, None, "fail"),
        (1, junit("fail"), "fail"),
    ],
    ids=["passed", "one-skipped", "all-skipped", "none-ran", "not-collected", "failed"],
)
def test_the_sdk_conformance_item_fails_on_a_skip_or_noncollection(code, report, status):
    def runner(argv):
        target = junit_path(argv)
        if target is not None and report is not None:
            target.write_text(report, encoding="utf-8")
        return subprocess.CompletedProcess(argv, code, "", "")

    assert gate.check_command(runner, SDK_ENTRY).status == status


NIGHTLY_RUN = 51569786147
NIGHTLY_ATTEMPT = 2
FULL = gate._NIGHTLY_FULL_TITLE
# The release commit the fake git reports as HEAD, and the commits it knows.
NIGHTLY_SHA = "a" * 40
OFF_HISTORY_SHA = "b" * 40
# Whole seconds, as GitHub's timestamps are, so a run `stamp`ed seven days back is that old.
NOW = datetime.now(UTC).replace(microsecond=0)


def stamp(age: timedelta) -> str:
    """GitHub's `created_at` for a run created `age` before `NOW`."""
    return (NOW - age).strftime("%Y-%m-%dT%H:%M:%SZ")


FRESH = stamp(timedelta(days=1))


def full_run(run_id: int = NIGHTLY_RUN, conclusion: str = "success", **fields) -> dict:
    """A completed full-suite run on main, a day old, on an ancestor of HEAD."""
    return {
        "id": run_id,
        "run_attempt": 1,
        "conclusion": conclusion,
        "html_url": "u",
        "display_title": FULL,
        "head_sha": NIGHTLY_SHA,
        "created_at": FRESH,
        **fields,
    }


def daily_run(
    run_id: int = 9, conclusion: str = "success", age: timedelta = timedelta(hours=12)
) -> dict:
    """A completed daily scheduled run on main, `age` old: by default newer than `full_run`."""
    return {
        "id": run_id,
        "run_attempt": 1,
        "conclusion": conclusion,
        "html_url": "u",
        "display_title": "Nightly",
        "created_at": stamp(age),
    }


def fake_history(ancestors, strangers):
    """Answer git's commit lookups: it knows the `ancestors` of HEAD and the `strangers`."""

    def answer(argv):
        if argv[1:3] == ["cat-file", "-e"]:
            known = argv[3].removesuffix("^{commit}") in (*ancestors, *strangers)
            return subprocess.CompletedProcess(argv, 0 if known else 128, "", "")
        assert argv[1:3] == ["merge-base", "--is-ancestor"] and argv[4] == "HEAD", argv
        return subprocess.CompletedProcess(argv, 0 if argv[3] in ancestors else 1, "", "")

    return answer


def fake_nightly(
    conclusion: str,
    failed_jobs=(),
    runs_code: int = 0,
    runs=None,
    *,
    jobs=None,
    page_cap: int = 100,
    total_count=None,
    ancestors=(NIGHTLY_SHA,),
    strangers=(OFF_HISTORY_SHA,),
):
    """A `gh api` and `git` stand-in for the nightly run list and the jobs of a run.

    It keeps GitHub's contract rather than answering any request alike: the run list
    honours `event`, `branch` and `status` and lists newest first; the jobs list honours
    `per_page` up to `page_cap` and `page`, and reports `total_count`, or the total of
    each page when `total_count` is a list. Git knows the `ancestors` of HEAD and the
    `strangers`, commits off its history, and no other commit.
    """
    listed = (
        runs
        if runs is not None
        else [{**full_run(conclusion=conclusion), "run_attempt": NIGHTLY_ATTEMPT}]
    )
    if jobs is None:
        jobs = [{"name": n, "conclusion": "failure"} for n in failed_jobs]
        jobs.append({"name": "fine", "conclusion": "success"})
    totals = total_count if isinstance(total_count, list) else None
    total = len(jobs) if total_count is None else total_count
    history = fake_history(ancestors, strangers)

    def runner(argv):
        if argv[0] == "git":
            return history(argv)
        assert argv[:2] == ["gh", "api"]
        assert len(argv) == 3, argv
        path, _, query = argv[2].partition("?")
        params = urllib.parse.parse_qs(query)
        if path.endswith("/jobs"):
            # Only the jobs of the attempt the run list reported: a later rerun's jobs
            # under `filter=latest` would judge an attempt that is not complete.
            judged = [
                f"repos/o/r/actions/runs/{r['id']}/attempts/{r.get('run_attempt')}/jobs"
                for r in listed
            ]
            assert path in judged and "filter" not in params, argv
            size = min(int(params.get("per_page", ["30"])[0]), page_cap)
            page = int(params.get("page", ["1"])[0])
            rows = jobs[(page - 1) * size : page * size]
            body = {"total_count": totals[page - 1] if totals else total, "jobs": rows}
            return subprocess.CompletedProcess(argv, 0, json.dumps(body), "")
        assert path == "repos/o/r/actions/workflows/nightly.yml/runs", path
        kept = [
            r
            for r in listed
            if all(
                r.get(key, default) == params[key][0]
                for key, default in (
                    ("event", "schedule"),
                    ("branch", "main"),
                    ("status", "completed"),
                )
                if key in params
            )
        ]
        size = int(params.get("per_page", ["30"])[0])
        body = {"total_count": len(kept), "workflow_runs": kept[:size]}
        return subprocess.CompletedProcess(argv, runs_code, json.dumps(body), "rate limited")

    return runner


def write_waivers(tmp_path: Path, *rows: tuple[int, str, str, str]) -> Path:
    path = tmp_path / "waivers.toml"
    path.write_text(
        "".join(
            f'[[waiver]]\nrun = {r}\njob = "{j}"\nbead = "{b}"\nreason = "{why}"\n'
            for r, j, b, why in rows
        ),
        encoding="utf-8",
    )
    return path


def nightly(runner, waivers: Path, now: datetime = NOW):
    return gate._guard(
        "n", "t", lambda: gate.check_nightly(runner, "o/r", waivers, now=now)
    )


def test_a_green_nightly_passes(tmp_path):
    assert nightly(fake_nightly("success"), tmp_path / "none.toml").status == "pass"


def test_a_red_nightly_with_an_unwaived_job_fails(tmp_path):
    waivers = write_waivers(tmp_path, (NIGHTLY_RUN, "heavy", "b-1", "tracked"))
    result = nightly(fake_nightly("failure", ["heavy", "audit"]), waivers)
    assert result.status == "fail"
    assert "audit" in result.evidence and "heavy" not in result.evidence


def test_every_failed_job_waived_for_that_run_passes(tmp_path):
    waivers = write_waivers(
        tmp_path,
        (NIGHTLY_RUN, "heavy", "b-1", "tracked"),
        (NIGHTLY_RUN, "audit", "b-2", "tracked"),
    )
    assert nightly(fake_nightly("failure", ["heavy", "audit"]), waivers).status == "pass"


def test_a_waiver_for_an_older_run_does_not_count(tmp_path):
    waivers = write_waivers(tmp_path, (1, "heavy", "b-1", "old"))
    assert nightly(fake_nightly("failure", ["heavy"]), waivers).status == "fail"


@pytest.mark.parametrize(
    "runner_args",
    [
        {"runs_code": 1},
        {"runs": []},
        {"runs": [{"id": 1, "display_title": FULL}]},
        {"runs": [full_run(1, "failure", run_attempt=None)]},
        {"runs": [{"id": 1, "run_attempt": 1, "conclusion": "success", "html_url": "u"}]},
        {"runs": [full_run(1, created_at=None)]},
    ],
    ids=["gh-fails", "no-run", "no-conclusion", "no-attempt", "no-full-run", "no-created-at"],
)
def test_an_unreadable_nightly_status_is_incomplete(tmp_path, runner_args):
    result = nightly(fake_nightly("success", **runner_args), tmp_path / "none.toml")
    assert result.status == "incomplete"


def test_a_malformed_waiver_is_incomplete(tmp_path):
    path = tmp_path / "w.toml"
    path.write_text('[[waiver]]\nrun = 5\njob = "heavy"\n', encoding="utf-8")
    assert nightly(fake_nightly("failure", ["heavy"]), path).status == "incomplete"


def test_a_newer_green_dispatch_does_not_mask_a_red_scheduled_nightly(tmp_path):
    runs = [
        {"id": 9, "conclusion": "success", "event": "workflow_dispatch", "html_url": "u"},
        full_run(conclusion="failure", event="schedule"),
    ]
    waivers = write_waivers(tmp_path, (9, "heavy", "b-1", "dispatch only"))
    result = nightly(fake_nightly("", ["heavy"], runs=runs), waivers)
    assert (result.status, str(NIGHTLY_RUN) in result.evidence) == ("fail", True)


def full_then_daily(full_conclusion: str) -> list[dict]:
    """A Monday full-suite run, then a newer green daily run, newest first."""
    full = full_run(conclusion=full_conclusion)
    daily = daily_run()
    return [daily, full]


def test_a_newer_green_daily_run_does_not_clear_a_red_full_suite_run(tmp_path):
    runs = full_then_daily("failure")
    waivers = write_waivers(tmp_path, (9, "heavy / Rust (macos)", "b-1", "the daily run"))
    result = nightly(fake_nightly("", ["heavy / Rust (macos)"], runs=runs), waivers)
    assert (result.status, "heavy / Rust (macos)" in result.evidence) == ("fail", True)
    waivers = write_waivers(tmp_path, (NIGHTLY_RUN, "heavy / Rust (macos)", "b-1", "flake"))
    assert nightly(fake_nightly("", ["heavy / Rust (macos)"], runs=runs), waivers).status == (
        "pass"
    )


def test_the_full_suite_title_is_the_one_nightly_yml_gives_its_weekly_run():
    nightly_yml = load("nightly.yml")
    crons = [entry["cron"] for entry in nightly_yml["on"]["schedule"]]
    (weekly,) = [cron for cron in crons if cron.split()[4].isdigit()]
    assert render(nightly_yml["run-name"], {"github.event.schedule": weekly}) == FULL


def test_a_dispatch_with_scope_full_gets_the_full_suite_title_the_gate_reads():
    # The run list carries no dispatch inputs; the run name is how the gate sees the scope.
    nightly_yml = load("nightly.yml")
    titles = {
        scope: render(
            nightly_yml["run-name"],
            {"github.event_name": "workflow_dispatch", "inputs.scope": scope},
        )
        for scope in nightly_yml["on"]["workflow_dispatch"]["inputs"]["scope"]["options"]
    }
    assert titles == {"surface": "Nightly", "full": FULL}


def test_a_dispatched_full_suite_run_on_main_counts_as_the_full_suite_evidence(tmp_path):
    daily = daily_run()
    dispatched = full_run(event="workflow_dispatch")
    result = nightly(fake_nightly("", runs=[daily, dispatched]), tmp_path / "x")
    assert (result.status, f"run {NIGHTLY_RUN}" in result.evidence) == ("pass", True)
    # The newer dispatched run is the one judged, red as well as green.
    older = full_run(7, created_at=stamp(timedelta(days=3)))
    runs = [daily, full_run(conclusion="failure", event="workflow_dispatch"), older]
    waivers = write_waivers(tmp_path, (7, "heavy", "b-1", "the older run"))
    result = nightly(fake_nightly("", ["heavy"], runs=runs), waivers)
    assert (result.status, f"run {NIGHTLY_RUN}" in result.evidence) == ("fail", True)


def test_a_dispatched_full_suite_run_on_another_branch_does_not_count(tmp_path):
    daily = daily_run()
    branch = full_run(event="workflow_dispatch", branch="topic")
    result = nightly(fake_nightly("", runs=[daily, branch]), tmp_path / "x")
    assert result.status == "incomplete"


@pytest.mark.parametrize(
    ("head_sha", "status"),
    [(NIGHTLY_SHA, "pass"), (OFF_HISTORY_SHA, "incomplete"), ("c" * 40, "incomplete")],
    ids=["ancestor", "not-an-ancestor", "unknown-commit"],
)
def test_a_full_suite_run_off_the_release_commits_history_does_not_count(
    tmp_path, head_sha, status
):
    result = nightly(fake_nightly("", runs=[full_run(head_sha=head_sha)]), tmp_path / "x")
    assert result.status == status


def test_an_older_full_suite_run_on_the_release_history_counts_when_a_newer_one_does_not(
    tmp_path,
):
    # A red full run on a commit after the release commit says nothing about the release.
    daily = daily_run()
    runs = [
        daily,
        full_run(5, "failure", head_sha=OFF_HISTORY_SHA),
        full_run(created_at=stamp(timedelta(days=2))),
    ]
    result = nightly(fake_nightly("", ["heavy"], runs=runs), tmp_path / "x")
    assert (result.status, f"run {NIGHTLY_RUN}" in result.evidence) == ("pass", True)


@pytest.mark.parametrize(
    ("age", "status"),
    [
        (timedelta(days=7), "pass"),
        (timedelta(days=7, seconds=1), "incomplete"),
        (timedelta(days=30), "incomplete"),
    ],
    ids=["seven-days", "just-over", "a-month"],
)
def test_a_full_suite_run_older_than_seven_days_does_not_count(tmp_path, age, status):
    result = nightly(fake_nightly("", runs=[full_run(created_at=stamp(age))]), tmp_path / "x")
    assert result.status == status


def test_a_green_full_suite_dispatch_after_a_red_monday_run_clears_it(tmp_path):
    # Monday is still the latest scheduled run; the newer full dispatch replaces it.
    monday = full_run(5, "failure", created_at=stamp(timedelta(hours=20)))
    sunday = daily_run(age=timedelta(hours=44))
    dispatched = full_run(event="workflow_dispatch", created_at=stamp(timedelta(hours=2)))
    runs = [monday, sunday, dispatched]
    waivers = write_waivers(tmp_path, (1, "heavy", "b-1", "another run"))
    result = nightly(fake_nightly("", ["heavy"], runs=runs), waivers)
    assert (result.status, "run 5 " in result.evidence) == ("pass", False)


def test_a_monday_run_off_the_release_commits_history_is_not_judged_as_the_daily_run(
    tmp_path,
):
    monday = full_run(
        5, "failure", head_sha=OFF_HISTORY_SHA, created_at=stamp(timedelta(hours=20))
    )
    sunday = daily_run(age=timedelta(hours=44))
    dispatched = full_run(event="workflow_dispatch", created_at=stamp(timedelta(days=3)))
    runs = [monday, sunday, dispatched]
    waivers = write_waivers(tmp_path, (1, "heavy", "b-1", "another run"))
    result = nightly(fake_nightly("", ["heavy"], runs=runs), waivers)
    assert (result.status, "run 9 " in result.evidence) == ("pass", True)


@pytest.mark.parametrize(
    ("daily_age", "status"),
    [(timedelta(days=2), "pass"), (timedelta(hours=12), "fail")],
    ids=["red-daily-then-green-full", "green-full-then-red-daily"],
)
def test_a_full_suite_run_supersedes_only_an_older_daily_run(tmp_path, daily_age, status):
    runs = [daily_run(conclusion="failure", age=daily_age), full_run(event="workflow_dispatch")]
    waivers = write_waivers(tmp_path, (1, "heavy", "b-1", "another run"))
    result = nightly(fake_nightly("", ["heavy"], runs=runs), waivers)
    assert result.status == status


def test_a_green_full_suite_run_and_a_newer_green_daily_run_pass(tmp_path):
    result = nightly(fake_nightly("", runs=full_then_daily("success")), tmp_path / "x")
    assert (result.status, f"run {NIGHTLY_RUN}" in result.evidence) == ("pass", True)


def test_an_unwaived_failure_on_the_second_jobs_page_blocks(tmp_path):
    jobs = [{"name": f"ok-{i}", "conclusion": "success"} for i in range(3)]
    jobs += [{"name": "heavy", "conclusion": "failure"}, {"name": "late", "conclusion": "failure"}]
    waivers = write_waivers(tmp_path, (NIGHTLY_RUN, "heavy", "b-1", "tracked"))
    result = nightly(fake_nightly("failure", jobs=jobs, page_cap=2), waivers)
    assert (result.status, "late" in result.evidence) == ("fail", True)


@pytest.mark.parametrize(
    "jobs_args",
    [
        {"jobs": [{"name": "heavy", "conclusion": "failure"}], "total_count": 3},
        {"jobs": [{"name": "heavy", "conclusion": "failure"}, "row"]},
        {"jobs": [{"name": "heavy", "conclusion": "failure"}, {"conclusion": "failure"}]},
        {"jobs": [{"name": "heavy", "conclusion": "failure"}, {"name": "x"}]},
        {
            "jobs": [{"name": "heavy", "conclusion": "failure"}]
            + [{"name": f"ok-{i}", "conclusion": "success"} for i in range(100)],
            "total_count": [102, 101],
            "page_cap": 100,
        },
    ],
    ids=["truncated", "not-a-table", "no-name", "no-conclusion", "total-shrinks"],
)
def test_an_unreadable_jobs_reply_is_incomplete_while_all_else_passes(
    evidence, tmp_path, jobs_args
):
    waivers = write_waivers(tmp_path, (NIGHTLY_RUN, "heavy", "b-1", "tracked"))
    github, rest = fake_nightly("failure", **{"page_cap": 1, **jobs_args}), fake_runner({})

    def runner(argv):
        return (github if argv[0] == "gh" else rest)(argv)

    results = gate.run_gate(
        CONFIG, runner, evidence, candidate=CANDIDATE_TAG, nightly_repo="o/r", waivers=waivers
    )
    others = {r.id: r.status for r in results if r.id != "nightly-green"}
    assert by_id(results)["nightly-green"].status == "incomplete"
    assert set(others.values()) == {"pass"}
    assert gate.exit_code(results) == 2


def test_run_gate_adds_the_nightly_item_only_when_asked(evidence, tmp_path):
    runner = fake_nightly("success")
    results = gate.run_gate(
        {}, runner, evidence, commands_only=True, nightly_repo="o/r", waivers=tmp_path / "x"
    )
    assert by_id(results)["nightly-green"].status == "pass"
    plain = gate.run_gate({}, runner, evidence, commands_only=True)
    assert "nightly-green" not in by_id(plain)


def fake_latest(reply, code: int = 0):
    """A `gh api` stand-in that answers only `releases/latest` of o/r."""

    def runner(argv):
        assert argv == ["gh", "api", "repos/o/r/releases/latest"], argv
        return subprocess.CompletedProcess(argv, code, json.dumps(reply), "boom")

    return runner


@pytest.mark.parametrize(
    ("reply", "code", "status"),
    [
        ({"tag_name": "v2.18.1", "draft": False, "prerelease": False}, 0, "pass"),
        ({"tag_name": "slopvac-plugin-v0.2.1", "draft": False, "prerelease": False}, 0, "fail"),
        ({"tag_name": "plugin-terms-v0.1.1", "draft": False, "prerelease": False}, 0, "fail"),
        ({"tag_name": "rc/v3.0.0-rc.12", "draft": False, "prerelease": True}, 0, "fail"),
        ({"tag_name": "v3.0.0", "draft": False, "prerelease": True}, 0, "fail"),
        ({"tag_name": "v2.18.1"}, 1, "incomplete"),
        ({"name": "no tag"}, 0, "incomplete"),
        (["not", "an", "object"], 0, "incomplete"),
    ],
    ids=["stable", "sdk", "plugin", "candidate", "marked-prerelease", "gh-failed", "no-tag", "list"],
)
def test_the_latest_release_item_passes_only_a_stable_app_release(
    evidence, reply, code, status
):
    results = gate.run_gate(
        {}, fake_latest(reply, code), evidence, commands_only=True, release_repo="o/r"
    )
    assert by_id(results)["latest-release"].status == status


def test_run_gate_adds_the_latest_release_item_only_when_asked(evidence):
    runner = fake_latest({"tag_name": "slopvac-plugin-v0.2.1"})
    plain = gate.run_gate({}, runner, evidence, commands_only=True)
    assert "latest-release" not in by_id(plain)


def _sdk_tree(tmp_path: Path, *, sdk_marked: bool) -> None:
    """A repository with a passing C5 contract test and an SDK test, marked or not."""
    (tmp_path / "pyproject.toml").write_text(
        '[tool.pytest.ini_options]\nmarkers = ["conformance(*row_ids): a section 4 row"]\n',
        encoding="utf-8",
    )
    contract = tmp_path / "tests" / "contract"
    contract.mkdir(parents=True)
    (contract / "test_terminal_color.py").write_text(
        'import pytest\n\n\n@pytest.mark.conformance("C5")\ndef test_c5():\n    pass\n',
        encoding="utf-8",
    )
    sdk = tmp_path / "packages" / "slopvac-plugin" / "tests"
    sdk.mkdir(parents=True)
    marker = '@pytest.mark.conformance("V9")\n' if sdk_marked else ""
    (sdk / "test_sdk_conformance.py").write_text(
        f"import pytest\n\n\n{marker}def test_v9():\n    pass\n", encoding="utf-8"
    )


@pytest.mark.parametrize(("sdk_marked", "status"), [(True, "pass"), (False, "fail")])
def test_only_an_sdk_test_can_pass_the_sdk_conformance_item(tmp_path, sdk_marked, status):
    # A passing conformance test elsewhere (C5) must not stand in for the SDK's V9 test.
    _sdk_tree(tmp_path, sdk_marked=sdk_marked)
    argv = gate.TRUSTED_COMMANDS["conformance-sdk"]
    assert argv[0] == "python3"

    def runner(args):
        return subprocess.run(
            [sys.executable, *args[1:]],
            capture_output=True,
            text=True,
            check=False,
            cwd=tmp_path,
        )

    entry = {**SDK_ENTRY, "run": list(argv)}
    result = gate.check_command(runner, entry)
    expected = "1 passed" if sdk_marked else "no test carries the conformance marker"
    assert (result.status, result.evidence.rsplit(": ", 1)[-1]) == (status, expected)
