"""Check a results file against the release-validation thresholds.

`python -m evals check <results> --labels <labels.jsonl>` applies, in order:

1. the Coverage completeness rules (`coverage_problems`); any problem ends the
   check with no threshold verdict (exit 2),
2. every threshold rule of `evals/thresholds.json` (`evaluate`), then prints one
   row per rule and rule family with pass, fail or uncertain and the reason.

Exit 0 means every gated rule passed, 1 that a rule failed, 2 that an input is
missing or the run is incomplete. The contract is part 1 of
docs/design/0003-release-validation.md.
"""

from __future__ import annotations

import json
from collections import Counter
from collections.abc import Collection, Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import ab as ab_mod
from . import claims as claims_mod
from . import corpuslib as lib
from . import gate, labelling, metrics, pairs, scoring
from .scoring import canonical_rule

THRESHOLDS_PATH = lib.EVALS_DIR / "thresholds.json"
THRESHOLDS_SCHEMA = 1
CLASSES = ("error", "warning", "suggestion")
REQUIRED_ORIGINS = frozenset(
    {"human", "stated-llm", "seeded-defect", "clean-control", "rewrite-pair"}
)
PASS, FAIL, UNCERTAIN = "pass", "fail", "uncertain"

_CLASS_KEYS = (
    "precision_point",
    "precision_wilson_lower",
    "seeded_recall",
    "control_fpr",
    "human_per_100_words",
)


class ThresholdsError(ValueError):
    """The thresholds file is malformed; the message names the file and the field."""


@dataclass(frozen=True)
class Row:
    scope: str  # a rule id, a severity class, a family or a comparison
    check: str
    status: str
    detail: str


@dataclass(frozen=True)
class RuleMeta:
    severity: str | None
    ai_signal: str | None


# --- thresholds file -------------------------------------------------------------


def _number(value: Any, where: str) -> float:
    if isinstance(value, bool) or not isinstance(value, int | float):
        raise ThresholdsError(f"{where} must be a number, not {value!r}")
    return float(value)


def _section(data: Mapping[str, Any], key: str, path: Path) -> Mapping[str, Any]:
    value = data.get(key)
    if not isinstance(value, dict):
        raise ThresholdsError(f"{path}: field {key} must be an object")
    return value


def load_thresholds(path: Path = THRESHOLDS_PATH) -> dict[str, Any]:
    """Read and validate `thresholds.json`; raise ThresholdsError naming file and field."""
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or data.get("schema_version") != THRESHOLDS_SCHEMA:
        raise ThresholdsError(
            f"{path}: field schema_version must be {THRESHOLDS_SCHEMA}"
        )
    severity = _section(data, "severity", path)
    for cls in CLASSES:
        entry = severity.get(cls)
        if not isinstance(entry, dict):
            raise ThresholdsError(f"{path}: field severity.{cls} must be an object")
        for key in _CLASS_KEYS:
            _number(entry.get(key), f"{path}: field severity.{cls}.{key}")
    twin = _section(data, "twin_detection", path)
    strong = twin.get("strong", {})
    _number(strong.get("delta_lower_above"), f"{path}: field twin_detection.strong.delta_lower_above")
    _number(strong.get("llm_to_human_ratio"), f"{path}: field twin_detection.strong.llm_to_human_ratio")
    _number(
        twin.get("weak", {}).get("delta_point_above"),
        f"{path}: field twin_detection.weak.delta_point_above",
    )
    for section, keys in (
        ("floors", ("min_cases", "wilson_min_true_positives", "wilson_min_labels")),
        ("claims", ("min_recall", "kind_min_edits", "kind_min_recall")),
        ("bootstrap", ("resamples",)),
        ("density", ("min_pair_share",)),
    ):
        block = _section(data, section, path)
        for key in keys:
            _number(block.get(key), f"{path}: field {section}.{key}")
    weights = _section(data, "density", path).get("weights")
    if not isinstance(weights, dict) or set(weights) != set(CLASSES):
        raise ThresholdsError(f"{path}: field density.weights must give {', '.join(CLASSES)}")
    for cls, value in weights.items():
        _number(value, f"{path}: field density.weights.{cls}")
    allow = data.get("allow")
    if not isinstance(allow, list):
        raise ThresholdsError(f"{path}: field allow must be an array")
    for i, entry in enumerate(allow):
        _check_allow(entry, f"{path}: field allow[{i}]")
    return data


