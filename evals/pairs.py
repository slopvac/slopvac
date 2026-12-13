"""Paired human-versus-twin measures for the release-validation check.

A model twin is written from the outline of one human parent, so the pair shares
structure and topic but no wording. For a rule `r` and a family `f`, the pair
delta is `rate_r(twin) - rate_r(parent)` in findings per 100 words. The rule's
delta for the family is the mean over the family's pairs. Its interval comes from
a bootstrap over root parents (`splits.root_id`), the unit that `scoring` also
resamples, so a parent and its twins always move together.
"""

from __future__ import annotations

from collections import Counter, defaultdict
from collections.abc import Collection, Iterable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from . import metrics
from .scoring import canonical_rule
from .splits import root_id

MISSING_FAMILY = "unknown"


@dataclass(frozen=True)
class Pair:
    """One twin and the human parent whose outline it was written from."""

    family: str
    root: str
    twin: str
    parent: str


def twin_pairs(manifest: Mapping[str, Any], results: Mapping[str, Any]) -> list[Pair]:
    """Every generated twin whose own and parent results both exist, in manifest order."""
    docs = {d["id"]: d for d in manifest["documents"]}
    found = results["documents"]
    pairs: list[Pair] = []
    for doc in manifest["documents"]:
        if doc["origin"] != "model-twin" or doc.get("status") != "generated":
            continue
        parent = doc["source"].get("outline_of")
        if doc["id"] not in found or parent not in found or parent not in docs:
            continue
        family = doc["source"].get("family") or MISSING_FAMILY
        pairs.append(Pair(family, root_id(docs[parent]), doc["id"], parent))
    return pairs


def _counts(results: Mapping[str, Any], doc_id: str) -> tuple[Counter[str], int]:
    entry = results["documents"][doc_id]
    return Counter(canonical_rule(f["rule"]) for f in entry["findings"]), entry["words"]


def _by_family(pairs: Iterable[Pair]) -> dict[str, list[Pair]]:
    out: dict[str, list[Pair]] = defaultdict(list)
    for pair in pairs:
        out[pair.family].append(pair)
    return dict(sorted(out.items()))


def paired_deltas(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    rules: Collection[str],
    *,
    resamples: int = 1000,
) -> dict[str, dict[str, dict[str, Any]]]:
    """Return `{rule: {family: {pairs, findings, mean, low, high, twin_per_100_words, ...}}}`.

    `low` and `high` are the 95% bootstrap interval over root parents, and are None
    for a rule with no measurable pair. A rule with no finding on any measured pair
    has the exact interval [0, 0], so it skips the resampling. A pair whose twin or
    parent has no words is skipped, since its rates are undefined.
    """
    cache: dict[str, tuple[Counter[str], int]] = {}

    def counts(doc_id: str) -> tuple[Counter[str], int]:
        if doc_id not in cache:
            cache[doc_id] = _counts(results, doc_id)
        return cache[doc_id]

    out: dict[str, dict[str, dict[str, Any]]] = {rule: {} for rule in rules}
    for family, members in _by_family(twin_pairs(manifest, results)).items():
        usable = [p for p in members if counts(p.twin)[1] and counts(p.parent)[1]]
        twin_words = sum(counts(p.twin)[1] for p in usable)
        parent_words = sum(counts(p.parent)[1] for p in usable)
        for rule in rules:
            clusters: dict[str, list[float]] = {}
            twin_hits = parent_hits = 0
            for pair in usable:
                t_counts, t_words = counts(pair.twin)
                p_counts, p_words = counts(pair.parent)
                delta = 100 * t_counts[rule] / t_words - 100 * p_counts[rule] / p_words
                cell = clusters.setdefault(pair.root, [0.0, 0])
                cell[0] += delta
                cell[1] += 1
                twin_hits += t_counts[rule]
                parent_hits += p_counts[rule]
            cells = [(s, int(n)) for s, n in clusters.values()]
            total = sum(n for _, n in cells)
            entry: dict[str, Any] = {
                "pairs": total,
                "findings": twin_hits + parent_hits,
                "mean": sum(s for s, _ in cells) / total if total else None,
                "low": None,
                "high": None,
                "twin_per_100_words": 100 * twin_hits / twin_words if twin_words else None,
                "parent_per_100_words": (
                    100 * parent_hits / parent_words if parent_words else None
                ),
            }
            if total and twin_hits + parent_hits == 0:
                entry["low"] = entry["high"] = 0.0
            elif total:
                boot = metrics.cluster_bootstrap(cells, _mean, resamples=resamples)
                entry["low"], entry["high"] = boot["low"], boot["high"]
            out[rule][family] = entry
    return out


def _mean(cells: Sequence[tuple[float, int]]) -> float | None:
    total = sum(n for _, n in cells)
    return sum(s for s, _ in cells) / total if total else None


def density_shares(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    weights: Mapping[str, float],
) -> dict[str, dict[str, Any]]:
    """Per family, how many pairs have a higher severity-weighted density on the twin.

    The density is the sum of the severity weights of a document's findings per 100
    words. The weights come from `thresholds.json`. A finding whose severity has no
    weight raises ValueError, since a silent zero would flatter the twin.
    """

    def density(doc_id: str) -> float | None:
        entry = results["documents"][doc_id]
        if not entry["words"]:
            return None
        total = 0.0
        for finding in entry["findings"]:
            severity = finding.get("severity")
            if severity not in weights:
                raise ValueError(
                    f"document {doc_id} has a finding of rule {finding['rule']!r} "
                    f"with severity {severity!r}, which density.weights does not list"
                )
            total += weights[severity]
        return 100 * total / entry["words"]

    out: dict[str, dict[str, Any]] = {}
    for family, members in _by_family(twin_pairs(manifest, results)).items():
        higher = measured = 0
        for pair in members:
            twin, parent = density(pair.twin), density(pair.parent)
            if twin is None or parent is None:
                continue
            measured += 1
            higher += twin > parent
        out[family] = {
            "pairs": measured,
            "higher": higher,
            "share": higher / measured if measured else None,
        }
    return out
