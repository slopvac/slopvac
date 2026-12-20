"""Labelling: two-family judges, order-swapped prompts, human adjudication.

The workflow turns engine findings into labels that the precision gate can trust.

    sample    pick findings to label, stratified by rule     -> labels/items.jsonl
    judge     ask one model family about every item, twice   -> labels/judgments/<family>.jsonl
    merge     combine families into labels and a dispute queue
    resolve   record a human verdict for one item

No step calls a model by itself. `judge` runs the command you give it, which
reads a prompt on stdin and writes the answer on stdout, the same contract as
`evals.twins`. Calling a paid provider needs approval from the lead first.

Rules of the procedure
1. Two judges from different model families label each item. Each judge sees the
   item twice with the two options in swapped positions. A judge whose answer
   follows the position instead of the content is `unstable`.
2. An item is labelled automatically only when both primary families are stable
   and agree. Every other item is a dispute. Without a tie-break family a human
   settles it. With one (`merge(tiebreak=...)`), a stable tie-break verdict
   labels it with the source `tiebreak`, and the rest stay uncertain: neither a
   label nor a dispute for a human. Agreement and kappa count only the primary
   families' own verdicts. Judgments from a family that is neither a primary
   nor the tie-break family, such as an earlier tie-break judge, are ignored.
3. A human also checks a spot check of the automatic and tie-break labels: at
   most `SPOT_CAP` items, taken round-robin across rules, the rules whose
   judged precision lies nearest their class floor (`PRECISION_FLOORS`) first.
   A human verdict always wins over judges.
4. Every change of a label appends a revision. Nothing is overwritten.
5. A judge's family must match its model id (`model_family`), so rule 1 holds.
   The recorded model id is the identity; the `--family` flag is only a claim.
6. A checkpoint is keyed by item, order, model and prompt version. Rows without a
   model or prompt version, or with another prompt version, are unusable and
   `merge` ignores them (it does not migrate them); `judge` asks those questions
   again. When a family has rows from several models, `merge` uses only the
   model of the newest row.
   Every judgment records `model` exactly as `--model` gave it, and every
   automatic label copies those ids into `models` (family -> model id).
7. `merge` writes no labels while a spot-check item has no human verdict, and
   exits 2, unless the caller passes `--spot-pending-ok`; `stats.json` then
   records the pending count. Sets that hold human verdicts only have nothing
   to spot-check.
"""

from __future__ import annotations

import csv
import datetime as dt
import hashlib
import json
import math
import random
import re
import shlex
import subprocess
import sys
import threading
from collections import Counter, defaultdict
from collections.abc import Callable, Iterable, Iterator, Mapping, Sequence
from concurrent.futures import FIRST_COMPLETED, Future, ThreadPoolExecutor, wait
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import corpuslib as lib
from . import models, procs, runner
from .scoring import canonical_rule, finding_ids, match_items
from .splits import split_of

LABELS_DIR = lib.EVALS_DIR / "labels"
SAMPLE_SEED = "slopvac-evals-labels-1"
PROMPT_VERSION = "1"
SPOT_CAP = 120  # the most spot-check items one merge asks a human for
# Precision floor per shipped severity class, from the release-validation design
# (docs/design/0003-release-validation.md, Thresholds). This is the one
# definition; a thresholds file loader replaces this default, not a copy of it.
PRECISION_FLOORS: Mapping[str, float] = {
    "error": 0.90,
    "warning": 0.80,
    "suggestion": 0.65,
}
PRIMARY_FAMILIES: tuple[str, ...] = ("anthropic", "openai")  # a tie-break's primaries
SAMPLE_ORIGINS = ("human", "stated-llm", "model-twin")  # text with no seeded defects
DEFAULT_ORIGINS = ("human", "stated-llm")
MIN_POSITIVES = 20  # adjudicated true positives a rule needs before it is gated
VERDICTS = ("tp", "fp", "unsure")
ORDERS = ("tp-first", "fp-first")
CONTEXT_LINES = 3

PROMPT = """\
You review one finding from a prose linter. Decide whether the flagged text really is an instance of the pattern the rule describes, in this document's own context.

Rule: {rule}
What it looks for: {about}

Document genre: {genre}
Lines {first}-{last} of the document (the flagged line is marked with >>):
{context}

Flagged text: {text!r}{where}

Options:
{options}

Answer with the letter of one option, then a short reason on the same line.
"""

OPTION_TEXT = {
    "tp": "The flagged text is a genuine instance of the pattern; the rule is right.",
    "fp": "The flagged text is not an instance, or the pattern is acceptable here; the rule is wrong.",
    "unsure": "The text alone does not settle it.",
}


# Patterns for the vendor named inside a model id. A model id that matches no
# vendor, or more than one, has no usable identity and fails the check.
FAMILY_PATTERNS = {
    "anthropic": r"claude|anthropic",
    "openai": r"gpt|openai|(?<![a-z0-9])o[134](?![a-z0-9])",
    "google": r"gemini|gemma",
    "meta": r"llama",
    "mistral": r"mistral|mixtral|codestral",
    "amazon": r"(?<![a-z])(?:nova|ergo)(?![a-z])|titan",
    "deepseek": r"deepseek",
    "qwen": r"qwen",
    "xai": r"grok|xai",
}


def model_family(model: str) -> str | None:
    """The one vendor family a model id names, or None when it names none or several."""
    found = [fam for fam, pat in FAMILY_PATTERNS.items() if re.search(pat, model.lower())]
    return found[0] if len(found) == 1 else None


def check_identity(family: str, model: str) -> None:
    """Raise unless `model` names `family`; the two-family rule depends on it."""
    actual = model_family(model)
    if actual != family:  # exact: a second spelling would fork the files and ledger
        seen = actual or "no single known family"
        raise runner.EngineError(
            f"judge family {family!r} does not match model {model!r} ({seen})"
        )


