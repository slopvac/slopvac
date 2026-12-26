"""The golden suite is complete, pinned, replayable and runnable against a binary."""

from __future__ import annotations

import copy
import datetime
import importlib.util
import json
import shlex
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "golden", ROOT / "scripts" / "contract" / "golden.py"
)
assert _spec is not None and _spec.loader is not None
golden = importlib.util.module_from_spec(_spec)
sys.modules["golden"] = golden
_spec.loader.exec_module(golden)

REFERENCE = str(Path(sys.executable).parent / "slopvac")
INPUTS = golden.load_inputs()
IDS = [i["id"] for i in INPUTS]
# The real ``deltas_for``, which the autouse fixture below wraps in a per-test cache.
REAL_DELTAS_FOR = golden.deltas_for


@pytest.fixture(autouse=True)
def _validated_deltas_once_per_test(monkeypatch):
    """Validate the reviewed deltas once per test, not once per expectation.

    ``golden.expected`` calls ``deltas_for`` for every input, and each call parses
    ``deltas.toml`` and checks every delta again. A test that builds the expectation of the
    whole corpus did that more than a thousand times, and the parse alone took two minutes.
    The cache is per test and keyed on what the call reads, so a test that patches
    ``load_deltas``, ``load_inputs`` or ``DELTAS_TOML`` gets a fresh validation. Callers get
    a deep copy, so each owns its nested values as before.
    """
    real = golden.deltas_for
    cache: dict = {}

    def deltas_for(mode, flavor, reviewed=None):
        if reviewed is not None or flavor == "2x":
            return real(mode, flavor, reviewed)
        path = golden.DELTAS_TOML
        stamp = path.stat().st_mtime_ns if path.is_file() else None
        key = (mode, flavor, golden.load_deltas, golden.load_inputs, path, stamp)
        if key not in cache:
            cache[key] = real(mode, flavor, None)
        return copy.deepcopy(cache[key])

    monkeypatch.setattr(golden, "deltas_for", deltas_for)


# --- inputs, golden files and pin ------------------------------------------


def test_input_ids_are_unique():
    assert len(IDS) == len(set(IDS))


@pytest.mark.parametrize("entry", INPUTS, ids=IDS)
def test_input_matches_its_recorded_hash(entry):
    assert golden.sha256(ROOT / entry["path"]) == entry["sha256"]


def test_inputs_manifest_equals_regenerated_output():
    assert golden.INPUTS_TOML.read_text("utf-8") == golden.render_inputs(
        golden.input_entries()
    )


def test_rule_example_inputs_equal_regenerated_output():
    for doc_id, text in golden.rule_example_documents().items():
        path = golden.RULE_EXAMPLES / f"{doc_id.removeprefix('rule-examples-')}.md"
        assert path.read_text("utf-8") == text


def test_format_fixtures_cover_mdx_html_rst_and_two_comment_languages():
    formats = {i["language"]: i for i in INPUTS if i["tier"] == "formats"}
    assert set(formats) == {"mdx", "html", "rst", "python", "javascript"}
    assert {formats[k]["surface"] for k in ("python", "javascript")} == {
        "code-comments"
    }
    assert {formats[k]["surface"] for k in ("mdx", "html", "rst")} == {"prose"}


CORPUS = [i for i in INPUTS if i["tier"] == "corpus"]


def test_corpus_tier_is_every_third_small_human_markdown_document_by_id():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    small = sorted(
        d["id"]
        for d in manifest["documents"]
        if d["origin"] == "human"
        and d["format"] == "markdown"
        and d["committed"]
        and d["bytes"] <= 4096
        and d["genre"] != "vendor-docs"
    )
    assert [i["id"] for i in CORPUS] == [f"corpus-{d}" for d in small[::3]]
    assert 10 <= len(CORPUS) <= 20


def test_corpus_tier_leaves_out_vendor_docs():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    vendor = {
        f"corpus-{d['id']}"
        for d in manifest["documents"]
        if d["genre"] == "vendor-docs"
        and d["format"] == "markdown"
        and d["committed"]  # a pending model-twin slot has no text, so no bytes
        and d["bytes"] <= 4096
    }
    # The slice has small Markdown documents, so the exclusion is exercised.
    assert vendor
    assert not vendor & {i["id"] for i in CORPUS}


def test_corpus_inputs_keep_the_sha256_that_the_eval_manifest_pins():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    pinned = {f"corpus-{d['id']}": d["sha256"] for d in manifest["documents"]}
    assert {i["id"]: i["sha256"] for i in CORPUS} == {
        i["id"]: pinned[i["id"]] for i in CORPUS
    }


def test_corpus_documents_are_staged_as_markdown(captured):
    staged = {f for c in captured("parity", "3x") for f in c["files"]}
    assert {f"{i['id']}.md" for i in CORPUS} <= staged


@pytest.mark.parametrize("profile", golden.PROFILES)
def test_every_input_has_a_golden_file(profile):
    missing = [i for i in IDS if not golden.golden_path(profile, i).is_file()]
    assert missing == []


@pytest.mark.parametrize("profile", golden.PROFILES)
def test_every_run_group_has_a_run_record(profile):
    groups = {golden.group_key(i) for i in INPUTS}
    assert set(json.loads(golden.runs_path(profile).read_text("utf-8"))) == groups


def test_no_golden_file_lacks_an_input():
    for profile in golden.PROFILES:
        stems = {p.stem for p in (golden.GOLDEN / "parity" / profile).glob("*.json")}
        assert stems == set(IDS)


def test_pin_matches_the_reference_in_use():
    assert golden.verify_pin() == []


def test_pin_records_no_commit():
    recorded = tomllib.loads(golden.PIN_TOML.read_text("utf-8"))
    assert set(recorded) == {"python_src_sha256", "launcher_sha256", "vale"}


def test_verify_pin_runs_no_subprocess(monkeypatch):
    def refuse(*args, **kwargs):
        raise AssertionError("a subprocess ran")

    recorded = tomllib.loads(golden.PIN_TOML.read_text("utf-8"))
    monkeypatch.setattr(golden, "vale_version", lambda: recorded["vale"])
    monkeypatch.setattr(golden.subprocess, "run", refuse)
    assert golden.verify_pin() == []


def _tree(root, files):
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    return root


SOURCES = {"a.py": "x = 1\n", "rules/r.yml": "k: v\n", "rules/a-b.yml": "k: w\n"}


def test_source_hash_ignores_creation_order(tmp_path):
    forward = _tree(tmp_path / "f", SOURCES)
    backward = _tree(tmp_path / "b", dict(reversed(SOURCES.items())))
    assert golden.reference_tree_hash(forward) == golden.reference_tree_hash(backward)


def test_source_hash_ignores_files_outside_the_reference_set(tmp_path):
    base = golden.reference_tree_hash(_tree(tmp_path / "a", SOURCES))
    extra = _tree(
        tmp_path / "b",
        {**SOURCES, "notes.md": "n", "__pycache__/a.py": "junk", ".git": "gitdir"},
    )
    assert golden.reference_tree_hash(extra) == base


@pytest.mark.parametrize(
    "change",
    [
        {"a.py": "x = 2\n"},
        {"rules/r.yml": "k: other\n"},
        {"new.json": "{}"},
    ],
    ids=["source-edit", "rule-data-edit", "added-file"],
)
def test_source_hash_changes_with_a_reference_file(tmp_path, change):
    base = golden.reference_tree_hash(_tree(tmp_path / "a", SOURCES))
    changed = golden.reference_tree_hash(_tree(tmp_path / "b", {**SOURCES, **change}))
    assert changed != base


def test_source_hash_changes_when_a_file_moves(tmp_path):
    base = golden.reference_tree_hash(_tree(tmp_path / "a", {"a.py": "x"}))
    moved = golden.reference_tree_hash(_tree(tmp_path / "b", {"sub/a.py": "x"}))
    assert moved != base


def test_source_hash_ignores_the_version_a_release_pr_sets(tmp_path):
    line = '__version__ = "{}"  # x-release-please-version\n'
    base = golden.reference_tree_hash(
        _tree(tmp_path / "a", {"i.py": line.format("0.0.0")})
    )
    bumped = golden.reference_tree_hash(
        _tree(tmp_path / "b", {"i.py": line.format("3.0.0-rc.4")})
    )
    unmarked = golden.reference_tree_hash(
        _tree(tmp_path / "c", {"i.py": '__version__ = "3.0.0-rc.4"\n'})
    )
    assert bumped == base
    assert unmarked != base


def test_verify_pin_names_a_source_hash_mismatch(monkeypatch):
    real = golden.current_pin
    monkeypatch.setattr(
        golden, "current_pin", lambda src: {**real(src), "python_src_sha256": "0" * 64}
    )
    assert any(p.startswith("python_src_sha256") for p in golden.verify_pin())


def test_verify_pin_names_a_launcher_only_change(monkeypatch, tmp_path):
    launcher = tmp_path / "golden_reference.py"
    launcher.write_text(
        golden.REFERENCE_LAUNCHER.read_text("utf-8") + "# no reference switch\n",
        encoding="utf-8",
    )
    monkeypatch.setattr(golden, "REFERENCE_LAUNCHER", launcher)
    problems = golden.verify_pin()
    assert [p.split(":")[0] for p in problems] == ["launcher_sha256"]


def test_verify_pin_names_a_vale_mismatch(monkeypatch):
    monkeypatch.setattr(golden, "vale_version", lambda: "0.0.1")
    assert any(p.startswith("vale") for p in golden.verify_pin())


def test_record_refuses_a_checkout_that_does_not_match_the_pin(monkeypatch, capsys):
    monkeypatch.setattr(
        golden, "verify_pin", lambda: ["vale: pinned '3.24.0', checkout has '9'"]
    )
    ran = []
    monkeypatch.setattr(golden, "run_binary", lambda *a, **k: ran.append(a))
    assert golden.main(["record", "--reference", REFERENCE]) == 2
    assert ran == []
    assert "does not match pin.toml" in capsys.readouterr().err


def _stale_tree(root):
    """A slopvac package other than the checkout, with the modules the launcher loads."""
    stale = root / "slopvac"
    stale.mkdir(parents=True)
    for name in ("__init__.py", "cli.py", "pipeline.py"):
        (stale / name).write_text("# an older build\n")
    return stale


def _marker_command(tmp_path):
    marker = tmp_path / "ran"
    script = tmp_path / "reference"
    script.write_text(f"#!/bin/sh\ntouch {shlex.quote(str(marker))}\n")
    script.chmod(0o755)
    return str(script), marker


@pytest.mark.pre30_2x
def test_the_launcher_reports_the_slopvac_source_it_imports():
    argv = [*shlex.split(golden.REFERENCE_COMMAND), "--print-slopvac-source"]
    proc = golden.subprocess.run(argv, capture_output=True, text=True, check=True)
    assert Path(proc.stdout.strip()) == golden.REFERENCE_SRC


@pytest.mark.pre30_2x
def test_the_default_reference_from_the_checkout_passes():
    assert golden.installed_reference_problems(golden.REFERENCE_COMMAND) == []


