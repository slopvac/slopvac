"""Behaviour of scripts/evals/rule_baseline.py: its record, record mode and compare mode."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import sys
import tomllib
from collections.abc import Iterator
from pathlib import Path
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "evals" / "rule_baseline.py"
spec = importlib.util.spec_from_file_location("rule_baseline", SCRIPT)
assert spec and spec.loader
rule_baseline = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rule_baseline)

TEXT = [f"line {n}" for n in range(1, 101)]


def finding(line: int, severity: str = "warning") -> dict[str, Any]:
    return {
        "rule": "core:a.b",
        "line": line,
        "column": 1,
        "match": "very",
        "severity": severity,
    }


def doc(
    file: str,
    lines: list[int],
    words: int = 500,
    text: list[str] = TEXT,
    severity: str = "warning",
) -> dict[str, Any]:
    return {
        "file": file,
        "text": "\n".join(text),
        "words": words,
        "findings": [finding(n, severity) for n in lines],
    }


def record(
    docs: list[dict[str, Any]],
    sample: int = 20,
    seed: int = 7,
    inventory: tuple[str, ...] = ("core:a.b",),
) -> dict[str, Any]:
    return rule_baseline.build_record(
        {"human": docs}, seed=seed, sample_size=sample, inventory=inventory
    )


def stored(
    docs: list[dict[str, Any]], inventory: tuple[str, ...] = ("core:a.b",)
) -> dict[str, Any]:
    """A record as `record` mode writes it: all three sides and the binary's version."""
    sides = {side: [doc("other.md", [])] for side in rule_baseline.SIDES}
    sides["human"] = docs
    out = rule_baseline.build_record(
        sides, seed=7, sample_size=20, inventory=inventory
    )
    out["slopvac"] = {"version": "1"}
    return out


def measured(result: dict[str, Any]) -> dict[str, Any]:
    return result["rules"]["core:a.b"]["human"]


# --- the record --------------------------------------------------------------------------


def test_a_record_counts_rates_and_documents_hit_per_side() -> None:
    entry = measured(
        record([doc("a.md", [1, 2, 3]), doc("b.md", [4]), doc("c.md", [])])
    )
    assert (entry["findings"], entry["documents_hit"]) == (4, 2)
    assert entry["per_1000_words"] == round(4 * 1000 / 1500, 4)
    assert {(s["file"], s["line"], s["text"]) for s in entry["sample"]} == {
        ("a.md", 1, "line 1"),
        ("a.md", 2, "line 2"),
        ("a.md", 3, "line 3"),
        ("b.md", 4, "line 4"),
    }


@pytest.mark.parametrize("seed", [7, 8])
def test_the_sample_is_the_lowest_seeded_hashes_in_any_input_order(seed: int) -> None:
    def rank(line: int) -> str:
        anchor = hashlib.sha256(f"line {line}".encode()).hexdigest()[:16]
        parts = (str(seed), "core:a.b", "a.md", anchor, "1", "very")
        return hashlib.sha256("\0".join(parts).encode()).hexdigest()

    expected = sorted(sorted(range(1, 61), key=rank)[:10])
    for order in (list(range(1, 61)), list(range(60, 0, -1))):
        found = measured(record([doc("a.md", order)], sample=10, seed=seed))["sample"]
        assert [s["line"] for s in found] == expected


# --- compare -----------------------------------------------------------------------------


def test_compare_reports_deltas_and_the_findings_new_or_lost_in_a_run() -> None:
    before = record([doc("a.md", [1, 2, 3])])
    after = record([doc("a.md", [2, 3, 9, 10])])
    delta = measured(rule_baseline.compare(before, after))
    assert delta["findings"] == {"before": 3, "after": 4, "delta": 1}
    assert delta["per_1000_words"]["delta"] == round(8.0 - 6.0, 4)
    assert delta["documents_hit"] == {"before": 1, "after": 1, "delta": 0}
    assert [s["line"] for s in delta["lost"]] == [1]
    assert sorted(s["line"] for s in delta["new"]) == [9, 10]


def test_a_line_inserted_above_a_finding_changes_nothing() -> None:
    before = record([doc("a.md", [2, 5])])
    after = record([doc("a.md", [3, 6], text=["inserted", *TEXT])])
    result = rule_baseline.compare(before, after)
    assert measured(result)["counts"] == {"new": 0, "lost": 0, "severity_changed": 0}
    assert "`core:a.b`" not in rule_baseline.compare_markdown(result)


