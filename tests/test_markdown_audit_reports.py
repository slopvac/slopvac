"""The Markdown audit refuses a report whose documents carry no usable gate verdict.

`scripts/ci/markdown_audit_reports.py` holds the check, and the audit step in
`.github/workflows/markdown-audit.yml` calls it on every report. A document without
`gate.passed`, or with a non-boolean, must fail the audit. A valid `false` is allowed in
the diagnostic scans, which may fail, and not in the authored scan.
"""

from __future__ import annotations

import importlib.util
import json
import subprocess
import textwrap
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "markdown-audit.yml"
_spec = importlib.util.spec_from_file_location(
    "markdown_audit_reports", ROOT / "scripts" / "ci" / "markdown_audit_reports.py"
)
assert _spec and _spec.loader
audit = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(audit)


def _report(*gates: object) -> dict:
    return {
        "documents": [
            {"path": f"doc{i}.md", **({} if gate is audit_missing else {"gate": gate})}
            for i, gate in enumerate(gates)
        ]
    }


audit_missing = object()
_PASS = {"passed": True, "reasons": []}


@pytest.mark.parametrize(
    ("gates", "allow_false", "failing"),
    [
        pytest.param([_PASS, _PASS], False, 0, id="valid"),
        pytest.param([_PASS, audit_missing], True, 1, id="gate-key-missing"),
        pytest.param([_PASS, {"reasons": []}], True, 1, id="passed-key-missing"),
        pytest.param([_PASS, {"passed": None}], True, 1, id="null"),
        pytest.param([_PASS, {"passed": "true"}], True, 1, id="string-true"),
        pytest.param([_PASS, {"passed": 1}], True, 1, id="integer-one"),
        pytest.param([_PASS, None], True, 1, id="gate-null"),
        pytest.param([_PASS, {"passed": False}], True, 0, id="false-in-a-diagnostic-scan"),
        pytest.param([_PASS, {"passed": False}], False, 1, id="false-in-the-authored-scan"),
    ],
)
def test_gate_verdicts(gates, allow_false, failing) -> None:
    problems = audit.gate_problems("scan", _report(*gates), allow_false=allow_false)
    assert len(problems) == failing
    assert all(p.startswith("scan: document 1 ") for p in problems)


@pytest.mark.parametrize("report", [None, [], {}, {"documents": None}], ids=str)
def test_a_report_without_a_documents_list_fails(report) -> None:
    assert audit.gate_problems("scan", report, allow_false=True)


def test_the_audit_never_saves_the_cargo_cache() -> None:
    # The audit is called from test.yml for pull requests and the queue. Only the `warm-cache`
    # job, on a push to main, saves the cache (tests/test_docs_scope.py).
    steps = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]["inventory-and-audit"]["steps"]
    (cache,) = [s for s in steps if str(s.get("uses", "")).startswith("Swatinem/rust-cache@")]
    assert cache["with"]["save-if"] == "false"


_EXPECTED = {"README.md", "docs/a.md", "docs/b.md"}


@pytest.mark.parametrize(
    ("reported", "problems"),
    [
        pytest.param(["README.md", "docs/a.md", "docs/b.md"], 0, id="exact-set"),
        pytest.param(["docs/b.md", "README.md", "docs/a.md"], 0, id="order-is-free"),
        pytest.param([], 1, id="empty-report"),
        pytest.param(["README.md", "docs/a.md"], 1, id="one-omitted"),
        pytest.param(["README.md", "docs/a.md", "docs/b.md", "extra.md"], 1, id="one-extra"),
        pytest.param(["README.md", "docs/a.md", "docs/a.md"], 2, id="duplicate-and-omitted"),
        pytest.param(["README.md", "docs/a.md", "docs/b.md", "docs/b.md"], 1, id="duplicate"),
    ],
)
def test_the_authored_report_holds_exactly_the_authored_documents(reported, problems) -> None:
    found = audit.document_set_problems("authored", reported, _EXPECTED)
    assert len(found) == problems


