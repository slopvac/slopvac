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
from . import gate, metrics, pairs, scoring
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
    severity: str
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


def load_thresholds(path: Path | None = None) -> dict[str, Any]:
    """Read and validate `thresholds.json`; raise ThresholdsError naming file and field."""
    path = THRESHOLDS_PATH if path is None else path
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


ALLOWED_CODE = "comment-rules-not-run"
ALLOWED_GENRE = "code-comments"


def validate_allow(allow: Sequence[Mapping[str, Any]], manifest: Mapping[str, Any]) -> None:
    """Hold the allow-list to what the design permits.

    The design allows one thing: `comment-rules-not-run` (kind `unchecked`) for
    `code-comments` documents, with rule ids. It allows no skip reason and no root
    notice for the Rust engine. Any other entry raises ThresholdsError.
    """
    comment_docs = {d["id"] for d in manifest["documents"] if d["genre"] == ALLOWED_GENRE}
    for i, entry in enumerate(allow):
        where = f"{THRESHOLDS_PATH}: field allow[{i}]"
        if entry["kind"] != "unchecked" or entry["code"] != ALLOWED_CODE:
            raise ThresholdsError(
                f"{where} allows {entry['kind']} {entry.get('code') or entry.get('reason')!r}; "
                f"only unchecked {ALLOWED_CODE!r} is permitted"
            )
        outside = sorted(set(entry.get("documents", [])) - comment_docs)
        if outside or not entry.get("documents"):
            raise ThresholdsError(
                f"{where}.documents must name only {ALLOWED_GENRE} documents"
                + (f"; not {outside[0]}" if outside else "")
            )
        if not entry["rules"]:
            raise ThresholdsError(f"{where}.rules must list the rule ids")


# --- rule metadata ---------------------------------------------------------------


class MissingRuleMetadata(ValueError):
    """A rule that the engine reported has no shipped severity in the engine's rule list."""


def rule_metadata(rules: Any, where: str) -> dict[str, RuleMeta]:
    """Map canonical rule ids to severity and `ai_signal`, from `slopvac rules --format json`.

    `rules` is the `rules` array of that report, as `claims.run_claims` stores it.
    """
    if not isinstance(rules, list) or not rules:
        raise MissingRuleMetadata(f"{where}: field rules must be a non-empty array")
    meta: dict[str, RuleMeta] = {}
    for i, rule in enumerate(rules):
        rid = rule.get("id") if isinstance(rule, dict) else None
        severity = rule.get("severity") if isinstance(rule, dict) else None
        signal = rule.get("ai_signal") if isinstance(rule, dict) else None
        if not isinstance(rid, str) or severity not in CLASSES:
            raise MissingRuleMetadata(
                f"{where}: rules[{i}] needs a string id and a severity of {', '.join(CLASSES)}"
            )
        meta[canonical_rule(rid)] = RuleMeta(severity, signal)
    return meta


def check_rule_metadata(rules: Iterable[str], meta: Mapping[str, RuleMeta]) -> None:
    """Raise MissingRuleMetadata naming every reported rule that has no shipped severity."""
    missing = sorted({canonical_rule(r) for r in rules} - set(meta))
    if missing:
        raise MissingRuleMetadata(
            f"no shipped severity for {len(missing)} reported rule(s): {', '.join(missing[:10])}"
        )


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
    if "batches" in results and not batches:
        problems.append("results hold an empty batches record, so nothing shows that the scan ran")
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
                if meta[rule].severity == cls and key in entry:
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
    rule: str, signal: str, deltas: Mapping[str, Mapping[str, Any]],
    entry: Mapping[str, Any], thresholds: Mapping[str, Any],
) -> list[Row]:
    """Twin detection for one rule.

    Fewer than `min_cases` measured pairs is uncertain. Ten or more measured
    pairs with no findings are a measured zero delta, which fails. For `strong`
    the pooled `llm_per_100_words` (stated-LLM and twin text, from the scorecard)
    must also be at least `llm_to_human_ratio` times `human_per_100_words`.
    """
    rows: list[Row] = []
    rules = thresholds["twin_detection"]
    floors = thresholds["floors"]
    llm = entry.get("llm_per_100_words") or 0.0
    human = entry.get("human_per_100_words") or 0.0
    for family, d in deltas.items():
        scope = f"{rule} [{family}]"
        check = f"twin detection ({signal})"
        if d["pairs"] < floors["min_cases"] or d["mean"] is None:
            rows.append(Row(scope, check, UNCERTAIN, f"{d['pairs']} pairs, fewer than {floors['min_cases']}"))
            continue
        if signal == "weak":
            ok = d["mean"] > rules["weak"]["delta_point_above"]
            rows.append(Row(scope, check, PASS if ok else FAIL, f"delta {_fmt(d['mean'])} over {d['pairs']} pairs"))
            continue
        ratio = rules["strong"]["llm_to_human_ratio"]
        low_ok = d["low"] is not None and d["low"] > rules["strong"]["delta_lower_above"]
        ratio_ok = llm >= ratio * human
        detail = (
            f"delta {_fmt(d['mean'])}, lower bound {_fmt(d['low'])}; pooled llm rate {_fmt(llm)} "
            f"against human rate {_fmt(human)}, need {ratio}x"
        )
        rows.append(Row(scope, check, PASS if low_ok and ratio_ok else FAIL, detail))
    return rows