@pytest.mark.parametrize("safe_path", [None, "1"], ids=["plain", "safe-path"])
def test_record_refuses_a_stale_slopvac_first_on_pythonpath(
    monkeypatch, capsys, tmp_path, safe_path
):
    stale = _stale_tree(tmp_path)
    monkeypatch.setenv("PYTHONPATH", str(tmp_path))
    if safe_path:
        monkeypatch.setenv("PYTHONSAFEPATH", safe_path)
    monkeypatch.setattr(golden, "verify_pin", list)
    ran = []
    monkeypatch.setattr(golden, "run_binary", lambda *a, **k: ran.append(a))
    assert golden.main(["record"]) == 2
    assert ran == []
    err = capsys.readouterr().err
    assert "installed source" in err
    assert str(stale) in err


def test_a_slopvac_next_to_the_launcher_is_the_one_checked(monkeypatch, tmp_path):
    launcher = tmp_path / "launch" / "golden_reference.py"
    stale = _stale_tree(launcher.parent)
    launcher.write_text(golden.REFERENCE_LAUNCHER.read_text("utf-8"))
    command = shlex.join([sys.executable, str(launcher)])
    problems = golden.installed_reference_problems(command)
    assert len(problems) == 1
    assert str(stale) in problems[0]


@pytest.mark.parametrize("default", [False, True], ids=["other", "bad-pin-default"])
def test_a_rejected_reference_starts_no_process(monkeypatch, tmp_path, default):
    command, marker = _marker_command(tmp_path)
    monkeypatch.setattr(golden, "run_binary", lambda *a, **k: ({}, {}))
    if default:
        monkeypatch.setattr(golden, "REFERENCE_COMMAND", command)
        monkeypatch.setattr(golden, "verify_pin", lambda: ["vale: pinned 'x'"])
        assert golden.main(["record"]) == 2
    else:
        monkeypatch.setattr(golden, "verify_pin", list)
        assert golden.main(["record", "--reference", command]) == 2
    assert not marker.exists()


def test_a_reference_program_that_cannot_be_found_fails_closed(tmp_path):
    problems = golden.installed_reference_problems(str(tmp_path / "no-such-slopvac"))
    assert len(problems) == 1
    assert "cannot report" in problems[0]


@pytest.mark.parametrize(
    "body", ["exit 3\n", "exit 0\n"], ids=["non-zero-exit", "empty-output"]
)
def test_a_reference_that_reports_no_source_fails_closed(tmp_path, body):
    script = tmp_path / "reference"
    script.write_text(f"#!/bin/sh\n{body}")
    script.chmod(0o755)
    problems = golden.installed_reference_problems(str(script))
    assert len(problems) == 1
    assert "cannot report" in problems[0]
    assert str(script) in problems[0]


def test_a_probe_that_times_out_fails_closed(monkeypatch):
    timeouts = []

    def stall(argv, **kwargs):
        timeouts.append(kwargs.get("timeout"))
        raise golden.subprocess.TimeoutExpired(argv, kwargs.get("timeout"))

    monkeypatch.setattr(golden.subprocess, "run", stall)
    problems = golden.installed_reference_problems(golden.REFERENCE_COMMAND)
    assert len(timeouts) == 1
    assert isinstance(timeouts[0], (int, float)) and 0 < timeouts[0] < float("inf")
    assert len(problems) == 1
    assert "timed out" in problems[0]
    assert str(golden.REFERENCE_LAUNCHER) in problems[0]


# --- how a binary is run ---------------------------------------------------

FAKE = (
    "import json, os, sys\n"
    "json.dump({'argv': sys.argv[1:], 'files': sorted(os.listdir('.')),\n"
    "           'config': open(sys.argv[sys.argv.index('--config') + 1]).read()},\n"
    "          open(os.environ['GOLDEN_CAPTURE'] + '/' + str(len(os.listdir(os.environ['GOLDEN_CAPTURE']))) + '.json', 'w'))\n"
    "print(json.dumps({'schema_version': 3, 'summary': {}, 'documents': []}))\n"
)


@pytest.fixture
def captured(tmp_path, monkeypatch):
    shim = tmp_path / "fake.py"
    shim.write_text(FAKE, encoding="utf-8")
    out = tmp_path / "captures"
    out.mkdir()
    monkeypatch.setenv("GOLDEN_CAPTURE", str(out))

    def run(mode, flavor, profile="normal"):
        for old in out.iterdir():
            old.unlink()
        golden.run_binary(f"{sys.executable} {shim}", mode, profile, INPUTS, flavor)
        return [json.loads(p.read_text("utf-8")) for p in sorted(out.iterdir())]

    return run


@pytest.mark.parametrize("mode", ["parity", "preserve"])
def test_a_3x_candidate_runs_the_legacy_style_in_parity_and_preserve(captured, mode):
    for call in captured(mode, "3x"):
        assert 'styles = ["core:legacy-normal"]' in call["config"]
        assert 'profile = "normal"' in call["config"]
        assert "--profile" not in call["argv"]


def test_a_3x_candidate_runs_the_default_styles_in_policy_mode(captured):
    for call in captured("policy", "3x"):
        assert "styles" not in call["config"]
        assert 'profile = "normal"' in call["config"]
        assert "--profile" not in call["argv"]


def test_a_2x_reference_gets_a_profile_flag_and_an_empty_config(captured):
    for call in captured("parity", "2x", "strict"):
        assert call["config"] == ""
        assert call["argv"][call["argv"].index("--profile") + 1] == "strict"


def test_each_surface_runs_once_and_code_comments_are_selected_explicitly(captured):
    modes = sorted(
        c["argv"][c["argv"].index("--mode") + 1] for c in captured("parity", "3x")
    )
    assert modes == [
        "code-comments",
        "code-comments",
        "prose",
        "prose",
        "prose",
        "prose",
    ]


def test_staged_files_keep_their_real_extension(captured):
    staged = {f for c in captured("parity", "3x") for f in c["files"]}
    for name in (
        "format-mdx.mdx",
        "format-html.html",
        "format-rst.rst",
        "format-python-comments.py",
        "format-javascript-comments.js",
    ):
        assert name in staged


# --- replay and runner -----------------------------------------------------


@pytest.mark.parametrize("mode", ["parity"])
@pytest.mark.pre30_2x
def test_the_python_reference_matches_its_golden(mode):
    assert golden.compare(mode, golden.REFERENCE_COMMAND, flavor="2x") == []


def test_record_runs_the_golden_reference_by_default(monkeypatch, tmp_path):
    monkeypatch.setattr(golden, "verify_pin", list)
    monkeypatch.setattr(golden, "installed_reference_problems", lambda command: [])
    monkeypatch.setattr(golden, "golden_path", lambda p, i: tmp_path / p / f"{i}.json")
    monkeypatch.setattr(golden, "runs_path", lambda p: tmp_path / f"{p}.json")
    ran = []

    def fake_run(command, mode, profile, inputs, flavor):
        ran.append((command, flavor))
        return {}, {}

    monkeypatch.setattr(golden, "run_binary", fake_run)
    assert golden.main(["record"]) == 0
    assert ran == [(golden.REFERENCE_COMMAND, "2x")] * len(golden.PROFILES)


def test_record_refuses_a_reference_other_than_the_golden_reference(
    monkeypatch, capsys
):
    monkeypatch.setattr(golden, "verify_pin", list)
    monkeypatch.setattr(golden, "installed_reference_problems", lambda command: [])
    ran = []
    monkeypatch.setattr(golden, "run_binary", lambda *a, **k: ran.append(a))
    assert golden.main(["record", "--reference", "slopvac"]) == 2
    assert ran == []
    assert "hybrid reference" in capsys.readouterr().err


def _rule(rule_id):
    from slopvac.rules import load_ruleset

    return next(r for r in load_ruleset().rules if r.qualified_id == rule_id)


@pytest.mark.pre30_2x  # runs the live 2.x pipeline
def test_the_reference_runs_metric_and_text_type_rules_natively():
    from slopvac.model import RuleKind, TextType
    from slopvac.pipeline import reference_native_rules

    lexical = _rule("prose-craft.wordiness")
    assert lexical.kind is not RuleKind.METRIC and lexical.text_type is TextType.ANY
    metric = lexical.model_copy(
        update={"id": "metric", "kind": RuleKind.METRIC, "metric": "sentence_words"}
    )
    typed = lexical.model_copy(update={"id": "typed", "text_type": TextType.PROCEDURAL})
    assert reference_native_rules([lexical, metric, typed]) == {
        metric.qualified_id,
        typed.qualified_id,
    }


def _vale_finding(rule_id, matched):
    from slopvac.enums import Severity
    from slopvac.model import Finding

    return Finding(
        path="doc.md",
        line=1,
        column=1,
        rule_id=rule_id,
        category=rule_id.split(".")[0],
        severity=Severity.ERROR,
        message="m",
        matched_text=matched,
    )


@pytest.mark.pre30_2x  # runs the live 2.x pipeline
def test_the_reference_drops_vale_all_caps_matches_of_rules_that_skip_them():
    from slopvac.pipeline import reference_vale_findings

    rules = [
        _rule("docs-discipline.internal-refs"),
        _rule("docs-discipline.status-language"),
    ]
    assert not rules[0].match_all_caps and rules[1].match_all_caps
    kept = reference_vale_findings(
        [
            _vale_finding("docs-discipline.internal-refs", "ADR"),
            _vale_finding("docs-discipline.internal-refs", "adr"),
            _vale_finding("docs-discipline.status-language", "TBD"),
        ],
        rules,
    )
    assert [(f.rule_id, f.matched_text) for f in kept] == [
        ("docs-discipline.internal-refs", "adr"),
        ("docs-discipline.status-language", "TBD"),
    ]


@pytest.mark.pre30_2x  # runs the live 2.x pipeline
def test_the_reference_drops_vale_findings_of_natively_run_rules():
    from slopvac.pipeline import reference_vale_findings

    rules = [_rule("prose-craft.sentence-length"), _rule("prose-craft.wordiness")]
    kept = reference_vale_findings(
        [
            _vale_finding("prose-craft.sentence-length", "We"),
            _vale_finding("prose-craft.wordiness", "utilize"),
        ],
        rules,
    )
    assert [f.rule_id for f in kept] == ["prose-craft.wordiness"]


# The mismatch tests below prove how `check` and `diff` report one kind of difference, not
# what the reference prints, so they run on two small inputs; the full replay stays in
# `test_the_python_reference_matches_its_golden`. The inputs are single-document groups of
# different surfaces and languages, so each gets its own process and its own run record, and a
# comparison that read only the first document would miss the second.
SMALL_SUITE = ("format-mdx", "format-html")


@pytest.fixture
def small_suite(monkeypatch):
    """Narrow the golden suite and its recorded runs to ``SMALL_SUITE``."""
    inputs = [e for e in golden.load_inputs() if e["id"] in SMALL_SUITE]
    assert [e["id"] for e in inputs] == list(SMALL_SUITE)
    groups = {golden.group_key(e) for e in inputs}
    assert len(groups) == len(inputs)
    full_runs = golden.expected_runs
    monkeypatch.setattr(golden, "load_inputs", lambda: inputs)
    monkeypatch.setattr(
        golden,
        "expected_runs",
        lambda *a, **k: {g: r for g, r in full_runs(*a, **k).items() if g in groups},
    )
    return inputs