# ---- the audit step's real script, against a stub linter ---------------------------

from markdown_audit_harness import PIN as harness_pin  # noqa: E402
from markdown_audit_harness import (  # noqa: E402
    STALE_PIN,
    assert_output_contract,
    audit_script,
    run_audit,
)

HOSTILE_PATH = "::error::pwned\n::add-mask::x"


def _no_workflow_command(text: str) -> None:
    assert "::" not in text
    assert "##[" not in text


def test_a_correct_audit_passes_and_prints_no_workflow_command(tmp_path) -> None:
    done = run_audit(tmp_path, {})
    assert_output_contract(done, tmp_path)
    # The step wrote its report directory under the test directory, not the system one.
    assert list((tmp_path / "tmp").glob("markdown-audit-*"))
    # The hostile file name still reaches the log, in escaped form.
    assert "%3A%3Aerror%3A%3Apwned" in done.stdout


# Each case makes one in-scope print carry the hostile text. The scan whose report holds it
# and the print it reaches are named in the id.
_PRINTS = {
    "summary": {"configured": 'report["summary"]["errors"] = "::error::pwned"'},
    "unchecked": {
        "all-files": (
            'report["documents"][0]["unchecked"] = '
            '[{"level": "warning", "message": "::error::pwned\\n::add-mask::x"}]'
        )
    },
    "configured-failure": {
        "configured": (
            'report["documents"][0]["gate"] = {"passed": False};'
            'report["documents"][0]["findings"] = [{"message": "::error::pwned"}]'
        )
    },
    "linter-output": {
        "configured": "pass",
        "configured-stdout": "::error::pwned\n##[group]x\n",
        "configured-exit": 2,
    },
}


@pytest.mark.parametrize("case", list(_PRINTS.values()), ids=list(_PRINTS))
def test_untrusted_report_text_reaches_the_log_only_escaped(tmp_path, case) -> None:
    done = run_audit(tmp_path, case)
    assert done.stderr == ""
    _no_workflow_command(done.stdout)


@pytest.mark.parametrize(
    "report",
    [
        pytest.param({"documents": [{"path": HOSTILE_PATH}]}, id="gate-missing"),
        pytest.param({"documents": [{"path": HOSTILE_PATH, "gate": {"passed": "x::y"}}]}, id="value"),
        pytest.param({"documents": [{"path": HOSTILE_PATH, "gate": {"passed": False}}]}, id="failed"),
    ],
)
def test_the_helper_messages_carry_no_report_text(report) -> None:
    messages = audit.gate_problems("authored", report, allow_false=False)
    assert messages
    for message in messages:
        _no_workflow_command(message)
        assert "pwned" not in message and "x::y" not in message


def test_the_set_messages_carry_no_path() -> None:
    messages = audit.document_set_problems("authored", [HOSTILE_PATH], {"README.md"})
    assert messages
    for message in messages:
        _no_workflow_command(message)
        assert "pwned" not in message


_MALFORMED = {
    "gate-key-missing": 'del report["documents"][0]["gate"]',
    "passed-null": 'report["documents"][0]["gate"]["passed"] = None',
    "passed-string": 'report["documents"][0]["gate"]["passed"] = "true"',
}


@pytest.mark.parametrize("fault", list(_MALFORMED))
@pytest.mark.parametrize("scan", ["authored", "configured", "all-files"])
def test_a_malformed_report_fails_the_audit_step(tmp_path, scan, fault) -> None:
    done = run_audit(tmp_path, {scan: _MALFORMED[fault]})
    assert_output_contract(done, tmp_path, f"{scan}: ", prefix=True)


def test_an_empty_authored_report_fails_the_audit_step(tmp_path) -> None:
    done = run_audit(tmp_path, {"authored": 'report["documents"] = []'})
    assert_output_contract(done, tmp_path, "authored: the report omits", prefix=True)


