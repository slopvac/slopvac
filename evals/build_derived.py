"""Generate the derived documents: seeded defects, clean controls, rewrite pairs.

    python -m evals.build_derived                 # update manifest records
    python -m evals.build_derived --materialise   # also write texts to the cache

Every output is a pure function of the committed human documents, the defect
bank and `SEED`, so a fresh checkout reproduces the manifest hashes exactly.
Parents are always committed documents, which keeps the offline test able to
regenerate everything.

- seeded-defect: a human document with sentences inserted that the rules flag.
- clean-control: the same document with the rule's matching clean sentence at
  each insertion point, so each control is a minimal pair of its defect twin.
- rewrite-pair: a human document with planted fact edits (dropped sentence,
  changed number, flipped modal, swapped identifier). The gold edits are in
  the manifest. This is the zero-paraphrase tier; a model paraphrase is applied
  on top by a later run.
- seeded variants: more seeded-defect and clean-control pairs over Markdown
  parents under new seed keys and ids (`seeded.m<k>.<parent>`), drawn until every
  finding rule has `MIN_SEEDED_PER_RULE` cases in the formats the Python baseline
  runs; see `seeded_variants`.
- model-twin: pending slots only; see `evals.twins`. Twin parents come from
  every human genre (`TWIN_GENRES`), drawn under their own generator version
  (`TWIN_GENERATOR_VERSION`), so adding twin parents leaves the seeded, control
  and rewrite documents byte-identical.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import re
from collections import Counter
from collections.abc import Callable, Collection, Iterable
from pathlib import Path
from typing import Any

from . import corpuslib as lib
from .runner import PYTHON_UNSUPPORTED
from .textops import (
    CODE_SPAN_RE,
    NUMBER_RE,
    outline_anchors,
    outline_for,
    prose_paragraphs,
    split_sentences,
)

GENERATOR_VERSION = "1"
SEED = "slopvac-evals-derived-1"
BANK_PATH = lib.EVALS_DIR / "defect-bank.json"
PROSE_GENRES = ("product", "reference", "tutorials", "readmes", "adrs")
SEEDED_PARENTS = 70
REWRITE_PARENTS = 50
# The twin parents of generator v1: 24 Markdown parents drawn from the prose
# genres. They keep their slot ids, so v2 draws them first, unchanged.
TWIN_PARENTS = 24
TWIN_GENERATOR_VERSION = "2"
# Every human genre gets twin parents. The seeding genres stay `PROSE_GENRES`.
TWIN_GENRES = tuple(g for g in lib.GENRES if g != "assistant-answers")
TWIN_PER_GENRE = 8
TWIN_MAX_WORDS = 4000
# Formats a model can write as text from an outline; draw.io XML is not one.
TWIN_EXCLUDED_FORMATS = ("drawio",)
TWIN_FAMILIES = ("anthropic", "openai", "mistral")
DEFECTS_PER_DOC = 3
# Seeded variants: more seeded draws over the same parents, under their own
# generator version, so the v1 seeded and control documents stay byte-identical.
VARIANT_GENERATOR_VERSION = "2"
# A finding rule is a bank rule that the eval configuration can emit. The scorer
# counts a seeded defect under `seeded_recall` by `entry["rule"]` alone, with no
# test on the bank kind, so a rule an engine can never emit would score 0 recall
# whatever the engine does. Those rules are listed here, each with its reason,
# and stay out of the floor. `tests/test_evals_manifest.py` checks that this
# table is exactly the bank's vocabulary-kind rules, and that `evals/eval.toml`
# enables only the sweep owner, with a smoke-test blocklist that no committed
# human document uses.
_NO_BLOCKLIST = "needs a blocklist that the Python baseline is not given"
_ONE_OWNER = "the vocabulary rules share one sweep and only its owner reports (policies.md, vocabulary-sweep-shared)"
UNEMITTABLE_RULES = {
    # The Python compiler elects one vocabulary rule to own the blocklist sweep
    # and compiles the others native (`compile_vale._elect_vocabulary_owner`).
    "ste-verbs.verb-form-not-listed": f"vocabulary rule, {_NO_BLOCKLIST}; not the sweep owner: {_ONE_OWNER}",
    "ste-words.verb-or-adjective-form-not-permitted": f"vocabulary rule, {_NO_BLOCKLIST}; not the sweep owner: {_ONE_OWNER}",
    "ste-words.word-outside-controlled-vocabulary": (
        f"vocabulary rule, {_NO_BLOCKLIST}; it owns the 3.x sweep, but its only seeded case"
        " plants 'utilize', which human documents in the corpus use, so the eval blocklist"
        " is a smoke test that scores no case"
    ),
    "ste-words.word-used-in-wrong-part-of-speech": f"vocabulary rule, {_NO_BLOCKLIST}; it loses the sweep election: {_ONE_OWNER}",
}
# Finding rules that a baseline cannot emit under its eval configuration, so its
# recall on their seeded cases is 0 by construction, not a generator or rule defect.
# One table: rule -> {baseline: reason}. The rules stay in the floor, because the
# other baseline may score them; read a zero on a listed rule as "not emitted".
#   python: slopvac 2.x ships the rule off in every profile
#           (`docs/contract/compat/profiles/mapping.json`), and the runner passes
#           the baseline no config (`Engine.reads_config`).
#   rust:   the 3.x engine ships the STE categories off (`STE_CATEGORIES` in
#           `crates/slopvac-config/src/resolve.rs`), the eval stages away from the
#           repository config, and `evals/eval.toml` enables only diagrams and
#           the vocabulary sweep owner, which `UNEMITTABLE_RULES` keeps out of the floor.
# `tests/test_evals_manifest.py` derives both columns from that data.
_OFF_IN_2X = "slopvac 2.x ships it off in every profile, and the Python baseline runs the default profile"
_OFF_IN_3X = "the STE category ships off in 3.x, and evals/eval.toml does not enable it"
BASELINE_DISABLED_RULES = {
    "prose-craft.latinisms": {"python": _OFF_IN_2X},
    "prose-inclusive.ableist": {"python": _OFF_IN_2X},
    "prose-inclusive.exclusive": {"python": _OFF_IN_2X},
    "ste-practices.gendered-or-exclusionary-language": {
        "python": _OFF_IN_2X,
        "rust": _OFF_IN_3X,
    },
    "ste-practices.latin-abbreviation": {"python": _OFF_IN_2X, "rust": _OFF_IN_3X},
    "ste-practices.false-friend-term": {"rust": _OFF_IN_3X},
    "ste-practices.omitted-conjunction-that": {"rust": _OFF_IN_3X},
    "ste-practices.phrasal-verb": {"rust": _OFF_IN_3X},
    "ste-practices.possessive-form-unclear": {"rust": _OFF_IN_3X},
    "ste-punctuation.hyphen-group-too-long": {"rust": _OFF_IN_3X},
    "ste-punctuation.hyphen-missing-in-compound-modifier": {"rust": _OFF_IN_3X},
    "ste-punctuation.semicolon-used": {"rust": _OFF_IN_3X},
    "ste-words.approved-word-substitution": {"rust": _OFF_IN_3X},
    "ste-words.obligation-word-substitution": {"rust": _OFF_IN_3X},
    "ste-words.slang-or-jargon-term": {"rust": _OFF_IN_3X},
}
# Formats the generator assumes the Python baseline does not run: rst, which the
# runner skips only when its converter (docutils) is missing, and the engine's own
# unsupported formats. The Taskfile tasks `eval-ratchet` and `eval-baseline` pass no skip flag.
PYTHON_SKIPPED_FORMATS = frozenset({"rst"}) | PYTHON_UNSUPPORTED
MIN_SEEDED_PER_RULE = 10
MAX_VARIANT_ROUNDS = 40
EDITS_PER_DOC = 4
DERIVED_ORIGINS = ("seeded-defect", "clean-control", "rewrite-pair", "model-twin")
MODALS = (
    (re.compile(r"\bcan\b"), "cannot"),
    (re.compile(r"\bmust\b"), "must not"),
    (re.compile(r"\bshould\b"), "should not"),
    (re.compile(r"\bis\b"), "is not"),
    (re.compile(r"\bare\b"), "are not"),
    (re.compile(r"\balways\b"), "never"),
)


def _rng(*parts: str) -> random.Random:
    return random.Random("|".join((SEED, GENERATOR_VERSION, *parts)))


def _twin_rng(*parts: str) -> random.Random:
    return random.Random("|".join((SEED, "twins", TWIN_GENERATOR_VERSION, *parts)))


def bank_digest(bank: dict[str, Any]) -> str:
    return hashlib.sha256(
        json.dumps(bank["entries"], sort_keys=True).encode()
    ).hexdigest()


def eligible_parents(
    manifest: dict[str, Any], read: Callable[[dict[str, Any]], str]
) -> list[dict[str, Any]]:
    out = []
    for doc in sorted(manifest["documents"], key=lambda d: d["id"]):
        if (
            doc["origin"] == "human"
            and doc["committed"]
            and doc["genre"] in PROSE_GENRES
            and doc["format"] in ("markdown", "rst")
            and 250 <= doc["words"] <= 4000
            and len(prose_paragraphs(read(doc))) >= 6
        ):
            out.append(doc)
    return out


def _derived_doc(
    parent: dict[str, Any],
    origin: str,
    text: str,
    source: dict[str, Any],
    variant: str | None = None,
) -> dict[str, Any]:
    prefix = {
        "seeded-defect": "seeded",
        "clean-control": "control",
        "rewrite-pair": "rewrite",
    }[origin]
    return {
        "id": f"{prefix}.{variant + '.' if variant else ''}{parent['id']}",
        "genre": parent["genre"],
        "origin": origin,
        "format": parent["format"],
        "license": parent["license"],
        "date": parent["date"],
        "source": source,
        "sha256": lib.sha256_text(text),
        "bytes": len(lib.normalise(text).encode()),
        "words": len(text.split()),
        "committed": False,
    }


def seed_defects(
    parent: dict[str, Any],
    text: str,
    bank: dict[str, Any],
    variant: str | None = None,
    deficit: dict[str, int] | None = None,
) -> tuple[tuple[dict, str], tuple[dict, str]] | None:
    """Return the (defect, control) documents for one parent, or None if it cannot host any.

    `variant` (for example "v1") draws another seeded variant of the parent under
    its own seed key and ids. `deficit` maps a rule to how many more cases it
    needs; a variant picks the rules with the largest deficit first.
    """
    rng = _rng("seeded", *([variant] if variant else []), parent["id"])
    lines = text.split("\n")
    paragraphs = prose_paragraphs(text)
    count = min(DEFECTS_PER_DOC, len(paragraphs) // 2)
    if count < 1:
        return None
    # Spread insertion points: one per equal slice of the document.
    step = len(paragraphs) / count
    points = sorted(
        {
            paragraphs[min(len(paragraphs) - 1, int(i * step + rng.random() * step))][1]
            for i in range(count)
        }
    )
    entries = list(bank["entries"])
    rng.shuffle(entries)
    if deficit is not None:
        entries.sort(key=lambda e: -deficit.get(e["rule"], 0))
    chosen: list[dict[str, Any]] = []
    for entry in entries:
        if all(entry["rule"] != c["rule"] for c in chosen):
            chosen.append(entry)
        if len(chosen) == len(points):
            break

    def build(which: str) -> tuple[str, list[dict[str, Any]]]:
        out = list(lines)
        pairs = list(zip(points, chosen))
        for end, entry in sorted(pairs, reverse=True):
            out[end + 1 : end + 1] = ["", entry[which]]
        placed = []
        for rank, (end, entry) in enumerate(sorted(pairs), 1):
            placed.append(
                {
                    "rule": entry["rule"],
                    "line": end + 2 * rank + 1,
                    "text": entry[which],
                }
            )
        return "\n".join(out), placed

    defect_text, defects = build("bad")
    control_text, controls = build("good")
    if variant:
        common = {
            "type": "derived",
            "generator": f"seed-variants/v{VARIANT_GENERATOR_VERSION}",
            "generator_version": VARIANT_GENERATOR_VERSION,
            "seed": f"{SEED}|seeded|{variant}|{parent['id']}",
            "parents": [parent["id"]],
        }
    else:
        common = {
            "type": "derived",
            "generator": f"seed-defects/v{GENERATOR_VERSION}",
            "seed": f"{SEED}|seeded|{parent['id']}",
            "parents": [parent["id"]],
        }
    defect = _derived_doc(
        parent, "seeded-defect", defect_text, {**common, "defects": defects}, variant
    )
    control = _derived_doc(
        parent,
        "clean-control",
        control_text,
        {**common, "pair": defect["id"], "controls": controls},
        variant,
    )
    return (defect, defect_text), (control, control_text)


def finding_rules(bank: dict[str, Any]) -> set[str]:
    """The bank rules the eval configuration can emit: every rule but `UNEMITTABLE_RULES`."""
    return {e["rule"] for e in bank["entries"]} - UNEMITTABLE_RULES.keys()


def seeded_counts(
    documents: Iterable[dict[str, Any]],
    skipped_formats: Collection[str] = (),
) -> Counter[str]:
    """Seeded cases per rule over the documents whose format is not skipped."""
    return Counter(
        item["rule"]
        for doc in documents
        if doc["origin"] == "seeded-defect" and doc["format"] not in skipped_formats
        for item in doc["source"]["defects"]
    )


def seeded_variants(
    parents: list[dict[str, Any]],
    seeded: list[tuple[dict, str]],
    bank: dict[str, Any],
    read: Callable[[dict[str, Any]], str],
) -> list[tuple[dict, str]]:
    """Variant (defect, control) documents until every finding rule has the floor.

    `seeded` holds the v1 outputs. Only the Python baseline's own formats count
    toward the floor, so variants come from parents it runs (never rst) and the
    rst v1 documents give a rule no credit. Each round walks those parents in id
    order and draws one variant each, choosing the rules still short first; it
    stops once every finding rule has `MIN_SEEDED_PER_RULE` seeded cases. Rules
    that no engine can emit (`UNEMITTABLE_RULES`) are not drawn.
    """
    rules = finding_rules(bank)
    emittable = {**bank, "entries": [e for e in bank["entries"] if e["rule"] in rules]}
    counts = seeded_counts((doc for doc, _ in seeded), PYTHON_SKIPPED_FORMATS)
    deficit = {r: MIN_SEEDED_PER_RULE - counts[r] for r in rules}
    hosts = [p for p in parents if p["format"] not in PYTHON_SKIPPED_FORMATS]
    out: list[tuple[dict, str]] = []
    for k in range(1, MAX_VARIANT_ROUNDS + 1):
        for parent in hosts:
            if all(v <= 0 for v in deficit.values()):
                return out
            pair = seed_defects(parent, read(parent), emittable, f"m{k}", deficit)
            if pair:
                out.extend(pair)
                for item in pair[0][0]["source"]["defects"]:
                    deficit[item["rule"]] -= 1
    raise RuntimeError("seeded variants did not reach the per-rule floor")


def _replace_number(sentence: str, rng: random.Random) -> tuple[str, str] | None:
    matches = list(NUMBER_RE.finditer(sentence))
    if not matches:
        return None
    m = rng.choice(matches)
    value = int(m.group(1))
    new = value + rng.choice((1, 2, 5, 10))
    return sentence[: m.start()] + str(new) + sentence[m.end() :], f"{value} -> {new}"


def _flip_modal(sentence: str, rng: random.Random) -> tuple[str, str] | None:
    if re.search(r"\b(not|no|never|cannot)\b", sentence):
        return None
    options = [(rx, rep) for rx, rep in MODALS if rx.search(sentence)]
    if not options:
        return None
    rx, rep = rng.choice(options)
    return rx.sub(rep, sentence, count=1), f"modal -> {rep}"


def _swap_identifier(
    sentence: str, pool: list[str], rng: random.Random
) -> tuple[str, str] | None:
    spans = CODE_SPAN_RE.findall(sentence)
    others = [p for p in pool if p not in spans]
    if not spans or not others:
        return None
    old = rng.choice(spans)
    new = rng.choice(others)
    return sentence.replace(f"`{old}`", f"`{new}`", 1), f"`{old}` -> `{new}`"


def damage_sentence(
    sentence: str, kind: str, pool: list[str], rng: random.Random
) -> tuple[str | None, str] | None:
    """Plant one fact edit in a sentence: (damaged sentence, detail) or None.

    The kinds are `drop` (the sentence goes, so the first value is None), `number`,
    `negation` and `entity`. None means the sentence has nothing to damage that way.
    """
    if kind == "drop":
        # Only drop sentences that carry a checkable fact.
        if not (NUMBER_RE.search(sentence) or CODE_SPAN_RE.search(sentence)):
            return None
        return None, "dropped"
    if kind == "number":
        return _replace_number(sentence, rng)
    if kind == "negation":
        return _flip_modal(sentence, rng)
    return _swap_identifier(sentence, pool, rng)


def plant_edits(parent: dict[str, Any], text: str) -> tuple[dict[str, Any], str] | None:
    rng = _rng("rewrite", parent["id"])
    lines = text.split("\n")
    pool = sorted(set(CODE_SPAN_RE.findall(text)))
    candidates = []
    for first, last in prose_paragraphs(text):
        sentences = split_sentences("\n".join(lines[first : last + 1]))
        if len(sentences) >= 2:
            candidates.append((first, last, sentences))
    rng.shuffle(candidates)
    kinds = ["drop", "number", "negation", "entity"]
    edits: list[dict[str, Any]] = []
    replacements: dict[int, tuple[int, str]] = {}
    for first, last, sentences in candidates:
        if len(edits) >= EDITS_PER_DOC:
            break
        kind = kinds[len(edits) % len(kinds)]
        order = list(range(len(sentences)))
        rng.shuffle(order)
        for i in order:
            sentence = sentences[i]
            damage = damage_sentence(sentence, kind, pool, rng)
            if damage is None:
                continue
            kept, detail = damage
            rebuilt = " ".join(
                sentences[:i] + ([kept] if kept is not None else []) + sentences[i + 1 :]
            )
            replacements[first] = (last, rebuilt)
            edits.append(
                {
                    "kind": kind,
                    "line": first + 1,
                    "detail": detail,
                    "original_sentence": sentence,
                }
            )
            break
    if len(edits) < 2:
        return None
    out: list[str] = []
    skip_until = -1
    for index, line in enumerate(lines):
        if index <= skip_until:
            continue
        if index in replacements:
            skip_until, rebuilt = replacements[index]
            out.append(rebuilt)
        else:
            out.append(line)
    edits.sort(key=lambda e: e["line"])
    new_text = "\n".join(out)
    doc = _derived_doc(
        parent,
        "rewrite-pair",
        new_text,
        {
            "type": "derived",
            "generator": f"plant-edits/v{GENERATOR_VERSION}",
            "seed": f"{SEED}|rewrite|{parent['id']}",
            "parents": [parent["id"]],
            "original_sha256": parent["sha256"],
            "edits": edits,
        },
    )
    return doc, new_text


def twin_slots(
    parents: list[dict[str, Any]], read: Callable[[dict[str, Any]], str]
) -> list[dict[str, Any]]:
    out = []
    for parent in parents:
        outline_hash = lib.sha256_text(
            outline_for(read(parent), parent["genre"], parent["format"])
        )
        for family in TWIN_FAMILIES:
            out.append(
                {
                    "id": f"twin.{family}.{parent['id']}",
                    "genre": parent["genre"],
                    "origin": "model-twin",
                    "format": parent["format"],
                    "license": "LicenseRef-model-output",
                    "date": None,
                    "status": "pending",
                    "source": {
                        "type": "model-output",
                        "family": family,
                        "outline_of": parent["id"],
                        "outline_sha256": outline_hash,
                    },
                    "sha256": None,
                    "committed": False,
                }
            )
    return out


def generate_all(
    manifest: dict[str, Any],
    bank: dict[str, Any],
    read: Callable[[dict[str, Any]], str],
) -> tuple[list[tuple[dict, str]], list[dict[str, Any]]]:
    """Return (derived documents with text, twin slots)."""
    parents = eligible_parents(manifest, read)
    pick = _rng("pick").sample(
        parents, min(len(parents), SEEDED_PARENTS + REWRITE_PARENTS)
    )
    seeded_parents, rewrite_parents = pick[:SEEDED_PARENTS], pick[SEEDED_PARENTS:]
    outputs: list[tuple[dict, str]] = []
    seeded_sorted = sorted(seeded_parents, key=lambda d: d["id"])
    for parent in seeded_sorted:
        pair = seed_defects(parent, read(parent), bank)
        if pair:
            outputs.extend(pair)
    variants = seeded_variants(seeded_sorted, list(outputs), bank, read)
    for parent in sorted(rewrite_parents, key=lambda d: d["id"]):
        rewrite = plant_edits(parent, read(parent))
        if rewrite:
            outputs.append(rewrite)
    outputs.extend(variants)
    return outputs, twin_slots(pick_twin_parents(manifest, parents, read), read)


def has_anchor(parent: dict[str, Any], read: Callable[[dict[str, Any]], str]) -> bool:
    """Whether the parent's outline names a topic anchor a twin can share."""
    return bool(outline_anchors(read(parent), parent["genre"], parent["format"]))