def _named(text):
    """The small-suite input ids a report line names."""
    return {i for i in SMALL_SUITE if f"/{i}:" in text}


@pytest.mark.pre30_2x
def test_the_small_suite_is_clean_for_the_reference(small_suite, capsys):
    code = golden.main(["check", "--candidate", REFERENCE, "--flavor", "2x"])
    assert code == 0, capsys.readouterr().err


@pytest.mark.pre30_2x
def test_diff_of_a_binary_with_itself_is_empty(small_suite):
    assert (
        golden.main(["diff", "--a", REFERENCE, "--b", REFERENCE, "--flavor", "2x"]) == 0
    )


def _shim(tmp_path, body):
    shim = tmp_path / "shim.py"
    shim.write_text(
        "import json, subprocess, sys\n"
        f"p = subprocess.run([*{shlex.split(golden.REFERENCE_COMMAND)!r}, *sys.argv[1:]], capture_output=True, text=True)\n"
        "r = json.loads(p.stdout)\n" + body,
        encoding="utf-8",
    )
    return f"{sys.executable} {shim}"


@pytest.mark.pre30_2x
def test_diff_reports_a_changed_severity(small_suite, tmp_path, capsys):
    shim = _shim(
        tmp_path,
        "f = r['documents'][0]['findings'][0]\n"
        "f['severity'] = 'suggestion' if f['severity'] == 'error' else 'error'\n"
        "print(json.dumps(r))\n"
        "sys.exit(p.returncode)\n",
    )
    code = golden.main(
        ["diff", "--a", golden.REFERENCE_COMMAND, "--b", shim, "--flavor", "2x"]
    )
    out = capsys.readouterr().out
    assert code == 1
    assert "differs in" in out
    assert _named(out) == set(SMALL_SUITE), out


@pytest.mark.pre30_2x
def test_check_fails_for_a_candidate_with_a_different_gate(
    small_suite, tmp_path, capsys
):
    shim = _shim(
        tmp_path,
        "for d in r['documents']:\n    d['passed'] = not d['passed']\n"
        "print(json.dumps(r))\n",
    )
    assert golden.main(["check", "--candidate", shim, "--flavor", "2x"]) == 1
    err = capsys.readouterr().err
    assert "differs in" in err
    assert _named(err) == set(SMALL_SUITE), err


@pytest.mark.pre30_2x
def test_check_fails_when_only_the_run_summary_differs(small_suite, tmp_path, capsys):
    shim = _shim(
        tmp_path,
        "r['summary']['score'] = r['summary']['score'] - 1\n"
        "print(json.dumps(r))\n"
        "sys.exit(p.returncode)\n",
    )
    assert golden.main(["check", "--candidate", shim, "--flavor", "2x"]) == 1
    err = capsys.readouterr().err
    assert "summary differs in ['score']" in err
    assert "differs in ['" not in err.replace("summary differs in", "")
    assert _named(err) == set()


@pytest.mark.pre30_2x
def test_check_fails_when_only_the_process_exit_status_differs(
    small_suite, tmp_path, capsys
):
    shim = _shim(
        tmp_path,
        "print(json.dumps(r))\nsys.exit(0 if p.returncode == 1 else p.returncode)\n",
    )
    assert golden.main(["check", "--candidate", shim, "--flavor", "2x"]) == 1
    assert "exit status 0, expected 1" in capsys.readouterr().err


# --- projection ------------------------------------------------------------

SOURCE = "Café ok. The cache is bad.\n".encode()


def _doc_2x(**finding):
    base = {
        "path": "a.md",
        "line": 1,
        "column": 10,
        "end_column": 19,
        "rule_id": "ste-sentences.x",
        "category": "ste-sentences",
        "severity": "warning",
        "message": "m",
        "ai_signal": "none",
        "matched_text": "The cache",
        "replacement": None,
    }
    return {
        "path": "a.md",
        "profile": "normal",
        "words": 6,
        "sentences": 2,
        "paragraphs": 1,
        "total_findings": 1,
        "errors": 0,
        "warnings": 1,
        "suggestions": 0,
        "per_100_words": 1.0,
        "score": 90.0,
        "passed": True,
        "failure_reasons": [],
        "categories": [],
        "unchecked": ["note"],
        "ai_register": {},
        "prose": {},
        "findings": [{**base, **finding}],
    }


def test_2x_finding_gets_a_byte_span_for_code_point_columns():
    projected = golden.project_document(_doc_2x(), SOURCE, 1)
    # "Café ok. " is 9 code points and 10 bytes, so the match starts at byte 10.
    assert projected["findings"][0]["span"] == {"start": 10, "end": 19}


def test_2x_finding_with_a_masked_match_keeps_line_and_column_only():
    doc = _doc_2x(matched_text="The ***** x", end_column=20)
    finding = golden.project_document(doc, SOURCE, 1)["findings"][0]
    assert (finding["line"], finding["column"]) == (1, 10)
    assert (finding["span"], finding["end_line"], finding["end_column"]) == (
        None,
        None,
        None,
    )


def test_2x_and_v3_reports_project_to_the_same_document():
    two = golden.project_document(_doc_2x(), SOURCE, 1)
    v3 = _doc_2x()
    # 2.x had no `spelling` category; the projection adds its empty row, as 3.x lists it.
    v3["categories"] = [dict(c) for c in two["categories"]]
    v3["gate"] = {"passed": True, "reasons": []}
    v3["unchecked"] = [{"code": "note", "level": "info", "message": "note"}]
    f = v3["findings"][0]
    f.update(rule_id="core:ste-sentences.x", end_line=1, span={"start": 10, "end": 19})
    f.pop("replacement")
    assert golden.project_document(v3, SOURCE, 3) == two


@pytest.mark.parametrize(
    ("source", "line", "column", "offset"),
    [
        # "Café " is 5 code points and 6 bytes, so column 6 starts at byte 6.
        pytest.param("Café ok.\n", 1, 6, 6, id="multibyte"),
        # "one\r\n" is 5 bytes, so column 1 of line 2 is byte 5 and the text has no final newline.
        pytest.param("one\r\ntwo", 2, 1, 5, id="crlf-last-line"),
        # The BOM is 3 bytes in offsets but no column: column 2 is "i", after "\ufeffH" (4 bytes).
        pytest.param("\ufeffHi\nyo", 1, 2, 4, id="bom"),
    ],
)
def test_v3_metric_finding_without_a_range_is_a_point_at_its_offset(
    source, line, column, offset
):
    doc = _doc_2x()
    f = doc["findings"][0]
    f.update(rule_id="core:metric.x", line=line, column=column, matched_text="")
    f.pop("end_column")
    f.pop("replacement")
    doc["gate"] = {"passed": True, "reasons": []}
    finding = golden.project_document(doc, source.encode(), 3)["findings"][0]
    assert finding["span"] == {"start": offset, "end": offset}
    assert (finding["end_line"], finding["end_column"]) == (line, column)


def test_multi_edit_fix_has_no_2x_replacement():
    doc = _doc_2x()
    f = doc["findings"][0]
    f.update(rule_id="core:a.b", end_line=1, span={"start": 10, "end": 19})
    f["fix"] = {
        "edits": [
            {"start": 10, "end": 12, "text": "a"},
            {"start": 13, "end": 15, "text": "b"},
        ]
    }
    doc["gate"] = {"passed": True, "reasons": []}
    with pytest.raises(ValueError, match="multi-edit"):
        golden.project_document(doc, SOURCE, 3)


def test_a_document_with_an_unchecked_note_exits_2_whatever_its_gate():
    assert golden.exit_for({"unchecked": ["x"], "gate": {"passed": False}}) == 2
    assert golden.exit_for({"unchecked": [], "gate": {"passed": False}}) == 1
    assert golden.exit_for({"unchecked": [], "gate": {"passed": True}}) == 0


# --- what only 3.x reports -------------------------------------------------

MARKDOWN_INPUT = next(e for e in INPUTS if golden.group_key(e) == "prose:markdown")


def _category(name):
    return {
        "category": name,
        "findings": 0,
        "errors": 0,
        "warnings": 0,
        "suggestions": 0,
        "per_100_words": 0.0,
        "score": 100.0,
    }


def _doc_3(**fields):
    """The v3 form of ``_doc_2x``: same counts, a gate object and notice entries."""
    doc = _doc_2x()
    doc.update(gate={"passed": True, "reasons": []}, unchecked=[])
    f = doc["findings"][0]
    f.update(rule_id="core:ste-sentences.x", end_line=1, span={"start": 10, "end": 19})
    f.pop("replacement")
    return {**doc, **fields}


def _report(schema_version, doc):
    return {
        "schema_version": schema_version,
        "summary": {"score": doc["score"], "categories": doc["categories"]},
        "documents": [doc],
    }


def _binary(tmp_path, report, exit_code=0):
    """A command that prints ``report`` with one copy of its document per linted file."""
    recorded = tmp_path / "report.json"
    recorded.write_text(json.dumps(report), encoding="utf-8")
    script = tmp_path / "binary.py"
    script.write_text(
        "import json, sys\n"
        f"report = json.loads(open({str(recorded)!r}, encoding='utf-8').read())\n"
        "names = sys.argv[2 : sys.argv.index('--config')]\n"
        "doc = report['documents'][0]\n"
        "report['documents'] = [{**doc, 'path': n, 'findings': []} for n in names]\n"
        "print(json.dumps(report))\n"
        f"sys.exit({exit_code})\n",
        encoding="utf-8",
    )
    return f"{sys.executable} {script}"


def test_categories_that_only_3x_reports_are_outside_the_projection():
    shared = [_category("ste-sentences")]
    only_3x = [_category("terms"), _category("diagram")]
    two = golden.project_report(
        _report(1, {**_doc_2x(), "categories": shared}), 0, {"a.md": SOURCE}
    )
    spelling = next(
        c for c in two["documents"][0]["categories"] if c["category"] == "spelling"
    )
    v3 = _doc_3(
        categories=shared + only_3x + [spelling],
        unchecked=[{"level": "info", "message": "note"}],
    )
    report = _report(3, v3)
    report["summary"]["categories"] = [
        two["summary"]["categories"][0],
        *shared,
        *only_3x,
    ]
    assert golden.project_report(report, 0, {"a.md": SOURCE}) == two


def test_the_run_record_of_a_3x_binary_drops_the_3x_only_categories(tmp_path):
    doc = _doc_3(
        categories=[
            _category("ste-sentences"),
            _category("terms"),
            _category("diagram"),
        ]
    )
    results, runs = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (run,) = runs.values()
    assert [c["category"] for c in run["summary"]["categories"]] == ["ste-sentences"]
    (result,) = results.values()
    assert [c["category"] for c in result["document"]["categories"]] == [
        "ste-sentences"
    ]