def _check_allow(entry: Any, where: str) -> None:
    if not isinstance(entry, dict) or entry.get("kind") not in ("unchecked", "skipped", "notice"):
        raise ThresholdsError(f"{where}.kind must be unchecked, skipped or notice")
    names = "code" if entry["kind"] != "skipped" else "reason"
    if not isinstance(entry.get(names), str):
        raise ThresholdsError(f"{where}.{names} must be a string")
    for key in ("documents", "rules", "kinds"):
        value = entry.get(key, [])
        if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
            raise ThresholdsError(f"{where}.{key} must be an array of strings")
    if entry["kind"] == "unchecked" and "rules" not in entry:
        raise ThresholdsError(f"{where}.rules is required for an unchecked entry")


# --- rule metadata ---------------------------------------------------------------


def rule_metadata(packs: Iterable[Path] | None = None) -> dict[str, RuleMeta]:
    """Map `category.rule` to its shipped severity and `ai_signal`, from the built-in packs."""
    meta: dict[str, RuleMeta] = {}
    for path in labelling.builtin_pack_files() if packs is None else packs:
        data = json.loads(path.read_text("utf-8"))
        for rule in data.get("rules", []):
            meta[f"{data['id']}.{rule['id']}"] = RuleMeta(
                rule.get("severity"), rule.get("ai_signal")
            )
    return meta


# --- coverage --------------------------------------------------------------------


def required_documents(manifest: Mapping[str, Any]) -> dict[str, Mapping[str, Any]]:
    return {
        d["id"]: d
        for d in manifest["documents"]
        if d["origin"] in REQUIRED_ORIGINS
        or (d["origin"] == "model-twin" and d.get("status") == "generated")
    }


def _allowed(
    allow: Sequence[Mapping[str, Any]], kind: str, key: str, value: str | None, doc: str | None
) -> list[Mapping[str, Any]]:
    name = "reason" if kind == "skipped" else "code"
    return [
        a
        for a in allow
        if a["kind"] == kind
        and a[name] == value
        and (doc is None or doc in a.get("documents", ()))
    ]


def coverage_problems(
    manifest: Mapping[str, Any], results: Mapping[str, Any], allow: Sequence[Mapping[str, Any]]
) -> list[str]:
    """List why the run is incomplete; an empty list means it is complete."""
    required = required_documents(manifest)
    found = results["documents"]
    skipped = results.get("skipped", {})
    problems: list[str] = []
    if "batches" not in results:
        problems.append(
            "results hold no batches record (a schema 1 file); run `evals run` again"
        )
    batches = results.get("batches", [])
    for doc_id in sorted(required):
        if doc_id not in found and doc_id not in skipped:
            problems.append(f"required document {doc_id} has no entry in the results")
    for doc_id in sorted(required):
        if doc_id in skipped and not _allowed(allow, "skipped", "reason", skipped[doc_id], doc_id):
            problems.append(
                f"required document {doc_id} is skipped ({skipped[doc_id]!r}) "
                "and no allow-list entry covers it"
            )
    for doc_id in sorted(required):
        entry = found.get(doc_id)
        if not entry or not entry.get("unchecked"):
            continue
        details = entry.get("unchecked_entries")
        if not details:
            problems.append(
                f"required document {doc_id} has unchecked rules but the results "
                "hold no unchecked_entries; run `evals run` again"
            )
            continue
        for item in details:
            rules = {canonical_rule(r) for r in item["rules"]}
            covered = any(
                rules <= {canonical_rule(r) for r in a["rules"]}
                for a in _allowed(allow, "unchecked", "code", item["code"], doc_id)
            )
            if not covered:
                problems.append(
                    f"required document {doc_id} has an unchecked entry "
                    f"{item['code']!r} for rules {sorted(rules)} that no allow-list entry covers"
                )
    for batch in batches:
        for notice in batch.get("notices", []):
            doc_id = notice.get("document")
            if doc_id is None:
                if not any(a["kind"] == "notice" and a["code"] == notice["code"] for a in allow):
                    problems.append(
                        f"a root notice {notice['code']!r} names no document and no "
                        "allow-list entry covers its code"
                    )
                continue
            flagged = notice["level"] == "warning" or notice["code"] == "extract-unsupported"
            if doc_id not in required or not flagged:
                continue
            kind = notice.get("kind")
            covered = any(
                not a.get("kinds") or kind in a["kinds"]
                for a in _allowed(allow, "notice", "code", notice["code"], doc_id)
            )
            if not covered:
                problems.append(
                    f"a notice {notice['code']!r} of level {notice['level']} (kind {kind!r}) "
                    f"names required document {doc_id} and no allow-list entry covers it"
                )
    for index, batch in enumerate(batches):
        explained = any(found.get(d, {}).get("unchecked") for d in batch.get("documents", []))
        if batch.get("exit") == 2 and not explained:
            problems.append(
                f"batch {index} ({batch.get('kind')}) exited 2 and none of its "
                "documents carries an unchecked entry"
            )
    return list(dict.fromkeys(problems))