def completed(
    rows: Iterable[Mapping[str, Any]], model: str, prompt_version: str | None = None
) -> set[tuple[str, str]]:
    """(item, order) pairs already judged by this model under this prompt version."""
    version = PROMPT_VERSION if prompt_version is None else prompt_version
    return {
        (r["item"], r["order"])
        for r in rows
        if r.get("model") == model
        and r.get("prompt_version") == version
        and not is_failed(r)
    }


def usable_judgments(
    rows: Sequence[Mapping[str, Any]],
) -> tuple[list[Mapping[str, Any]], int]:
    """Keep rows that merge may trust, in order, and count the rest.

    A row is usable with a model, the current prompt version and a family that
    matches the model. Per family, only the newest row's model counts, and the
    newest is chosen before failed rows are dropped: a replacement model that
    produced only failures leaves its family without verdicts instead of
    reviving the older model's.
    """
    fresh = [
        r for r in rows if r.get("model") and r.get("prompt_version") == PROMPT_VERSION
    ]
    for r in fresh:
        if not isinstance(r.get("model"), str) or not isinstance(r.get("family"), str):
            raise runner.EngineError(
                "a recorded judgment has a family or model that is not text: "
                f"family={r.get('family')!r}, model={r.get('model')!r}"
            )
        check_identity(r["family"], r["model"])
    newest = {r["family"]: r["model"] for r in fresh}
    usable = [
        r for r in fresh if r["model"] == newest[r["family"]] and not is_failed(r)
    ]
    return usable, len(rows) - len(usable)


def today() -> str:
    return dt.date.today().isoformat()


def check_unique_ids(items: Iterable[Mapping[str, Any]]) -> None:
    """Raise ValueError naming every item id that more than one stored row carries.

    One judgment per id cannot stand for several findings, so a file with
    duplicate ids is refused before anything is written.
    """
    counts = Counter(i["id"] for i in items)
    dup = sorted(i for i, n in counts.items() if n > 1)
    if dup:
        raise ValueError(
            f"items.jsonl repeats {len(dup)} item id(s): {', '.join(dup)}; "
            "see evals/labels/id-map.jsonl for the migration"
        )


# --- jsonl helpers -------------------------------------------------------------


def read_jsonl(path: Path) -> list[dict[str, Any]]:
    if not path.is_file():
        return []
    return [json.loads(line) for line in path.read_text("utf-8").splitlines() if line]


