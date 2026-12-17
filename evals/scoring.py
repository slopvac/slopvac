"""Score engine results against the corpus manifest.

Measures per rule and per split:

- recall on seeded defects and adjudicated true positives: the rule must fire
  at the inserted or labelled line (`seeded_recall` and `adjudicated_recall`
  show the two parts),
- false-positive rate on clean controls: the rule must stay quiet at the
  counterpart line of the same document,
- human-baseline rate: findings per 100 words on pre-2022 human text,
- LLM firing rate: findings per 100 words on stated-LLM and model-twin text,
- precision, when adjudicated labels are supplied.

Uncertainty is a bootstrap over root parents, because findings inside one
document are not independent and nor are the variants, controls and pairs derived
from one human document (`splits.root_id`). Raw case and document counts are
not clustered.
"""

from __future__ import annotations

import hashlib
import json
from collections import defaultdict
from collections.abc import Iterable, Mapping, Sequence
from pathlib import Path
from typing import Any

from . import metrics, runner
from .splits import root_id, split_of

LINE_SLACK = 1
# Origins that count as LLM text: answers a publisher labels with the producing
# model, and documents a model wrote from a human outline.
LLM_ORIGINS = frozenset({"stated-llm", "model-twin"})
SCORE_SCHEMA = 1

Label = str  # "tp" or "fp"; anything else (for example "unsure") is ignored
# (document id, rule, line, item id). `score` joins on the item id: findings
# of one rule can share a line, so the other three fields do not name a finding.
LabelKey = tuple[str, str, int, str]


def canonical_rule(rule: str) -> str:
    """Map the built-in `core:` pack prefix away; another pack keeps its prefix.

    The Rust engine reports `core:<category>.<rule>` and the Python baseline
    holds `<category>.<rule>`, so both compare on the unqualified id.
    """
    return rule.removeprefix("core:")