# --- threshold rules -------------------------------------------------------------


def _fmt(value: float | None) -> str:
    return "-" if value is None else f"{value:.3f}"


def _precision_rows(rule: str, entry: Mapping[str, Any], cls: str, t: Mapping[str, Any], floors: Mapping[str, Any]) -> list[Row]:
    prec = entry.get("precision")
    if not prec:
        return []
    rows: list[Row] = []
    n, tp = prec["n"], prec["tp"]
    point = t["precision_point"]
    if n < floors["min_cases"]:
        rows.append(Row(rule, "precision", UNCERTAIN, f"{n} labels, fewer than {floors['min_cases']}"))
        return rows
    rate = tp / n
    rows.append(
        Row(rule, "precision", PASS if rate >= point else FAIL, f"{_fmt(rate)} on {n} labels, need {point}")
    )
    if tp >= floors["wilson_min_true_positives"] or n >= floors["wilson_min_labels"]:
        low = metrics.wilson(tp, n)[0]  # type: ignore[index]
        bound = t["precision_wilson_lower"]
        rows.append(
            Row(rule, "precision Wilson lower", PASS if low >= bound else FAIL,
                f"{_fmt(low)} on {n} labels, need {bound}")
        )
    return rows


def _single_rule_rows(rule: str, entry: Mapping[str, Any], t: Mapping[str, Any], floors: Mapping[str, Any]) -> list[Row]:
    rows: list[Row] = []
    recall = entry.get("seeded_recall")
    if recall and recall["n"] >= floors["min_cases"]:
        high = metrics.wilson(recall["hits"], recall["n"])[1]  # type: ignore[index]
        need = t["seeded_recall"]
        rows.append(
            Row(rule, "seeded recall, single rule", FAIL if high < need else PASS,
                f"{_fmt(recall['rate'])} on {recall['n']} cases, Wilson upper {_fmt(high)}, need {need}")
        )
    control = entry.get("control_fpr")
    if control and control["n"] >= floors["min_cases"]:
        low = metrics.wilson(control["hits"], control["n"])[0]  # type: ignore[index]
        need = t["control_fpr"]
        rows.append(
            Row(rule, "control rate, single rule", FAIL if low > need else PASS,
                f"{_fmt(control['rate'])} on {control['n']} cases, Wilson lower {_fmt(low)}, need at most {need}")
        )
    return rows


def _human_row(rule: str, entry: Mapping[str, Any], t: Mapping[str, Any], floors: Mapping[str, Any]) -> Row | None:
    rate = entry.get("human_per_100_words")
    if rate is None:
        return None
    limit = t["human_per_100_words"]
    found = entry["human_findings"]
    if rate <= limit:
        return Row(rule, "human findings per 100 words", PASS, f"{_fmt(rate)}, at most {limit}")
    if found < floors["min_cases"]:
        return Row(rule, "human findings per 100 words", UNCERTAIN,
                   f"{_fmt(rate)} above {limit} but only {found} findings")
    return Row(rule, "human findings per 100 words", FAIL, f"{_fmt(rate)} on {found} findings, at most {limit}")


def _pooled_rows(card: Mapping[str, Any], meta: Mapping[str, RuleMeta], thresholds: Mapping[str, Any]) -> list[Row]:
    floors = thresholds["floors"]
    rows: list[Row] = []
    for cls in CLASSES:
        t = thresholds["severity"][cls]
        for key, label, worse_is_high in (("seeded_recall", "seeded recall, pooled", False), ("control_fpr", "control rate, pooled", True)):
            hits = n = 0
            for rule, entry in card["rules"].items():
                if meta.get(rule, RuleMeta(None, None)).severity == cls and key in entry:
                    hits += entry[key]["hits"]
                    n += entry[key]["n"]
            if not n:
                continue
            if n < floors["min_cases"]:
                rows.append(Row(cls, label, UNCERTAIN, f"{n} cases, fewer than {floors['min_cases']}"))
                continue
            rate, need = hits / n, t[key]
            ok = rate <= need if worse_is_high else rate >= need
            bound = "at most" if worse_is_high else "at least"
            rows.append(Row(cls, label, PASS if ok else FAIL, f"{_fmt(rate)} on {n} cases, {bound} {need}"))
    return rows


