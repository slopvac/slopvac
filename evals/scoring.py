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
from collections import Counter, defaultdict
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
    doc: str, rule: str, line: int, text: str | None = None, column: int | None = None
) -> str:
    """A 12-hex id for one finding, from the finding alone.

    The id hashes a JSON array of the document, the unqualified rule, the line
    and the matched text. Only a repeat of the same text on the same line adds
    its `column`, so a finding keeps its id when other findings appear, vanish
    or reorder, and no two arrays serialize alike. No rank is ever hashed.
    """
    fields: list[Any] = [doc, canonical_rule(rule), line, text or ""]
    if column is not None:
        fields.append(column)
    body = json.dumps(fields, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(body.encode()).hexdigest()[:12]


def _column(finding: Mapping[str, Any]) -> int | None:
    column = finding.get("column")
    return column if isinstance(column, int) and not isinstance(column, bool) else None


def finding_ids(doc: str, findings: Sequence[Mapping[str, Any]]) -> list[str | None]:
    """One id per finding, in order; see `item_id`.

    Findings that repeat one rule, line and text are told apart by their
    column. A repeat whose report carries no column has no id (`None`): its
    siblings cannot be told from it, and its order is not an identity.
    """
    keys = [
        (canonical_rule(f["rule"]), f["line"], f.get("text") or "") for f in findings
    ]
    seen = Counter(keys)
    ids: list[str | None] = []
    for f, key in zip(findings, keys):
        if seen[key] == 1:
            ids.append(item_id(doc, *key))
        elif (column := _column(f)) is not None:
            ids.append(item_id(doc, *key, column))
        else:
            ids.append(None)
    return ids


def match_items(
    doc: str,
    findings: Sequence[Mapping[str, Any]],
    items: Iterable[Mapping[str, Any]] = (),
    known: Iterable[str] = (),
) -> list[str | None]:
    """The item id each finding of `doc` matches, in order; `None` for no match.

    A finding matches an item when the item's id equals the finding's id. Failing
    that, it matches an item of the same document, unqualified rule, line and
    text when both carry a column and the columns are equal, or the item has no
    column and the finding is the only one on that document, rule, line and
    text. No item matches two findings, and no finding matches two items: an
    exact id wins, and any other ambiguity matches nothing. `known` adds ids
    that have no item row (they match only on an equal id).
    """
    rows = [i for i in items if i.get("doc") == doc]
    ids = finding_ids(doc, findings)
    exact = {i["id"] for i in rows} | set(known)
    matched: list[str | None] = [i if i in exact else None for i in ids]
    taken = {m for m in matched if m}
    keys = [
        (canonical_rule(f["rule"]), f["line"], f.get("text") or "") for f in findings
    ]
    seen = Counter(keys)
    for n, finding in enumerate(findings):
        if matched[n] is not None:
            continue
        column = _column(finding)
        cands = [
            i["id"]
            for i in rows
            if i["id"] not in taken
            and (canonical_rule(i["rule"]), i["line"], i.get("text") or "") == keys[n]
            and (
                (column is not None and _column(i) == column)
                or (_column(i) is None and seen[keys[n]] == 1)
            )
        ]
        if len(cands) == 1:
            matched[n] = cands[0]
    claims = Counter(m for n, m in enumerate(matched) if m and ids[n] != m)
    return [
        None if m and ids[n] != m and claims[m] > 1 else m
        for n, m in enumerate(matched)
    ]


def load_items(labels_path: Path) -> list[dict[str, Any]]:
    """The `items.jsonl` beside a labels file; empty when there is none."""
    path = labels_path.parent / "items.jsonl"
    if not path.is_file():
        return []
    return [json.loads(line) for line in path.read_text("utf-8").splitlines() if line]


class RuleAliasConflict(ValueError):
    """Results or labels name one rule under both its `core:` and unqualified ids."""


class LabelsNeedMigration(ValueError):
    """A label row carries no `item` id, so it cannot join a finding."""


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
    items: Sequence[Mapping[str, Any]] = (),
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
    positives: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for (label_doc, label_rule, _line, item), verdict in (labels or {}).items():
        if verdict == "tp":
            positives[label_doc].append((label_rule, item))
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
        # It joins by item occurrence (`match_items`), so a surviving false
        # positive on the same line cannot stand in for it; seeded defects keep
        # their line slack.
        ids = match_items(doc_id, findings, items, by_item)
        present = {i for i in ids if i}
        by_rule = defaultdict(lambda: [0, 0])
        for rule, item in positives.get(doc_id, ()):
            cell = by_rule[rule]
            cell[0] += item in present
            cell[1] += 1
        for rule, (hit, n) in by_rule.items():
            adjudicated[rule].append((root_id(doc), hit, n))
            pooled[rule].append((root_id(doc), hit, n))
        if labels:
            for f, iid in zip(findings, ids):
                verdict = by_item.get(iid) if iid else None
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
            per_doc = [
                (root_id(docs[d]), h, n) for d, (h, n) in precision_cells[rule].items()
            ]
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
            raise LabelsNeedMigration(
                f"{path}: a label row for {r.get('doc')} line {r.get('line')} has no item id; "
                "the labels predate item ids, see evals/labels/id-map.jsonl for the migration"
            )
        out[(r["doc"], r["rule"], r["line"], r["item"])] = r["label"]
    return out