def test_no_recorded_golden_holds_a_3x_only_category():
    """Dropping the 3.x-only categories leaves the recorded parity golden as it is."""
    assert sorted(golden.V3_ONLY_CATEGORIES) == ["diagram", "terms"]
    for path in (golden.GOLDEN / "parity").rglob("*.json"):
        doc = json.loads(path.read_text(encoding="utf-8"))["document"]
        assert (
            not {c["category"] for c in doc["categories"]} & golden.V3_ONLY_CATEGORIES
        )
    for path in (golden.GOLDEN / "runs").glob("*.json"):
        for run in json.loads(path.read_text(encoding="utf-8")).values():
            names = {c["category"] for c in run["summary"]["categories"]}
            assert not names & golden.V3_ONLY_CATEGORIES


@pytest.mark.parametrize(
    ("level", "passed", "exit_code"),
    [
        pytest.param("info", True, 0, id="info-passed"),
        pytest.param("info", False, 1, id="info-failed"),
        pytest.param("warning", True, 2, id="warning"),
    ],
)
def test_only_a_warning_level_3x_entry_makes_a_document_incomplete(
    tmp_path, level, passed, exit_code
):
    entry = {"code": "comment-rules-not-run", "level": level, "message": "note"}
    doc = _doc_3(gate={"passed": passed, "reasons": []}, unchecked=[entry])
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (result,) = results.values()
    assert result["exit_code"] == exit_code
    # The projection keeps the message alone, as the recorded golden holds it.
    assert result["document"]["unchecked"] == ["note"]


@pytest.mark.parametrize(
    "level",
    [
        pytest.param("<missing>", id="missing"),
        pytest.param(None, id="null"),
        pytest.param("notice", id="unknown"),
        pytest.param("INFO", id="wrong-case"),
        pytest.param(1, id="non-string"),
    ],
)
def test_a_3x_entry_without_the_info_level_makes_a_document_incomplete(tmp_path, level):
    entry = {"code": "x", "message": "note"}
    if level != "<missing>":
        entry["level"] = level
    doc = _doc_3(gate={"passed": True, "reasons": []}, unchecked=[entry])
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (result,) = results.values()
    assert result["exit_code"] == 2


def test_a_2x_string_entry_still_makes_a_document_incomplete(tmp_path):
    doc = {**_doc_2x(), "unchecked": ["note"]}
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(1, doc)), "parity", "normal", [MARKDOWN_INPUT], "2x"
    )
    (result,) = results.values()
    assert result["exit_code"] == 2


@pytest.mark.parametrize(
    ("matched", "replacement", "cased"),
    [
        pytest.param("start", "begin", "begin", id="lower"),
        pytest.param("Start", "begin", "Begin", id="sentence-initial"),
        pytest.param("START", "begin", "BEGIN", id="all-caps"),
        pytest.param("2FA", "two-factor", "TWO-FACTOR", id="caps-and-digits"),
        pytest.param("Utilize it", "use it", "Use it", id="mixed-case"),
        pytest.param("start", None, None, id="no-replacement"),
        # Python 3.14 (Unicode 16) and the pinned Rust (Unicode 17) disagree on
        # whether U+16EA0 is upper-case, so only ASCII letters decide the case.
        pytest.param("\U00016ea0", "begin", "begin", id="unicode-17-letter"),
        pytest.param("Ünder", "begin", "begin", id="non-ascii-capital"),
        pytest.param("ÜNDER", "begin", "BEGIN", id="ascii-caps-beside-non-ascii"),
        pytest.param("Start", "élan", "élan", id="non-ascii-replacement-head"),
        pytest.param("START", "ünder", "üNDER", id="non-ascii-replacement-caps"),
    ],
)
def test_a_3x_check_cases_the_recorded_replacement_like_its_match(
    tmp_path, monkeypatch, matched, replacement, cased
):
    finding = {"matched_text": matched, "replacement": replacement}
    recorded = {
        "exit_code": 0,
        "document": {"unchecked": [], "gate": {"passed": True}, "findings": [finding]},
    }
    path = tmp_path / "golden.json"
    path.write_text(golden.render_golden(recorded), encoding="utf-8")
    monkeypatch.setattr(golden, "golden_path", lambda profile, input_id: path)
    monkeypatch.setattr(golden, "load_deltas", list)

    def replacement_for(flavor):
        want = golden.expected("parity", "normal", "x", flavor)
        return want["document"]["findings"][0]["replacement"]

    assert replacement_for("3x") == cased
    # The 2.x reference reports the replacement as the rule gives it, and the file stays.
    assert replacement_for("2x") == replacement
    assert json.loads(path.read_text(encoding="utf-8")) == recorded


# --- policy deltas ---------------------------------------------------------


def _finding(rule_id, line, column, **kw):
    return {
        "rule_id": rule_id,
        "line": line,
        "column": column,
        "end_line": line,
        "end_column": column + 4,
        "severity": "warning",
        **kw,
    }


def _base(passed=True):
    return {
        "exit_code": 0 if passed else 1,
        "document": {
            "score": 90.0,
            "unchecked": [],
            "gate": {"passed": passed, "reasons": [] if passed else ["x"]},
            "findings": [
                _finding("core:a.b", 3, 1),
                _finding("core:a.c", 5, 1, severity="error"),
                _finding("core:ste-verbs.complex-tense", 5, 10),
                _finding("core:ste-verbs.complex-tense", 5, 30),
            ],
        },
    }


def _delta(**kw):
    return {
        "input": "x",
        "profile": "normal",
        "rule_id": "core:a.b",
        "line": 3,
        "column": 1,
        "kind": "removed",
        "reason": "r",
        **kw,
    }


def _rules(result):
    return [
        (f["rule_id"], f["line"], f["column"]) for f in result["document"]["findings"]
    ]


def test_removed_delta_drops_the_finding():
    out = golden.apply_deltas(_base(), "normal", "x", [_delta()])
    assert ("core:a.b", 3, 1) not in _rules(out)


def test_changed_delta_patches_the_finding_and_the_document():
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [
            _delta(
                kind="changed", set={"severity": "suggestion"}, document={"score": 95.0}
            )
        ],
    )
    assert out["document"]["findings"][0]["severity"] == "suggestion"
    assert out["document"]["score"] == 95.0


def test_changed_delta_clears_the_keys_it_lists():
    base = _base()
    base["document"]["findings"][0]["replacement"] = "begin"
    out = golden.apply_deltas(
        base, "normal", "x", [_delta(kind="changed", clear=["replacement"])]
    )
    assert out["document"]["findings"][0]["replacement"] is None


@pytest.mark.parametrize(
    ("extra", "error"),
    [
        ({"set": {"severity": "error"}, "clear": ["severity"]}, "both"),
        ({"clear": ["no_such_key"]}, "unknown"),
    ],
)
def test_changed_delta_refuses_a_bad_clear(extra, error):
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(_base(), "normal", "x", [_delta(kind="changed", **extra)])


def test_added_delta_clears_the_keys_it_lists():
    finding = _finding("core:a.d", 7, 1)
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [_delta(kind="added", finding=finding, clear=["replacement"])],
    )
    added = next(f for f in out["document"]["findings"] if f["rule_id"] == "core:a.d")
    assert added == {**finding, "replacement": None}


@pytest.mark.parametrize(
    ("clear", "error"), [(["severity"], "both"), (["no_such_key"], "unknown")]
)
def test_added_delta_refuses_a_bad_clear(clear, error):
    delta = _delta(kind="added", finding=_finding("core:a.d", 7, 1), clear=clear)
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(_base(), "normal", "x", [delta])


def test_delta_for_another_input_is_ignored():
    base = _base()
    assert golden.apply_deltas(base, "normal", "y", [_delta()]) == base


def test_delta_that_matches_no_finding_is_an_error():
    with pytest.raises(ValueError, match="one finding"):
        golden.apply_deltas(_base(), "normal", "x", [_delta(line=99)])


def test_delta_without_a_column_is_an_error():
    d = _delta()
    del d["column"]
    with pytest.raises(ValueError, match="needs a column"):
        golden.apply_deltas(_base(), "normal", "x", [d])


def test_delta_picks_one_of_two_matches_of_one_rule_on_one_line_by_column():
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [_delta(rule_id="core:ste-verbs.complex-tense", line=5, column=30)],
    )
    assert _rules(out).count(("core:ste-verbs.complex-tense", 5, 10)) == 1
    assert ("core:ste-verbs.complex-tense", 5, 30) not in _rules(out)


def test_a_delta_that_fails_the_gate_changes_the_expected_exit_status():
    gate = {"passed": False, "reasons": ["1 error(s), limit 0"]}
    out = golden.apply_deltas(
        _base(passed=True), "normal", "x", [_delta(document={"gate": gate})]
    )
    assert (out["document"]["gate"]["passed"], out["exit_code"]) == (False, 1)


def test_a_delta_that_passes_the_gate_changes_the_expected_exit_status():
    gate = {"passed": True, "reasons": []}
    out = golden.apply_deltas(
        _base(passed=False), "normal", "x", [_delta(document={"gate": gate})]
    )
    assert (out["document"]["gate"]["passed"], out["exit_code"]) == (True, 0)


def test_a_run_delta_patches_the_run_summary_and_exit_status():
    base = {
        "prose:markdown": {"exit_code": 0, "summary": {"score": 90.0, "passed": True}}
    }
    delta = {
        "profile": "normal",
        "run": {
            "group": "prose:markdown",
            "exit_code": 1,
            "summary": {"passed": False},
        },
    }
    out = golden.apply_run_deltas(base, "normal", [delta])
    assert out["prose:markdown"] == {
        "exit_code": 1,
        "summary": {"score": 90.0, "passed": False},
    }


def _document_delta(**kw):
    return {
        "input": "x",
        "profile": "normal",
        "kind": "document",
        "reason": "r",
        **kw,
    }


def test_a_document_delta_moves_document_values_and_names_no_finding():
    base = _base()
    out = golden.apply_deltas(
        base, "normal", "x", [_document_delta(document={"score": 80.0})]
    )
    assert out["document"]["score"] == 80.0
    assert _rules(out) == _rules(base)


def test_a_document_delta_sets_the_expected_exit_status():
    # A recorded 2.x note makes the document exit 2; the delta records the 3.x exit.
    base = _base()
    base["document"]["unchecked"] = ["comment rules did not run"]
    assert golden.apply_deltas(base, "normal", "x", [])["exit_code"] == 2
    out = golden.apply_deltas(
        base,
        "normal",
        "x",
        [_document_delta(document={"unchecked": ["notice"]}, exit_code=0)],
    )
    assert (out["document"]["unchecked"], out["exit_code"]) == (["notice"], 0)


def test_a_document_delta_for_another_input_is_ignored():
    base = _base()
    delta = _document_delta(input="y", document={"score": 1.0}, exit_code=2)
    assert golden.apply_deltas(base, "normal", "x", [delta]) == base


def _categories():
    return [
        {"category": "a", "findings": 1, "budget": None, "score": 90.0},
        {"category": "b", "findings": 0, "budget": None, "score": 100.0},
    ]


def test_a_keyed_categories_table_merges_into_the_recorded_entries():
    base = _base()
    base["document"]["categories"] = _categories()
    patch = {"categories": {"a": {"findings": 2, "score": 80.0}}}
    out = golden.apply_deltas(base, "normal", "x", [_document_delta(document=patch)])
    want = _categories()
    want[0].update(findings=2, score=80.0)
    assert out["document"]["categories"] == want