def _twin_rows(
    rule: str, signal: str, deltas: Mapping[str, Mapping[str, Any]], human_rate: float | None,
    thresholds: Mapping[str, Any],
) -> list[Row]:
    rows: list[Row] = []
    rules = thresholds["twin_detection"]
    floors = thresholds["floors"]
    for family, d in deltas.items():
        scope = f"{rule} [{family}]"
        check = f"twin detection ({signal})"
        if d["pairs"] < floors["min_cases"] or d["findings"] < floors["min_cases"]:
            rows.append(
                Row(
                    scope,
                    check,
                    UNCERTAIN,
                    f"{d['pairs']} pairs and {d['findings']} findings, "
                    f"fewer than {floors['min_cases']}",
                )
            )
            continue
        if signal == "weak":
            ok = d["mean"] > rules["weak"]["delta_point_above"]
            rows.append(Row(scope, check, PASS if ok else FAIL, f"delta {_fmt(d['mean'])} over {d['pairs']} pairs"))
            continue
        twin_rate = d["twin_per_100_words"] or 0.0
        ratio = rules["strong"]["llm_to_human_ratio"]
        low_ok = d["low"] is not None and d["low"] > rules["strong"]["delta_lower_above"]
        ratio_ok = twin_rate >= ratio * (human_rate or 0.0)
        detail = (
            f"delta {_fmt(d['mean'])}, lower bound {_fmt(d['low'])}; twin rate {_fmt(twin_rate)} "
            f"against human rate {_fmt(human_rate)}, need {ratio}x"
        )
        rows.append(Row(scope, check, PASS if low_ok and ratio_ok else FAIL, detail))
    return rows


def evaluate(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    labels: Mapping[scoring.LabelKey, str],
    thresholds: Mapping[str, Any],
    meta: Mapping[str, RuleMeta],
    claims: Mapping[str, Any] | None,
    *,
    baseline: Mapping[str, Any] | None = None,
    previous: Mapping[str, Any] | None = None,
    resamples: int | None = None,
) -> list[Row]:
    """Apply every threshold rule to a complete run and return the rows."""
    runs: int = (
        int(thresholds["bootstrap"]["resamples"]) if resamples is None else resamples
    )
    floors = thresholds["floors"]
    card = scoring.score(manifest, results, labels=labels, resamples=runs)
    rows: list[Row] = []
    for rule, entry in card["rules"].items():
        info = meta.get(rule)
        if info is None or info.severity not in CLASSES:
            rows.append(Row(rule, "severity", UNCERTAIN, "no shipped severity in the built-in packs"))
            continue
        t = thresholds["severity"][info.severity]
        rows += _precision_rows(rule, entry, info.severity, t, floors)
        rows += _single_rule_rows(rule, entry, t, floors)
        human = _human_row(rule, entry, t, floors)
        if human:
            rows.append(human)
    rows += _pooled_rows(card, meta, thresholds)
    signalled = {r: m.ai_signal for r, m in meta.items() if m.ai_signal in ("strong", "weak")}
    strong = {r for r, s in signalled.items() if s == "strong"}
    deltas = pairs.paired_deltas(
        manifest, results, set(signalled), interval_rules=strong, resamples=runs
    )
    for rule in sorted(signalled):
        human_rate = card["rules"].get(rule, {}).get("human_per_100_words")
        rows += _twin_rows(rule, signalled[rule], deltas[rule], human_rate, thresholds)
    rows += _density_rows(manifest, results, thresholds)
    rows += _claims_rows(manifest, claims, thresholds)
    if baseline is not None:
        rows += _baseline_rows(manifest, results, labels, baseline, runs)
    if previous is not None:
        rows += _previous_rows(manifest, previous, results, runs)
    return rows


def _density_rows(manifest: Mapping[str, Any], results: Mapping[str, Any], thresholds: Mapping[str, Any]) -> list[Row]:
    need = thresholds["density"]["min_pair_share"]
    rows: list[Row] = []
    shares = pairs.density_shares(manifest, results, thresholds["density"]["weights"])
    for family, s in shares.items():
        check = "severity-weighted density, twin above parent"
        if s["pairs"] < thresholds["floors"]["min_cases"]:
            rows.append(Row(family, check, UNCERTAIN, f"{s['pairs']} pairs"))
            continue
        ok = s["share"] >= need
        rows.append(Row(family, check, PASS if ok else FAIL, f"{s['higher']} of {s['pairs']} pairs ({_fmt(s['share'])}), need {need}"))
    return rows