def test_a_replaced_finding_outside_both_samples_is_still_reported() -> None:
    lines = list(range(1, 61))
    before = record([doc("a.md", lines)], sample=5)
    shown = {s["line"] for s in measured(before)["sample"]}
    dropped = next(n for n in lines if n not in shown)
    after = record([doc("a.md", [n for n in lines if n != dropped] + [90])], sample=5)
    assert dropped not in {s["line"] for s in measured(after)["sample"]}
    result = rule_baseline.compare(before, after)
    assert measured(result)["counts"] == {"new": 1, "lost": 1, "severity_changed": 0}
    report = rule_baseline.compare_markdown(result)
    assert "| `core:a.b` | human | 60 → 60 | +0 |" in report
    assert "- new: `a.md:90` `very` in `line 90`" in report
    assert f"- lost: `a.md:{dropped}` `very` in `line {dropped}`" in report


def test_each_repeat_of_one_finding_counts() -> None:
    same = ["very"] * 4
    result = rule_baseline.compare(
        record([doc("a.md", [1, 2], text=same)]),
        record([doc("a.md", [1, 2, 3], text=same)]),
    )
    assert measured(result)["counts"] == {"new": 1, "lost": 0, "severity_changed": 0}


def test_a_change_of_rate_alone_has_a_row() -> None:
    result = rule_baseline.compare(
        record([doc("a.md", [1], words=500)]), record([doc("a.md", [1], words=1000)])
    )
    report = rule_baseline.compare_markdown(result)
    assert "| `core:a.b` | human | 1 → 1 | +0 | 2.000 → 1.000 |" in report


def test_a_change_of_severity_is_not_a_new_or_lost_finding() -> None:
    result = rule_baseline.compare(
        record([doc("a.md", [4])]), record([doc("a.md", [4], severity="error")])
    )
    assert measured(result)["counts"] == {"new": 0, "lost": 0, "severity_changed": 1}
    report = rule_baseline.compare_markdown(result)
    assert "- severity warning → error: `a.md:4` `very` in `line 4`" in report


def test_compare_tells_a_removed_rule_from_one_without_findings() -> None:
    before = record([doc("a.md", [])], inventory=("core:kept", "core:gone"))
    after = record([doc("a.md", [])], inventory=("core:kept", "core:came"))
    result = rule_baseline.compare(before, after)
    assert result["rules_removed"] == ["core:gone"]
    assert result["rules_added"] == ["core:came"]
    report = rule_baseline.compare_markdown(result)
    assert "Rules removed: `core:gone`." in report
    assert "core:kept" not in report


def test_a_finding_that_only_left_the_sample_is_not_new_or_lost() -> None:
    lines = list(range(1, 61))
    before = record([doc("a.md", lines)], sample=5)
    after = record([doc("a.md", lines)], sample=50)
    delta = measured(rule_baseline.compare(before, after))
    assert delta["new"] == []
    assert delta["lost"] == []


def test_a_rule_in_only_one_run_counts_from_zero() -> None:
    before = record([doc("a.md", [1])])
    gone = measured(rule_baseline.compare(before, record([doc("a.md", [])])))
    assert gone["findings"] == {"before": 1, "after": 0, "delta": -1}
    assert [s["line"] for s in gone["lost"]] == [1]
    came = measured(rule_baseline.compare(record([doc("a.md", [])]), before))
    assert [s["line"] for s in came["new"]] == [1]


def test_compare_names_the_sides_whose_documents_differ() -> None:
    before = record([doc("a.md", [1])])
    same = rule_baseline.compare(before, record([doc("a.md", [])]))
    assert same["corpus_changed"] == []
    other = rule_baseline.compare(before, record([doc("b.md", [1])]))
    assert other["corpus_changed"] == ["human"]


def run_compare(tmp_path: Path, before: str, after: str) -> int:
    (tmp_path / "before.json").write_text(before, encoding="utf-8")
    (tmp_path / "after.json").write_text(after, encoding="utf-8")
    return rule_baseline.main(
        [
            "compare",
            str(tmp_path / "before.json"),
            str(tmp_path / "after.json"),
            "--out",
            str(tmp_path / "out"),
        ]
    )