def test_a_run_delta_merges_a_keyed_categories_table():
    base = {"prose:mdx": {"exit_code": 0, "summary": {"categories": _categories()}}}
    run = {"group": "prose:mdx", "summary": {"categories": {"b": {"findings": 3}}}}
    out = golden.apply_run_deltas(base, "normal", [{"profile": "normal", "run": run}])
    assert [c["findings"] for c in out["prose:mdx"]["summary"]["categories"]] == [1, 3]


def test_a_keyed_categories_table_clears_a_budget():
    base = _base()
    base["document"]["categories"] = _categories()
    base["document"]["categories"][0]["budget"] = 1.5
    patch = {"categories": {"a": {"score": 80.0, "clear": ["budget"]}}}
    out = golden.apply_deltas(base, "normal", "x", [_document_delta(document=patch)])
    want = _categories()
    want[0].update(score=80.0)
    assert out["document"]["categories"] == want


def test_a_run_delta_clears_a_category_budget():
    categories = _categories()
    categories[1]["budget"] = 0.4
    base = {"prose:mdx": {"exit_code": 0, "summary": {"categories": categories}}}
    run = {
        "group": "prose:mdx",
        "summary": {"categories": {"b": {"clear": ["budget"]}}},
    }
    out = golden.apply_run_deltas(base, "normal", [{"profile": "normal", "run": run}])
    assert out["prose:mdx"]["summary"]["categories"][1]["budget"] is None


@pytest.mark.parametrize(
    ("patch", "error"),
    [
        ({"zzz": {"findings": 1}}, "unknown category"),
        ({"a": {"nope": 1}}, "unknown key"),
        ({"a": {"clear": ["score"]}}, "clears only"),
        ({"a": {"clear": "budget"}}, "clears only"),
        ({"a": {"budget": 1.0, "clear": ["budget"]}}, "both"),
    ],
)
def test_a_keyed_categories_table_refuses_unknown_names(patch, error):
    base = _base()
    base["document"]["categories"] = _categories()
    delta = _document_delta(document={"categories": patch})
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(base, "normal", "x", [delta])


def _mode_deltas(monkeypatch, *deltas):
    monkeypatch.setattr(golden, "load_deltas", lambda: list(deltas))


# A malformed keyed category patch, and the words its refusal names.
BAD_CATEGORY_PATCHES = [
    pytest.param({"a": {"clear": "budget"}}, "clear", id="clear-is-a-string"),
    pytest.param({"a": {"clear": [1]}}, "clear", id="clear-holds-a-number"),
    pytest.param({"a": {"clear": ["score"]}}, "clears only", id="clear-score"),
    pytest.param({"a": {"nope": 1}}, "unknown key", id="unknown-key"),
    pytest.param(
        {"a": {"budget": 1.0, "clear": ["budget"]}}, "both", id="set-and-clear"
    ),
    pytest.param({"a": 1}, "not a table", id="patch-is-a-number"),
]


@pytest.mark.parametrize(("patch", "error"), BAD_CATEGORY_PATCHES)
@pytest.mark.parametrize("where", ["document", "run"])
def test_deltas_for_refuses_a_malformed_category_patch(
    monkeypatch, patch, error, where
):
    table = {"categories": patch}
    if where == "document":
        delta = _document_delta(input="issue-254", document=table)
    else:
        delta = _document_delta(input="issue-254", run={"group": "g", "summary": table})
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def _known(**kw):
    """A delta for a real golden input, which ``deltas_for`` validates."""
    return _delta(**{"input": "issue-254", **kw})


@pytest.mark.parametrize(
    ("delta", "key"),
    [
        (_known(kind="changed", clear={"replacement": True}), "clear"),
        (_known(kind="changed", clear=["replacement", 1]), "clear"),
        (_known(kind="document"), "rule_id"),
        (_document_delta(input="issue-254", line=3), "line"),
        (_document_delta(input="issue-254", column=1), "column"),
        (_document_delta(input="issue-254", finding={}), "finding"),
        (_document_delta(input="issue-254", set={}), "set"),
        (_document_delta(input="issue-254", clear=[]), "clear"),
        (_document_delta(input="issue-25x"), "issue-25x"),
        (_known(input="issue-25x"), "issue-25x"),
        (_known(profile="lax"), "lax"),
        (_known(kind="moved"), "moved"),
        (_known(kind="changed", cleer=["replacement"]), "cleer"),
        (_known(kind="changed"), "set"),
        (_known(kind="changed", set={}, clear=[]), "set"),
        (_known(reasn="typo"), "reasn"),
        (_document_delta(input="issue-254", document={"findings": []}), "findings"),
        (_known(kind="changed", clear=["span"]), "span"),
        (_known(kind="changed", clear=["end_line"]), "end_line"),
        (_known(kind="added", finding={}, clear=["end_column"]), "end_column"),
        (_known(kind="changed", set=["replacement"]), "set"),
        (_known(kind="added", finding=[]), "finding"),
        (_document_delta(input="issue-254", document=[]), "document"),
        (_known(kind="changed", set={"message": "x"}, clear=["message"]), "message"),
        (_known(kind="changed", set={"note_text": "x"}), "note_text"),
        (_known(kind="added", finding={"rule": "a"}), "rule"),
        (
            _document_delta(input="issue-254", document={"category_scores": []}),
            "category_scores",
        ),
    ],
)
@pytest.mark.parametrize("mode", ["parity", "policy"])
def test_deltas_for_refuses_a_malformed_delta(monkeypatch, delta, key, mode):
    # Every entry is checked before the mode filter, so a parity-only delta is
    # refused in a policy run too. The refusal names the key and the delta.
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=key) as refusal:
        golden.deltas_for(mode, "3x")
    assert "issue-25" in str(refusal.value)


@pytest.mark.parametrize(
    ("mode", "applies"),
    [("parity", False), ("preserve", False), ("policy", True)],
)
def test_a_delta_without_modes_applies_to_policy_only(monkeypatch, mode, applies):
    _mode_deltas(monkeypatch, _known())
    assert bool(golden.deltas_for(mode, "3x")) is applies


@pytest.mark.parametrize(
    ("mode", "applies"),
    [("parity", True), ("preserve", False), ("policy", True)],
)
def test_a_delta_applies_to_the_modes_it_lists(monkeypatch, mode, applies):
    _mode_deltas(monkeypatch, _known(modes=["parity", "policy"]))
    assert bool(golden.deltas_for(mode, "3x")) is applies


@pytest.mark.parametrize("mode", ["parity", "preserve", "policy"])
def test_the_2x_reference_never_gets_a_delta(monkeypatch, mode):
    _mode_deltas(monkeypatch, _known(modes=["parity", "preserve", "policy"]))
    assert golden.deltas_for(mode, "2x") == []


def _rule_delta(**kw):
    return {
        "profile": "normal",
        "kind": "rule",
        "reason": "r",
        "approved_by": "a",
        **kw,
    }


def test_a_rule_delta_removes_every_finding_of_its_rule_id_in_its_profile_only():
    deltas = [
        _rule_delta(rule_id="core:a.b", removed=True),
        _rule_delta(profile="strict", rule_id="core:a.c", removed=True),
    ]
    out = golden.apply_deltas(_base(), "normal", "any-input", deltas)
    assert _rules(out) == _rules(_base())[1:]


def test_a_rule_delta_sets_the_severity_of_every_finding_of_its_prefix_only():
    deltas = [
        _rule_delta(rule_prefix="core:ste-", set={"severity": "suggestion"}),
        _rule_delta(profile="strict", rule_prefix="core:a.", set={"severity": "error"}),
    ]
    out = golden.apply_deltas(_base(), "normal", "any-input", deltas)
    severities = [f["severity"] for f in out["document"]["findings"]]
    assert severities == ["warning", "error", "suggestion", "suggestion"]


@pytest.mark.parametrize(
    ("delta", "key"),
    [
        (_rule_delta(rule_id="core:a.b", removed=True, line=3), "line"),
        (_rule_delta(rule_id="core:a.b", removed=True, input="issue-254"), "input"),
        (_rule_delta(rule_id="a", rule_prefix="a", removed=True), "rule_prefix"),
        (_rule_delta(removed=True), "rule_prefix"),
        (_rule_delta(rule_id="a", removed=True, set={"severity": "error"}), "set"),
        (_rule_delta(rule_id="a"), "set"),
        (_rule_delta(rule_id="a", removed=False), "removed"),
        (_rule_delta(rule_id="a", set={"message": "x"}), "set"),
        (_rule_delta(rule_id="a", set={"severity": "fatal"}), "fatal"),
        (_rule_delta(profile="lax", rule_id="a", removed=True), "lax"),
        (_rule_delta(rule_id="", removed=True), "nonempty string"),
        (_rule_delta(rule_prefix="", removed=True), "nonempty string"),
        (_rule_delta(rule_id=1, removed=True), "nonempty string"),
        (_rule_delta(rule_prefix=["core:"], removed=True), "nonempty string"),
        (
            {
                k: v
                for k, v in _rule_delta(rule_id="a", removed=True).items()
                if k != "profile"
            },
            "profile",
        ),
    ],
)
def test_deltas_for_refuses_a_malformed_rule_delta(monkeypatch, delta, key):
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=key):
        golden.deltas_for("policy", "3x")


def test_a_well_formed_rule_delta_is_accepted(monkeypatch):
    _mode_deltas(monkeypatch, _rule_delta(rule_prefix="core:ste-", removed=True))
    assert len(golden.deltas_for("policy", "3x")) == 1


def _deltas_copy(monkeypatch, tmp_path):
    path = tmp_path / "deltas.toml"
    path.write_bytes(golden.DELTAS_TOML.read_bytes())
    monkeypatch.setattr(golden, "DELTAS_TOML", path)
    return path


def test_derive_with_a_missing_binary_leaves_the_deltas_byte_identical(
    monkeypatch, tmp_path
):
    path = _deltas_copy(monkeypatch, tmp_path)
    before = path.read_bytes()
    args = golden.argparse.Namespace(candidate=str(tmp_path / "no-such-binary"))
    with pytest.raises((OSError, SystemExit)):
        golden.cmd_derive(args)
    assert path.read_bytes() == before
    assert sorted(p.name for p in tmp_path.iterdir()) == ["deltas.toml"]


def test_derive_reads_the_reviewed_deltas_only_and_rewrites_the_derived_ones(
    monkeypatch, tmp_path
):
    path = _deltas_copy(monkeypatch, tmp_path)
    head = path.read_text(encoding="utf-8").split(f"\n{golden.DERIVED_MARKER}\n")[0]
    seen = []

    def derived(candidate, reviewed):
        seen.append(reviewed)
        return [("issue-254", "normal", {"document": {"score": 1.0}})]

    monkeypatch.setattr(golden, "derived_deltas", derived)
    monkeypatch.setattr(golden, "spelling_deltas", lambda candidate, reviewed: [])
    assert golden.cmd_derive(golden.argparse.Namespace(candidate="c")) == 0
    assert seen == [tomllib.loads(head)["delta"]]
    text = path.read_text(encoding="utf-8")
    assert text.startswith(head.rstrip("\n") + f"\n\n{golden.DERIVED_MARKER}\n")
    last = tomllib.loads(text)["delta"][-1]
    assert (last["input"], last["profile"], last["kind"]) == (
        "issue-254",
        "normal",
        "document",
    )
    assert last["document"] == {"score": 1.0}
    assert sorted(p.name for p in tmp_path.iterdir()) == ["deltas.toml"]