_CONFIGURED_FAULTS = {
    "empty": 'report["documents"] = []',
    "one-extra": 'report["documents"].append(dict(report["documents"][0], path="extra.md"))',
    "duplicate": 'report["documents"].append(dict(report["documents"][0]))',
}


@pytest.mark.parametrize("fault", list(_CONFIGURED_FAULTS))
def test_a_bad_configured_report_fails_the_audit_step(tmp_path, fault) -> None:
    done = run_audit(tmp_path, {"configured": _CONFIGURED_FAULTS[fault]})
    assert_output_contract(done, tmp_path, "configured: the report ", prefix=True)


def test_a_proper_subset_is_a_valid_configured_report(tmp_path) -> None:
    # The config's exclusions are the CLI's business, so a smaller report is not a fault.
    done = run_audit(tmp_path, {"configured": 'del report["documents"][0]'})
    assert_output_contract(done, tmp_path)


@pytest.mark.parametrize(
    ("configured", "all_files", "authored_count", "problems"),
    [
        pytest.param(["a.md"], ["a.md", "b.md"], 2, 0, id="proper-subset"),
        pytest.param(["a.md", "b.md"], ["a.md", "b.md"], 2, 0, id="same-set"),
        pytest.param([], ["a.md"], 0, 0, id="empty-with-no-authored"),
        pytest.param([], ["a.md"], 1, 1, id="empty-with-authored"),
        pytest.param(["a.md", "x.md"], ["a.md"], 1, 1, id="extra"),
        pytest.param(["a.md", "a.md"], ["a.md"], 1, 1, id="duplicate"),
    ],
)
def test_configured_coverage(configured, all_files, authored_count, problems) -> None:
    found = audit.configured_problems(configured, set(all_files), authored_count)
    assert len(found) == problems
    for message in found:
        assert ".md" not in message


_ALL_FILES_FAULTS = {"empty": 'report["documents"] = []', "one-omitted": 'del report["documents"][0]'}


@pytest.mark.parametrize("fault", list(_ALL_FILES_FAULTS))
def test_a_partial_all_files_report_fails_the_audit_step(tmp_path, fault) -> None:
    done = run_audit(tmp_path, {"all-files": _ALL_FILES_FAULTS[fault]})
    assert_output_contract(done, tmp_path, "all-files: the report ", prefix=True)


_PAYLOAD = "::error::pwned\n##[group]x\n"


@pytest.mark.parametrize("scan", ["authored", "configured", "all-files"])
@pytest.mark.parametrize("code", [1, 2])
def test_a_failed_linter_with_no_report_fails_with_fixed_text(tmp_path, scan, code) -> None:
    case = {
        scan + "-noreport": True,
        scan + "-exit": code,
        scan + "-stdout": _PAYLOAD,
        scan + "-stderr": _PAYLOAD,
    }
    done = run_audit(tmp_path, case)
    line = f"{scan}: the linter exited {code} and wrote no report"
    assert_output_contract(done, tmp_path, line, payload_free=True)


@pytest.mark.parametrize("scan", ["authored", "configured", "all-files"])
def test_a_report_path_outside_the_root_fails_with_fixed_text(tmp_path, scan) -> None:
    case = {scan: 'report["documents"][0]["path"] = "/outside/::error::pwned.md"'}
    done = run_audit(tmp_path, case)
    line = f"{scan}: document 0 lies outside the repository"
    assert_output_contract(done, tmp_path, line, payload_free=True)


# ---- one fixed line for every other failure ---------------------------------------


@pytest.mark.parametrize("scan", ["authored", "configured", "all-files"])
def test_a_linter_timeout_fails_with_fixed_text(tmp_path, scan) -> None:
    case = {scan + "-sleep": True, "env": {"AUDIT_LINTER_TIMEOUT": "1"}}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path, f"{scan}: the linter timed out after 1 s", payload_free=True)