def test_compare_mode_reads_two_json_files_and_writes_json_and_markdown(
    tmp_path: Path,
) -> None:
    before, after = (json.dumps(stored([doc("a.md", [n])])) for n in (1, 2))
    assert run_compare(tmp_path, before, after) == 0
    result = json.loads((tmp_path / "out" / "compare.json").read_text(encoding="utf-8"))
    assert [s["line"] for s in measured(result)["new"]] == [2]
    report = (tmp_path / "out" / "compare.md").read_text(encoding="utf-8")
    assert (
        "| `core:a.b` | human | 1 → 1 | +0 | 2.000 → 2.000 | 1 → 1 | 1 | 1 | 0 |"
        in report
    )
    assert "- new: `a.md:2` `very` in `line 2`" in report
    assert "- lost: `a.md:1` `very` in `line 1`" in report


def broken(change: str) -> str:
    data = stored([doc("a.md", [1])])
    entry = data["rules"]["core:a.b"]["human"]
    if change == "not-a-record":
        return "{}"
    if change == "schema-true":
        data["schema"] = True
    elif change == "no-sides":
        data["sides"], data["rules"] = {}, {}
    elif change == "null-count":
        entry["findings"] = None
    elif change == "null-hits":
        entry["hits"] = None
    elif change == "count":
        entry["findings"] = 2
    elif change == "rate":
        entry["per_1000_words"] = 9.0
    elif change == "sample":
        entry["sample"] = []
    elif change == "float-sample-size":
        data["sample_size"] = 1.0
    elif change == "deeply-nested":
        return "[" * 100_000
    return json.dumps(data)


@pytest.mark.parametrize(
    "change",
    [
        "not-a-record",
        "schema-true",
        "no-sides",
        "null-count",
        "null-hits",
        "count",
        "rate",
        "sample",
        "float-sample-size",
        "deeply-nested",
    ],
)
def test_compare_mode_refuses_a_file_that_is_not_a_whole_record(
    tmp_path: Path, change: str, capsys: pytest.CaptureFixture[str]
) -> None:
    good = json.dumps(stored([doc("a.md", [1])]))
    assert run_compare(tmp_path, good, broken(change)) == 2
    assert "rule_baseline: " in capsys.readouterr().err
    assert not (tmp_path / "out").exists()