def _claims_rows(manifest: Mapping[str, Any], claims: Mapping[str, Any] | None, thresholds: Mapping[str, Any]) -> list[Row]:
    if claims is None:
        return []
    c = thresholds["claims"]
    scored = claims_mod.score_claims(manifest, claims)
    rows: list[Row] = []
    if scored["recall"] is None:
        return [Row("claims", "planted edits listed", UNCERTAIN, "the manifest has no planted edits")]
    rows.append(Row("claims", "planted edits listed", PASS if scored["recall"] >= c["min_recall"] else FAIL,
                    f"{scored['listed']} of {scored['edits']} ({_fmt(scored['recall'])}), need {c['min_recall']}"))
    for kind, k in scored["kinds"].items():
        if k["edits"] < c["kind_min_edits"]:
            rows.append(Row(f"claims {kind}", "edit kind listed", UNCERTAIN, f"{k['edits']} edits, fewer than {c['kind_min_edits']}"))
            continue
        rows.append(Row(f"claims {kind}", "edit kind listed", PASS if k["recall"] >= c["kind_min_recall"] else FAIL,
                        f"{k['listed']} of {k['edits']} ({_fmt(k['recall'])}), need {c['kind_min_recall']}"))
    return rows


def _baseline_rows(
    manifest: Mapping[str, Any], results: Mapping[str, Any], labels: Mapping[scoring.LabelKey, str],
    baseline: Mapping[str, Any], resamples: int,
) -> list[Row]:
    cards = {s: scoring.score(manifest, results, split=s, labels=labels, resamples=resamples) for s in gate.SPLITS}
    rows_in = [{"rule": k[1], "label": v} for k, v in labels.items()]
    result = gate.compare(baseline, cards, labels=rows_in)
    rows = [
        Row(r["rule"], f"no regression against 2.x ({r['metric']}, {r['split']})", FAIL,
            f"was {_fmt(r.get('was'))}, now {_fmt(r.get('now'))}" + (f"; {r['reason']}" if r.get("reason") else ""))
        for r in result["regressions"]
    ]
    rows += [
        Row(u["rule"], f"no regression against 2.x ({u['metric']}, {u['split']})", UNCERTAIN,
            f"{u['n']} cases or too few true positives")
        for u in result["uncertain"]
    ]
    if not result["regressions"]:
        rows.append(Row("ratchet", "no rule regresses against 2.x", PASS, "gate.compare found none"))
    return rows


def _previous_rows(manifest: Mapping[str, Any], previous: Mapping[str, Any], results: Mapping[str, Any], resamples: int) -> list[Row]:
    report = ab_mod.ab(manifest, previous, results, resamples=resamples)
    bad = ab_mod.regressions(report)
    rows = [Row(item.split(":")[0], f"no regression against the previous candidate ({item.split(':')[1]})", FAIL, "interval excludes 0") for item in bad]
    if not bad:
        rows.append(Row("ab", "no rule regresses against the previous candidate", PASS, "ab.regressions found none"))
    return rows


# --- labels and the final round ---------------------------------------------------


def pending_spot_items(labels_path: Path) -> list[str]:
    """Spot-check items with no human verdict, from the files beside `labels_path`."""
    spot = labels_path.parent / "spot-check.json"
    if not spot.is_file():
        raise FileNotFoundError(f"{spot} is missing; run `label merge` first")
    items = json.loads(spot.read_text("utf-8"))
    human_path = labels_path.parent / "human.jsonl"
    done = {r["item"] for r in labelling.read_jsonl(human_path)} if human_path.is_file() else set()
    return [i for i in items if i not in done]


# --- report ----------------------------------------------------------------------


def exit_code(rows: Sequence[Row]) -> int:
    return 1 if any(r.status == FAIL for r in rows) else 0


def markdown(rows: Sequence[Row]) -> str:
    counts = Counter(r.status for r in rows)
    lines = [
        "### Release-validation check",
        "",
        f"{counts[PASS]} pass, {counts[FAIL]} fail, {counts[UNCERTAIN]} uncertain.",
        "",
        "| Scope | Rule | Status | Reason |",
        "| --- | --- | --- | --- |",
    ]
    order = {FAIL: 0, UNCERTAIN: 1, PASS: 2}
    for r in sorted(rows, key=lambda r: (order[r.status], r.scope, r.check)):
        lines.append(f"| {r.scope} | {r.check} | {r.status} | {r.detail} |")
    return "\n".join(lines) + "\n"


def incomplete_markdown(problems: Collection[str]) -> str:
    lines = ["### Release-validation check", "", f"The run is incomplete ({len(problems)} problem(s)); no threshold verdict.", ""]
    lines += [f"- {p}" for p in problems]
    return "\n".join(lines) + "\n"