_BAD_PATHS = {
    "null": 'report["documents"][0]["path"] = None',
    "missing": 'del report["documents"][0]["path"]',
    "number": 'report["documents"][0]["path"] = 7',
}


@pytest.mark.parametrize("fault", list(_BAD_PATHS))
@pytest.mark.parametrize("scan", ["authored", "configured", "all-files"])
def test_a_document_without_a_string_path_fails_with_fixed_text(tmp_path, scan, fault) -> None:
    done = run_audit(tmp_path, {scan: _BAD_PATHS[fault]})
    assert_output_contract(done, tmp_path, f"{scan}: document 0 has no path", payload_free=True)


def test_an_unexpected_exception_prints_one_fixed_line(tmp_path) -> None:
    # A finding without `severity` is a report shape the step does not expect.
    case = {"all-files": 'report["documents"][0]["findings"] = [{"message": "x"}]'}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path, "Audit failed: internal error (KeyError)")


@pytest.mark.parametrize(
    ("report", "problems"),
    [
        pytest.param({"documents": [{"path": "a.md"}]}, 0, id="string"),
        pytest.param({"documents": [{"path": None}]}, 1, id="null"),
        pytest.param({"documents": [{}]}, 1, id="missing"),
        pytest.param({"documents": [{"path": 3}, "x", None]}, 3, id="number-and-non-dicts"),
        pytest.param({"documents": [{"path": ""}]}, 1, id="empty"),
    ],
)
def test_path_problems(report, problems) -> None:
    found = audit.path_problems("scan", report)
    assert len(found) == problems
    for message in found:
        assert message.startswith("scan: document ") and message.endswith(" has no path")


# ---- the launcher boundary ----------------------------------------------------------


def _stderr_file(root):
    return (root / "runner-temp" / "markdown-audit.stderr").read_text()


def test_a_checkout_module_cannot_shadow_an_import(tmp_path) -> None:
    # The interpreter runs isolated, so a `markdown_it.py` at the checkout root is not
    # imported and the audit's outcome is the same as without it.
    done = run_audit(tmp_path, {"shadow-markdown-it": True})
    assert_output_contract(done, tmp_path)
    assert not (tmp_path / "shadow-imported").exists()
    assert "SHADOW-IMPORTED" not in done.stdout


def test_a_failure_to_start_the_interpreter_prints_one_fixed_line(tmp_path) -> None:
    case = {"env": {"UV_FAIL": "1", "UV_STDERR": "::error::pwned\n##[group]x"}}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path, "Audit failed (exit 1)", payload_free=True)
    assert done.stdout.strip() == "Audit failed (exit 1)"
    # What the launcher printed went to the private file, which nothing prints.
    assert "pwned" in _stderr_file(tmp_path)


def test_a_launcher_exit_other_than_1_is_forwarded_with_its_footer(tmp_path) -> None:
    # Every other failing case exits 1, so only a non-1 code shows that the step's shell
    # boundary passes the launcher's own status on instead of a constant.
    done = run_audit(tmp_path, {"env": {"UV_FAIL": "3"}})
    assert_output_contract(done, tmp_path, "Audit failed (exit 3)", code=3)
    assert done.returncode == 3
    assert done.stdout.strip() == "Audit failed (exit 3)"


def test_a_launcher_warning_with_a_payload_reaches_no_stream(tmp_path) -> None:
    done = run_audit(tmp_path, {"env": {"UV_STDERR": "::error::WARNPAYLOAD ##[group]x"}})
    assert_output_contract(done, tmp_path)
    assert "WARNPAYLOAD" not in done.stdout + done.stderr
    assert "WARNPAYLOAD" in _stderr_file(tmp_path)


# ---- the trust pin of the repository config -----------------------------------------


def test_the_audit_loads_the_trust_pin_for_the_linter(tmp_path) -> None:
    # The stub, like the binary, exits 2 with no report unless SLOPVAC_TRUST holds the pin.
    done = run_audit(tmp_path, {})
    assert_output_contract(done, tmp_path)
    assert "COMMAND configured EXIT 0" in done.stdout