def pick_twin_parents(
    manifest: dict[str, Any],
    parents: list[dict[str, Any]],
    read: Callable[[dict[str, Any]], str],
) -> list[dict[str, Any]]:
    """Up to `TWIN_PER_GENRE` committed human parents for each of `TWIN_GENRES`.

    The v1 draw comes first and is kept whole, so its slot ids do not change.
    Each genre is then filled to `TWIN_PER_GENRE` from a seeded order: a draw
    seeded with the genre and `TWIN_GENERATOR_VERSION`, then the remaining
    candidates in a second seeded shuffle. A candidate whose outline has no
    topic anchor is skipped for the next in that order. A genre with too few
    candidates gets every one that has an anchor.
    """
    legacy = [p for p in parents if p["format"] == "markdown"]
    chosen = _rng("twins").sample(legacy, min(len(legacy), TWIN_PARENTS))
    taken = {p["id"] for p in chosen}
    for genre in TWIN_GENRES:
        have = sum(1 for p in chosen if p["genre"] == genre)
        candidates = [
            d
            for d in sorted(manifest["documents"], key=lambda d: d["id"])
            if d["origin"] == "human"
            and d["committed"]
            and d["genre"] == genre
            and d["format"] not in TWIN_EXCLUDED_FORMATS
            and d["words"] <= TWIN_MAX_WORDS
            and d["id"] not in taken
        ]
        need = max(0, TWIN_PER_GENRE - have)
        rng = _twin_rng(genre)
        first = rng.sample(candidates, min(need, len(candidates)))
        rest = [c for c in candidates if c not in first]
        order = first + rng.sample(rest, len(rest))
        chosen += [c for c in order if has_anchor(c, read)][:need]
    return sorted(chosen, key=lambda d: d["id"])


