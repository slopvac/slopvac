"""Behaviour of scripts/evals/rule_baseline.py: the record it builds and its compare mode."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
from typing import Any

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "evals" / "rule_baseline.py"
spec = importlib.util.spec_from_file_location("rule_baseline", SCRIPT)
assert spec and spec.loader
rule_baseline = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rule_baseline)


def finding(line: int, rule: str = "core:a.b") -> dict[str, Any]:
    return {"rule": rule, "line": line, "column": 1, "match": "very"}


def doc(file: str, lines: list[int], words: int = 500) -> dict[str, Any]:
    text = "\n".join(f"line {n}" for n in range(1, 101))
    return {
        "file": file,
        "text": text,
        "words": words,
        "findings": [finding(n) for n in lines],
    }


def record(docs: list[dict[str, Any]], sample: int = 20) -> dict[str, Any]:
    return rule_baseline.build_record({"human": docs}, seed=7, sample_size=sample)


def test_a_record_counts_rates_and_documents_hit_per_side() -> None:
    entry = record([doc("a.md", [1, 2, 3]), doc("b.md", [4]), doc("c.md", [])])["rules"][
        "core:a.b"
    ]["human"]
    assert (entry["findings"], entry["documents_hit"]) == (4, 2)
    assert entry["per_1000_words"] == round(4 * 1000 / 1500, 4)
    assert {(s["file"], s["line"], s["text"]) for s in entry["sample"]} == {
        ("a.md", 1, "line 1"),
        ("a.md", 2, "line 2"),
        ("a.md", 3, "line 3"),
        ("b.md", 4, "line 4"),
    }


def test_the_sample_is_seeded_and_a_lost_finding_changes_only_its_own_slot() -> None:
    lines = list(range(1, 61))
    first = record([doc("a.md", lines)], sample=10)["rules"]["core:a.b"]["human"]
    again = record([doc("a.md", lines)], sample=10)["rules"]["core:a.b"]["human"]
    assert first["sample"] == again["sample"]
    assert len(first["sample"]) == 10

    dropped = first["sample"][0]["line"]
    after = record([doc("a.md", [n for n in lines if n != dropped])], sample=10)
    kept = {s["line"] for s in after["rules"]["core:a.b"]["human"]["sample"]}
    assert {s["line"] for s in first["sample"]} - kept == {dropped}


def test_compare_reports_deltas_and_the_findings_new_or_lost_in_a_run() -> None:
    before = record([doc("a.md", [1, 2, 3])])
    after = record([doc("a.md", [2, 3, 9, 10])])
    delta = rule_baseline.compare(before, after)["rules"]["core:a.b"]["human"]
    assert delta["findings"] == {"before": 3, "after": 4, "delta": 1}
    assert delta["per_1000_words"]["delta"] == round(8.0 - 6.0, 4)
    assert delta["documents_hit"] == {"before": 1, "after": 1, "delta": 0}
    assert [s["line"] for s in delta["lost"]] == [1]
    assert sorted(s["line"] for s in delta["new"]) == [9, 10]


def test_a_finding_that_only_left_the_sample_is_not_new_or_lost() -> None:
    lines = list(range(1, 61))
    before = record([doc("a.md", lines)], sample=5)
    after = record([doc("a.md", lines)], sample=50)
    delta = rule_baseline.compare(before, after)["rules"]["core:a.b"]["human"]
    assert delta["new"] == []
    assert delta["lost"] == []


def test_a_rule_in_only_one_run_counts_from_zero() -> None:
    before = record([doc("a.md", [1])])
    gone = rule_baseline.compare(before, record([doc("a.md", [])]))
    assert gone["rules"]["core:a.b"]["human"]["findings"] == {
        "before": 1,
        "after": 0,
        "delta": -1,
    }
    assert [s["line"] for s in gone["rules"]["core:a.b"]["human"]["lost"]] == [1]
    came = rule_baseline.compare(record([doc("a.md", [])]), before)
    assert [s["line"] for s in came["rules"]["core:a.b"]["human"]["new"]] == [1]


def test_compare_names_the_sides_whose_documents_differ() -> None:
    before = record([doc("a.md", [1])])
    same = rule_baseline.compare(before, record([doc("a.md", [])]))
    assert same["corpus_changed"] == []
    other = rule_baseline.compare(before, record([doc("b.md", [1])]))
    assert other["corpus_changed"] == ["human"]


def test_compare_mode_reads_two_json_files_and_writes_json_and_markdown(
    tmp_path: Path,
) -> None:
    for name, lines in (("before", [1]), ("after", [2])):
        (tmp_path / f"{name}.json").write_text(
            json.dumps(record([doc("a.md", lines)])), encoding="utf-8"
        )
    out = tmp_path / "out"
    code = rule_baseline.main(
        [
            "compare",
            str(tmp_path / "before.json"),
            str(tmp_path / "after.json"),
            "--out",
            str(out),
        ]
    )
    assert code == 0
    result = json.loads((out / "compare.json").read_text(encoding="utf-8"))
    assert [s["line"] for s in result["rules"]["core:a.b"]["human"]["new"]] == [2]
    assert (out / "compare.md").stat().st_size > 0


def test_compare_mode_refuses_a_file_that_is_not_a_record(tmp_path: Path) -> None:
    (tmp_path / "x.json").write_text("{}", encoding="utf-8")
    code = rule_baseline.main(
        [
            "compare",
            str(tmp_path / "x.json"),
            str(tmp_path / "x.json"),
            "--out",
            str(tmp_path),
        ]
    )
    assert code == 2