# --- flavor isolation through compare ---------------------------------------


# The recorded (match, replacement) pairs whose replacement a 3.x binary capitalises.
# Every other recorded pair keeps its replacement as recorded.
CASED_REPLACEMENTS = {
    ("Architected", "designed"): "Designed",
    ("As mentioned above", "earlier on this page"): "Earlier on this page",
    ("Ensure", "make sure"): "Make sure",
    ("Set up", "configure"): "Configure",
    ("Spin up", "start"): "Start",
    ("The example below", "the following one"): "The following one",
}


def _parity_binary(monkeypatch, deltas):
    """A fake binary that reports exactly the parity golden, plus fixed deltas."""
    inputs = golden.load_inputs()
    profile = "normal"
    source = next(
        e["id"]
        for e in inputs
        if json.loads(golden.golden_path(profile, e["id"]).read_text("utf-8"))[
            "document"
        ]["findings"]
    )
    parity = {
        e["id"]: json.loads(golden.golden_path(profile, e["id"]).read_text("utf-8"))
        for e in inputs
    }
    runs = json.loads(golden.runs_path(profile).read_text("utf-8"))
    extra = json.loads(json.dumps(parity[source]["document"]["findings"][0]))
    extra["column"] += 1000
    delta = {
        "input": source,
        "profile": profile,
        "kind": "added",
        "finding": extra,
        "reason": "r",
        "approved_by": "a",
        "run": {"group": next(iter(runs)), "summary": {"score": -1.0}},
        **deltas,
    }
    monkeypatch.setattr(golden, "load_deltas", lambda: [delta])
    # A 3.x binary reports each replacement in the case of its match. The cased
    # forms are spelled out here, not computed, so a bug in the harness's casing
    # helper cannot make the candidate and the expectation agree.
    cased = json.loads(json.dumps(parity))
    for value in cased.values():
        for f in value["document"]["findings"]:
            if f.get("replacement") is not None:
                key = (f["matched_text"], f["replacement"])
                f["replacement"] = CASED_REPLACEMENTS.get(key, f["replacement"])
    monkeypatch.setattr(
        golden,
        "run_binary",
        lambda command, mode, _prof, _ins, flavor="3x": (
            cased if flavor == "3x" else parity,
            runs,
        ),
    )


def _compare(mode, flavor):
    return golden.compare(mode, "unused", only_profile="normal", flavor=flavor)


@pytest.mark.parametrize("mode", ["parity", "preserve", "policy"])
def test_the_2x_reference_is_compared_without_deltas_in_every_mode(monkeypatch, mode):
    _parity_binary(monkeypatch, {"modes": ["parity", "preserve", "policy"]})
    assert _compare(mode, "2x") == []


@pytest.mark.parametrize(
    ("modes", "mode", "reported"),
    [
        (None, "policy", True),
        (None, "parity", False),
        (["parity"], "parity", True),
        (["parity"], "policy", False),
        (["parity", "preserve", "policy"], "preserve", True),
    ],
)
def test_a_3x_candidate_is_compared_with_the_deltas_of_its_mode(
    monkeypatch, modes, mode, reported
):
    _parity_binary(monkeypatch, {"modes": modes} if modes else {})
    problems = _compare(mode, "3x")
    # A parity-only candidate differs from the delta-adjusted expectation in the
    # document (the added finding) and in the run summary (the patched score).
    assert bool(problems) is reported
    if reported:
        assert any("differs in" in p and "/normal/" in p for p in problems)
        assert any("summary differs in ['score']" in p for p in problems)


def test_every_recorded_delta_has_a_reason_and_an_approver():
    for delta in golden.load_deltas():
        assert delta["reason"].strip()
        assert delta["approved_by"].strip()
        assert set(delta.get("modes", ["policy"])) <= {"parity", "preserve", "policy"}


def test_vale_is_resolved_on_the_path_a_run_uses(tmp_path, monkeypatch):
    python_dir = tmp_path / "py"
    other_dir = tmp_path / "other"
    for directory, version in ((python_dir, "1.2.3"), (other_dir, "9.9.9")):
        directory.mkdir()
        vale = directory / "vale"
        vale.write_text(f"#!/bin/sh\necho 'vale version {version}'\n", encoding="utf-8")
        vale.chmod(0o755)
    monkeypatch.setattr(sys, "executable", str(python_dir / "python"))
    monkeypatch.setenv("PATH", f"{other_dir}:/usr/bin:/bin")
    assert golden.vale_version() == "1.2.3"
    assert golden.execution_env()["PATH"].split(":")[0] == str(python_dir)


def test_vale_falls_back_to_the_original_path_when_the_python_dir_has_none(
    tmp_path, monkeypatch
):
    python_dir = tmp_path / "py"
    other_dir = tmp_path / "other"
    python_dir.mkdir()
    other_dir.mkdir()
    vale = other_dir / "vale"
    vale.write_text("#!/bin/sh\necho 'vale version 9.9.9'\n", encoding="utf-8")
    vale.chmod(0o755)
    monkeypatch.setattr(sys, "executable", str(python_dir / "python"))
    monkeypatch.setenv("PATH", f"{other_dir}:/usr/bin:/bin")
    assert golden.vale_version() == "9.9.9"


# --- residue: classified check lines -----------------------------------------

LINE = "strict/stacklok-before: differs in ['findings']"
FP = "0" * 64


def _residue(**kw):
    return {
        "line": LINE,
        "fingerprint": FP,
        "class": "vale",
        "reason": "r",
        "modes": ["parity", "preserve"],
        **kw,
    }


def _check(monkeypatch, mode, problems, *entries):
    pairs = [(p, FP) if isinstance(p, str) else p for p in problems]
    monkeypatch.setattr(golden, "differences", lambda *a, **k: list(pairs))
    monkeypatch.setattr(golden, "load_residue", lambda: list(entries))
    return golden.main(["check", "--candidate", "unused", "--mode", mode])


def test_an_unlisted_check_line_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [f"parity/{LINE}"])
    assert code == 1
    assert f"unclassified: parity/{LINE}" in capsys.readouterr().err


def test_a_listed_line_with_another_fingerprint_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [(f"parity/{LINE}", "1" * 64)], _residue())
    assert code == 1
    err = capsys.readouterr().err
    assert f"unclassified: parity/{LINE} [fingerprint {'1' * 64}]" in err
    assert f"stale residue entry for parity: {LINE}" in err


def test_a_stale_residue_entry_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [], _residue())
    assert code == 1
    assert f"stale residue entry for parity: {LINE}" in capsys.readouterr().err


@pytest.mark.parametrize("mode", ["parity", "preserve"])
def test_a_fully_classified_run_passes_and_still_prints_the_residue(
    monkeypatch, capsys, mode
):
    other = "normal: run prose:markdown summary differs in ['score']"
    entries = (
        _residue(),
        _residue(line=other, **{"class": ["vale", "block-position"]}),
    )
    code = _check(monkeypatch, mode, [f"{mode}/{LINE}", f"{mode}/{other}"], *entries)
    assert code == 0
    err = capsys.readouterr().err
    assert f"residue [vale]: {mode}/{LINE}" in err
    assert f"residue [vale, block-position]: {mode}/{other}" in err


def test_a_residue_entry_applies_only_to_its_modes(monkeypatch, capsys):
    code = _check(monkeypatch, "policy", [f"policy/{LINE}"], _residue())
    assert code == 1
    err = capsys.readouterr().err
    assert f"unclassified: policy/{LINE}" in err
    assert "stale" not in err


def _golden_binary(monkeypatch, mutate):
    """A fake binary that reports the expected documents, changed by ``mutate``."""

    def run(command, mode, profile, inputs, flavor="3x"):
        results = {e["id"]: golden.expected(mode, profile, e["id"]) for e in inputs}
        if profile == "normal":
            mutate(results)
        return results, golden.expected_runs(mode, profile)

    monkeypatch.setattr(golden, "run_binary", run)


def test_a_new_change_in_a_listed_document_fails_though_its_line_is_the_same(
    monkeypatch, capsys
):
    # A document with a replacement and another finding: move the other finding, list
    # that line, then also change the replacement. The line text stays the same.
    doc_id, rep, other = next(
        (e["id"], i, j)
        for e in INPUTS
        for fs in [golden.expected("parity", "normal", e["id"])["document"]["findings"]]
        for i, f in enumerate(fs)
        if f.get("replacement")
        for j in range(len(fs))
        if j != i
    )

    def moved(results):
        results[doc_id]["document"]["findings"][other]["column"] += 1000

    def moved_and_replaced(results):
        moved(results)
        results[doc_id]["document"]["findings"][rep]["replacement"] = "zzz"

    _golden_binary(monkeypatch, moved)
    ((line, fingerprint),) = golden.differences("parity", "unused")
    entry = _residue(line=line.removeprefix("parity/"), fingerprint=fingerprint)
    monkeypatch.setattr(golden, "load_residue", lambda: [entry])
    assert golden.main(["check", "--candidate", "unused"]) == 0

    _golden_binary(monkeypatch, moved_and_replaced)
    ((changed, _),) = golden.differences("parity", "unused")
    assert changed == line
    assert golden.main(["check", "--candidate", "unused"]) == 1
    assert f"unclassified: {line} [fingerprint " in capsys.readouterr().err


@pytest.mark.parametrize(
    ("entry", "key"),
    [
        (_residue(**{"class": "other"}), "class"),
        (_residue(**{"class": []}), "class"),
        (_residue(**{"class": ["vale", "vale"]}), "class"),
        (_residue(**{"class": ["vale", "other"]}), "class"),
        (_residue(reason=""), "reason"),
        (_residue(modes=[]), "modes"),
        (_residue(modes=["lax"]), "modes"),
        (_residue(line=""), "line"),
        (_residue(fingerprint="abc"), "fingerprint"),
        (_residue(reasn="typo"), "reasn"),
    ],
)
def test_residue_for_refuses_a_malformed_entry(monkeypatch, entry, key):
    monkeypatch.setattr(golden, "load_residue", lambda: [entry])
    with pytest.raises(ValueError, match=key):
        golden.residue_for("parity", "3x")


ENTRY_TOML = (
    f'[[residue]]\nline = "x"\nreason = "r"\nmodes = ["parity"]\nfingerprint = "{FP}"\n'
)