def write_jsonl(path: Path, rows: Iterable[Mapping[str, Any]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    body = "".join(json.dumps(r, sort_keys=True, ensure_ascii=False) + "\n" for r in rows)
    path.write_text(body, encoding="utf-8")


def append_jsonl(path: Path, rows: Iterable[Mapping[str, Any]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as fh:
        for r in rows:
            fh.write(json.dumps(r, sort_keys=True, ensure_ascii=False) + "\n")


# --- rule notes ------------------------------------------------------------------


def _rules(rules_dir: Path) -> Iterator[tuple[str, Mapping[str, Any]]]:
    """Yield `category.rule` and its YAML entry from each rule file."""
    import yaml

    for path in sorted(rules_dir.glob("*.yml")):
        for data in yaml.safe_load_all(path.read_text("utf-8")):
            for rule in (data or {}).get("rules", []):
                yield f"{data['id']}.{rule['id']}", rule


def rule_notes(rules_dir: Path) -> dict[str, str]:
    """Map `category.rule` to a one-line description from the rule YAML."""
    notes: dict[str, str] = {}
    for key, rule in _rules(rules_dir):
        about = rule.get("name") or ""
        if rule.get("message"):
            message = re.sub(r"\s+", " ", rule["message"])
            about = f"{about}. {message}"
        notes[key] = about.strip()
    return notes


def rule_severities(
    rules_dir: Path, packs: Iterable[Path] | None = None
) -> dict[str, str]:
    """Map `category.rule` to its shipped severity.

    The built-in 3.x packs (`builtin_pack_files`) win. The rule YAML under
    `rules_dir` fills in rules that only the Python engine ships.
    """
    found = {
        key: rule["severity"] for key, rule in _rules(rules_dir) if "severity" in rule
    }
    for path in builtin_pack_files() if packs is None else packs:
        data = json.loads(path.read_text("utf-8"))
        for rule in data.get("rules", []):
            if "severity" in rule:
                found[f"{data['id']}.{rule['id']}"] = rule["severity"]
    return found


REPO_DIR = lib.EVALS_DIR.parent
CORE_PACK_MANIFEST = REPO_DIR / "crates/slopvac-plugin-loader/core/slopvac-plugin.toml"
# Rule packs the binary compiles in beside the core categories, under the `core:` id.
EXTRA_BUILTIN_PACKS = (
    REPO_DIR / "crates/slopvac-diagrams/pack/diagram.json",
    REPO_DIR / "crates/slopvac-engine/data/terms-pack.json",
)


def builtin_pack_files() -> list[Path]:
    """The JSON rule packs built into the 3.x binary: core categories, diagram, terms."""
    import tomllib

    manifest = tomllib.loads(CORE_PACK_MANIFEST.read_text("utf-8"))
    core = [CORE_PACK_MANIFEST.parent / p for p in manifest["provides"]["categories"]]
    return [*core, *EXTRA_BUILTIN_PACKS]


# --- sampling --------------------------------------------------------------------


def sample_items(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    *,
    per_rule: int = 40,
    origins: Sequence[str] = DEFAULT_ORIGINS,
    seed: str = SAMPLE_SEED,
    existing: Iterable[str | Mapping[str, Any]] = (),
) -> list[dict[str, Any]]:
    """Pick up to `per_rule` unlabelled findings per rule, balanced across documents.

    Only findings on text with no inserted defects are sampled: a seeded
    sentence is a true positive by construction and says nothing about
    precision. Items already in `existing` are kept out, so reruns extend the
    set instead of replacing it. An `existing` entry is an id or an items row;
    rows also keep out the same occurrence under a changed id (`match_items`).
    A new batch that repeats an id, or reuses one in `existing`, is refused.
    """
    docs = {d["id"]: d for d in manifest["documents"]}
    rows = [e for e in existing if isinstance(e, Mapping)]
    have = {e if isinstance(e, str) else e["id"] for e in existing}
    pool: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for doc_id, res in results["documents"].items():
        doc = docs[doc_id]
        if doc["origin"] not in origins:
            continue
        matched = match_items(doc_id, res["findings"], rows, have)
        found = zip(res["findings"], finding_ids(doc_id, res["findings"]), matched)
        for f, iid, seen_item in found:
            if iid is None:
                raise ValueError(
                    f"document {doc_id} line {f['line']} rule {f['rule']!r}: the same "
                    "text repeats on the line and the report has no column; "
                    "rerun `evals run` so findings carry columns"
                )
            if seen_item is not None or iid in have:
                continue
            pool[f["rule"]].append(
                {
                    **(
                        {"column": f["column"]}
                        if isinstance(f.get("column"), int)
                        else {}
                    ),
                    "id": iid,
                    "doc": doc_id,
                    "genre": doc["genre"],
                    "origin": doc["origin"],
                    "rule": f["rule"],
                    "line": f["line"],
                    "text": f.get("text", ""),
                    "split": split_of(doc),
                }
            )
    picked: list[dict[str, Any]] = []
    for rule in sorted(pool):
        rng = random.Random(f"{seed}|{rule}")
        by_doc: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for it in pool[rule]:
            by_doc[it["doc"]].append(it)
        queues = [by_doc[d] for d in sorted(by_doc)]
        for q in queues:
            rng.shuffle(q)
        rng.shuffle(queues)
        chosen: list[dict[str, Any]] = []
        while queues and len(chosen) < per_rule:
            for q in list(queues):
                if len(chosen) == per_rule:
                    break
                chosen.append(q.pop())
                if not q:
                    queues.remove(q)
        picked.extend(chosen)
    counts = Counter(i["id"] for i in picked)
    dup = sorted(i for i, n in counts.items() if n > 1 or i in have)
    if dup:
        raise ValueError(
            f"the new batch repeats {len(dup)} item id(s): {', '.join(dup)}; "
            "two findings share one document, rule, line, text and column, "
            "so nothing was written"
        )
    return picked


def recover_items(
    manifest: Mapping[str, Any],
    results: Mapping[str, Any],
    *,
    lost: Mapping[str, tuple[str, str, int, int, str]],
    existing: Iterable[Mapping[str, Any]] = (),
) -> tuple[list[dict[str, Any]], dict[str, list[str]]]:
    """Re-sample the findings whose old item id the id migration could not map.

    `lost` maps an old id to `(doc, rule, line, count, text)`: the legacy item
    sat on that document, rule and line with that text, and `count` items
    shared its id. The legacy id hashed document, rule and line only, so the
    findings it stood for are the repeats of that text on that line. Returns the new items, which origin
    filters and the per-rule quota do not touch, and the new ids per old id.

    Raises ValueError, writing nothing, when the report lacks a document, when
    a repeat has no column, or when the report holds another number of repeats
    than `count`: it is not the report the labels were drawn from. Also raises
    when two candidates share one id (repeats at the same column).
    """
    docs = {d["id"]: d for d in manifest["documents"]}
    rows = [e for e in existing if isinstance(e, Mapping)]
    have = {e["id"] for e in rows}
    new: list[dict[str, Any]] = []
    mapping: dict[str, list[str]] = {}
    seen: Counter[str] = Counter()
    for old in sorted(lost):
        doc_id, rule, line, count, text = lost[old]
        res = results["documents"].get(doc_id)
        if res is None or doc_id not in docs:
            raise ValueError(f"old id {old}: the report has no document {doc_id}")
        findings = res["findings"]
        keys = [
            (canonical_rule(f["rule"]), f["line"], f.get("text") or "") for f in findings
        ]
        repeats = Counter(keys)
        ids = finding_ids(doc_id, findings)
        stored = match_items(doc_id, findings, rows, have)
        got = [
            (f, iid, m)
            for f, key, iid, m in zip(findings, keys, ids, stored)
            if key == (canonical_rule(rule), line, text) and repeats[key] > 1
        ]
        if any(iid is None for _, iid, _ in got):
            raise ValueError(
                f"old id {old} ({doc_id} line {line}): the same text repeats and the "
                "report has no column; rerun `evals run` so findings carry columns"
            )
        if len(got) != count:
            raise ValueError(
                f"old id {old} ({doc_id} line {line}): the labels held {count} "
                f"repeated findings and the report has {len(got)}"
            )
        doc = docs[doc_id]
        mapping[old] = []
        for f, qualified, held in got:
            assert qualified is not None  # the column check above
            # An occurrence already stored, even under another id, keeps that item.
            iid = held or qualified
            seen[iid] += 1
            mapping[old].append(iid)
            if iid in have:
                continue
            have.add(iid)
            new.append(
                {
                    **(
                        {"column": f["column"]}
                        if isinstance(f.get("column"), int)
                        else {}
                    ),
                    "id": iid,
                    "doc": doc_id,
                    "genre": doc["genre"],
                    "origin": doc["origin"],
                    "rule": f["rule"],
                    "line": f["line"],
                    "text": f.get("text", ""),
                    "split": split_of(doc),
                }
            )
    dup = sorted(i for i, n in seen.items() if n > 1)
    if dup:
        raise ValueError(
            f"the report repeats {len(dup)} candidate id(s): {', '.join(dup)}; "
            "two repeats share one column, so nothing was written"
        )
    return new, mapping


# The text of each legacy item the id migration could not map, from
# `165a897850^:evals/labels/items.jsonl`. The archive keeps no text.
LEGACY_TEXT = {
    "51e9411e5bac": "ADRs",
    "8fdb51a99584": "\u266b",
    "ae289411f036": "ADRs",
    "efb026517ae4": "master",
}


def lost_old_ids(labels_dir: Path) -> dict[str, tuple[str, str, int, int, str]]:
    """The old ids the id map could not remap: document, rule, line, items and text.

    Read from the map rows that are `ambiguous` with no new id, and from the
    archived labels, which keep the old id, document, rule and line. The text
    comes from `LEGACY_TEXT`. Raises ValueError when `id-map.jsonl` or the
    archived labels are missing, when an unresolved id has no archived label,
    or when the unresolved ids are not the ones `LEGACY_TEXT` names.
    """
    map_path = labels_dir / "id-map.jsonl"
    archive = labels_dir / "archive" / "labels.jsonl"
    for path in (map_path, archive):
        if not path.is_file():
            raise ValueError(f"{path} is missing: not a migrated labels directory")
    ambiguous = {
        r["old"]
        for r in read_jsonl(map_path)
        if r["status"] == "ambiguous" and not r["new"]
    }
    where: dict[str, tuple[str, str, int]] = {}
    count: Counter[str] = Counter()
    for r in read_jsonl(archive):
        if r["item"] in ambiguous:
            where[r["item"]] = (r["doc"], r["rule"], r["line"])
            count[r["item"]] += 1
    bare = sorted(ambiguous - set(where))
    if bare:
        raise ValueError(f"no archived label for unresolved old id(s): {', '.join(bare)}")
    if ambiguous != set(LEGACY_TEXT):
        raise ValueError(
            f"the unresolved old ids {sorted(ambiguous)} are not the migration's "
            f"{sorted(LEGACY_TEXT)}"
        )
    return {old: (*where[old], count[old], LEGACY_TEXT[old]) for old in sorted(where)}


# --- prompts and judging -----------------------------------------------------------


def select_items(
    items: Sequence[Mapping[str, Any]], chosen: Iterable[Mapping[str, Any]]
) -> list[Mapping[str, Any]]:
    """The `items` rows that `chosen` names, in its order and once each.

    A chosen row names its item by `id` (an items file) or `item` (a disputes
    or labels file). Raises ValueError on a row that names no known item.
    """
    by_id = {i["id"]: i for i in items}
    out: dict[str, Mapping[str, Any]] = {}
    for n, row in enumerate(chosen, 1):
        iid = row.get("id", row.get("item"))
        if iid not in by_id:
            raise ValueError(f"row {n}: unknown item {iid!r}")
        out.setdefault(iid, by_id[iid])
    return list(out.values())


def context_for(text: str, line: int, width: int = CONTEXT_LINES) -> tuple[int, int, str]:
    lines = text.splitlines()
    first = max(1, line - width)
    last = min(len(lines), line + width)
    body = "\n".join(
        f"{'>>' if n == line else '  '} {n}: {lines[n - 1]}"
        for n in range(first, last + 1)
    )
    return first, last, body


def _where(item: Mapping[str, Any]) -> str:
    """Name the occurrence when the item carries a column, so repeats on one line differ."""
    column = item.get("column")
    if not isinstance(column, int):
        return ""
    line_text = f"line {item['line']}, column {column}"
    return f"\nThis finding is the occurrence at {line_text}; the same text may repeat on that line."


def build_prompt(
    item: Mapping[str, Any], order: str, doc_text: str, notes: Mapping[str, str]
) -> tuple[str, dict[str, str]]:
    """Return the prompt and the letter -> verdict map for this option order."""
    if order not in ORDERS:
        raise ValueError(f"unknown order {order!r}")
    verdicts = ["tp", "fp"] if order == "tp-first" else ["fp", "tp"]
    verdicts.append("unsure")
    letters = {chr(ord("A") + i): v for i, v in enumerate(verdicts)}
    options = "\n".join(f"{k}) {OPTION_TEXT[v]}" for k, v in letters.items())
    first, last, context = context_for(doc_text, item["line"])
    prompt = PROMPT.format(
        rule=item["rule"],
        about=notes.get(item["rule"], "(no description)"),
        genre=item["genre"],
        first=first,
        last=last,
        context=context,
        text=item["text"],
        where=_where(item),
        options=options,
    )
    return prompt, letters


def parse_answer(answer: str, letters: Mapping[str, str]) -> str:
    """Read the first option letter; anything unreadable counts as unsure."""
    m = re.match(r"\s*\(?([A-C])\b", answer)
    return letters.get(m.group(1), "unsure") if m else "unsure"


MAX_ATTEMPTS = 3
"""Provider calls one (item, order) pair gets, counted across runs from its failed rows."""


class ProviderFailure(runner.EngineError):
    """One provider call failed: it exited non-zero or ran past its timeout.

    `kind` is `timeout`, `credential` (the command exited `procs.CREDENTIAL_EXIT`)
    or `provider-exit`. `usage` is what the command reported before failing.
    Only this error is recorded and skipped; any other error still stops the run.
    """

    def __init__(
        self, kind: str, message: str, usage: dict[str, int] | None = None
    ) -> None:
        super().__init__(message)
        self.kind = kind
        self.usage = usage


@dataclass(frozen=True)
class Asked:
    """A provider answer and the token usage its command reported (None when absent)."""

    text: str
    usage: dict[str, int] | None = None


def is_failed(row: Mapping[str, Any]) -> bool:
    return row.get("status") == "failed"


def failed_attempts(
    rows: Iterable[Mapping[str, Any]], model: str, prompt_version: str | None = None
) -> Counter[tuple[str, str]]:
    """Failed calls per (item, order) pair for this model and prompt version."""
    version = PROMPT_VERSION if prompt_version is None else prompt_version
    return Counter(
        (r["item"], r["order"])
        for r in rows
        if is_failed(r) and r.get("model") == model and r.get("prompt_version") == version
    )


def skipped_pairs(
    rows: Sequence[Mapping[str, Any]], model: str
) -> list[tuple[str, str]]:
    """Pairs with no judgment that used up their attempts, in file order."""
    done = completed(rows, model)
    seen = failed_attempts(rows, model)
    return [pair for pair in seen if seen[pair] >= MAX_ATTEMPTS and pair not in done]


Job = tuple[str, str, str, dict[str, str], int]


def judge_items(
    items: Sequence[Mapping[str, Any]],
    ask: Callable[[str], str | Asked],
    *,
    family: str,
    model: str,
    manifest: Mapping[str, Any],
    cache: Path,
    notes: Mapping[str, str],
    done: Iterable[tuple[str, str]] = (),
    failed: Mapping[tuple[str, str], int] | None = None,
    sink: Callable[[dict[str, Any]], None] | None = None,
    budget: models.Budget | None = None,
    workers: int = 1,
    live: procs.LiveGroups | None = None,
) -> list[dict[str, Any]]:
    """Judge every pending (item, order) pair. `ask` maps a prompt to an answer.

    An `ask` may return an `Asked` to report token usage, which each row and the
    ledger's finish entry then carry (null when absent).

    With a `budget`, each call is charged before it runs. `models.BudgetExceeded`
    then stops the run, and the rows already passed to `sink` stay.

    `sink` receives each row as soon as its call ends, before the pair is asked
    again, so an interrupted run resumes without repeating a charged call. Calls
    to `sink` never overlap. On an interrupt, `live` (the groups `ask` started)
    is cancelled and no pair retries.

    A `ProviderFailure` is written as a row with `status` `failed` and no verdict,
    then the pair is asked again, up to `MAX_ATTEMPTS` calls in all, counting the
    `failed` map from earlier runs. A pair that runs out of attempts is skipped.
    A credential failure is recorded and then stops the run. Any other error stops
    the run too, and `workers` calls run at once: after a stop no new call starts,
    and the calls already running finish and are recorded.
    """
    check_identity(family, model)
    if workers < 1:
        raise ValueError("workers must be at least 1")
    docs = {d["id"]: d for d in manifest["documents"]}
    skip = set(done)
    prior = failed or {}
    texts: dict[str, str] = {}
    specs: list[tuple[Mapping[str, Any], str, int]] = []
    for item in items:
        for order in ORDERS:
            if (item["id"], order) in skip:
                continue
            attempts = MAX_ATTEMPTS - prior.get((item["id"], order), 0)
            if attempts > 0:
                specs.append((item, order, attempts))

    def prepare(spec: tuple[Mapping[str, Any], str, int]) -> Job:
        # Built when a worker slot opens, so a missing later document cannot
        # block the calls before it.
        item, order, attempts = spec
        if item["doc"] not in texts:
            texts[item["doc"]] = runner.text_path(
                docs[item["doc"]], cache
            ).read_text("utf-8")
        prompt, letters = build_prompt(item, order, texts[item["doc"]], notes)
        return (item["id"], order, prompt, letters, attempts)

    stop = threading.Event()
    # Admission and stopping share the budget lock, so a worker blocked in
    # `reserve` cannot start a call after another worker's credential failure.
    gate = budget if budget is not None else models.Budget(sys.maxsize)
    rows: list[dict[str, Any]] = []
    record_lock = threading.Lock()

    def record(row: dict[str, Any]) -> None:
        with record_lock:
            if sink:
                sink(row)
            rows.append(row)

    def base(item: str, order: str) -> dict[str, Any]:
        return {
            "item": item,
            "family": family,
            "model": model,
            "order": order,
            "prompt_version": PROMPT_VERSION,
        }

    def run(job: Job) -> None:
        item, order, prompt, letters, attempts = job
        for _ in range(attempts):
            if stop.is_set():
                return
            try:
                answer = _charged_ask(ask, prompt, gate, model, stop, budget is None)
            except models.Stopped:
                return
            except ProviderFailure as exc:
                if exc.kind == "credential":
                    # Close admission before the checkpoint is written, so no
                    # other worker can start a paid call while it is.
                    gate.halt(stop)
                try:
                    record({**base(item, order), "status": "failed", "error": exc.kind})
                except BaseException:
                    gate.halt(stop)
                    raise
                # Diagnostic only, best effort: bounded and redacted, never
                # written to the JSONL, and never allowed to mask the failure.
                try:
                    print(f"provider failure ({exc.kind}): {exc}", file=sys.stderr)
                except (OSError, ValueError):
                    pass
                if exc.kind == "credential":
                    raise
                continue
            except BaseException:
                gate.halt(stop)
                raise
            try:
                record(
                    {
                        **base(item, order),
                        "verdict": parse_answer(answer.text, letters),
                        "usage": answer.usage,
                    }
                )
            except BaseException:
                gate.halt(stop)
                raise
            return

    fatal: BaseException | None = None
    pending = iter(specs)
    with ThreadPoolExecutor(max_workers=workers) as pool:
        running: set[Future[None]] = set()
        try:
            while True:
                while not stop.is_set() and len(running) < workers:
                    spec = next(pending, None)
                    if spec is None:
                        break
                    try:
                        job = prepare(spec)
                    except Exception as exc:
                        # Calls already running finish and are recorded.
                        fatal = fatal or exc
                        gate.halt(stop)
                        break
                    running.add(pool.submit(run, job))
                if not running:
                    break
                finished, running = wait(running, return_when=FIRST_COMPLETED)
                for future in finished:
                    if (exc := future.exception()) is not None:
                        fatal = fatal or exc
        except BaseException:
            # An interrupt: no pair retries, and the running provider groups
            # die before the executor's shutdown waits on them.
            gate.halt(stop)
            if live is not None:
                live.cancel()
            raise
    if fatal is not None:
        raise fatal
    return rows


def _charged_ask(
    ask: Callable[[str], str | Asked],
    prompt: str,
    budget: models.Budget,
    model: str,
    stop: threading.Event,
    unmetered: bool,
) -> Asked:
    """Reserve one call unless `stop` is set, then ask. `unmetered` skips the ledger.

    A plain-string answer carries no usage.
    """
    number = budget.reserve(model, stop)
    try:
        answer = ask(prompt)
    except BaseException as exc:
        budget.finish(
            number,
            "failed",
            model,
            exc.usage if isinstance(exc, ProviderFailure) else None,
        )
        raise
    if isinstance(answer, str):
        answer = Asked(answer)
    budget.finish(number, "ok", model, answer.usage)
    return answer


def command_asker(
    command: str,
    timeout: float = procs.OUTER_TIMEOUT,
    live: procs.LiveGroups | None = None,
) -> Callable[[str], Asked]:
    """Run `command` with the prompt on stdin; a call past `timeout` seconds fails.

    The command runs in its own process group (`procs.run_group`), so a timeout
    kills what it started too, and `live.cancel()` kills every call in flight.
    An exit of `procs.CREDENTIAL_EXIT` is a credential failure. Usage the command
    reports on stderr rides on the answer or on the failure.
    """
    argv = shlex.split(command)

    def fail(returncode: int, stderr: str) -> ProviderFailure:
        usage = procs.parse_usage_line(stderr)
        kind = "credential" if returncode == procs.CREDENTIAL_EXIT else "provider-exit"
        detail = procs.redact(procs.strip_usage_lines(stderr))[:300]
        return ProviderFailure(
            kind, f"provider command exited {returncode}: {detail}", usage
        )

    def ask(prompt: str) -> Asked:
        try:
            proc = procs.run_group(argv, input=prompt, timeout=timeout, live=live)
        except subprocess.TimeoutExpired as exc:
            stderr = exc.stderr if isinstance(exc.stderr, str) else ""
            raise ProviderFailure(
                "timeout",
                f"provider command ran past {timeout:g} s",
                procs.parse_usage_line(stderr),
            ) from None
        except procs.OutputDecodeError as exc:
            if exc.returncode != 0:  # the exit status outranks the bad output
                raise fail(exc.returncode, exc.stderr) from None
            raise ProviderFailure(
                "provider-exit",
                "provider output was not valid UTF-8",
                procs.parse_usage_line(exc.stderr),
            ) from None
        usage = procs.parse_usage_line(proc.stderr)
        if proc.returncode != 0:
            raise fail(proc.returncode, proc.stderr)
        return Asked(proc.stdout, usage)

    return ask


# --- merging ----------------------------------------------------------------------


def family_verdict(rows: Sequence[Mapping[str, Any]]) -> str:
    """One family's verdict: stable only if both option orders give the same answer."""
    by_order = {r["order"]: r["verdict"] for r in rows}
    if set(by_order) != set(ORDERS):
        return "missing"
    first, second = by_order[ORDERS[0]], by_order[ORDERS[1]]
    return first if first == second and first != "unsure" else "unstable"


def cohen_kappa(pairs: Sequence[tuple[str, str]]) -> float | None:
    """Chance-corrected agreement between two raters; None when undefined."""
    n = len(pairs)
    if n == 0:
        return None
    observed = sum(a == b for a, b in pairs) / n
    left, right = Counter(a for a, _ in pairs), Counter(b for _, b in pairs)
    expected = sum(left[k] * right[k] for k in left) / (n * n)
    if expected == 1:
        return None
    return (observed - expected) / (1 - expected)


def primary_families(
    primary: Sequence[str] | None = None,
    tiebreak: str | None = None,
) -> list[str]:
    """The two families whose agreement makes an automatic label.

    Given families win, an empty selection included; `PRIMARY_FAMILIES` is the
    default only when `primary` is None, with or without a tie-break. Raises
    ValueError when there are not two primaries or when the tie-break family is
    a primary family, so a tie-break judge never counts as a primary.
    """
    families = sorted(PRIMARY_FAMILIES if primary is None else set(primary))
    if len(families) != 2:
        raise ValueError(f"name two primary families, not {len(families)}")
    if tiebreak is not None and tiebreak in families:
        raise ValueError(
            f"the tie-break family {tiebreak!r} is also a primary family "
            f"({', '.join(families)}); pick a third family"
        )
    return families


def role_judgments(
    judgments: Sequence[Mapping[str, Any]],
    families: Sequence[str],
    tiebreak: str | None,
) -> tuple[list[Mapping[str, Any]], list[str]]:
    """The judgments of the primary and tie-break families, and the other families.

    A family outside both roles, such as an earlier tie-break judge, is ignored:
    none of its verdicts can label, dispute or count towards agreement.
    """
    roles = {*families, tiebreak}
    kept = [j for j in judgments if j["family"] in roles]
    return kept, sorted({j["family"] for j in judgments} - roles)


def _draw_key(seed: str, item: str) -> str:
    # Per-item, so adding or resolving other items never reorders this one.
    return hashlib.sha256(f"{seed}|spot|{item}".encode()).hexdigest()


def spot_sample(
    pool: Sequence[Mapping[str, Any]],
    severities: Mapping[str, str],
    *,
    cap: int = SPOT_CAP,
    floors: Mapping[str, float] = PRECISION_FLOORS,
    seed: str = SAMPLE_SEED,
) -> list[str]:
    """Pick up to `cap` judge-made labels for a human to re-check.

    `pool` holds the automatic and tie-break labels (`item`, `rule`, `label`).
    Rules go in order of how near their precision in the pool lies to the floor
    of their shipped severity; a rule with no known floor goes last. Items are
    then taken round-robin across the rules, in a seeded order per item. Human
    verdicts play no part, so the draw stays the same as a human resolves items.
    A `core:` rule id and its unqualified id are one rule (`canonical_rule`).
    """
    by_rule: dict[str, list[Mapping[str, Any]]] = defaultdict(list)
    for row in pool:
        by_rule[canonical_rule(row["rule"])].append(row)

    def distance(rule: str) -> float:
        floor = floors.get(severities.get(rule, ""))
        if floor is None:
            return math.inf
        rows = by_rule[rule]
        return abs(sum(r["label"] == "tp" for r in rows) / len(rows) - floor)

    queues = [
        sorted((r["item"] for r in by_rule[rule]), key=lambda i: (_draw_key(seed, i), i))
        for rule in sorted(by_rule, key=lambda rule: (distance(rule), rule))
    ]
    picked: list[str] = []
    depth = 0
    while len(picked) < cap and any(depth < len(q) for q in queues):
        for q in queues:
            if depth < len(q) and len(picked) < cap:
                picked.append(q[depth])
        depth += 1
    return picked


def merge(
    items: Sequence[Mapping[str, Any]],
    judgments: Sequence[Mapping[str, Any]],
    human: Sequence[Mapping[str, Any]],
    *,
    tiebreak: str | None = None,
    primary: Sequence[str] | None = None,
    severities: Mapping[str, str] | None = None,
    spot_cap: int = SPOT_CAP,
    seed: str = SAMPLE_SEED,
) -> dict[str, Any]:
    """Combine judge and human verdicts into labels, disputes and a spot-check queue.

    Raises ValueError when `tiebreak` and the primary families conflict
    (`primary_families`).
    """
    check_unique_ids(items)
    families = primary_families(primary, tiebreak)
    judgments, ignored_families = role_judgments(judgments, families, tiebreak)
    by_item: dict[str, dict[str, list[Mapping[str, Any]]]] = defaultdict(
        lambda: defaultdict(list)
    )
    for j in judgments:
        by_item[j["item"]][j["family"]].append(j)
    people = {h["item"]: h for h in human}
    labels: list[dict[str, Any]] = []
    disputes: list[dict[str, Any]] = []
    uncertain: list[dict[str, Any]] = []
    pool: list[dict[str, Any]] = []
    pairs: list[tuple[str, str]] = []
    # Exact model ids as recorded in the judgments, copied to automatic labels.
    recorded = {j["family"]: j.get("model") for j in judgments}
    judge_models = {f: m for f, m in recorded.items() if f in families}
    tie_models = {f: m for f, m in recorded.items() if f in families or f == tiebreak}
    for item in items:
        verdicts = {
            fam: family_verdict(by_item[item["id"]].get(fam, [])) for fam in families
        }
        if len(families) >= 2:
            a, b = verdicts[families[0]], verdicts[families[1]]
            if a in ("tp", "fp") and b in ("tp", "fp"):
                pairs.append((a, b))
        base = {k: item[k] for k in ("doc", "rule", "line", "split")}
        base["item"] = item["id"]
        agree = (
            len(families) >= 2
            and len(set(verdicts.values())) == 1
            and next(iter(verdicts.values())) in ("tp", "fp")
        )
        settled: dict[str, Any] | None = None
        tie = None
        if agree:
            label = next(iter(verdicts.values()))
            settled = {**base, "label": label, "source": "judges"}
            settled["models"] = dict(judge_models)
        elif tiebreak is not None:
            tie = family_verdict(by_item[item["id"]].get(tiebreak, []))
            if tie in ("tp", "fp"):
                settled = {**base, "label": tie, "source": "tiebreak"}
                settled["models"] = dict(tie_models)
        if settled is not None:
            # The spot-check pool holds every judge-made label, also after a
            # human re-checked it, so the draw stays the same.
            pool.append(settled)
        if item["id"] in people:
            h = people[item["id"]]
            labels.append({**base, "label": h["label"], "source": "human"})
            continue
        if not agree:
            dispute = {**base, "verdicts": verdicts}
            if tiebreak is not None:
                dispute["tiebreak"] = tie
            disputes.append(dispute)
        if settled is not None:
            labels.append(settled)
        elif tiebreak is not None:
            uncertain.append(base)
    spot = spot_sample(pool, severities or {}, cap=spot_cap, seed=seed)
    pending = [i for i in spot if i not in people]
    stats = {
        "items": len(items),
        "labelled": len(labels),
        "by_source": dict(Counter(label["source"] for label in labels)),
        "primary": families,
        "tiebreak": tiebreak,
        "ignored_families": ignored_families,
        "disputes": len(disputes),
        "uncertain": len(uncertain),
        "uncertain_by_rule": dict(sorted(Counter(u["rule"] for u in uncertain).items())),
        "spot_check": len(spot),
        "spot_pending": len(pending),
        "kappa": cohen_kappa(pairs),
        "kappa_n": len(pairs),
        "unstable": sum(
            v == "unstable"
            for it in items
            for v in (family_verdict(by_item[it["id"]].get(f, [])) for f in families)
        ),
        "positives_by_rule": dict(
            sorted(Counter(lbl["rule"] for lbl in labels if lbl["label"] == "tp").items())
        ),
    }
    return {
        "labels": labels,
        "disputes": disputes,
        "uncertain": [u["item"] for u in uncertain],
        "spot_check": spot,
        "spot_pending": pending,
        "stats": stats,
    }


# --- the human review worksheet ---------------------------------------------------

WORKSHEET_HEAD = (
    "queue",
    "item",
    "rule",
    "doc",
    "line",
    "flagged text",
    "context",
    "rule note",
)
WORKSHEET_FORMULA_STARTS = ("=", "+", "-", "@", "\t", "\r")


def neutralize_cell(value: str) -> str:
    """Stop a spreadsheet reading a cell as a formula (CWE-1236) with a leading quote."""
    return "'" + value if value.startswith(WORKSHEET_FORMULA_STARTS) else value


def restore_cell(value: str) -> str:
    """Undo `neutralize_cell`: drop the quote only where it shields a formula start."""
    if value.startswith("'") and value[1:].startswith(WORKSHEET_FORMULA_STARTS):
        return value[1:]
    return value


def worksheet_rows(
    items: Sequence[Mapping[str, Any]],
    judgments: Sequence[Mapping[str, Any]],
    human: Sequence[Mapping[str, Any]],
    *,
    doc_text: Callable[[str], str],
    notes: Mapping[str, str],
    tiebreak: str | None = None,
    primary: Sequence[str] | None = None,
    severities: Mapping[str, str] | None = None,
    spot_cap: int = SPOT_CAP,
) -> tuple[list[str], list[dict[str, str]]]:
    """Rows for every item that still needs a human verdict, and the family names.

    Both queues come from `merge` on the inputs, not from files that `label merge`
    writes only after a clean run, so pass the same merge options. With a
    tie-break family no dispute goes to a human: the tie-break settles it or it
    stays uncertain. Disputes come first, then rule, then document.
    """
    merged = merge(
        items,
        judgments,
        human,
        tiebreak=tiebreak,
        primary=primary,
        severities=severities,
        spot_cap=spot_cap,
    )
    by_id = {i["id"]: i for i in items}
    judgments, _ = role_judgments(judgments, primary_families(primary, tiebreak), tiebreak)
    families = sorted({j["family"] for j in judgments})
    grouped: dict[tuple[str, str], list[Mapping[str, Any]]] = defaultdict(list)
    for j in judgments:
        grouped[(j["item"], j["family"])].append(j)
    queued = [] if tiebreak else [("dispute", d["item"]) for d in merged["disputes"]]
    queued += [("spot", i) for i in merged["spot_pending"]]
    rows: list[dict[str, str]] = []
    for queue, iid in queued:
        item = by_id[iid]
        row = {
            "queue": queue,
            "item": iid,
            "rule": item["rule"],
            "doc": item["doc"],
            "line": str(item["line"]),
            "flagged text": item["text"],
            "context": context_for(doc_text(item["doc"]), item["line"])[2],
            "rule note": notes.get(item["rule"], ""),
        }
        for fam in families:
            row[f"judge {fam}"] = family_verdict(grouped[(iid, fam)])
        rows.append(row)
    rows.sort(
        key=lambda r: (r["queue"] != "dispute", r["rule"], r["doc"], int(r["line"]))
    )
    return families, rows


def write_worksheet(
    path: Path, families: Sequence[str], rows: Sequence[Mapping[str, str]]
) -> None:
    head = [*WORKSHEET_HEAD, *(f"judge {f}" for f in families), "verdict", "reason"]
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as fh:
        out = csv.DictWriter(fh, fieldnames=head, restval="")
        out.writeheader()
        for row in rows:
            out.writerow({k: neutralize_cell(v) for k, v in row.items()})


def worksheet_verdicts(
    path: Path,
    known_items: Iterable[str],
    existing: Sequence[Mapping[str, Any]],
    *,
    reviewer: str,
    date: str,
) -> list[dict[str, Any]]:
    """Validate every filled row and return the human rows to append.

    Raises ValueError naming the spreadsheet row (the header is row 1) on the first
    problem, so a caller writes nothing. Rows with a blank verdict are skipped, and
    so is a row that repeats a human entry with the same item, reviewer, verdict
    and reason.
    """
    known = set(known_items)
    seen = {(h["item"], h.get("reviewer"), h["label"], h.get("reason")) for h in existing}
    with path.open(encoding="utf-8-sig", newline="") as fh:
        reader = csv.reader(fh, strict=True)
        number = 1
        try:
            header = next(reader, [])
            if len(set(header)) != len(header):
                dupes = sorted({h for h in header if header.count(h) > 1})
                raise ValueError(f"row 1: duplicate columns {', '.join(dupes)}")
            missing = {"item", "verdict", "reason"} - set(header)
            if missing:
                raise ValueError(
                    f"row 1: the worksheet has no {', '.join(sorted(missing))} column"
                )
            at = {name: header.index(name) for name in ("item", "verdict", "reason")}
            out: list[dict[str, Any]] = []
            for fields in reader:
                number += 1
                if not fields:  # a blank line, as spreadsheets leave at the end
                    continue
                if len(fields) != len(header):
                    raise ValueError(
                        f"row {number}: {len(fields)} fields, the header has {len(header)}"
                    )
                verdict = restore_cell(fields[at["verdict"]]).strip().lower()
                if not verdict:
                    continue
                item = restore_cell(fields[at["item"]]).strip()
                reason = restore_cell(fields[at["reason"]])
                if item not in known:
                    raise ValueError(f"row {number}: unknown item {item!r}")
                try:
                    human = record_human(
                        item=item,
                        label=verdict,
                        reviewer=reviewer,
                        reason=reason,
                        date=date,
                    )
                except ValueError as exc:
                    raise ValueError(f"row {number}: {exc}") from None
                key = (item, reviewer, verdict, reason)
                if key not in seen:
                    seen.add(key)
                    out.append(human)
        except csv.Error as exc:
            raise ValueError(f"row {number + 1}: malformed CSV ({exc})") from None
    return out


def underlabelled(
    labels: Sequence[Mapping[str, Any]],
    rules: Iterable[str],
    minimum: int = MIN_POSITIVES,
) -> dict[str, int]:
    """Rules with fewer than `minimum` adjudicated true positives, with their count."""
    have = Counter(lbl["rule"] for lbl in labels if lbl["label"] == "tp")
    return {r: have[r] for r in sorted(set(rules)) if have[r] < minimum}


def record_human(
    *, item: str, label: str, reviewer: str, reason: str, date: str
) -> dict[str, Any]:
    """Build one human verdict row. The file is append-only; the last row wins."""
    if label not in ("tp", "fp"):
        raise ValueError("a human verdict is tp or fp")
    if not reason.strip():
        raise ValueError("a human verdict needs a reason")
    return {
        "item": item,
        "label": label,
        "reviewer": reviewer,
        "reason": reason,
        "date": date,
    }


def revisions_for_merge(
    previous: Mapping[str, str],
    labels: Sequence[Mapping[str, Any]],
    date: str,
    human: Sequence[Mapping[str, Any]] = (),
    previous_sources: Mapping[str, str] | None = None,
) -> list[dict[str, Any]]:
    """One revision for every label that is new, differs from `previous` or is gone.

    A label that `previous` holds and `labels` no longer does, such as a
    tie-break label after the tie-break model changed, gets a revision to None
    with the source `removed` and its earlier source in `from_source`.
    """
    latest = {h["item"]: h for h in human}
    sources = previous_sources or {}
    current = {lbl["item"] for lbl in labels}
    out: list[dict[str, Any]] = []
    for lbl in labels:
        if previous.get(lbl["item"]) == lbl["label"]:
            continue
        rev = {
            "item": lbl["item"],
            "from": previous.get(lbl["item"]),
            "to": lbl["label"],
            "source": lbl["source"],
            "date": date,
        }
        if lbl["source"] == "human":
            h = latest[lbl["item"]]
            rev.update(reviewer=h["reviewer"], reason=h["reason"])
        out.append(rev)
    for item in sorted(set(previous) - current):
        out.append(
            {
                "item": item,
                "from": previous[item],
                "to": None,
                "source": "removed",
                "from_source": sources.get(item),
                "date": date,
            }
        )
    return out