def test_compare_mode_bounds_the_file_it_reads(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    good = json.dumps(stored([doc("a.md", [1])]))
    monkeypatch.setattr(rule_baseline, "MAX_RECORD_BYTES", len(good) - 1)
    assert run_compare(tmp_path, good, good) == 2


def test_compare_mode_keeps_the_output_of_an_earlier_run(tmp_path: Path) -> None:
    (tmp_path / "out").mkdir()
    (tmp_path / "out" / "compare.json").write_text("earlier", encoding="utf-8")
    good = json.dumps(stored([doc("a.md", [1])]))
    assert run_compare(tmp_path, good, good) == 2
    assert (tmp_path / "out" / "compare.json").read_text(encoding="utf-8") == "earlier"


def test_a_failed_write_publishes_neither_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    write_text = Path.write_text

    def fail_on_markdown(path: Path, *args: Any, **kwargs: Any) -> int:
        if path.suffix == ".md":
            raise OSError("disk full")
        return write_text(path, *args, **kwargs)

    good = json.dumps(stored([doc("a.md", [1])]))
    (tmp_path / "before.json").write_text(good, encoding="utf-8")
    monkeypatch.setattr(Path, "write_text", fail_on_markdown)
    before = str(tmp_path / "before.json")
    out = tmp_path / "out"
    assert rule_baseline.main(["compare", before, before, "--out", str(out)]) == 2
    assert sorted(p.name for p in tmp_path.iterdir()) == ["before.json"]


# --- record mode -------------------------------------------------------------------------

# A stand-in for the installed binary. `plan.json` beside it says how it misbehaves.
FAKE_SLOPVAC = """
import json, sys
from pathlib import Path

plan = json.loads((Path(__file__).parent / "plan.json").read_text())
args = sys.argv[1:]
if args == ["--version"]:
    print("slopvac 9.9.9")
    sys.exit(0)
register = {"findings": 0, "errors": 0, "warnings": 0, "per_100_words": 0.0}
counts = {"findings": 0, "errors": 0, "warnings": 0, "suggestions": 0, "score": 100.0,
          "words": 3, "per_100_words": 0.0, "categories": [], "prose": register,
          "ai_register": {"strong": register, "weak": register}}
if args[0] == "rules":
    print(json.dumps({"schema_version": 3, "plugin": "core", "plugins": ["core"],
                      "categories": [], "rules": []} | plan.get("rules", {})))
    sys.exit(0)
targets = [Path(target) for target in args[1 : args.index("--format")]]
walked = any(path.is_dir() for path in targets)
files = []
for path in targets:
    files += sorted(path.rglob("*.md")) if path.is_dir() else [path]
# The repo lint names its targets relative to the tree; the corpus lint names staged files.
side = "corpus" if files[0].is_absolute() else "repo"
documents = [
    counts | {"path": str(f), "profile": "normal", "contexts_seen": [],
              "config_sources": [], "sentences": 1, "paragraphs": 1, "total_findings": 0,
              "genre": {"id": "consumer", "source": "default", "reasons": []},
              "gate": {"passed": True, "reasons": []}, "unchecked": [], "findings": []}
    for f in files
    # Like slopvac under the revision's config, never report the excluded file; `omit` is
    # a file that a walk of the directory loses.
    if str(f) != "docs/skip.md" and not (walked and str(f) == plan.get("omit"))
]
if plan.get("no_findings_key") == side:
    del documents[0]["findings"]
print(json.dumps({"schema_version": 3, "slopvac_version": "9.9.9", "notices": [],
                  "summary": counts | {"documents": len(documents), "passed": True},
                  "documents": documents}))
sys.exit(plan.get(side + "_exit", 0))
"""


@pytest.fixture
def fake_run(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Iterator[Any]:
    """Run `record` mode on two corpus documents and a three-file docs revision."""
    manifest = rule_baseline.lib.load_manifest()
    two = [
        next(
            d
            for d in manifest["documents"]
            if d.get("committed") and d["origin"] == origin and d["format"] == "markdown"
        )
        for origin in rule_baseline.CORPUS_ORIGINS
    ]
    monkeypatch.setattr(
        rule_baseline.lib, "load_manifest", lambda: manifest | {"documents": two}
    )

    def export(ref: str, scratch: Path) -> tuple[str, Path]:
        tree = scratch / "repo"
        (tree / "docs").mkdir(parents=True)
        (tree / "slopvac.toml").write_text(
            'schema_version = 3\nexclude = ["docs/skip.md"]\n', encoding="utf-8"
        )
        for name in ("README.md", "docs/a.md", "docs/skip.md"):
            (tree / name).write_text("one two three\n", encoding="utf-8")
        return "abc123", tree

    monkeypatch.setattr(rule_baseline, "export_revision", export)
    binary = tmp_path / "bin" / "slopvac"
    binary.parent.mkdir()
    binary.write_text(f"#!{sys.executable}\n{FAKE_SLOPVAC}", encoding="utf-8")
    binary.chmod(0o755)

    def run(plan: dict[str, Any], *extra: str, slopvac: Path = binary) -> int:
        rules = {"rules": [rule_output("core:a.b")]}
        defaults = {"rules": rules}
        _ = (binary.parent / "plan.json").write_text(
            json.dumps(defaults | plan), encoding="utf-8"
        )
        argv = ["record", "--slopvac", str(slopvac), "--out", str(tmp_path / "out")]
        return rule_baseline.main([*argv, *extra])

    environment = dict(os.environ)
    yield run
    # `record` points this process at scratch directories.
    os.environ.clear()
    os.environ.update(environment)


def rule_output(rule: str) -> dict[str, Any]:
    return {
        "id": rule,
        "name": "b",
        "message": "m",
        "severity": "warning",
        "effective_severity": "warning",
        "scope": "prose",
        "text_type": "any",
        "match": {"kind": "pattern", "pattern": "very"},
        "ai_signal": "none",
        "ai_signal_source": "unmeasured",
        "citation": {"source": "a test", "url": "https://example.invalid/"},
        "category": "a",
        "plugin": "core",
        "kind": "pattern",
    }


def test_record_mode_writes_a_record_that_compare_mode_reads(
    fake_run: Any, tmp_path: Path
) -> None:
    assert fake_run({}) == 0
    assert sorted(p.name for p in (tmp_path / "out").iterdir()) == [
        "baseline.json",
        "summary.md",
    ]
    written = str(tmp_path / "out" / "baseline.json")
    data = json.loads(Path(written).read_text(encoding="utf-8"))
    assert data["inventory"] == ["core:a.b"]
    assert data["sides"]["repo-docs"]["documents"] == 2
    argv = ["compare", written, written, "--out", str(tmp_path / "delta")]
    assert rule_baseline.main(argv) == 0


@pytest.mark.parametrize(
    "plan",
    [
        pytest.param({"corpus_exit": 2}, id="corpus-exit-2"),
        pytest.param({"repo_exit": 2}, id="repo-exit-2"),
        pytest.param({"omit": "docs/a.md"}, id="repo-file-not-reported"),
        pytest.param({"no_findings_key": "corpus"}, id="corpus-report-malformed"),
        pytest.param({"no_findings_key": "repo"}, id="repo-report-malformed"),
        pytest.param({"rules": {"rules": None}}, id="rule-list-malformed"),
    ],
)
def test_record_mode_writes_nothing_for_an_incomplete_or_malformed_run(
    fake_run: Any,
    tmp_path: Path,
    plan: dict[str, Any],
    capsys: pytest.CaptureFixture[str],
) -> None:
    assert fake_run(plan) == 2
    assert "rule_baseline: " in capsys.readouterr().err
    assert not (tmp_path / "out").exists()


def test_record_mode_refuses_a_document_that_changed_during_the_run(
    fake_run: Any, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    reads: list[Path] = []
    read = rule_baseline._read

    def edited_after_first_read(path: Path) -> str:
        again = path in reads
        reads.append(path)
        corpus = path.is_relative_to(rule_baseline.lib.EVALS_DIR)
        return read(path) + ("edited" if corpus and again else "")

    monkeypatch.setattr(rule_baseline, "_read", edited_after_first_read)
    assert fake_run({}) == 2
    assert not (tmp_path / "out").exists()


@pytest.mark.parametrize("size", ["-1", "0", "1001"])
def test_record_mode_bounds_the_sample_size(
    fake_run: Any, tmp_path: Path, size: str
) -> None:
    assert fake_run({}, "--sample", size) == 2
    assert not (tmp_path / "out").exists()


def test_record_mode_refuses_a_version_manager_shim(
    fake_run: Any, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    binary, manager = tmp_path / "bin" / "slopvac", tmp_path / "bin" / "mise"
    _ = binary.rename(manager)
    binary.symlink_to(manager)
    assert fake_run({}) == 2
    assert "is a shim for mise" in capsys.readouterr().err


def test_record_mode_keeps_the_record_of_an_earlier_run(
    fake_run: Any, tmp_path: Path
) -> None:
    (tmp_path / "out").mkdir()
    (tmp_path / "out" / "baseline.json").write_text("earlier", encoding="utf-8")
    assert fake_run({}) == 2
    assert (tmp_path / "out" / "baseline.json").read_text(encoding="utf-8") == "earlier"


# --- inputs ------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "own",
    [
        pytest.param("", id="no-rules-table"),
        pytest.param('[rules]\n"core:x.y" = "off"\n', id="own-table"),
        pytest.param(
            '[rules] # ours\n"core:ste-verbs.passive-voice" = "off"\n"core:x.y" = "off"\n'
            '[terms]\nallow = ["a"]\n',
            id="own-table-turning-an-opt-in-rule-off",
        ),
        pytest.param('  [rules]\n"core:x.y" = "off"\n', id="indented-header"),
        pytest.param("[rules]", id="header-without-newline"),
        pytest.param(
            'exclude = ["a\\\\*.md", "\u00e9\\u007f\U0001f600"]\n[thresholds]\n'
            'max_errors = 0\nratio = 1.5\non = true\n[[genres]]\nfiles = ["b"]\n'
            'since = 2026-01-02\n[rules."core:x.y"]\nlevel = "off"\n',
            id="every-value-type",
        ),
    ],
)
def test_the_opt_in_rules_merge_into_the_revisions_own_config(own: str) -> None:
    base = f"schema_version = 3\n{own}"
    merged = tomllib.loads(rule_baseline._opt_in_config(base))
    rules = merged.pop("rules")
    assert {rules.pop(rule) for rule in rule_baseline.OPT_IN_RULES} == {"warning"}
    expected = tomllib.loads(base)
    kept = expected.pop("rules", {})
    kept.pop("core:ste-verbs.passive-voice", None)
    assert (rules, merged) == (kept, expected)


def test_the_repo_docs_targets_are_those_of_the_prose_gate() -> None:
    assert {"README.md", "docs"} <= set(rule_baseline.prose_targets())