@pytest.mark.parametrize(
    ("text", "key"),
    [
        ("resdiue = []\n", "resdiue"),
        ("residue = 1\n", "residue"),
        ("residue = [1]\n", "residue"),
        (ENTRY_TOML + 'class = [["vale"]]\n', "class"),
        (ENTRY_TOML + "class = 1\n", "class"),
        (ENTRY_TOML.replace('["parity"]', "[1]") + 'class = "vale"\n', "modes"),
        (ENTRY_TOML.replace('"r"', "1") + 'class = "vale"\n', "reason"),
        (
            ENTRY_TOML.replace(f'fingerprint = "{FP}"\n', "") + 'class = "vale"\n',
            "fingerprint",
        ),
    ],
)
def test_check_refuses_a_malformed_residue_file(monkeypatch, tmp_path, text, key):
    path = tmp_path / "residue.toml"
    path.write_text(text, encoding="utf-8")
    monkeypatch.setattr(golden, "RESIDUE_TOML", path)
    monkeypatch.setattr(golden, "differences", lambda *a, **k: [])
    with pytest.raises(ValueError, match=key):
        golden.main(["check", "--candidate", "unused"])


def test_a_duplicate_residue_line_is_refused(monkeypatch):
    monkeypatch.setattr(golden, "load_residue", lambda: [_residue(), _residue()])
    with pytest.raises(ValueError, match="duplicate"):
        golden.residue_for("parity", "3x")


def test_the_2x_reference_gets_no_residue(monkeypatch):
    monkeypatch.setattr(golden, "load_residue", lambda: [_residue()])
    assert golden.residue_for("parity", "2x") == []


@pytest.mark.parametrize("mode", golden.MODES)
def test_the_recorded_residue_list_is_well_formed(mode):
    golden.residue_for(mode, "3x")


def test_write_atomically_keeps_the_existing_file_mode(tmp_path):
    target = tmp_path / "deltas.toml"
    target.write_text("old\n", encoding="utf-8")
    target.chmod(0o644)
    golden.write_atomically(target, "new\n")
    assert target.read_text(encoding="utf-8") == "new\n"
    assert target.stat().st_mode & 0o777 == 0o644


def _reasoned_delta(reason: str, **values) -> dict:
    return {"input": "a", "profile": "strict", "kind": "document", "reason": reason} | values


def test_a_new_or_changed_delta_without_the_citation_is_reported():
    kept = _reasoned_delta("old", document={"score": 1.0})
    changed = _reasoned_delta("old", document={"score": 2.0})
    cited = _reasoned_delta("moved (lead ruling 2026-12-12)", document={"score": 3.0})
    uncited = _reasoned_delta("moved", document={"score": 4.0})
    assert golden.uncited_deltas([kept, changed], [kept, changed | {"input": "b"}]) == [
        changed | {"input": "b"}
    ]
    assert golden.uncited_deltas([kept], [kept, cited, uncited]) == [uncited]
    assert golden.uncited_deltas([kept], [cited], "lead ruling 2026-12-13") == [cited]