@pytest.mark.parametrize(
    "pin",
    [
        None,
        "",
        harness_pin + "," + harness_pin + "\n",
        harness_pin + "\n" + harness_pin + "\n",
        harness_pin[:30] + "\n" + harness_pin[30:] + "\n",
        STALE_PIN + "\n",
    ],
    ids=["missing", "empty", "comma-list", "two-lines", "split", "stale"],
)
def test_the_audit_fails_before_linting_on_a_bad_pin(tmp_path, pin) -> None:
    case = {"files": {".slopvac/ci-trust.txt": pin}} if pin is not None else {"drop": [".slopvac/ci-trust.txt"]}
    done = run_audit(tmp_path, case)
    assert done.returncode != 0
    assert "COMMAND" not in done.stdout
    assert "the terms trust pin is missing or malformed" in done.stdout + done.stderr


def test_routing_covers_the_authored_documents_that_the_config_does_not_exclude(tmp_path) -> None:
    from markdown_audit_harness import EXCLUDED

    done = run_audit(tmp_path, {"files": {EXCLUDED: "# Excluded\n"}})
    assert_output_contract(done, tmp_path)
    (line,) = [ln for ln in done.stdout.splitlines() if ln.startswith("ROUTING ")]
    assert json.loads(line.removeprefix("ROUTING "))["documents"] == 3


def test_a_vendored_upstream_document_is_not_an_authored_document(tmp_path) -> None:
    """vendor/markdown keeps upstream's README byte for byte; its VENDOR.md is ours."""
    seen = tmp_path / "authored-inputs.json"
    record = (
        f'__import__("pathlib").Path({str(seen)!r}).write_text('
        '__import__("json").dumps([d["path"] for d in report["documents"]]))'
    )
    files = {
        "vendor/markdown/README.md": "# Upstream\n",
        "vendor/markdown/VENDOR.md": "# Vendored\n",
        "docs/engineering.md": "# Engineering\n",
    }
    done = run_audit(tmp_path, {"files": files, "authored": record})
    assert_output_contract(done, tmp_path)
    authored = set(json.loads(seen.read_text(encoding="utf-8")))
    assert "vendor/markdown/README.md" not in authored
    assert {"vendor/markdown/VENDOR.md", "docs/engineering.md"} <= authored


# ---- the routing check on `--explain-config --format json` -------------------------


def test_a_correct_audit_prints_the_routing_counts(tmp_path) -> None:
    done = run_audit(tmp_path, {})
    assert_output_contract(done, tmp_path)
    lines = [ln for ln in done.stdout.splitlines() if ln.startswith("ROUTING ")]
    assert len(lines) == 1, done.stdout
    counts = json.loads(lines[0].removeprefix("ROUTING "))
    # The harness repository has two authored documents besides the hostile-named one.
    assert counts == {"documents": 3, "rules_total": 120, "front_matter_resolved": False}


def test_a_report_without_min_score_for_every_document_passes(tmp_path) -> None:
    """The real report: no document holds `thresholds.min_score`, README.md included."""
    case = {
        "routing": 'assert not [s for i in document["inputs"] for s in i["settings"]'
        ' if s["key"] == "thresholds.min_score"]'
    }
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path)
    assert [ln for ln in done.stdout.splitlines() if ln.startswith("ROUTING ")]