def committed_reader(doc: dict[str, Any]) -> str:
    return lib.committed_file(doc).read_text(encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument(
        "--materialise", action="store_true", help="write texts to the cache"
    )
    parser.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("SLOPVAC_EVALS_CACHE", lib.DEFAULT_CACHE)),
    )
    args = parser.parse_args(argv)
    manifest = lib.load_manifest()
    bank = json.loads(BANK_PATH.read_text(encoding="utf-8"))
    outputs, slots = generate_all(manifest, bank, committed_reader)

    existing = {d["id"]: d for d in manifest["documents"] if d["origin"] == "model-twin"}
    slot_records = []
    for slot in slots:
        old = existing.get(slot["id"])
        same = old and old["source"]["outline_sha256"] == slot["source"]["outline_sha256"]
        slot_records.append(old if same else slot)
    manifest["documents"] = (
        [d for d in manifest["documents"] if d["origin"] not in DERIVED_ORIGINS]
        + [doc for doc, _ in outputs]
        + slot_records
    )
    manifest["derived"] = {
        "seed": SEED,
        "generator_version": GENERATOR_VERSION,
        "bank_sha256": bank_digest(bank),
        "twin_families": list(TWIN_FAMILIES),
        "twin_generator": f"twins/v{TWIN_GENERATOR_VERSION}",
        "seed_variant_generator": f"seed-variants/v{VARIANT_GENERATOR_VERSION}",
    }
    lib.dump_manifest(manifest)
    errors = lib.validate_manifest(manifest)
    for error in errors[:20]:
        print(error)
    if args.materialise:
        for doc, text in outputs:
            target = lib.cache_file(args.cache, doc["id"])
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(lib.normalise(text), encoding="utf-8")
    print(f"{len(outputs)} derived documents, {len(slot_records)} twin slots")
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