def _deltas_of_origin_main() -> list[dict] | None:
    """The deltas of origin/main, or None when no such ref is present (a shallow clone)."""
    path = golden.DELTAS_TOML.relative_to(ROOT).as_posix()
    done = subprocess.run(
        ["git", "show", f"origin/main:{path}"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    return tomllib.loads(done.stdout)["delta"] if done.returncode == 0 else None


def test_every_delta_that_a_branch_adds_or_changes_cites_a_lead_ruling():
    base = _deltas_of_origin_main()
    if base is None:
        pytest.skip("origin/main is not present, so there is nothing to compare with")
    head = tomllib.loads(golden.DELTAS_TOML.read_text(encoding="utf-8"))["delta"]
    missing = golden.uncited_deltas(base, head)
    assert not missing, [(d["input"], d["profile"], d["kind"]) for d in missing]


def _spelling_document(gate_reasons, categories, score=50.0, findings=()):
    return {
        "findings": [{"category": c, "severity": "error"} for c in findings],
        "categories": categories,
        "score": score,
        "gate": {"passed": not gate_reasons, "reasons": gate_reasons},
    }


def _row(name, findings):
    return {"category": name, "findings": findings, "errors": findings}


def test_the_spelling_deltas_take_only_the_spelling_budget_reasons_and_rows(monkeypatch):
    # 2.x: `ste-words` held the spelling findings, 79 errors, and a `ste-descriptive` budget.
    # The candidate differs in the errors, the score and the descriptive budget (residue), and
    # in the spelling move itself: `spelling` holds the findings and `ste-words` is under budget.
    want = _spelling_document(
        [
            "79 error(s), limit 0",
            "score 48.4, minimum 85.0",
            "ste-descriptive at 0.47 severity-weighted findings per 100 words, budget 0.4",
            "ste-words at 0.90 severity-weighted findings per 100 words, budget 0.5",
        ],
        [_row("ste-words", 8)],
        score=48.4,
        findings=["spelling"] * 3,
    )
    got = _spelling_document(
        [
            "74 error(s), limit 0",
            "score 50.4, minimum 85.0",
            "spelling at 0.66 severity-weighted findings per 100 words, budget 0.5",
        ],
        [_row("spelling", 3), _row("ste-words", 5)],
        score=50.4,
        findings=["spelling"],
    )
    monkeypatch.setattr(golden, "load_inputs", lambda: [{"id": "doc", "surface": "prose", "language": "markdown"}])
    monkeypatch.setattr(
        golden, "run_binary", lambda *a: ({"doc": {"document": got, "exit_code": 1}}, {})
    )
    monkeypatch.setattr(
        golden,
        "expected",
        lambda *a, **k: {"document": want, "exit_code": 1},
    )
    monkeypatch.setattr(golden, "expected_runs", lambda *a, **k: {})
    derived = golden.spelling_deltas("candidate", [])
    assert {profile for _, profile, _ in derived} == {"strict", "normal", "relaxed"}
    for _, _, delta in derived:
        values = delta["document"]
        assert set(values) == {"categories", "gate"}, "no score, no other key"
        assert set(values["categories"]) == {"spelling", "ste-words"}
        assert values["gate"] == {
            "passed": False,
            "reasons": [
                "79 error(s), limit 0",
                "score 48.4, minimum 85.0",
                "spelling at 0.66 severity-weighted findings per 100 words, budget 0.5",
                "ste-descriptive at 0.47 severity-weighted findings per 100 words, budget 0.4",
            ],
        }


def test_a_gate_without_a_spelling_budget_reason_is_left_as_it_is():
    gate = {"passed": False, "reasons": ["74 error(s), limit 0"]}
    assert golden._spelling_gate(gate, {"passed": False, "reasons": ["3 error(s)"]}) == gate


def _spelling_move_fixtures(monkeypatch, want, got):
    """Patch the binary run so that ``want`` is the expectation and ``got`` the candidate."""
    entry = {"id": "doc", "surface": "prose", "language": "markdown"}
    key = golden.group_key(entry)
    monkeypatch.setattr(golden, "load_inputs", lambda: [entry])
    monkeypatch.setattr(
        golden,
        "run_binary",
        lambda *a: (
            {"doc": {"document": got, "exit_code": 1}},
            {key: {"summary": got, "exit_code": 1}},
        ),
    )
    monkeypatch.setattr(
        golden, "expected", lambda *a, **k: {"document": want, "exit_code": 1}
    )
    monkeypatch.setattr(
        golden,
        "expected_runs",
        lambda *a, **k: {key: {"summary": want, "exit_code": 1}},
    )


_SAFETY = _row("ste-safety", 2)


def test_a_candidate_with_only_the_spelling_move_gets_exactly_the_two_keyed_rows(
    monkeypatch,
):
    want = _spelling_document(
        [], [_SAFETY, _row("ste-words", 8)], findings=["spelling"] * 3
    )
    got = _spelling_document(
        [], [_SAFETY, _row("spelling", 3), _row("ste-words", 5)], findings=["spelling"]
    )
    _spelling_move_fixtures(monkeypatch, want, got)
    derived = golden.spelling_deltas("candidate", [])
    assert len(derived) == 6, "a document delta and a run delta per profile"
    for _, _, delta in derived:
        values = delta.get("document") or delta["run"]["summary"]
        assert values["categories"] == {
            "spelling": {"findings": 3, "errors": 3},
            "ste-words": {"findings": 5, "errors": 5},
        }


@pytest.mark.parametrize("renamed", [False, True])
def test_a_candidate_that_drops_another_category_gets_no_delta(monkeypatch, renamed):
    want = _spelling_document(
        [], [_SAFETY, _row("ste-words", 8)], findings=["spelling"] * 3
    )
    kept = [_row("ste-safety-x", 2)] if renamed else []
    got = _spelling_document(
        [], kept + [_row("spelling", 3), _row("ste-words", 5)], findings=["spelling"]
    )
    _spelling_move_fixtures(monkeypatch, want, got)
    with pytest.raises(golden.SpellingMoveError, match="drops or renames"):
        golden.spelling_deltas("candidate", [])


def test_a_candidate_that_drops_another_category_in_a_run_summary_only_gets_no_delta(
    monkeypatch,
):
    want = _spelling_document([], [_SAFETY, _row("ste-words", 8)])
    got = _spelling_document([], [_row("ste-words", 5)], findings=[])
    _spelling_move_fixtures(monkeypatch, want, got)
    # No finding is a spelling one, so the document path emits nothing; the run path decides.
    with pytest.raises(golden.SpellingMoveError, match="drops or renames"):
        golden.spelling_deltas("candidate", [])


def test_a_ste_words_score_change_in_a_group_without_spelling_findings_gets_no_patch(
    monkeypatch,
):
    # The relaxed JavaScript example: only the `ste-words` score moves, and 2.x held no
    # spelling finding, so the move cannot explain it. The check line must keep failing.
    want = _spelling_document([], [_SAFETY, {**_row("ste-words", 0), "score": 100.0}])
    got = _spelling_document([], [_SAFETY, {**_row("ste-words", 0), "score": 12.3}])
    _spelling_move_fixtures(monkeypatch, want, got)
    assert golden.spelling_deltas("candidate", []) == []


def test_a_spelling_move_with_the_wrong_counts_raises(monkeypatch):
    want = _spelling_document(
        [], [_SAFETY, _row("ste-words", 8)], findings=["spelling"] * 3
    )
    got = _spelling_document(
        [], [_SAFETY, _row("spelling", 3), _row("ste-words", 6)], findings=["spelling"]
    )
    _spelling_move_fixtures(monkeypatch, want, got)
    with pytest.raises(golden.SpellingMoveError, match="`findings`"):
        golden.spelling_deltas("candidate", [])


def _two_document_group(monkeypatch, got_other_ste_words, got_ste_words):
    """A group of a spelling document and a clean one; the clean one's candidate may differ."""
    entries = [
        {"id": "spell", "surface": "prose", "language": "markdown"},
        {"id": "clean", "surface": "prose", "language": "markdown"},
    ]
    key = golden.group_key(entries[0])
    spell_want = _spelling_document(
        [], [_SAFETY, _row("ste-words", 8)], findings=["spelling"] * 3
    )
    clean_want = _spelling_document([], [_SAFETY, _row("ste-words", 2)])
    spell_got = _spelling_document(
        [], [_SAFETY, _row("spelling", 3), _row("ste-words", 5)], findings=["spelling"]
    )
    clean_got = _spelling_document(
        [], [_SAFETY, _row("ste-words", got_other_ste_words)]
    )
    wants = {"spell": spell_want, "clean": clean_want}
    gots = {"spell": spell_got, "clean": clean_got}
    group_want = _spelling_document([], [_SAFETY, _row("ste-words", 10)])
    group_got = _spelling_document(
        [], [_SAFETY, _row("spelling", 3), _row("ste-words", got_ste_words)]
    )
    monkeypatch.setattr(golden, "load_inputs", lambda: entries)
    monkeypatch.setattr(
        golden,
        "run_binary",
        lambda *a: (
            {i: {"document": g, "exit_code": 1} for i, g in gots.items()},
            {key: {"summary": group_got, "exit_code": 1}},
        ),
    )
    monkeypatch.setattr(
        golden,
        "expected",
        lambda mode, profile, i, **k: {"document": wants[i], "exit_code": 1},
    )
    monkeypatch.setattr(
        golden,
        "expected_runs",
        lambda *a, **k: {key: {"summary": group_want, "exit_code": 1}},
    )


def test_a_group_carries_the_ste_words_change_of_a_document_without_spelling(
    monkeypatch,
):
    # The clean document lost one `ste-words` finding (residue): 10 - 3 - 1 = 6.
    _two_document_group(monkeypatch, got_other_ste_words=1, got_ste_words=6)
    derived = golden.spelling_deltas("candidate", [])
    runs = [d for _, _, d in derived if "run" in d]
    assert len(runs) == 3
    assert runs[0]["run"]["summary"]["categories"]["ste-words"] == {
        "findings": 6,
        "errors": 6,
    }


def test_a_group_with_an_unexplained_ste_words_change_raises(monkeypatch):
    _two_document_group(monkeypatch, got_other_ste_words=1, got_ste_words=5)
    with pytest.raises(golden.SpellingMoveError, match="strict/prose:markdown"):
        golden.spelling_deltas("candidate", [])



# --- malformed delta sets (slopvac-8l4.3.v3-golden-parity.1) -----------------


def _removed(**kw):
    return _delta(input="issue-254", **kw)


def _case_document_delta(**kw):
    return {
        "input": "issue-254",
        "profile": "normal",
        "kind": "document",
        "reason": "r",
        "exit_code": 1,
        **kw,
    }


@pytest.mark.parametrize(
    ("deltas", "error"),
    [
        pytest.param([_removed(reason="")], "empty reason", id="empty-reason"),
        pytest.param([_removed(reason="  ")], "empty reason", id="blank-reason"),
        pytest.param(
            [{k: v for k, v in _removed().items() if k != "reason"}],
            "empty reason",
            id="no-reason",
        ),
        pytest.param([_removed(), _removed()], "duplicate", id="duplicate"),
        pytest.param(
            [_removed(), _removed(kind="changed", set={"severity": "error"})],
            "conflicting",
            id="removed-and-changed",
        ),
        pytest.param(
            [
                _rule_delta(rule_id="a", set={"severity": "error"}),
                _rule_delta(rule_id="a", set={"severity": "warning"}),
            ],
            "conflicting",
            id="two-severities-for-one-rule",
        ),
        pytest.param(
            [_case_document_delta(), _case_document_delta()],
            "duplicate",
            id="duplicate-document",
        ),
        pytest.param(
            [
                _rule_delta(rule_id="core:a.b", set={"severity": "error"}),
                _rule_delta(rule_prefix="core:a.", set={"severity": "warning"}),
            ],
            "conflicting",
            id="rule-id-inside-a-prefix",
        ),
        pytest.param(
            [
                _rule_delta(rule_prefix="core:a.", removed=True),
                _rule_delta(rule_prefix="core:a", removed=True),
            ],
            "conflicting",
            id="prefix-inside-a-prefix",
        ),
        pytest.param([_removed(modes=[["policy"]])], "modes", id="nested-modes"),
        pytest.param([_removed(modes="policy")], "modes", id="modes-a-string"),
        pytest.param([_removed(modes=["nope"])], "modes", id="unknown-mode"),
        pytest.param([_removed(modes=[])], "modes", id="no-modes"),
    ],
)
def test_deltas_for_refuses_a_malformed_delta_set(monkeypatch, deltas, error):
    _mode_deltas(monkeypatch, *deltas)
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def test_deltas_for_refuses_a_delta_for_a_case_with_no_golden_file(monkeypatch):
    monkeypatch.setattr(golden, "golden_path", lambda profile, input_id: Path("/nope"))
    _mode_deltas(monkeypatch, _removed())
    with pytest.raises(ValueError, match="missing golden case"):
        golden.deltas_for("policy", "3x")


def test_deltas_for_accepts_deltas_that_share_no_mode_or_move_one_rule_two_ways(
    monkeypatch,
):
    kept = [
        _removed(kind="changed", set={"severity": "error"}, modes=["policy"]),
        _rule_delta(rule_id="a", set={"severity": "error"}),
        _rule_delta(rule_id="a", removed=True),
    ]
    _mode_deltas(monkeypatch, _removed(modes=["parity"]), *kept)
    assert golden.deltas_for("policy", "3x") == kept


def test_deltas_for_accepts_a_rule_id_and_a_prefix_over_it_in_disjoint_modes(
    monkeypatch,
):
    prefix = _rule_delta(rule_prefix="core:a.", set={"severity": "warning"})
    _mode_deltas(
        monkeypatch,
        _rule_delta(rule_id="core:a.b", set={"severity": "error"}, modes=["parity"]),
        prefix,
        _rule_delta(rule_id="core:ab", set={"severity": "error"}),
        _case_document_delta(),
        _case_document_delta(exit_code=0, modes=["parity"]),
    )
    assert golden.deltas_for("policy", "3x") == [
        prefix,
        _rule_delta(rule_id="core:ab", set={"severity": "error"}),
        _case_document_delta(),
    ]


# A case delta that names its finding badly, and the field its refusal names.
BAD_FINDING_NAMES = [
    pytest.param({"line": [3]}, "`line`", id="line-a-list"),
    pytest.param({"line": True}, "`line`", id="line-a-bool"),
    pytest.param({"line": "3"}, "`line`", id="line-a-string"),
    pytest.param({"line": 0}, "`line`", id="line-zero"),
    pytest.param({"line": None}, "`line`", id="no-line"),
    pytest.param({"column": [1]}, "`column`", id="column-a-list"),
    pytest.param({"column": False}, "`column`", id="column-a-bool"),
    pytest.param({"column": 1.0}, "`column`", id="column-a-float"),
    pytest.param({"column": None}, "`column`", id="no-column"),
    pytest.param({"rule_id": ""}, "`rule_id`", id="rule-id-empty"),
    pytest.param({"rule_id": ["core:a.b"]}, "`rule_id`", id="rule-id-a-list"),
    pytest.param({"rule_id": None}, "`rule_id`", id="no-rule-id"),
]


@pytest.mark.parametrize("kind", ["removed", "changed"])
@pytest.mark.parametrize(("fields", "error"), BAD_FINDING_NAMES)
def test_deltas_for_refuses_a_badly_named_finding_in_an_inactive_mode(
    monkeypatch, kind, fields, error
):
    """The finding a delta names becomes a set key, so a list there raised a TypeError."""
    delta = _removed(kind=kind, modes=["parity"], **fields)
    if kind == "changed":
        delta["set"] = {"severity": "error"}
    delta = {k: v for k, v in delta.items() if v is not None}
    _mode_deltas(monkeypatch, delta)
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def test_differences_validates_the_deltas_once_per_comparison(monkeypatch):
    """Every case and run expectation of a comparison reads one validated selection."""
    profile = golden.PROFILES[0]
    inputs = golden.load_inputs()
    # A binary that answers what the policy expects, built before the counting starts.
    answers = (
        {e["id"]: golden.expected("policy", profile, e["id"]) for e in inputs},
        golden.expected_runs("policy", profile),
    )
    monkeypatch.setattr(golden, "run_binary", lambda *a: answers)
    monkeypatch.setattr(golden, "deltas_for", REAL_DELTAS_FOR)
    checked, probes = [], []
    real_check, real_path = golden.check_delta, golden.golden_path

    def check_delta(delta, input_ids):
        checked.append(delta)
        return real_check(delta, input_ids)

    def golden_path(profile, input_id):
        probes.append((profile, input_id))
        return real_path(profile, input_id)

    monkeypatch.setattr(golden, "check_delta", check_delta)
    monkeypatch.setattr(golden, "golden_path", golden_path)
    reviewed = golden.load_deltas()
    case_deltas = [d for d in reviewed if d["kind"] != "rule"]
    assert case_deltas, "deltas.toml holds case deltas"
    assert golden.differences("policy", "x", only_profile=profile) == []
    assert len(checked) == len(reviewed)
    # One probe per case delta, and one read of each case's golden file.
    assert len(probes) == len(case_deltas) + len(inputs)


def test_derive_validates_the_reviewed_deltas_once_for_two_cases(monkeypatch):
    """The policy and parity derivations read one validated selection per call."""
    inputs = golden.load_inputs()
    reviewed = golden.load_deltas()
    first = next(d for d in reviewed if d["kind"] != "rule")["input"]
    two = [e for e in inputs if e["id"] == first] + [
        e for e in inputs if e["id"] != first
    ][:1]
    ids = {e["id"] for e in two}
    reviewed = [d for d in reviewed if d["kind"] == "rule" or d["input"] in ids]
    monkeypatch.setattr(golden, "load_inputs", lambda: two)
    monkeypatch.setattr(golden, "deltas_for", REAL_DELTAS_FOR)
    # A binary that answers what each mode expects, built before the counting starts.
    answers = {
        (mode, profile): (
            {
                e["id"]: golden.expected(mode, profile, e["id"], reviewed=reviewed)
                for e in two
            },
            golden.expected_runs(mode, profile, reviewed=reviewed),
        )
        for mode in ("policy", "parity")
        for profile in golden.PROFILES
    }
    monkeypatch.setattr(
        golden, "run_binary", lambda _bin, mode, profile, _inputs: answers[mode, profile]
    )
    checked = []
    real_check = golden.check_delta

    def check_delta(delta, input_ids):
        checked.append(delta)
        return real_check(delta, input_ids)

    monkeypatch.setattr(golden, "check_delta", check_delta)
    policy = golden.mode_selections(reviewed)["policy"]
    derived = golden.derived_deltas("x", reviewed)
    assert derived, "two cases and their groups give derived entries"
    for input_id, profile, delta in derived:
        golden._derived_reason(profile, input_id, delta, reviewed, policy)
    # One validation for the selections above and one inside `derived_deltas`.
    assert len(checked) == 2 * len(reviewed)


def test_a_toml_date_in_approved_by_is_refused_by_field(monkeypatch):
    """An inactive delta with a date for ``approved_by`` raises a ValueError, not a TypeError."""
    delta = _removed(rule_id="r", line=1, column=1, modes=["parity"])
    delta["approved_by"] = datetime.date(2026, 12, 21)
    _mode_deltas(monkeypatch, delta)
    with pytest.raises(ValueError, match="approved_by"):
        golden.deltas_for("policy", "3x")