_ROUTING_FAULTS = {
    "config-root": (
        'document["inputs"][0]["config_root"] = "docs"',
        "routing: 1 document(s) do not resolve to the repository config",
    ),
    "extra-config-source": (
        'document["inputs"][0]["config_sources"].append({"layer": "extends", "file": "base.toml"})',
        "routing: 1 document(s) do not resolve to the repository config",
    ),
    "profile": (
        'document["inputs"][0]["profile"] = "::error::pwned"',
        "routing: 1 document(s) do not resolve to the profile of their genre",
    ),
    "readme-strict": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["profile"] = "strict"',
        "routing: 1 document(s) do not resolve to the profile of their genre",
    ),
    "readme-settings-empty": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"] = []',
        "routing: 1 document(s) have no resolved settings",
    ),
    "other-document-settings-empty": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"] = []',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-source-missing": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-source-not-an-object": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": "override", "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-source-layer-empty": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": ""}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "other-source-layer-unknown": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "typo"}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "other-source-file-not-a-string": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "core", "file": 42}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "other-source-line-zero": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "core", "line": 0}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-source-file-not-a-string": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "core", "file": 42}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "min-score-repeated": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "core"}, "replaced": []})\nnext(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "core"}, "replaced": []})',
        "routing: 1 document(s) have no resolved settings",
    ),
    "other-document-min-score-repeated": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"].extend([{"key": "thresholds.min_score", "value": 0, "source": {"layer": "core"}, "replaced": []}] * 2)',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-with-override": (
        'next(i for i in document["inputs"] if i["path"] == "README.md")["settings"].append({"key": "thresholds.min_score", "value": 0, "source": {"layer": "override", "file": "slopvac.toml", "line": 68, "column": 1}, "replaced": []})',
        "routing: 1 document(s) have an unexpected min_score override",
    ),
    "other-document-with-override": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"][0].update(key="thresholds.min_score", source={"layer": "override", "file": "slopvac.toml", "line": 9, "column": 1})',
        "routing: 1 document(s) have an unexpected min_score override",
    ),
    "unexpected-style": (
        'document["inputs"][0]["settings"].append({"key": "styles", "value": ["ste"],'
        ' "source": {"layer": "project", "file": "slopvac.toml", "line": 3, "column": 1},'
        ' "replaced": []})',
        "routing: 1 document(s) do not resolve to the repository styles",
    ),
    "settings-missing": (
        'del next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"]',
        "routing: 1 document(s) have no resolved settings",
    ),
    "settings-null": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"] = None',
        "routing: 1 document(s) have no resolved settings",
    ),
    "settings-not-a-list": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"] = "thresholds.min_score"',
        "routing: 1 document(s) have no resolved settings",
    ),
    "settings-entry-not-an-object": (
        'next(i for i in document["inputs"] if i["path"] == "docs/a.md")["settings"].append("styles")',
        "routing: 1 document(s) have no resolved settings",
    ),
    "readme-settings-missing": (
        'del next(i for i in document["inputs"] if i["path"] == "README.md")["settings"]',
        "routing: 1 document(s) have no resolved settings",
    ),
    "no-rules": (
        'document["inputs"][0]["rules"]["total"] = 0',
        "routing: 1 document(s) have no rule that runs",
    ),
    "every-rule-off": (
        'document["inputs"][0]["rules"] = {"total": 5, "configured": {"off": 5}}',
        "routing: 1 document(s) have no rule that runs",
    ),
    "document-omitted": (
        'del document["inputs"][0]',
        "routing: the report omits 1 expected document(s)",
    ),
    "document-repeated": (
        'document["inputs"].append(dict(document["inputs"][0]))',
        "routing: the report holds 1 duplicate document(s)",
    ),
    "path-outside-the-root": (
        'document["inputs"][0]["path"] = "/outside/::error::pwned.md"',
        "routing: document 0 lies outside the repository",
    ),
    "path-missing": (
        'del document["inputs"][0]["path"]',
        "routing: input 0 has no path",
    ),
    "schema-version": (
        'document["schema_version"] = 2',
        "routing: the output has no schema_version 3",
    ),
    "inputs-missing": (
        'del document["inputs"]',
        "routing: the output has no `inputs` list",
    ),
    "schema-version-missing": (
        'del document["schema_version"]',
        "routing: the output has no schema_version 3",
    ),
}