def evaluate(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    labels: Mapping[scoring.LabelKey, str],
    thresholds: Mapping[str, Any],
    meta: Mapping[str, RuleMeta],
    claims: Mapping[str, Any],
    *,
    baseline: Mapping[str, Any],
    previous: Mapping[str, Any],
    resamples: int | None = None,
) -> list[Row]:
    """Apply every threshold rule to a complete run and return the rows."""
    runs: int = (
        int(thresholds["bootstrap"]["resamples"]) if resamples is None else resamples
    )
    floors = thresholds["floors"]
    card = scoring.score(manifest, results, labels=labels, resamples=runs)
    check_rule_metadata(card["rules"], meta)
    rows: list[Row] = []
    for rule, entry in card["rules"].items():
        info = meta[rule]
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
        rows += _twin_rows(rule, signalled[rule], deltas[rule], card["rules"].get(rule, {}), thresholds)
    rows += _density_rows(manifest, results, thresholds)
    rows += _claims_rows(manifest, claims, thresholds)
    rows += _baseline_rows(manifest, results, labels, baseline, runs)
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


def _claims_rows(manifest: Mapping[str, Any], claims: Mapping[str, Any], thresholds: Mapping[str, Any]) -> list[Row]:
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
    rows = []
    for item in bad:
        rule, _, metric = item.rpartition(":")  # a rule id may hold a pack prefix such as `core:`
        rows.append(
            Row(rule, f"no regression against the previous candidate ({metric})", FAIL, "interval excludes 0")
        )
    if not bad:
        rows.append(Row("ab", "no rule regresses against the previous candidate", PASS, "ab.regressions found none"))
    return rows


# --- labels and the final round ---------------------------------------------------


class EvidenceError(ValueError):
    """A label-side input is malformed; the message names the file and line or field."""


def pending_spot_items(labels_path: Path) -> list[str]:
    """Spot-check items with no valid human verdict, from the files beside `labels_path`.

    A row of `human.jsonl` clears an item only when its `label` is tp or fp and it
    names a reviewer, as `labelling.record_human` writes it. Any malformed row
    raises EvidenceError.
    """
    spot = labels_path.parent / "spot-check.json"
    if not spot.is_file():
        raise FileNotFoundError(f"{spot} is missing; run `label merge` first")
    items = json.loads(spot.read_text("utf-8"))
    if not isinstance(items, list) or not all(isinstance(i, str) for i in items):
        raise EvidenceError(f"{spot}: must be an array of item ids")
    human_path = labels_path.parent / "human.jsonl"
    done: set[str] = set()
    if human_path.is_file():
        for number, line in enumerate(human_path.read_text("utf-8").splitlines(), 1):
            if not line:
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError as exc:
                raise EvidenceError(f"{human_path}:{number}: not JSON ({exc.msg})") from exc
            if not isinstance(row, dict) or not isinstance(row.get("item"), str):
                raise EvidenceError(f"{human_path}:{number}: field item must be a string")
            if row.get("label") not in ("tp", "fp"):
                raise EvidenceError(f"{human_path}:{number}: field label must be tp or fp")
            reviewer = row.get("reviewer")
            if not isinstance(reviewer, str) or not reviewer.strip():
                raise EvidenceError(f"{human_path}:{number}: field reviewer must be a non-empty string")
            done.add(row["item"])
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