def item_id(
    doc: str, rule: str, line: int, text: str | None = None, nth: int = 0
) -> str:
    """A 12-hex id for one finding, from the finding alone.

    The id hashes a JSON array of the document, the unqualified rule, the line
    and the matched text. Only a repeat of the same text on the same line adds
    its position `nth` (the second and later repeats), so a finding keeps its
    id when other findings appear on its line, and no two arrays serialize
    alike.
    """
    fields: list[Any] = [doc, canonical_rule(rule), line, text or ""]
    if nth:
        fields.append(nth)
    body = json.dumps(fields, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(body.encode()).hexdigest()[:12]


def _column(finding: Mapping[str, Any]) -> int:
    column = finding.get("column")
    return column if isinstance(column, int) else 0


def finding_ids(doc: str, findings: Sequence[Mapping[str, Any]]) -> list[str]:
    """One id per finding, in order; see `item_id`.

    Findings that repeat one rule, line and text take `nth` from their column
    when the report carries one, else from their order in the report.
    """
    groups: dict[tuple[str, int, str], list[int]] = defaultdict(list)
    for n, f in enumerate(findings):
        groups[(canonical_rule(f["rule"]), f["line"], f.get("text") or "")].append(n)
    ids = [""] * len(findings)
    for (rule, line, text), members in groups.items():
        for nth, n in enumerate(sorted(members, key=lambda m: _column(findings[m]))):
            ids[n] = item_id(doc, rule, line, text, nth)
    return ids


class RuleAliasConflict(ValueError):
    """Results or labels name one rule under both its `core:` and unqualified ids."""


class LabelConflict(RuleAliasConflict):
    """One item is labelled under two spellings of a rule with different verdicts."""


def canonical_labels(labels: Mapping[LabelKey, Label]) -> dict[LabelKey, Label]:
    """Map the `core:` prefix away from label keys; reject conflicting aliases."""
    out: dict[LabelKey, Label] = {}
    for (doc, rule, line, item), verdict in labels.items():
        key = (doc, canonical_rule(rule), line, item)
        if out.setdefault(key, verdict) != verdict:
            raise LabelConflict(
                f"labels give {doc} line {line} rule {key[1]!r} conflicting verdicts "
                "under its core: and unqualified ids"
            )
    return out


def _canonical_findings(
    doc_id: str, findings: Iterable[Mapping[str, Any]]
) -> list[dict[str, Any]]:
    """Map the `core:` prefix away from finding rule ids.

    A document that spells one rule both ways, `core:x` and `x`, is refused:
    the stored rows carry no column, so the two spellings cannot be told apart
    from a repeat of one finding, and a merge could count it twice.
    """
    rows = list(findings)
    spelled = {f["rule"] for f in rows}
    mixed = sorted(r for r in spelled if r.startswith("core:") and canonical_rule(r) in spelled)
    if mixed:
        raise RuleAliasConflict(
            f"document {doc_id} reports rule {canonical_rule(mixed[0])!r} under both "
            "its core: and unqualified ids"
        )
    return [{**f, "rule": canonical_rule(f["rule"])} for f in rows]


def _span(entry: Mapping[str, Any]) -> tuple[int, int]:
    start = entry["line"]
    return start - LINE_SLACK, start + entry["text"].count("\n") + LINE_SLACK


def _fires(findings: Iterable[Mapping[str, Any]], rule: str, lo: int, hi: int) -> bool:
    return any(f["rule"] == rule and lo <= f["line"] <= hi for f in findings)


def _ratio(clusters: Sequence[tuple[int, int]]) -> float | None:
    hits = sum(h for h, _ in clusters)
    total = sum(n for _, n in clusters)
    return hits / total if total else None


Case = tuple[str, int, int]  # (root parent id, hits, n) for one document


def _by_root(cases: Iterable[Case]) -> list[tuple[int, int]]:
    """Sum the cases of each root parent into one bootstrap cluster, in first-seen order."""
    merged: dict[str, list[int]] = {}
    for root, hit, n in cases:
        cell = merged.setdefault(root, [0, 0])
        cell[0] += hit
        cell[1] += n
    return [(h, n) for h, n in merged.values()]


def _summarise(per_doc: Sequence[Case], resamples: int) -> dict[str, Any]:
    hits = sum(h for _, h, _ in per_doc)
    total = sum(n for _, _, n in per_doc)
    interval = metrics.wilson(hits, total)
    boot = metrics.cluster_bootstrap(_by_root(per_doc), _ratio, resamples=resamples)
    return {
        "n": total,
        "hits": hits,
        "rate": metrics.rate(hits, total),
        "wilson": list(interval) if interval else None,
        "bootstrap": [boot["low"], boot["high"]] if boot["low"] is not None else None,
        "documents": len(per_doc),
    }


def score(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    *,
    split: str = "all",
    labels: Mapping[LabelKey, Label] | None = None,
    resamples: int = 1000,
) -> dict[str, Any]:
    """Return the scorecard for `split` ("all", "tuning" or "holdout")."""
    labels = canonical_labels(labels) if labels else labels
    by_item = {key[3]: verdict for key, verdict in (labels or {}).items()}
    docs = {d["id"]: d for d in manifest["documents"]}
    found = results["documents"]

    def wanted(doc_id: str) -> bool:
        return doc_id in found and (split == "all" or split_of(docs[doc_id]) == split)

    seeded: dict[str, list[Case]] = defaultdict(list)
    adjudicated: dict[str, list[Case]] = defaultdict(list)
    pooled: dict[str, list[Case]] = defaultdict(list)
    positives: dict[str, list[tuple[str, int]]] = defaultdict(list)
    for (label_doc, label_rule, label_line, _item), verdict in (labels or {}).items():
        if verdict == "tp":
            positives[label_doc].append((label_rule, label_line))
    control: dict[str, list[Case]] = defaultdict(list)
    human_hits: dict[str, int] = defaultdict(int)
    human_words = 0
    llm_hits: dict[str, int] = defaultdict(int)
    llm_words = 0
    origin_stats: dict[str, dict[str, Any]] = defaultdict(
        lambda: {"documents": 0, "words": 0, "findings": 0}
    )
    incomplete = 0
    precision_cells: dict[str, dict[str, list[int]]] = defaultdict(
        lambda: defaultdict(lambda: [0, 0])
    )

    for doc_id, doc in docs.items():
        if not wanted(doc_id):
            continue
        res = found[doc_id]
        findings = _canonical_findings(doc_id, res["findings"])
        stats = origin_stats[doc["origin"]]
        stats["documents"] += 1
        stats["words"] += res["words"]
        stats["findings"] += len(findings)
        incomplete += bool(res.get("unchecked"))
        if doc["origin"] == "human":
            human_words += res["words"]
            for f in findings:
                human_hits[f["rule"]] += 1
        elif doc["origin"] in LLM_ORIGINS:
            llm_words += res["words"]
            for f in findings:
                llm_hits[f["rule"]] += 1
        for kind, bucket in (("defects", seeded), ("controls", control)):
            entries = doc["source"].get(kind)
            if not entries:
                continue
            by_rule: dict[str, list[int]] = defaultdict(lambda: [0, 0])
            for entry in entries:
                lo, hi = _span(entry)
                cell = by_rule[entry["rule"]]
                cell[0] += _fires(findings, entry["rule"], lo, hi)
                cell[1] += 1
            for rule, (hit, n) in by_rule.items():
                bucket[rule].append((root_id(doc), hit, n))
                if kind == "defects":
                    pooled[rule].append((root_id(doc), hit, n))
        # An adjudicated true positive the engine no longer reports is a miss.
        by_rule = defaultdict(lambda: [0, 0])
        for rule, line in positives.get(doc_id, ()):
            cell = by_rule[rule]
            cell[0] += _fires(
                findings, canonical_rule(rule), line - LINE_SLACK, line + LINE_SLACK
            )
            cell[1] += 1
        for rule, (hit, n) in by_rule.items():
            adjudicated[rule].append((root_id(doc), hit, n))
            pooled[rule].append((root_id(doc), hit, n))
        if labels:
            for f, iid in zip(findings, finding_ids(doc_id, findings)):
                verdict = by_item.get(iid)
                if verdict in ("tp", "fp"):
                    cell = precision_cells[f["rule"]][doc_id]
                    cell[0] += verdict == "tp"
                    cell[1] += 1

    rules: dict[str, Any] = {}
    names = (
        set(pooled)
        | set(control)
        | set(human_hits)
        | set(llm_hits)
        | set(precision_cells)
    )
    for rule in sorted(names):
        entry: dict[str, Any] = {}
        if rule in pooled:
            entry["recall"] = _summarise(pooled[rule], resamples)
        if rule in seeded:
            entry["seeded_recall"] = _summarise(seeded[rule], resamples)
        if rule in adjudicated:
            entry["adjudicated_recall"] = _summarise(adjudicated[rule], resamples)
        if rule in control:
            entry["control_fpr"] = _summarise(control[rule], resamples)
        entry["human_findings"] = human_hits.get(rule, 0)
        entry["human_per_100_words"] = (
            100 * human_hits.get(rule, 0) / human_words if human_words else None
        )
        entry["llm_findings"] = llm_hits.get(rule, 0)
        entry["llm_per_100_words"] = (
            100 * llm_hits.get(rule, 0) / llm_words if llm_words else None
        )
        if rule in precision_cells:
            per_doc = [(d, h, n) for d, (h, n) in precision_cells[rule].items()]
            summary = _summarise(per_doc, resamples)
            entry["precision"] = {**summary, "tp": summary["hits"]}
        rules[rule] = entry

    for stats in origin_stats.values():
        stats["per_100_words"] = (
            100 * stats["findings"] / stats["words"] if stats["words"] else None
        )
    return {
        "schema": SCORE_SCHEMA,
        "split": split,
        "engine": results.get("engine"),
        "corpus": results.get("corpus"),
        "staging": {"ui_strings_extractor": staging}
        if (staging := runner.strings_staging(results, manifest)) is not None
        else None,
        "incomplete_documents": incomplete,
        "origins": dict(sorted(origin_stats.items())),
        "rules": rules,
    }


def load_verdicts(path: Path) -> dict[LabelKey, Label]:
    """Read a labels JSON Lines file into the map `score` takes."""
    rows = (json.loads(line) for line in path.read_text("utf-8").splitlines() if line)
    out: dict[LabelKey, Label] = {}
    for r in rows:
        if not isinstance(r.get("item"), str):
            raise ValueError(f"{path}: a label row for {r['doc']} line {r['line']} has no item id")
        out[(r["doc"], r["rule"], r["line"], r["item"])] = r["label"]
    return out