@pytest.mark.parametrize("fault", list(_ROUTING_FAULTS))
def test_a_wrong_routing_fails_the_audit_step_with_fixed_text(tmp_path, fault) -> None:
    snippet, line = _ROUTING_FAULTS[fault]
    done = run_audit(tmp_path, {"routing": snippet})
    assert_output_contract(done, tmp_path, line, payload_free=True)
    assert not [ln for ln in done.stdout.splitlines() if ln.startswith("ROUTING ")]


@pytest.mark.parametrize("code", [1, 2])
def test_a_failed_routing_run_fails_with_the_exit_code_and_no_output(tmp_path, code) -> None:
    case = {"routing-exit": code, "routing-stderr": _PAYLOAD}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path, f"routing: the linter exited {code}", payload_free=True)


def test_a_routing_run_that_prints_no_json_fails_with_fixed_text(tmp_path) -> None:
    done = run_audit(tmp_path, {"routing-noreport": True})
    assert_output_contract(
        done, tmp_path, "routing: the linter wrote no JSON document", payload_free=True
    )


def test_a_routing_timeout_fails_with_fixed_text(tmp_path) -> None:
    case = {"routing-sleep": True, "env": {"AUDIT_LINTER_TIMEOUT": "1"}}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path, "routing: the linter timed out after 1 s", payload_free=True)


_STYLED_CONFIG = 'schema_version = 3\nstyles = ["ste"]\nexclude = [\n  "CHANGELOG.md",\n]\n'
_STYLES_SETTING = (
    'for record in document["inputs"]: record["settings"].append({"key": "styles",'
    ' "value": ["ste"], "source": {"layer": "project", "file": "slopvac.toml", "line": 2,'
    ' "column": 1}, "replaced": []})'
)


def test_the_styles_of_the_repository_config_are_the_expected_styles(tmp_path) -> None:
    case = {"files": {"slopvac.toml": _STYLED_CONFIG}, "routing": _STYLES_SETTING}
    done = run_audit(tmp_path, case)
    assert_output_contract(done, tmp_path)


def _document_class():
    """The audit step's own `document_class`, taken from the workflow script."""
    script = audit_script()
    start = script.index("def document_class(path):")
    end = script.index('return "authored"\n', start) + len('return "authored"\n')
    namespace: dict = {}
    exec(textwrap.dedent(script[start:end]), namespace)
    return namespace["document_class"]


def test_no_authored_document_resolves_to_a_config_of_its_own() -> None:
    # The routing check requires every authored document to resolve to the root
    # `slopvac.toml`. A tracked document under a directory with its own config is an input
    # for that directory's tool, so the audit must not class it as authored.
    document_class = _document_class()
    tracked = subprocess.run(
        ["git", "ls-files", "-z", "--", "*.md", "*.mdx"],
        cwd=ROOT,
        check=True,
        capture_output=True,
    ).stdout.decode("utf-8").split("\0")
    nested = []
    for name in filter(None, tracked):
        if document_class(name) != "authored":
            continue
        parent = (ROOT / name).parent
        while parent != ROOT:
            if (parent / "slopvac.toml").is_file():
                nested.append(name)
                break
            parent = parent.parent
    assert nested == []


def test_a_document_that_resolves_without_the_configured_styles_fails(tmp_path) -> None:
    done = run_audit(tmp_path, {"files": {"slopvac.toml": _STYLED_CONFIG}})
    assert_output_contract(
        done,
        tmp_path,
        "routing: 3 document(s) do not resolve to the repository styles",
        payload_free=True,
    )


def test_the_source_check_follows_the_schema() -> None:
    schema = json.loads((ROOT / "schemas" / "v3" / "common.schema.json").read_text(encoding="utf-8"))
    layers = schema["$defs"]["ConfigSource"]["properties"]["layer"]["enum"]
    assert all(audit._is_config_source({"layer": layer}) for layer in layers)
    assert not audit._is_config_source({"layer": "typo"})
    assert not audit._is_config_source({"layer": "core", "extra": 1})
    assert audit._is_config_source({"layer": "core", "x-note": 1})
