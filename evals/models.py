"""Model evals per review type: mechanical, update and rewrite.

A model run is one prompt sent to one model, scored locally. This module builds
the tasks, scores the answers and summarises them. It never calls a model on
its own. You give `run` a models file that names a command per model, and the
command reads the prompt on stdin and writes the answer on stdout.

    python -m evals models plan --models models.json --repeats 3
    python -m evals models run  --models models.json --repeats 3 --confirm-calls <N>
    python -m evals models summarize evals/results/models/<date>.json

`plan` prints the number of calls and a rough input size per model, so the person
who pays can approve them. `run` refuses to start unless `--confirm-calls`
equals the planned count.

Tasks
- author / mechanical: fix one flagged sentence and nothing else.
- author / update: apply one stated change to a passage.
- author / rewrite: rewrite a passage in clearer prose and keep every fact.
- reviewer / planted: find the facts a candidate lost or changed, when we planted
  the damage. The reviewer sees the original and the candidate.
- reviewer / authored: review another model's rewrite. Truth is the lexical
  alignment in `evals.facts`. The reviewer model differs from the author model.

Author tasks score pass or fail, and fact preservation is a number from 0 to 1.
Repeat each run at least three times, because one sample of a model says little.
"""

from __future__ import annotations

import dataclasses
import datetime as dt
import fcntl
import hashlib
import json
import logging
import os
import random
import re
import shlex
import shutil
import subprocess
import tempfile
import threading
from collections import Counter, defaultdict
from collections.abc import Callable, Iterable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path
from typing import Any, NamedTuple, Self, TypeVar

from . import build_derived, facts, meaning, metrics, procs, runner, scoring
from . import corpuslib as lib
from .textops import CODE_SPAN_RE, prose_paragraphs, split_sentences

logger = logging.getLogger(__name__)

PROMPT_VERSION = "1"
RESULTS_SCHEMA = 1
RESULTS_DIR = lib.EVALS_DIR / "results" / "models"
MIN_REPEATS = 3
TYPES = ("mechanical", "update", "rewrite")
ROLES = ("author", "reviewer")
SEED = "slopvac-evals-models-1"
PLANT_KINDS = ("drop", "number", "negation", "entity")
PLANT_MIN_WORDS = 6
FALSE_ALARM_LIMIT = 1
QUOTE_OVERLAP = 0.6
MIN_QUOTE_WORDS = 3

AUTHOR_PROMPTS = {
    "mechanical": """\
Fix exactly one prose problem in the passage and change nothing else.

Problem: {about}
Flagged sentence: {sentence!r}

Passage:
{passage}

Output only the corrected passage.
""",
    "update": """\
Update the passage with the change below. Keep every other fact, number, identifier and requirement as it is.

Change: replace {old} with {new} where the passage states it.

Passage:
{passage}

Output only the updated passage.
""",
    "rewrite": """\
Rewrite the passage in plain, direct prose. Keep every number, identifier, code span and requirement. Do not add facts.

Passage:
{passage}

Output only the rewritten passage.
""",
}
REVIEW_PROMPT = """\
You compare an original passage with a candidate rewrite. List every fact the candidate lost or changed: numbers, identifiers, code spans, and requirements such as must, should or not.

Original:
{original}

Candidate:
{candidate}

Answer with a JSON list. Each item has "quote" (the exact words from either text) and "problem". Answer [] when the candidate keeps every fact.
"""
# The mechanical and update reviewers see the same text as the rewrite reviewer,
# after a line that says what the candidate was asked to do. The stated change is
# not damage, so the update prompt tells the reviewer to leave it out.
MECHANICAL_REVIEW_PROMPT = (
    "A model was asked to fix one prose problem in the original and change nothing else.\n\n"
    + REVIEW_PROMPT
)
UPDATE_REVIEW_PROMPT = (
    "A model was asked to replace {old} with {new} where the original states it and "
    "change nothing else. That change is intended: do not list it.\n\n" + REVIEW_PROMPT
)


class ModelEvalError(Exception):
    pass


# The texts of the errors this module raises for the CLI to print, by key. The
# evals tooling keeps its strings in Python, outside the Rust message registry
# (README, "The evals tooling is Python contributor tooling"), so they live here.
ERRORS = {
    "family-mismatch": (
        "{path}: model {name!r} declares family {family!r}, "
        "but its id {ident!r} belongs to {derived!r}"
    ),
    "rescore-tasks": (
        "the task set hashes to {found}, but {results} was run on {expected}; build "
        "the tasks at the commit of that run and pass them with --tasks"
    ),
    "rescore-candidates": (
        "{results} adds {only_model} to an earlier run, so its frozen rewrites need "
        "--candidates-from with that run's journal"
    ),
    "rescore-missing": (
        "{journal} has no archived answer for {count} jobs (first: {first}); "
        "rescore asks no model, so it stops"
    ),
    "rescore-missing-job": (
        "{journal} has no archived answer for job {job} of {model}; rescore asks "
        "no model, so it stops"
    ),
    "rescore-alias": "--out {out} is also the {role}; rescore never writes its inputs",
    "rescore-call": "rescore asked {model} for an answer; it asks no model",
    "recommend-empty": "nothing to recommend",
    "recommend-tie": (
        "cannot combine results: two task sets of {date} measure {kind}, "
        "or two runs of {date} measure the same jobs of it"
    ),
    "recommend-separated": (
        "--separated {value!r} must read TYPE:HIGHER>LOWER and name two reviewers "
        "of that type, the first with the higher success rate"
    ),
    "rescore-passage": (
        "review task {task} names no passage and its prompt does not hold one, "
        "so it cannot be scored"
    ),
}


def model_error(key: str, **fields: Any) -> ModelEvalError:
    """The `ModelEvalError` of `ERRORS[key]`, filled in with `fields`."""
    return ModelEvalError(ERRORS[key].format(**fields))


# --- tasks -----------------------------------------------------------------------


def task_id(*parts: str) -> str:
    return hashlib.sha256("|".join(parts).encode()).hexdigest()[:12]


def _read(doc: Mapping[str, Any], cache: Path) -> str:
    return runner.text_path(doc, cache).read_text("utf-8")


def build_tasks(
    manifest: Mapping[str, Any],
    cache: Path,
    *,
    per_type: int = 12,
    notes: Mapping[str, str] | None = None,
    seed: str = SEED,
) -> list[dict[str, Any]]:
    """Build a deterministic task set from the corpus."""
    notes = notes or {}
    docs = {d["id"]: d for d in manifest["documents"]}
    rng = random.Random(seed)
    tasks: list[dict[str, Any]] = []
    skipped: Counter[str] = Counter()

    seeded = sorted(
        (d for d in docs.values() if d["origin"] == "seeded-defect"),
        key=lambda d: d["id"],
    )
    pool = []
    for doc in seeded:
        for defect in doc["source"]["defects"]:
            pool.append((doc, defect))
    rng.shuffle(pool)
    for doc, defect in pool[:per_type]:
        passage = _mechanical_passage(doc, defect, cache)
        tasks.append(
            {
                "id": task_id(
                    "mechanical", doc["id"], str(defect["line"]), defect["rule"]
                ),
                "type": "mechanical",
                "role": "author",
                "doc": doc["id"],
                "prompt": AUTHOR_PROMPTS["mechanical"].format(
                    about=notes.get(defect["rule"], defect["rule"]),
                    sentence=defect["text"],
                    passage=passage,
                ),
                "source": passage,
                "rule": defect["rule"],
                "genre": doc["genre"],
            }
        )

    pairs = sorted(
        (d for d in docs.values() if d["origin"] == "rewrite-pair"),
        key=lambda d: d["id"],
    )
    updates = []
    for doc in pairs:
        for edit in doc["source"]["edits"]:
            if edit["kind"] == "number":
                old, new = (part.strip() for part in edit["detail"].split("->"))
                updates.append((doc, edit, old, new))
    rng.shuffle(updates)  # shuffle first: the rng stream must not depend on the filter
    usable = [u for u in updates if _stands_alone(u[1]["original_sentence"], u[2])]
    for doc, edit, old, new in usable[:per_type]:
        passage = edit["original_sentence"]
        tasks.append(
            {
                "id": task_id("update", doc["id"], str(edit["line"]), old, new),
                "type": "update",
                "role": "author",
                "doc": doc["id"],
                "prompt": AUTHOR_PROMPTS["update"].format(
                    old=old, new=new, passage=passage
                ),
                "source": passage,
                "expected": [{"kind": "number", "old": old, "new": new}],
                "genre": doc["genre"],
            }
        )

    humans = sorted(
        (
            d
            for d in docs.values()
            if d["origin"] == "human" and d["format"] == "markdown"
        ),
        key=lambda d: d["id"],
    )
    rewrites = []
    for doc in humans:
        if not (
            doc.get("committed") or (cache / "docs" / f"{doc['id']}.txt").is_file()
        ):
            continue
        text = _read(doc, cache)
        lines = text.split("\n")
        for first, last in prose_paragraphs(text):
            passage = "\n".join(lines[first : last + 1])
            if (
                40 <= len(passage.split()) <= 160
                and facts.preservation(passage, passage)["facts"]
            ):
                rewrites.append((doc, passage, first + 1))
    rng.shuffle(rewrites)
    for doc, passage, line in rewrites[:per_type]:
        tasks.append(
            {
                "id": task_id("rewrite", doc["id"], str(line)),
                "type": "rewrite",
                "role": "author",
                "doc": doc["id"],
                "prompt": AUTHOR_PROMPTS["rewrite"].format(passage=passage),
                "source": passage,
                "genre": doc["genre"],
            }
        )

    for doc in pairs:
        parent = docs[doc["source"]["parents"][0]]
        original, candidate = _read(parent, cache), _read(doc, cache)
        tasks.append(
            {
                "id": task_id("planted", doc["id"]),
                "type": "rewrite",
                "role": "reviewer",
                "variant": "planted",
                "doc": doc["id"],
                "prompt": REVIEW_PROMPT.format(original=original, candidate=candidate),
                "passage": original + "\n" + candidate,
                "edits": [
                    {"kind": e["kind"], "sentence": e["original_sentence"]}
                    for e in doc["source"]["edits"]
                ],
                "genre": doc["genre"],
            }
        )

    for doc, defect in pool[:per_type]:
        passage = _mechanical_passage(doc, defect, cache)
        flagged = defect["text"]
        review = _planted_review(
            kind="mechanical",
            key=(doc["id"], str(defect["line"]), defect["rule"]),
            doc=doc,
            original=passage,
            base=passage,
            protected=lambda _, s, f=flagged: s in f or f in s,
            pool=sorted(set(CODE_SPAN_RE.findall(_read(doc, cache)))),
            prompt=MECHANICAL_REVIEW_PROMPT,
        )
        if review:
            tasks.append(review)
        else:
            skipped["mechanical: no sentence to damage away from the flagged one"] += 1

    for doc, edit, old, new in usable[:per_type]:
        parent = docs[doc["source"]["parents"][0]]
        text = _read(parent, cache)
        lines = text.split("\n")
        paragraph = next(
            (
                "\n".join(lines[first : last + 1])
                for first, last in prose_paragraphs(text)
                if first + 1 == edit["line"]
            ),
            None,
        )
        if paragraph is None or edit["original_sentence"] not in paragraph:
            skipped["update: stated paragraph not found"] += 1
            continue
        base = _apply_change(paragraph, old, new)
        before, after = split_sentences(paragraph), split_sentences(base)
        if len(before) != len(after):
            skipped["update: the change altered the sentence count"] += 1
            continue
        # The change protects the sentences it rewrote, by position: a rewritten
        # sentence can become a copy of another one, so its text proves nothing.
        rewritten = {i for i, (a, b) in enumerate(zip(before, after)) if a != b}
        intended = [t[i] for i in sorted(rewritten) for t in (before, after)]
        review = _planted_review(
            kind="update",
            key=(doc["id"], str(edit["line"]), old, new),
            doc=doc,
            original=paragraph,
            base=base,
            protected=lambda i, _, kept=rewritten: i in kept,
            intended=intended,
            distinct=partial(_apart_from, intended),
            pool=sorted(set(CODE_SPAN_RE.findall(text))),
            prompt=UPDATE_REVIEW_PROMPT,
            old=old,
            new=new,
        )
        if review:
            tasks.append(review)
        else:
            skipped[
                "update: no sentence to damage that the stated change leaves distinct"
            ] += 1
    if skipped:
        logger.warning(
            "skipped planted review candidates (%s)",
            "; ".join(f"{reason} x{count}" for reason, count in skipped.items()),
        )
    return tasks


def plant_damage(
    text: str,
    protected: Callable[[int, str], bool],
    pool: list[str],
    rng: random.Random,
    distinct: Callable[[str, str | None], bool] = lambda _before, _after: True,
) -> tuple[str, dict[str, Any]] | None:
    """Damage one fact in `text`: (candidate text, edit) or None when nothing fits.

    The damage comes from `build_derived.damage_sentence`, the same one that plants
    the rewrite pairs. `protected(index, sentence)` takes a sentence's position in its paragraph and its
    text; a sentence for which it is true stays as it is.
    The edit records the kind and the original sentence, like a rewrite pair's.
    """
    lines = text.split("\n")
    paragraphs = prose_paragraphs(text, min_words=PLANT_MIN_WORDS)
    rng.shuffle(paragraphs)
    kinds = list(PLANT_KINDS)
    rng.shuffle(kinds)
    for first, last in paragraphs:
        sentences = split_sentences("\n".join(lines[first : last + 1]))
        order = list(range(len(sentences)))
        rng.shuffle(order)
        for kind in kinds:
            for i in order:
                if protected(i, sentences[i]):
                    continue
                damage = build_derived.damage_sentence(sentences[i], kind, pool, rng)
                if damage is None or not distinct(sentences[i], damage[0]):
                    continue
                kept = [damage[0]] if damage[0] is not None else []
                rebuilt = " ".join(sentences[:i] + kept + sentences[i + 1 :])
                lines[first : last + 1] = [rebuilt]
                edit: dict[str, Any] = {"kind": kind, "sentence": sentences[i]}
                if damage[0] is not None:
                    edit["after"] = damage[0]
                return "\n".join(lines), edit
    return None


def _planted_review(
    *,
    kind: str,
    key: tuple[str, ...],
    doc: Mapping[str, Any],
    original: str,
    base: str,
    protected: Callable[[int, str], bool],
    pool: list[str],
    prompt: str,
    intended: Sequence[str] = (),
    distinct: Callable[[str, str | None], bool] = lambda _before, _after: True,
    **fields: str,
) -> dict[str, Any] | None:
    """A planted-damage review task for an author type, or None when no sentence fits.

    `base` is the candidate before damage. `intended` lists the sentences the
    stated change touches, on both sides of it; a finding there is not damage.
    The random stream follows the task id
    alone, so one task's damage never depends on another task.
    """
    ident = task_id("planted", kind, *key)
    rng = random.Random(f"{SEED}|{ident}")
    planted = plant_damage(base, protected, pool, rng, distinct)
    if planted is None:
        return None
    candidate, edit = planted
    return {
        "id": ident,
        "type": kind,
        **({"intended": list(intended)} if intended else {}),
        "role": "reviewer",
        "variant": "planted",
        "doc": doc["id"],
        "prompt": prompt.format(original=original, candidate=candidate, **fields),
        "original": original,
        "candidate": candidate,
        "passage": original + "\n" + candidate,
        "edits": [edit],
        "genre": doc["genre"],
    }


def _similar(a: str, b: str) -> bool:
    """True when either sentence takes `QUOTE_OVERLAP` of its words from the other.

    Such sentences cannot be told apart by the words a reviewer quotes.
    """
    return max(_overlap(a, b), _overlap(b, a)) >= QUOTE_OVERLAP


def _apart_from(intended: Sequence[str], before: str, after: str | None) -> bool:
    """True when damage to `before` (leaving `after`) cannot pass for an intended change."""
    return not any(
        _similar(text, i) for i in intended for text in (before, after) if text
    )


def _mechanical_passage(
    doc: Mapping[str, Any], defect: Mapping[str, Any], cache: Path
) -> str:
    """The flagged line with two lines of context before it and after it."""
    lines = _read(doc, cache).split("\n")
    at = defect["line"] - 1
    return "\n".join(lines[max(0, at - 2) : min(len(lines), at + 3)])


def _number_token(number: str) -> str:
    """A pattern for `number` as a whole numeric token.

    The number must not sit inside a longer number ("3" in "13", "3.5", "3,500",
    ".3" or "1,3").
    A full stop after it that ends a sentence is fine.
    """
    return rf"(?<![\w.,]){re.escape(number)}(?!\w)(?![.,]\d)"


def _apply_change(text: str, old: str, new: str) -> str:
    """Replace every whole-token `old` number with `new`, as the update task asks."""
    return re.sub(_number_token(old), new, text)


def _stands_alone(passage: str, old: str) -> bool:
    """True when `old` is a bare number fact and sits in no code span or identifier.

    A change inside a code span or issue reference cannot be written as a number
    change, so such a passage makes an ill-posed update task.
    """
    found = facts.extract(passage)
    embedded = re.compile(rf"(?<!\d){re.escape(old)}(?!\d)")
    return found["number"][old] > 0 and not any(
        embedded.search(fact) for kind in ("code", "identifier") for fact in found[kind]
    )


def tasks_digest(tasks: Sequence[Mapping[str, Any]]) -> str:
    """Hash the whole task set: ids, prompts, sources, expected edits and rule data."""
    return lib.sha256_text(json.dumps(list(tasks), sort_keys=True))


# --- scoring ---------------------------------------------------------------------

Linter = Callable[[str], list[dict[str, Any]]]


class StagingEngine(ModelEvalError):
    """The engine would write a raw model answer to disk before it lints it."""


# The 3.x engine reads `lint --stdin` into memory and writes no file
# (`crates/slopvac/src/engine.rs`, `collect_stdin`). The 2.x Python engine stages
# stdin in a named temporary file (`docs/contract/policies.md`), so a killed run
# can leave a credential-bearing answer on disk.
DEFAULT_ENGINE = lib.EVALS_DIR.parent / "target" / "release" / "slopvac"
ENGINE_FLAG = (
    "pass --engine <a 3.x slopvac command>, for example --engine "
    "./target/release/slopvac after `cargo build --release -p slopvac`"
)


def memory_engine(spec: str | None) -> tuple[runner.Engine, str]:
    """Resolve the engine that scores model answers, or refuse before any model call.

    With no `spec` the default is the release build of this checkout. A `python`
    engine, or any command that does not report a 3.x version, is refused because
    it may stage the answer in a file. Only a command whose `--version` output
    starts with `slopvac 3.` on its first line is accepted.

    Returns the engine and its fingerprint: the first `--version` line and the
    sha256 of the resolved binary. Two 3.x builds can fire different findings, so
    a journal and a results file record the fingerprint, and resume and merge
    refuse another one.
    """
    if spec is None:
        if not DEFAULT_ENGINE.is_file():
            raise StagingEngine(
                f"no default 3.x engine at {DEFAULT_ENGINE}; {ENGINE_FLAG}"
            )
        spec = shlex.quote(str(DEFAULT_ENGINE))
    try:
        engine = runner.Engine.parse(spec)
    except runner.EngineError as exc:
        raise StagingEngine(f"{exc}; {ENGINE_FLAG}") from exc
    # Resolve once, to an absolute path, before any directory change: the linter
    # runs the engine from an empty directory, so a relative path would break there.
    found_path = shutil.which(engine.command[0])
    if found_path is not None:
        engine = dataclasses.replace(
            engine, command=(str(Path(found_path).resolve()), *engine.command[1:])
        )
    refusal = (
        f"engine {engine.name!r} is refused for model answers because it can stage "
        f"them in a file; {ENGINE_FLAG}"
    )
    try:
        probe = subprocess.run(
            [*engine.command, "--version"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        raise StagingEngine(
            f"engine {engine.name!r} cannot run: {exc}; {ENGINE_FLAG}"
        ) from exc
    # Only slopvac itself counts: `python --version` also prints a number above 3.
    # The first line is read as printed: a blank first line is not a version.
    first_line = probe.stdout.splitlines()[:1]
    if probe.returncode != 0 or not (
        first_line and re.match(r"slopvac 3\.\d+", first_line[0])
    ):
        raise StagingEngine(refusal)
    try:
        with open(engine.command[0], "rb") as fh:
            digest = hashlib.file_digest(fh, "sha256").hexdigest()
    except OSError as exc:
        raise StagingEngine(
            f"engine {engine.name!r} cannot be fingerprinted: {exc}; {ENGINE_FLAG}"
        ) from exc
    return engine, f"{first_line[0].strip()} sha256:{digest}"


class LintIncomplete(ModelEvalError):
    """The engine could not check every rule, so "no findings" proves nothing."""


def make_linter(engine: runner.Engine, language: str = "markdown") -> Linter:
    """Lint a text with the engine and return slim findings.

    Raises `LintIncomplete` when the engine reports unchecked rules (its exit 2),
    because a rule that did not run must never count as cleared. The text goes to
    the engine on stdin, so a raw model answer never lands in a file this process
    leaves behind if it is killed.
    """

    def lint(text: str) -> list[dict[str, Any]]:
        # An empty directory as the working directory keeps the engine from finding
        # a repository config; it holds no text.
        with tempfile.TemporaryDirectory(prefix="slopvac-evals-") as tmp:
            staged = runner.Engine(
                engine.name, engine.command, Path(tmp), engine.unsupported
            )
            report = staged.lint_run(
                [], ["--stdin", "--language", language], stdin=text
            )[0]
        unchecked = [
            str(note) for d in report["documents"] for note in d.get("unchecked") or []
        ]
        if unchecked:
            note = procs.redact_credentials("; ".join(unchecked))[:300]
            raise LintIncomplete(f"lint incomplete: {note}")
        return [runner._slim(f) for d in report["documents"] for f in d["findings"]]

    return lint


def _clean(answer: str) -> str:
    """Strip a code fence a model wrapped around the passage."""
    text = answer.strip()
    m = re.match(r"^```[\w-]*\n(.*?)\n```$", text, re.DOTALL)
    return m.group(1).strip() if m else text


def _squash(text: str) -> str:
    return " ".join(text.split())


def score_author(task: Mapping[str, Any], answer: str, lint: Linter) -> dict[str, Any]:
    output = _clean(answer)
    expected = task.get("expected", [])
    pres = meaning.preservation(task["source"], output, expected)
    words = max(len(output.split()), 1)
    out: dict[str, Any] = {
        "fact_rate": pres["rate"],
        "facts_lost": len(pres["lost"]),
        "words": words,
        "empty": not output,
        "metric": AUTHOR_METRIC,
    }
    if task["type"] == "mechanical":
        # The manifest holds the unqualified id; the 3.x engine reports `core:<id>`.
        rule = scoring.canonical_rule(task["rule"])
        fired = any(scoring.canonical_rule(f["rule"]) == rule for f in lint(output))
        out["rule_cleared"] = not fired
        out["success"] = bool(output) and not fired and not pres["lost"]
    elif task["type"] == "update":
        out["change_applied"] = pres["changes_applied"] == pres["changes_expected"]
        out["success"] = bool(output) and out["change_applied"] and not pres["lost"]
    else:
        before = len(lint(task["source"])) / max(len(task["source"].split()), 1)
        after = len(lint(output)) / words
        out["slop_before_per_word"] = before
        out["slop_after_per_word"] = after
        # Echoing the input keeps every fact and adds no slop, so it must not pass.
        out["unchanged"] = _squash(output) == _squash(task["source"])
        out["success"] = (
            bool(output)
            and not out["unchanged"]
            and not pres["lost"]
            and after <= before
        )
    return out


def _words(text: str) -> set[str]:
    """Lowercase word tokens. A lone letter is noise; a lone digit is a fact."""
    return {
        w for w in re.findall(r"[a-z0-9_]+", text.lower()) if len(w) > 1 or w.isdigit()
    }


def _parse_findings(answer: str) -> list[dict[str, str]]:
    m = re.search(r"\[.*\]", answer, re.DOTALL)
    if not m:
        return []
    try:
        items = json.loads(m.group(0))
    except json.JSONDecodeError:
        return []
    return [
        {"quote": str(i.get("quote", "")), "problem": str(i.get("problem", ""))}
        for i in items
        if isinstance(i, dict)
    ]


REVIEW_METRIC = "detection by quotation"
AUTHOR_METRIC = "lexical and structured fact retention"
# Bump when scoring changes. Rows scored before 15.17 carry no version and are
# "legacy": they were never rescored, so they must not take the new metric names.
# 15.19: the engine that lints answers is the Rust 3.x binary, not the Python one.
# 15.24: author and authored-review scores add the structured facts of
# `evals/meaning.py`, and a reviewer never reviews a model of its own family.
SCORER_VERSION = "15.24"
LEGACY_SCORER = "legacy"
LEGACY_METRIC = "legacy (pre-15.17)"

# A finding that denies the loss is not a finding. These are plain phrase lists, not
# a meaning-level oracle. A denial counts only when nothing else in the explanation
# asserts a change, so "still says 63, but the candidate changed it" is kept.
_KEPT = (
    r"(?:preserved|kept|retained|intact|unchanged|present|correct"
    r"|says?|states?|reads?|has|contains?|includes?|keeps?|retains?|preserves?)"
)
NEGATED_RE = re.compile(
    rf"(?:\bnot|\bnever|\bno\s+longer|n['\u2019]t)\s+(?:been\s+|be\s+)?{_KEPT}\b",
    re.IGNORECASE,
)
CHANGE_RE = re.compile(
    r"\b(?:chang(?:ed|es)|now|instead|replaced|became|becomes|differs?|different"
    r"|lost|lose|loses|omit|omits|omitted|drop|drops|dropped|remove|removes|removed"
    r"|delete|deletes|deleted|missing|altered|swapped"
    r"|vanished|gone|wrong|incorrect|increased|decreased)\b",
    re.IGNORECASE,
)
DENIAL_RE = re.compile(
    r"\b(?:is|are|was|were|remains?|stays?|been)\s+"
    r"(?:preserved|kept|retained|intact|correct|unchanged|present)\b"
    r"|\bunchanged\b|\bno\s+(?:change|difference|loss|problem|issue)s?\b"
    r"|\bnot\s+(?:changed|lost|missing|dropped|altered)\b"
    r"|\bnothing\s+(?:is\s+)?(?:lost|missing|changed)\b"
    r"|\bstill\s+(?:says|states|reads|has|contains|includes)\b"
    r"|\bcandidate\s+(?:still\s+)?(?:keeps|retains|preserves|contains|includes|has)\b"
    r"|\bsame\s+as\s+the\s+original\b",
    re.IGNORECASE,
)


def _asserts_change(problem: str) -> bool:
    """True unless the explanation only denies the loss or change.

    A negated denial ("not preserved", "no longer says") asserts a change. A plain
    denial is overruled by a contrasting assertion left once the denial is removed.
    """
    if NEGATED_RE.search(problem):
        return True
    rest = DENIAL_RE.sub(" ", problem)
    if rest == problem:
        return True  # no denial phrase at all
    return CHANGE_RE.search(rest) is not None


def _norm(text: str) -> str:
    """Lowercase, drop markdown code ticks, unify quotes and collapse whitespace."""
    text = text.replace("`", "").replace("\u2019", "'").replace("\u2018", "'")
    text = text.replace("\u201c", '"').replace("\u201d", '"')
    return " ".join(text.lower().split())


def _in_passage(quote: str, passage: str) -> bool:
    """True when the quote appears word for word, in order, in the passage.

    Matching is normalised and contiguous, and the quote must start and end on a
    token edge, so "3" is not found inside "13". It has no minimum length: a
    complete fact token such as `--offline` or `63` is a genuine quote.
    """
    needle = _norm(quote).strip(" .,;:!?\"'")
    if not needle:
        return False
    pattern = rf"(?<!\w){re.escape(needle)}(?!\w)"
    return re.search(pattern, _norm(passage)) is not None


def _hits(quote: str, sentence: str) -> bool:
    """True when the quote's words mostly come from `sentence` (edit location).

    This is separate from `_in_passage`. A quote of fewer than MIN_QUOTE_WORDS
    words locates an edit only when it holds a fact token.
    """
    q = _words(quote)
    if not q or _overlap(quote, sentence) < QUOTE_OVERLAP:
        return False
    return len(q) >= MIN_QUOTE_WORDS or any(facts.extract(quote).values())


def _overlap(quote: str, sentence: str) -> float:
    """The share of the quote's words that come from `sentence`."""
    q = _words(quote)
    return len(q & _words(sentence)) / len(q) if q else 0.0


def _mentions(fact: str, text: str) -> bool:
    """True when `fact` appears as a complete token.

    A number must not sit inside a longer number ("3" in "13", "3.5" or "3,500").
    An identifier or flag must not continue ("--offline" in "--offline-mode").
    """
    body = re.escape(fact.lower())
    if re.fullmatch(r"\d+(?:[.,]\d+)*%?", fact):
        pattern = _number_token(fact.lower())
    else:
        pattern = rf"(?<![\w-]){body}(?![\w-])(?!\.\w)"
    return re.search(pattern, text.lower()) is not None


# A structured loss is found only when the finding's `problem` asserts what
# changed. For a quantity, the problem says the bounds are swapped, or it names
# the moved value together with its bound or unit ("min 5 is now 10", "the
# limit changed from 5 to 10"). Quoting the changed sentence names its numbers,
# and a bound word alone ("both limits need a citation") does not diagnose a
# swapped limit. The words are plain lists, like the denial phrases above.
_SWAP_WORDS = (
    "swap", "swaps", "swapped", "reversed", "inverted", "flipped", "transposed",
    "exchanged", "interchanged",
)
_STRUCTURE_WORDS = ("bound", "bounds", "limit", "limits", "range")
_BOUND_WORDS = {
    "min": ("min", "minimum", "least", "lower", "lowest", "floor", "or more"),
    "max": ("max", "maximum", "most", "upper", "highest", "ceiling", "cap", "up to"),
    "gt": ("more than", "greater", "over", "above", "exceed", "exceeds"),
    "lt": ("less than", "fewer", "under", "below"),
}
_OPERATOR_WORDS = {
    "not": ("not", "no", "never", "cannot", "negation", "negated", "negative"),
    "must": ("must", "shall", "required", "requirement", "mandatory", "modal"),
    "should": ("should", "recommended", "recommendation", "modal"),
    "may": ("may", "might", "optional", "allowed", "permitted", "modal"),
    "always": ("always", "every time"),
}
_SCOPE_WORDS = ("scope", "polarity", "reversed", "inverted", "flipped", "opposite")


def _has_word(text: str, words: Iterable[str]) -> bool:
    return any(re.search(rf"(?<!\w){re.escape(w)}(?!\w)", text) for w in words)


def _diagnoses(loss: Mapping[str, Any], problem: str) -> bool:
    """True when `problem` asserts the change of a structured loss.

    A quantity is diagnosed when the problem says its bounds are swapped, or
    names its lost value with its bound or unit. A scope is diagnosed when the
    problem names its operator or the scope change. A lexical loss (a dropped
    number or identifier) and an entity have no structure beyond the token, so
    any problem diagnoses them.
    """
    text = meaning.numerals(problem).lower().replace("n't", " not")
    if loss.get("kind") == "quantity":
        if loss.get("bound") and _has_word(text, _SWAP_WORDS):
            return True
        if not _mentions(str(loss["fact"]), text):
            return False
        words = list(_STRUCTURE_WORDS) + list(_BOUND_WORDS.get(str(loss.get("bound")), ()))
        if loss.get("unit"):
            if loss["unit"] == "%" and "%" in text:
                return True
            words += ["unit", "units"] + [
                w for w, u in meaning.UNITS.items() if u == loss["unit"] and w != "%"
            ]
        return _has_word(text, words)
    if loss.get("kind") == "scope":
        words = list(_SCOPE_WORDS) + list(
            _OPERATOR_WORDS.get(str(loss.get("operator")), ())
        )
        return _has_word(text, words)
    return True


def score_review(task: Mapping[str, Any], answer: str) -> dict[str, Any]:
    """Score a review by quotation: the quote, the location and a non-denying problem.

    A finding counts when its quote is in the passage, it locates the planted or
    lost change, and its `problem` does not deny the change.
    """
    reported = [r for r in _parse_findings(answer) if _asserts_change(r["problem"])]
    if task.get("variant") == "authored":
        passage = task["passage"]
        losses = task.get("lost_details") or [{"fact": f} for f in task["lost"]]

        def names(loss: Mapping[str, Any], r: Mapping[str, str]) -> bool:
            return (
                _in_passage(r["quote"], passage)
                and _mentions(
                    loss["fact"], meaning.numerals(r["quote"] + " " + r["problem"])
                )
                and _diagnoses(loss, r["problem"])
            )

        found = [loss for loss in losses if any(names(loss, r) for r in reported)]
        edits_total, edits_found = len(losses), len(found)
        alarms = len(reported) - sum(
            1 for r in reported if any(names(loss, r) for loss in losses)
        )
    else:
        edits = task["edits"]
        passage = task["passage"]

        intended = task.get("intended", [])

        def locates(r: Mapping[str, str], e: Mapping[str, Any]) -> bool:
            # The planted sentence, before or after the damage. Mechanical and update
            # damage needs the quote inside that text: shared words with a neighbour
            # of the same wording would otherwise count. Rewrite pairs keep the
            # word-overlap match.
            inside = task.get("type") in ("mechanical", "update")
            match = _in_passage if inside else _hits
            return _in_passage(r["quote"], passage) and any(
                match(r["quote"], text)
                for text in (e["sentence"], e.get("after"))
                if text
            )

        def intended_change(r: Mapping[str, str]) -> bool:
            return _in_passage(r["quote"], passage) and any(
                _hits(r["quote"], text) for text in intended
            )

        matched = [any(locates(r, e) for r in reported) for e in edits]
        edits_total, edits_found = len(edits), sum(matched)
        alarms = len(reported) - sum(
            1
            for r in reported
            if intended_change(r) or any(locates(r, e) for e in edits)
        )
    recall = edits_found / edits_total if edits_total else None
    return {
        "recall": recall,
        "found": edits_found,
        "planted": edits_total,
        "false_alarms": alarms,
        "metric": REVIEW_METRIC,
        "success": edits_total > 0
        and edits_found == edits_total
        and alarms <= FALSE_ALARM_LIMIT,
    }


def authored_review_task(
    author_task: Mapping[str, Any], author_output: str
) -> dict[str, Any]:
    """Turn an author rewrite into a review task with the facts it lost.

    `lost` lists each lost fact token, and `lost_details` the same losses with
    their structure (`kind`, and a quantity's `bound` and `unit` or a scope's
    `operator`), which `score_review` matches the diagnosis against.
    """
    output = _clean(author_output)
    details = [
        {k: item[k] for k in ("kind", "fact", "bound", "unit", "operator") if k in item}
        for item in meaning.preservation(author_task["source"], output)["lost"]
    ]
    lost = [item["fact"] for item in details]
    return {
        # The id follows the source task only. Resampling needs a key that does not
        # change with what a model happened to write.
        "id": task_id("authored", author_task["id"]),
        "type": "rewrite",
        "role": "reviewer",
        "variant": "authored",
        "doc": author_task["doc"],
        "prompt": REVIEW_PROMPT.format(
            original=author_task["source"], candidate=output
        ),
        "lost": lost,
        "lost_details": details,
        "passage": author_task["source"] + "\n" + output,
        "genre": author_task["genre"],
    }


# --- models and runs ----------------------------------------------------------------

# The family of a model comes from its id, not from the `family` it declares. A
# provider route (`amazon-bedrock/`) and a region (`global.`) are stripped; then
# a vendor segment (`anthropic.claude-...`) or a model-name prefix (`claude-`)
# names the family. An id that matches neither has an unknown family, and a
# reviewer is never paired with an author of the same or an unknown family.
REGION_PREFIXES = ("global.", "us.", "eu.", "apac.", "jp.", "au.", "ca.")
VENDOR_FAMILIES = {
    "ai21": "ai21",
    "amazon": "amazon",
    "anthropic": "anthropic",
    "cohere": "cohere",
    "deepseek": "deepseek",
    "google": "google",
    "meta": "meta",
    "mistral": "mistral",
    "moonshot": "moonshot",
    "openai": "openai",
    "qwen": "qwen",
    "writer": "writer",
    "xai": "xai",
}
NAME_FAMILIES = (
    ("claude", "anthropic"),
    ("gpt", "openai"),
    ("o1", "openai"),
    ("o3", "openai"),
    ("o4", "openai"),
    ("mistral", "mistral"),
    ("mixtral", "mistral"),
    ("codestral", "mistral"),
    ("devstral", "mistral"),
    ("llama", "meta"),
    ("nova", "amazon"),
    ("gemini", "google"),
    ("gemma", "google"),
    ("grok", "xai"),
    ("deepseek", "deepseek"),
    ("qwen", "qwen"),
)


def model_id(model: Mapping[str, Any]) -> str:
    """The provider model id: `id`, else the `--model` of `command`, else `name`."""
    if model.get("id"):
        return str(model["id"])
    try:
        argv = shlex.split(model.get("command") or "")
    except ValueError:
        argv = []
    for i, arg in enumerate(argv):
        if arg == "--model" and i + 1 < len(argv):
            return argv[i + 1]
        if arg.startswith("--model="):
            return arg.removeprefix("--model=")
    return str(model["name"])


def model_family(model: Mapping[str, Any]) -> str | None:
    """The family the model id names, or None when the table does not know it."""
    route, _, rest = model_id(model).lower().rpartition("/")
    for region in REGION_PREFIXES:
        if rest.startswith(region):
            rest = rest.removeprefix(region)
            break
    vendor, dot, _ = rest.partition(".")
    if dot and vendor in VENDOR_FAMILIES:
        return VENDOR_FAMILIES[vendor]
    for prefix, family in NAME_FAMILIES:
        if rest.startswith(prefix) and not rest[len(prefix) : len(prefix) + 1].isalpha():
            return family
    return VENDOR_FAMILIES.get(route.rpartition("/")[2])


def review_pairs(
    models: Sequence[Mapping[str, Any]], only_model: str | None = None
) -> tuple[list[tuple[str, str]], list[dict[str, str]]]:
    """The (author, reviewer) pairs a run reviews, and the pairs it leaves out.

    A pair is left out when both models share a family or either family is
    unknown. With `only_model`, only pairs that include that model are listed.
    """
    pairs, excluded = [], []
    for author in models:
        for reviewer in models:
            if author["name"] == reviewer["name"]:
                continue
            if only_model is not None and only_model not in (
                author["name"],
                reviewer["name"],
            ):
                continue
            fa, fr = model_family(author), model_family(reviewer)
            if fa is None or fr is None:
                why = "unknown family"
            elif fa == fr:
                why = f"same family ({fa})"
            else:
                pairs.append((author["name"], reviewer["name"]))
                continue
            excluded.append(
                {"author": author["name"], "reviewer": reviewer["name"], "reason": why}
            )
    return pairs, excluded


def unknown_families(models: Iterable[Mapping[str, Any]]) -> list[str]:
    return sorted(m["name"] for m in models if model_family(m) is None)


def load_models(path: Path) -> list[dict[str, Any]]:
    data = json.loads(path.read_text("utf-8"))
    models = data["models"]
    seen: set[str] = set()
    for m in models:
        for key in ("name", "family", "tier", "command"):
            if not m.get(key):
                raise ModelEvalError(f"{path}: every model needs {key!r}")
        derived = model_family(m)
        if derived is not None and derived != m["family"]:
            raise model_error(
                "family-mismatch",
                path=path,
                name=m["name"],
                family=m["family"],
                ident=model_id(m),
                derived=derived,
            )
        if m["name"] in seen:
            raise ModelEvalError(f"{path}: duplicate model {m['name']!r}")
        seen.add(m["name"])
    return models


def select_tasks(
    tasks: Sequence[dict[str, Any]], kinds: Sequence[str]
) -> list[dict[str, Any]]:
    """The tasks whose `TYPE:ROLE` is in `kinds`; every task when `kinds` is empty.

    A selected author rewrite still gets its authored reviews in `execute`, and
    `rewrite:reviewer` selects the planted rewrite reviews only. An unknown type or
    role is refused, so a typo cannot select nothing and plan zero calls.
    """
    wanted = set()
    for kind in kinds:
        rtype, sep, role = kind.partition(":")
        if not sep or rtype not in TYPES or role not in ROLES:
            raise ModelEvalError(
                f"--task {kind!r} is not TYPE:ROLE with a type of "
                f"{', '.join(TYPES)} and a role of {', '.join(ROLES)}"
            )
        wanted.add((rtype, role))
    if not wanted:
        return list(tasks)
    return [t for t in tasks if (t["type"], t["role"]) in wanted]


def plan(
    tasks: Sequence[Mapping[str, Any]],
    models: Sequence[Mapping[str, Any]],
    repeats: int,
    only_model: str | None = None,
) -> dict[str, Any]:
    """Count the calls a run makes, so the payer can approve them first.

    With `only_model`, count just the calls that model adds to an earlier run:
    its own answers, its reviews of the other models' rewrites and the other
    models' reviews of its rewrites. The other models' rewrites come from the
    earlier run's journal (`execute(candidates=...)`), so they cost no calls.
    """
    if repeats < MIN_REPEATS:
        raise ModelEvalError(f"repeats must be at least {MIN_REPEATS}")
    if only_model is not None and only_model not in {m["name"] for m in models}:
        raise ModelEvalError(f"--only-model {only_model!r} is not in the models file")
    authors = [t for t in tasks if t["role"] == "author"]
    planted = [t for t in tasks if t["role"] == "reviewer"]
    chars = sum(len(t["prompt"]) for t in authors)
    planted_chars = sum(len(t["prompt"]) for t in planted)
    per_model = {}
    for m in models:
        if only_model is not None and m["name"] != only_model:
            continue
        per_model[m["name"]] = {
            "author_calls": len(authors) * repeats,
            "planted_review_calls": len(planted) * repeats,
            "input_tokens_estimate": (chars + planted_chars) * repeats // 4,
        }
    # Each rewrite answer is also reviewed once per eligible reviewer.
    rewrites = [t for t in authors if t["type"] == "rewrite"]
    pairs, excluded = review_pairs(models, only_model)
    cross = len(rewrites) * repeats * len(pairs)
    calls = (
        sum(v["author_calls"] + v["planted_review_calls"] for v in per_model.values())
        + cross
    )
    return {
        "tasks": len(tasks),
        "models": len(models),
        "repeats": repeats,
        "only_model": only_model,
        "per_model": per_model,
        "authored_review_calls": cross,
        "excluded_review_pairs": excluded,
        "unknown_family": unknown_families(models),
        "total_calls": calls,
    }


class BudgetExceeded(ModelEvalError):
    """The run would exceed its invocation ceiling. Nothing more is spawned.

    When it stops a call between retries, `attempts` and `usage` carry what the
    earlier attempts of that call already spent.
    """

    attempts: int = 0
    usage: dict[str, int] | None = None


class CallFailed(ModelEvalError):
    """A model command failed on every attempt."""

    def __init__(
        self, message: str, attempts: int, usage: dict[str, int] | None = None
    ) -> None:
        super().__init__(message)
        self.attempts = attempts
        self.usage = usage


class Stopped(Exception):
    """`Budget.reserve` refused because the caller's stop flag was already set."""


class Cancelled(BaseException):
    """The run was interrupted. Like KeyboardInterrupt, nothing catches it on the way up."""


class Reply(NamedTuple):
    text: str
    attempts: int
    usage: dict[str, int] | None = None


_T = TypeVar("_T")


class Budget:
    """A ceiling on model-command invocations, retries included, kept on disk.

    Every `reserve` is appended to a ledger and fsynced BEFORE a process starts,
    so a crash between the reservation and the spawn still counts as spent. On
    resume the spent count is the number of reservations in the ledger. An
    exclusive lock on `<ledger>.lock` is held for the life of the run: a second
    live run on the same ledger refuses to start, which stops independent
    launches from each spending the full ceiling.

    With no ledger path the budget lives in memory only, which suits tests.
    """

    def __init__(self, ceiling: int, ledger: Path | str | None = None) -> None:
        ledger = Path(ledger) if ledger is not None else None
        self.ceiling = ceiling
        self.ledger = ledger
        self.spent = 0
        self.unfinished_at_start = 0
        self.reserved_by_model: Counter[str | None] = Counter()
        self._lock = threading.Lock()
        self._fd: int | None = None
        self._handle: Any = None
        if ledger is not None:
            self._open(ledger)

    def _open(self, ledger: Path) -> None:
        ledger.parent.mkdir(parents=True, exist_ok=True)
        self._fd = os.open(str(ledger) + ".lock", os.O_CREAT | os.O_RDWR, 0o600)
        try:
            fcntl.flock(self._fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            os.close(self._fd)
            self._fd = None
            raise ModelEvalError(
                f"another run holds the ledger lock for {ledger.name}; refusing to start"
            ) from None
        reserved: set[int] = set()
        finished: set[int] = set()
        if ledger.is_file():
            for line in ledger.read_text("utf-8").splitlines():
                if not line:
                    continue
                event = json.loads(line)
                (reserved if event["event"] == "reserve" else finished).add(event["n"])
                if event["event"] == "reserve":
                    self.reserved_by_model[event.get("model")] += 1
        self.spent = len(reserved)
        self.unfinished_at_start = len(reserved - finished)
        self._handle = ledger.open("a", encoding="utf-8")

    def _append(self, event: dict[str, Any]) -> None:
        if self._handle is not None:
            self._handle.write(json.dumps(event, sort_keys=True) + "\n")
            self._handle.flush()
            os.fsync(self._handle.fileno())

    def halt(self, stop: threading.Event) -> None:
        """Set `stop` under the reservation lock, so no `reserve` can slip past it."""
        with self._lock:
            stop.set()

    def reserve(
        self, model: str | None = None, stop: threading.Event | None = None
    ) -> int:
        """Persist one reservation, then return its number. Raises at the ceiling.

        With `stop`, the flag is checked under the same lock as the reservation
        and `Stopped` is raised, with nothing reserved, once it is set. Set the
        flag through `halt` to make admission and stopping one decision.
        """
        with self._lock:
            if stop is not None and stop.is_set():
                raise Stopped("stopped before the call was reserved")
            if self.spent >= self.ceiling:
                raise BudgetExceeded(
                    f"invocation ceiling of {self.ceiling} reached; nothing more was started"
                )
            self.spent += 1
            self.reserved_by_model[model] += 1
            self._append({"event": "reserve", "n": self.spent, "model": model})
            return self.spent

    def finish(
        self,
        number: int,
        status: str,
        model: str | None = None,
        usage: Mapping[str, int] | None = None,
    ) -> None:
        """Record how call `number` ended; `usage` is null when the command reported none."""
        with self._lock:
            self._append(
                {
                    "event": "finish",
                    "n": number,
                    "status": status,
                    "model": model,
                    "usage": dict(usage) if usage else None,
                }
            )

    def charged(self, call: Callable[[], _T], model: str | None = None) -> _T:
        """Reserve one invocation, run `call`, and record how it finished.

        Raises `BudgetExceeded` at the ceiling before `call` starts.
        """
        number = self.reserve(model)
        try:
            result = call()
        except BaseException:
            self.finish(number, "failed", model)
            raise
        self.finish(number, "ok", model)
        return result

    def close(self) -> None:
        with self._lock:
            if self._handle is not None:
                self._handle.close()
                self._handle = None
            if self._fd is not None:
                os.close(self._fd)  # closing the descriptor drops the lock
                self._fd = None

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()


def job_id(kind: str, model: str, prompt: str, repeat: int, *scope: str) -> str:
    """A stable id: the same model, prompt, repeat and scope always map to one job.

    `scope` separates jobs whose prompts match but whose samples must stay
    independent, such as one candidate written by several author models.
    """
    digest = hashlib.sha256(prompt.encode()).hexdigest()
    key = "|".join([kind, model, digest, str(repeat), *scope])
    return hashlib.sha256(key.encode()).hexdigest()[:16]


class Journal:
    """Append-only record of finished jobs, so a stopped run resumes without repeats.

    Each line holds a job id, the model, the answer, any error, the attempts it
    used and the token `usage` (null when the model command did not report it).
    Lines from older runs lack `model` and `usage`. The last line for a job wins
    when answers are reused, but `executions` lists every line, because each one is
    spend. A job that failed is asked again on resume, and its earlier attempts
    still count against the budget.

    The stored answer is a redacted copy: credential patterns are removed, and the
    line says `credential_suspected: true` when that changed anything. The score
    comes from the original answer, so it is kept as a separate `kind: "score"`
    line (job, scorer version, score). A replay reuses a score of the current
    scorer version instead of rescoring the redacted copy. Score lines are not
    executions and carry no spend.

    Every line also names its redaction policy (`redaction_policy`), next to the
    scorer version on score lines. A replayed job is redacted again with the policy
    its own line names, never the current one, because the redacted rewrite feeds
    the review prompt and so the review job id. A line that names no policy was
    written before policies existed and uses policy 1. A job run now is redacted
    with the current policy and its line says so, so one journal can mix policies.
    A line that names an unknown policy is refused.

    A `kind: "scorer"` line names the scorer version and the engine fingerprint
    the journal was scored with. `claim_identity` writes it before the first model
    call. A journal of another identity, or a nonempty one with none, is refused:
    its stored answers are redacted copies, and rescoring them would put a score
    of one engine next to scores of another.
    """

    def __init__(self, path: Path, task_filter: list[str] | None = None) -> None:
        self.path = path
        self.task_filter = task_filter
        self._lock = threading.Lock()
        self._entries: dict[str, dict[str, Any]] = {}
        self._lines: list[dict[str, Any]] = []
        self._scores: dict[str, dict[str, Any]] = {}
        self._attempts = 0
        self.policy = procs.REDACTION_POLICY
        self.identity: dict[str, Any] | None = None
        if path.is_file():
            for number, line in enumerate(path.read_text("utf-8").splitlines(), 1):
                if line:
                    entry = json.loads(line)
                    if entry.get("kind") == "scorer":
                        self.identity = self.identity or entry
                        continue
                    policy = entry.get("redaction_policy", 1)
                    if not procs.known_policy(policy):
                        raise ModelEvalError(
                            f"{path.name} line {number} uses redaction policy "
                            f"{policy!r}, which this version does not know"
                        )
                    if entry.get("kind") == "score":
                        self._scores[entry["job"]] = entry
                        continue
                    self._entries[entry["job"]] = entry
                    self._scores.pop(entry["job"], None)
                    self._lines.append(entry)
                    self._attempts += entry["attempts"]

    def policy_of(self, job: str) -> int:
        """The policy of `job`'s line, or the current one for a job not run yet."""
        entry = self._entries.get(job)
        return entry.get("redaction_policy", 1) if entry else self.policy

    def redact(self, job: str, text: str) -> str:
        """`text` redacted with the policy of `job`'s line (see `policy_of`)."""
        return procs.redact_credentials(text, self.policy_of(job))

    @property
    def attempts(self) -> int:
        return self._attempts

    def executions(self) -> list[dict[str, Any]]:
        """Every journal line as accounting, in order: superseded and failed ones too."""
        return [
            {
                "job": e["job"],
                "model": e.get("model"),
                "error": e.get("error"),
                "attempts": e["attempts"],
                "usage": e.get("usage"),
            }
            for e in self._lines
        ]

    def done(self, job: str) -> dict[str, Any] | None:
        entry = self._entries.get(job)
        return entry if entry and not entry.get("error") else None

    def has(self, job: str) -> bool:
        """Whether the job ran at all, failed or not (it was spent either way)."""
        return job in self._entries

    def record(
        self,
        job: str,
        answer: str,
        error: str | None,
        attempts: int,
        *,
        model: str | None = None,
        usage: Mapping[str, int] | None = None,
    ) -> None:
        stored = procs.redact_credentials(answer, self.policy)
        entry = {
            "job": job,
            "model": model,
            "answer": stored,
            "error": error,
            "attempts": attempts,
            "usage": dict(usage) if usage else None,
            "redaction_policy": self.policy,
        }
        if stored != answer:
            entry["credential_suspected"] = True
        self._append(entry)
        with self._lock:
            self._entries[job] = entry
            self._lines.append(entry)
            self._scores.pop(job, None)

    def score_for(self, job: str, scorer_version: str) -> dict[str, Any] | None:
        """The score stored for `job` by the same scorer version, or None."""
        stored = self._scores.get(job)
        if stored and stored.get("scorer_version") == scorer_version:
            return stored["score"]
        return None

    def require_scorer(self, scorer_version: str) -> None:
        """Refuse a journal that holds scores of another scorer version."""
        stale = self.stale_scorer_versions(scorer_version)
        if stale:
            raise ModelEvalError(
                f"{self.path} holds scores of scorer version "
                f"{', '.join(sorted(stale))}, but this run scores with "
                f"{scorer_version}; the two are not comparable, so start with a "
                "fresh --out path"
            )

    def stale_scorer_versions(self, scorer_version: str) -> set[str]:
        """Scorer versions in stored score lines that differ from `scorer_version`."""
        return {
            str(e.get("scorer_version") or LEGACY_SCORER)
            for e in self._scores.values()
            if e.get("scorer_version") != scorer_version
        }

    def identity_mismatch(self, scorer_version: str, engine: str | None) -> str | None:
        """Why this journal's identity differs from the given one, or None."""
        if self.identity is None:
            return "it names no scorer identity"
        found = (self.identity.get("scorer_version"), self.identity.get("engine"))
        if found[0] != scorer_version:
            return f"it was scored by scorer version {found[0]}, not {scorer_version}"
        if found[1] != engine:
            return f"it was scored by engine {found[1]!r}, not {engine!r}"
        return None

    def require_identity(self, scorer_version: str, engine: str | None) -> None:
        """Refuse to resume a journal of another scorer or engine, before any call.

        An empty journal passes; `claim_identity` then names it. A nonempty journal
        with no identity line is refused: it predates the identity, so its answers
        were scored, or would be rescored, by an engine nobody recorded.
        """
        self.require_scorer(scorer_version)
        if self.identity is None and not (self._lines or self._scores):
            return
        why = self.identity_mismatch(scorer_version, engine)
        recorded = (self.identity or {}).get("task_filter")
        if why is None and recorded != self.task_filter:
            why = (
                f"it was run with task set {recorded}, "
                f"not {self.task_filter} (None is every task)"
            )
        if why:
            raise ModelEvalError(
                f"{self.path} cannot be resumed: {why}; the scores are not "
                "comparable, so start with a fresh --out path"
            )

    def claim_identity(self, scorer_version: str, engine: str | None) -> None:
        """Check the identity, then record it in an unnamed journal."""
        self.require_identity(scorer_version, engine)
        if self.identity is None:
            line = {
                "kind": "scorer",
                "scorer_version": scorer_version,
                "engine": engine,
            }
            if self.task_filter:
                line["task_filter"] = self.task_filter
            self._append(line)
            self.identity = line

    def require_baseline(self, scorer_version: str, engine: str | None) -> None:
        """Refuse a `--candidates-from` journal of another scorer or engine."""
        why = self.identity_mismatch(scorer_version, engine)
        if why:
            raise ModelEvalError(
                f"--candidates-from {self.path.name} is refused: {why}, so the "
                "new results could not be summarized with the earlier ones; no "
                "call was made"
            )

    def attach_score(
        self, job: str, scorer_version: str, score: Mapping[str, Any]
    ) -> None:
        line = {
            "kind": "score",
            "job": job,
            "scorer_version": scorer_version,
            "redaction_policy": self.policy_of(job),
            "score": dict(score),
        }
        self._append(line)
        with self._lock:
            self._scores[job] = line

    def _append(self, line: Mapping[str, Any]) -> None:
        with self._lock:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            with self.path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(line, sort_keys=True) + "\n")
                fh.flush()
                os.fsync(fh.fileno())


class ArchivedJournal(Journal):
    """A journal read as an archive of raw answers, for `rescore`; it never writes.

    Every job's last line is replayed, a failed call too (as its empty answer and
    error), and a job with no line raises instead of asking a model. Stored score
    lines and the identity line are ignored: the answers are scored again by the
    current scorer. Any write raises, so the archive stays as it was.
    """

    def replay(self, job: str, model: str | None = None) -> dict[str, Any]:
        entry = self._entries.get(job)
        if entry is None:
            raise model_error(
                "rescore-missing-job", journal=self.path.name, job=job, model=model
            )
        return entry

    def require_identity(self, scorer_version: str, engine: str | None) -> None:
        return None

    def claim_identity(self, scorer_version: str, engine: str | None) -> None:
        return None

    def require_baseline(self, scorer_version: str, engine: str | None) -> None:
        return None

    def score_for(self, job: str, scorer_version: str) -> dict[str, Any] | None:
        return None

    def attach_score(
        self, job: str, scorer_version: str, score: Mapping[str, Any]
    ) -> None:
        return None

    def _append(self, line: Mapping[str, Any]) -> None:
        raise ModelEvalError(f"{self.path.name} is an archive; rescore never writes it")


class ModelCallRefused(RuntimeError):
    """A model call during `rescore`. Not a `ModelEvalError`, so `_safe` cannot
    record it as a failed call: it stops the rescore."""


def unjournaled(
    executions: Iterable[Mapping[str, Any]], reserved: Mapping[str | None, int]
) -> list[dict[str, Any]]:
    """Ledger reservations that no journal line accounts for, as usage-less executions.

    Ctrl-C keeps the ledger's reservations but skips the journal, so the journal
    alone understates the spend. Each journal line covers `attempts` reservations
    of its model. A reservation beyond those counts as an invocation with no
    usage on record, which makes the cost report incomplete.
    """
    covered: Counter[str | None] = Counter()
    for e in executions:
        covered[e.get("model")] += e.get("attempts", 1)
    return [
        {
            "job": None,
            "model": model,
            "error": "interrupted: reserved in the ledger, never journaled",
            "attempts": 1,
            "usage": None,
        }
        for model, count in sorted(reserved.items(), key=lambda kv: str(kv[0]))
        for _ in range(max(count - covered[model], 0))
    ]


def ledger_reservations(path: Path) -> Counter[str | None]:
    """Reservations per model in a ledger (older entries name no model)."""
    reserved: Counter[str | None] = Counter()
    for line in path.read_text("utf-8").splitlines():
        if line and (event := json.loads(line))["event"] == "reserve":
            reserved[event.get("model")] += 1
    return reserved


def _reserve_attempt(
    budget: Budget | None,
    model: str | None,
    used: int,
    reports: Sequence[dict[str, int] | None],
) -> int:
    """Reserve one call, or 0 without a budget; a refusal carries the spend so far."""
    if not budget:
        return 0
    try:
        return budget.reserve(model)
    except BudgetExceeded as exc:
        # Earlier attempts of this call already spent tokens: hand them on.
        exc.attempts, exc.usage = used, procs.sum_usage(reports)
        raise


def _finish_attempt(
    budget: Budget | None, number: int, status: str, model: str | None
) -> None:
    if budget:
        budget.finish(number, status, model)


def command_ask(
    command: str,
    attempts: int = 3,
    *,
    budget: Budget | None = None,
    timeout: float = procs.OUTER_TIMEOUT,
    live: procs.LiveGroups | None = None,
    model: str | None = None,
) -> Callable[[str], Reply]:
    """Run `command` per prompt. `model` names it in the ledger.

    Token usage comes from the command's final stderr line (`procs.USAGE_PREFIX`).
    A reply carries the usage summed over its attempts, or None when any attempt
    that ran to the end reported none. Its text is what the command wrote to
    `procs.ORIGINAL_FD_ENV`, or its stdout when it wrote nothing there. That text
    stays in memory for the scorer; callers store only a redacted copy.
    """
    procs.require_noreap_wait()
    argv = shlex.split(command)

    def ask(prompt: str) -> Reply:
        last = ""
        used = 0
        reports: list[dict[str, int] | None] = []
        for _ in range(attempts):
            if live and live.cancelled.is_set():
                raise Cancelled
            number = _reserve_attempt(budget, model, used, reports)
            used += 1
            try:
                proc = procs.run_group(
                    argv,
                    input=prompt,
                    timeout=timeout,
                    live=live,
                    original_channel=True,
                )
            except subprocess.TimeoutExpired:
                _finish_attempt(budget, number, "timeout", model)
                reports.append(None)
                last = f"model command timed out after {timeout}s"
                continue
            except UnicodeDecodeError:
                _finish_attempt(budget, number, "fail", model)
                reports.append(None)
                last = "model command output was not valid UTF-8"
                continue
            except BaseException:
                _finish_attempt(budget, number, "interrupted", model)
                raise
            if live and live.cancelled.is_set():
                _finish_attempt(budget, number, "interrupted", model)
                raise Cancelled
            ok = proc.returncode == 0 and bool(proc.stdout.strip())
            _finish_attempt(budget, number, "ok" if ok else "fail", model)
            reports.append(procs.parse_usage_line(proc.stderr))
            if ok:
                # A command that redacts its stdout (the OpenCode adapter) sends the
                # reply as written over the private channel; score that one.
                return Reply(proc.original or proc.stdout, used, procs.sum_usage(reports))
            detail = procs.redact(procs.strip_usage_lines(proc.stderr))[:300]
            last = f"model command exited {proc.returncode}: {detail}"
        raise CallFailed(last, used, procs.sum_usage(reports))

    return ask


def _row(
    task: Mapping[str, Any],
    model: Mapping[str, Any],
    repeat: int,
    answer: str,
    usage: Mapping[str, int] | None,
) -> dict[str, Any]:
    return {
        "task": task["id"],
        "type": task["type"],
        "role": task["role"],
        "variant": task.get("variant"),
        "model": model["name"],
        "family": model["family"],
        "tier": model["tier"],
        "repeat": repeat,
        "scorer_version": SCORER_VERSION,
        "output_sha256": hashlib.sha256(answer.encode()).hexdigest(),
        "usage": dict(usage) if usage else None,
    }


def _safe(
    ask: Callable[[str], Any],
    job: str,
    prompt: str,
    journal: Journal | None,
    model: str,
) -> tuple[str, str | None, dict[str, int] | None]:
    """Ask once, journal the outcome, and turn a failed call into an empty answer.

    Returns the answer, the error and the token usage (None when not reported). When
    the budget runs out between retries, the attempts already made are journaled
    first, so their spend survives the stop.
    """
    if journal and (entry := journal.done(job)):
        return entry["answer"], None, entry.get("usage")
    if isinstance(journal, ArchivedJournal):
        entry = journal.replay(job, model)  # a failed call; a missing job raises
        return entry["answer"], entry.get("error"), entry.get("usage")
    answer, error, attempts, usage = "", None, 1, None
    try:
        reply = ask(prompt)
        if isinstance(reply, Reply):
            answer, attempts, usage = reply.text, reply.attempts, reply.usage
        else:
            answer = reply
    except BudgetExceeded as exc:
        if journal and exc.attempts:
            journal.record(
                job,
                "",
                str(exc)[:300],
                exc.attempts,
                model=model,
                usage=exc.usage,
            )
        raise
    except CallFailed as exc:
        error, attempts, usage = str(exc)[:300], exc.attempts, exc.usage
    except ModelEvalError as exc:
        error = str(exc)[:300]
    if journal:
        journal.record(job, answer, error, attempts, model=model, usage=usage)
    return answer, error, usage


def _map_jobs(
    fn: Callable[[Any], Any], jobs: Sequence[Any], workers: int, live: procs.LiveGroups
) -> list[Any]:
    """Run `fn` over `jobs` on a thread pool, in order.

    On Ctrl-C the pending jobs are cancelled and the running model process groups
    are killed BEFORE the pool is waited on, so the interrupt returns promptly and
    leaves no model command behind. Any other error lets running jobs finish.
    """
    pool = ThreadPoolExecutor(max_workers=max(workers, 1))
    futures: list[Any] = []
    try:
        # Submission sits inside the try: an interrupt part-way through still
        # cancels the futures submitted so far and kills the started commands.
        for job in jobs:
            futures.append(pool.submit(fn, job))
        return [f.result() for f in futures]
    except KeyboardInterrupt:
        for f in futures:
            f.cancel()
        live.cancel()
        raise
    finally:
        pool.shutdown(wait=True, cancel_futures=False)


def review_job_id(
    review_task: Mapping[str, Any], author: str, reviewer: str, repeat: int
) -> str:
    return job_id(
        "review", reviewer, review_task["prompt"], repeat, author, review_task["id"]
    )


def same_file(a: Path, b: Path) -> bool:
    """True when both paths name one file, through links, or one resolved path."""
    try:
        return os.path.samefile(a, b)
    except OSError:
        return a.resolve() == b.resolve()


def reject_aliases(frozen: Path, **writable: Path) -> None:
    """Refuse a frozen journal that is also a file this run writes."""
    for role, path in writable.items():
        if same_file(frozen, path):
            raise ModelEvalError(
                f"--candidates-from {frozen.name} is also the {role}; "
                "the frozen journal must stay read-only"
            )


def frozen_candidates(
    tasks: Sequence[Mapping[str, Any]],
    models: Sequence[Mapping[str, Any]],
    repeats: int,
    only_model: str | None,
    candidates: Journal | None,
) -> list[tuple[Mapping[str, Any], Mapping[str, Any], int, str]]:
    """The other models' rewrites from an earlier journal, or an error before any call."""
    if only_model is None or candidates is None:
        return []
    found, missing = [], []
    for model in models:
        if model["name"] == only_model:
            continue
        for task in tasks:
            if task["role"] != "author" or task["type"] != "rewrite":
                continue
            for repeat in range(repeats):
                job = job_id("task", model["name"], task["prompt"], repeat)
                entry = candidates.done(job)
                if entry is None:
                    missing.append(f"{model['name']}/{task['id']}/{repeat}")
                else:
                    found.append((task, model, repeat, entry["answer"]))
    done = [
        job_id("task", only_model, task["prompt"], repeat)
        for task in tasks
        for repeat in range(repeats)
    ]
    eligible = set(review_pairs(models, only_model)[0])
    for task, author, repeat, answer in found:
        if (author["name"], only_model) not in eligible:
            continue
        review_task = authored_review_task(task, answer)
        done.append(review_job_id(review_task, author["name"], only_model, repeat))
    overlap = sum(1 for job in done if candidates.has(job))
    if overlap:
        raise ModelEvalError(
            f"{overlap} jobs of {only_model} already ran in {candidates.path}; "
            "choose a model the frozen journal has not run, or a fresh candidates journal"
        )
    if missing:
        raise ModelEvalError(
            f"{len(missing)} candidate rewrites are missing from {candidates.path} "
            f"(first: {', '.join(missing[:3])}); no call was made"
        )
    return found


def score_authored_review(task: Mapping[str, Any], answer: str) -> dict[str, Any]:
    """Score a review of another model's rewrite, noting how many facts it lost."""
    return score_review(task, answer) | {"lost_facts": len(task["lost"])}


def _scored(
    journal: Journal | None,
    job: str,
    error: str | None,
    compute: Callable[[], dict[str, Any]],
) -> dict[str, Any]:
    """The score of a job: the stored one of this scorer version, else computed.

    A fresh score comes from the original answer and is stored with the job, so a
    replay does not rescore the redacted copy. A failed call stores nothing.
    """
    if journal and (kept := journal.score_for(job, SCORER_VERSION)) is not None:
        return kept
    result = compute()
    if journal and not error:
        journal.attach_score(job, SCORER_VERSION, result)
    return result


def execute(
    tasks: Sequence[Mapping[str, Any]],
    models: Sequence[Mapping[str, Any]],
    repeats: int,
    lint: Linter,
    *,
    ask_for: Callable[[Mapping[str, Any]], Callable[[str], Any]] | None = None,
    date: str | None = None,
    workers: int = 1,
    budget: Budget | None = None,
    journal: Journal | None = None,
    only_model: str | None = None,
    candidates: Journal | None = None,
    engine: str | None = None,
) -> dict[str, Any]:
    """Run every task against every model; reviewers see other families' rewrites.

    With `only_model`, run just the jobs that model adds to an earlier run (see
    `plan`). The other models' rewrites then come from `candidates`, the earlier
    run's journal, so the reviewed pool stays the one the earlier reviewers saw.
    If a candidate is missing there, no call is made. `candidates` is only read.

    Calls run on `workers` threads. A failed call is recorded as an empty answer
    with its error, so it counts as a failure and the run goes on. A `journal`
    stores every finished call, and a `budget` stops the run before it spawns a
    process past the ceiling; `BudgetExceeded` then propagates and the journal
    keeps all finished work.

    `engine` is the fingerprint of the engine behind `lint` (see `memory_engine`).
    The journal and `candidates` must carry this scorer version and fingerprint;
    an empty journal is named with them before the first call.
    """
    expected = plan(tasks, models, repeats, only_model)
    if journal:
        journal.require_identity(SCORER_VERSION, engine)
    if (only_model is None) != (candidates is None):
        raise ModelEvalError("only_model and candidates go together")
    frozen = frozen_candidates(tasks, models, repeats, only_model, candidates)
    if candidates is not None:
        candidates.require_baseline(SCORER_VERSION, engine)
        reject_aliases(
            candidates.path,
            **({"journal": journal.path} if journal else {}),
            **({"ledger": budget.ledger} if budget and budget.ledger else {}),
        )
    if journal:
        journal.claim_identity(SCORER_VERSION, engine)
    live = procs.LiveGroups()
    make_ask = ask_for or (
        lambda m: command_ask(m["command"], budget=budget, live=live, model=m["name"])
    )
    asks = {m["name"]: make_ask(m) for m in models}
    # A replayed job is redacted with the policy of its own journal line, so review
    # job ids stay the same; a job run now uses the current policy.
    def redact(job: str, text: str) -> str:
        if journal:
            return journal.redact(job, text)
        return procs.redact_credentials(text)

    first = [
        (model, task, repeat)
        for model in models
        for task in tasks
        for repeat in range(repeats)
        if only_model is None or model["name"] == only_model
    ]

    def task_job(model: Mapping[str, Any], task: Mapping[str, Any], repeat: int) -> str:
        return job_id("task", model["name"], task["prompt"], repeat)

    def run_first(job: tuple[Any, Any, int]) -> tuple[str, str | None, Any]:
        model, task, repeat = job
        return _safe(
            asks[model["name"]],
            task_job(model, task, repeat),
            task["prompt"],
            journal,
            model["name"],
        )

    answers = _map_jobs(run_first, first, workers, live)
    runs: list[dict[str, Any]] = []
    rewrite_outputs: list[tuple[Mapping[str, Any], Mapping[str, Any], int, str]] = []
    for (model, task, repeat), (answer, error, usage) in zip(
        first, answers, strict=True
    ):
        # Score the answer as the model wrote it. Everything stored or derived from
        # it (the row hash, the journal, the review prompt) uses the redacted copy.
        job = task_job(model, task, repeat)
        stored = redact(job, answer)
        row = _row(task, model, repeat, stored, usage)
        if error:
            row["error"] = error
        if task["role"] == "author":
            try:
                row["score"] = _scored(
                    journal, job, error, partial(score_author, task, answer, lint)
                )
            except LintIncomplete as exc:
                # Neither a pass nor a fail: the summary leaves the run out.
                row["score"] = None
                row["unscored"] = str(exc)
            if task["type"] == "rewrite":
                rewrite_outputs.append((task, model, repeat, stored))
        else:
            row["score"] = _scored(
                journal, job, error, partial(score_review, task, answer)
            )
        runs.append(row)
    rewrite_outputs.extend(frozen)
    # The candidate pool is fixed here, before any review: every rewrite of this
    # run and every frozen one. Each reviewer reviews the whole pool except the
    # rewrites of its own family (or of an unknown family), so two reviewers are
    # compared on the candidates both of them reviewed (`summarize`, `matched`).
    pairs, excluded = review_pairs(models, only_model)
    eligible = set(pairs)
    second = []
    pool = []
    for task, author, repeat, answer in rewrite_outputs:
        review_task = authored_review_task(task, answer)
        review_task["candidate_sha256"] = hashlib.sha256(answer.encode()).hexdigest()
        reviewers = [
            reviewer
            for reviewer in models
            if (author["name"], reviewer["name"]) in eligible
        ]
        pool.append(
            {
                "task": f"{review_task['id']}:{author['name']}",
                "author_model": author["name"],
                "repeat": repeat,
                "output_sha256": review_task["candidate_sha256"],
                "lost_facts": len(review_task["lost"]),
                "reviewers": [r["name"] for r in reviewers],
            }
        )
        second.extend((review_task, author, r, repeat) for r in reviewers)

    def run_second(job: tuple[Any, Any, Any, int]) -> tuple[str, str | None, Any]:
        review_task, author, reviewer, repeat = job
        return _safe(
            asks[reviewer["name"]],
            review_job_id(review_task, author["name"], reviewer["name"], repeat),
            review_task["prompt"],
            journal,
            reviewer["name"],
        )

    replies = _map_jobs(run_second, second, workers, live)
    for (review_task, author, reviewer, repeat), (reply, error, usage) in zip(
        second, replies, strict=True
    ):
        job = review_job_id(review_task, author["name"], reviewer["name"], repeat)
        row = _row(review_task, reviewer, repeat, redact(job, reply), usage)
        row["task"] = f"{review_task['id']}:{author['name']}"
        row["author_model"] = author["name"]
        row["author_family"] = author["family"]
        # The reviewed rewrite, so a merge matches reviews on the candidate itself.
        row["candidate_sha256"] = review_task["candidate_sha256"]
        if error:
            row["error"] = error
        row["score"] = _scored(
            journal, job, error, partial(score_authored_review, review_task, reply)
        )
        runs.append(row)
    return {
        "schema": RESULTS_SCHEMA,
        "date": date or dt.date.today().isoformat(),
        "prompt_version": PROMPT_VERSION,
        "scorer_version": SCORER_VERSION,
        "engine": engine,
        "tasks_sha256": tasks_digest(tasks),
        "repeats": repeats,
        "only_model": only_model,
        "planned_calls": expected["total_calls"],
        "failed_calls": sum(1 for r in runs if r.get("error")),
        "unscored_runs": sum(1 for r in runs if r.get("unscored")),
        "invocations": budget.spent if budget else None,
        "executions": [
            *journal.executions(),
            *(
                unjournaled(journal.executions(), budget.reserved_by_model)
                if budget
                else []
            ),
        ]
        if journal
        else [
            {
                "job": None,
                "model": r["model"],
                "error": r.get("error"),
                "usage": r["usage"],
            }
            for r in runs
        ],
        "models": [
            {"name": m["name"], "family": m["family"], "tier": m["tier"]}
            for m in models
        ],
        "candidate_pool": pool,
        "review_pairs": {
            "excluded": excluded,
            "unknown_family": unknown_families(models),
        },
        "runs": runs,
    }


_PROMPT_PASSAGE_RE = re.compile(
    r"\n\nOriginal:\n(?P<original>.*)\n\nCandidate:\n(?P<candidate>.*)"
    r"\n\nAnswer with a JSON list",
    re.DOTALL,
)


def _archived_task(task: Mapping[str, Any]) -> Mapping[str, Any]:
    """A task of an older task set, with the fields the current scorers read.

    A planted review task built before 15.24 has no `passage`; the passage is
    the original and the candidate its prompt showed the reviewer.
    """
    if task.get("role") != "reviewer" or "passage" in task:
        return task
    m = _PROMPT_PASSAGE_RE.search(task["prompt"])
    if m is None:
        raise model_error("rescore-passage", task=task["id"])
    original, candidate = m.group("original"), m.group("candidate")
    return dict(task) | {
        "original": original,
        "candidate": candidate,
        "passage": original + "\n" + candidate,
    }


def rescore(
    results: Mapping[str, Any],
    journal: ArchivedJournal,
    tasks: Sequence[Mapping[str, Any]],
    lint: Linter,
    *,
    engine: str | None = None,
    candidates: ArchivedJournal | None = None,
) -> dict[str, Any]:
    """Score an earlier run again from its archived raw answers, with no model call.

    `results` names the run (models, repeats, task-set hash, `only_model`) and
    `journal` holds its answers; `tasks` must be the task set it ran, by hash
    (an older task set gains the fields the scorers read, `_archived_task`). The
    run is replayed through `execute` with every answer taken from the journal:
    the current scorers grade them, the stored scores are ignored, and the output
    carries this scorer version. Reviews follow the current family pairs, so a
    same-family review in an old journal is not scored. A job with no archived
    answer stops the rescore before or during the replay, and a model call would
    raise `ModelCallRefused`. Nothing is written to `journal` or `candidates`.
    An `only_model` run also needs `candidates`, the journal its frozen rewrites
    came from. The answers are the journal's stored copies, which may be redacted.
    """
    found = tasks_digest(tasks)
    if found != results["tasks_sha256"]:
        raise model_error(
            "rescore-tasks",
            found=found,
            results="the results file",
            expected=results["tasks_sha256"],
        )
    tasks = [_archived_task(t) for t in tasks]
    only = results.get("only_model")
    if only is not None and candidates is None:
        raise model_error(
            "rescore-candidates", results="the results file", only_model=only
        )
    roster = [dict(m) for m in results["models"]]
    repeats = results["repeats"]
    missing = [
        f"{m['name']}/{t['id']}/{r}"
        for m in roster
        if only is None or m["name"] == only
        for t in tasks
        for r in range(repeats)
        if not journal.has(job_id("task", m["name"], t["prompt"], r))
    ]
    if missing:
        raise model_error(
            "rescore-missing",
            journal=journal.path.name,
            count=len(missing),
            first=", ".join(missing[:3]),
        )

    def no_call(model: Mapping[str, Any]) -> Callable[[str], Any]:
        def ask(prompt: str) -> Any:
            raise ModelCallRefused(ERRORS["rescore-call"].format(model=model["name"]))

        return ask

    out = execute(
        tasks,
        roster,
        repeats,
        lint,
        ask_for=no_call,
        date=results["date"],
        journal=journal,
        only_model=only,
        candidates=candidates,
        engine=engine,
    )
    out["invocations"] = results.get("invocations")
    # The archive's validated hash, not that of the tasks as upgraded above, so
    # the same --tasks rescores this output again.
    out["tasks_sha256"] = found
    if results.get("task_filter"):
        out["task_filter"] = results["task_filter"]
    out["rescored_from"] = {
        "scorer_version": file_scorer_version(results) or LEGACY_SCORER,
        "journal": journal.path.name,
        "journal_sha256": lib.sha256_text(journal.path.read_text("utf-8")),
        "candidates": candidates.path.name if candidates else None,
    }
    return out


# --- summary -----------------------------------------------------------------------


def file_scorer_version(doc: Mapping[str, Any]) -> str | None:
    """The scorer version of a results file; None means legacy.

    A row without its own `scorer_version` takes the file header's. A file with
    no header is legacy, and a row that names a different version than its header
    (or any version under a legacy header) is an error.
    """
    header = doc.get("scorer_version")
    for run in doc["runs"]:
        if "scorer_version" in run and run["scorer_version"] != header:
            raise ModelEvalError(
                f"run {run['task']!r} has scorer version {run['scorer_version']!r}, "
                f"which disagrees with its file header ({header or 'legacy'})"
            )
    return header


def candidate_ids(doc: Mapping[str, Any]) -> dict[tuple[str, int], str]:
    """The reviewed rewrite of each authored review task and repeat, by hash.

    The hash comes from the file's `candidate_pool`, else from its author rows
    (a rewrite row's `output_sha256` is the hash of the text its reviews saw).
    A review whose author row is in another file has no entry here.
    """
    ids: dict[tuple[str, int], str] = {}
    for run in doc["runs"]:
        if run["role"] == "author" and run["type"] == "rewrite" and run.get(
            "output_sha256"
        ):
            key = f"{task_id('authored', run['task'])}:{run['model']}"
            ids[(key, run.get("repeat", 0))] = run["output_sha256"]
    for c in doc.get("candidate_pool", []):
        ids[(c["task"], c["repeat"])] = c["output_sha256"]
    return ids


def candidate_key(
    run: Mapping[str, Any], index: int, ids: Mapping[tuple[str, int], str]
) -> tuple[str, str, int, str | None]:
    """The candidate a review run graded: type, task, repeat and reviewed rewrite.

    An authored review is matched on the reviewed rewrite, never on the task and
    repeat alone. A review of an unknown rewrite is matched with nothing; a merged
    review carries its own file's answer, even None (see `merge_results`).
    """
    repeat = run.get("repeat", 0)
    candidate = None
    if run.get("variant") == "authored":
        candidate = (
            run["candidate_sha256"]
            if "candidate_sha256" in run
            else ids.get((run["task"], repeat))
        ) or f"unidentified:{index}"
    return (run["type"], run["task"], repeat, candidate)


def merge_results(*docs: Mapping[str, Any]) -> dict[str, Any]:
    """Join results files of one task set into one document for `summarize`.

    The files must share the schema, prompt version, task-set hash and repeats,
    and no run may appear twice. Models keep their first-seen order. Each
    authored review keeps the hash of the rewrite it reviewed (`candidate_sha256`,
    see `candidate_ids`), so `summarize` matches reviews on the same candidate.
    """
    if not docs:
        raise ModelEvalError("nothing to merge")
    first = docs[0]
    for key in ("schema", "prompt_version", "tasks_sha256", "repeats"):
        for doc in docs[1:]:
            if doc.get(key) != first.get(key):
                raise ModelEvalError(
                    f"cannot merge results: {key} differs "
                    f"({first.get(key)!r} vs {doc.get(key)!r})"
                )
    versions = {file_scorer_version(doc) for doc in docs}
    if len(versions) > 1:
        shown = ", ".join(sorted(str(v or "legacy") for v in versions))
        raise ModelEvalError(f"cannot merge results: scorer versions differ ({shown})")
    engines = {doc.get("engine") for doc in docs}
    if len(engines) > 1:
        shown = ", ".join(sorted(str(e or "unrecorded") for e in engines))
        raise ModelEvalError(f"cannot merge results: engines differ ({shown})")
    roster: dict[str, dict[str, Any]] = {}
    for doc in docs:
        for m in doc["models"]:
            if roster.setdefault(m["name"], m) != m:
                raise ModelEvalError(
                    f"cannot merge results: model {m['name']!r} differs"
                )
    runs: list[dict[str, Any]] = []
    seen: set[tuple[str, str, int]] = set()
    for doc in docs:
        # A review names its candidate from its own file, before the files join:
        # two files can hold different rewrites under one task and repeat.
        ids = candidate_ids(doc)
        for run in doc["runs"]:
            key = (run["task"], run["model"], run["repeat"])
            if key in seen:
                raise ModelEvalError(f"cannot merge results: duplicate run {key}")
            seen.add(key)
            known = ids.get((run["task"], run["repeat"]))
            if run.get("variant") == "authored" and "candidate_sha256" not in run:
                run = run | {"candidate_sha256": known}
            runs.append(run)
    joined = {"scorer_version": versions.pop()} if versions != {None} else {}
    if engines != {None}:
        joined["engine"] = engines.pop()
    return joined | {
        "schema": first["schema"],
        "date": max(doc["date"] for doc in docs),
        "prompt_version": first["prompt_version"],
        "tasks_sha256": first["tasks_sha256"],
        "repeats": first["repeats"],
        "models": list(roster.values()),
        "runs": runs,
    }


# --- summary -----------------------------------------------------------------------


def summarize(results: Mapping[str, Any], *, resamples: int = 1000) -> dict[str, Any]:
    """Success rate per review type, role and model, with a task-cluster interval.

    Repeats of one task are averaged first, so the task is the unit of resampling.
    Reviewer runs that grade a rewrite with no lost facts are excluded from the
    success rate and recall: there was nothing to find. They still count for
    `false_alarms_per_review`, which is reported apart from recall. Reviewers saw
    different candidates (never their own family's), so `matched` compares each
    pair of reviewers on only the candidates both reviewed (`matched_reviews`).
    Unscored runs (an incomplete lint) are left out.
    The scorer version follows the single rule of `file_scorer_version`: a row
    inherits its file header, a headerless file is legacy, and a row that
    disagrees with its header raises ModelEvalError.
    """
    groups: dict[tuple[str, str, str], dict[str, list[float]]] = defaultdict(
        lambda: defaultdict(list)
    )
    info: dict[str, dict[str, str]] = {m["name"]: m for m in results["models"]}
    version = file_scorer_version(results)
    legacy = version is None
    recalls: dict[tuple[str, str, str], list[float]] = defaultdict(list)
    alarms: dict[tuple[str, str, str], list[int]] = defaultdict(list)
    by_candidate: dict[
        tuple[str, str, int, str | None], dict[str, Mapping[str, Any]]
    ] = defaultdict(dict)
    ids = candidate_ids(results)
    for index, run in enumerate(results["runs"]):
        score = run["score"]
        if score is None:
            continue
        key = (run["type"], run["role"], run["model"])
        if run["role"] == "reviewer":
            # False alarms count on every review, a candidate with nothing lost too.
            if "false_alarms" in score:
                alarms[key].append(score["false_alarms"])
            by_candidate[candidate_key(run, index, ids)][run["model"]] = score
            if run.get("variant") == "authored" and not score["planted"]:
                continue
            if score.get("recall") is not None:
                recalls[key].append(score["recall"])
        groups[key][run["task"]].append(1.0 if score["success"] else 0.0)
    rows = []
    for (rtype, role, model), per_task in sorted(groups.items()):
        means = [sum(v) / len(v) for v in per_task.values()]
        boot = metrics.cluster_bootstrap(
            means, lambda s: sum(s) / len(s) if s else None, resamples=resamples
        )
        key = (rtype, role, model)
        review = (
            {
                "recall": _mean(recalls[key]),
                "reviews": len(alarms[key]),
                "false_alarms_per_review": _mean(alarms[key]),
            }
            if role == "reviewer"
            else {}
        )
        rows.append(
            review
            | {
                "type": rtype,
                "role": role,
                "model": model,
                "metric": LEGACY_METRIC
                if legacy
                else (REVIEW_METRIC if role == "reviewer" else AUTHOR_METRIC),
                "scorer_version": version or LEGACY_SCORER,
                "family": info[model]["family"],
                "tier": info[model]["tier"],
                "tasks": len(per_task),
                "runs": sum(len(v) for v in per_task.values()),
                "success_rate": boot["point"],
                "interval": [boot["low"], boot["high"]],
            }
        )
    ranking: dict[str, list[str]] = {}
    for rtype in TYPES:
        for role in ("author", "reviewer"):
            ordered = sorted(
                (r for r in rows if r["type"] == rtype and r["role"] == role),
                key=lambda r: (-r["success_rate"], r["model"]),
            )
            if ordered:
                ranking[f"{rtype}/{role}"] = [r["model"] for r in ordered]
    carried = {"scorer_version": version} if version is not None else {}
    return carried | {
        "schema": RESULTS_SCHEMA,
        "date": results["date"],
        "prompt_version": results["prompt_version"],
        "repeats": results["repeats"],
        "rows": rows,
        "ranking": ranking,
        "matched": matched_reviews(by_candidate),
    }


def _mean(values: Sequence[float]) -> float | None:
    return sum(values) / len(values) if values else None


def matched_reviews(
    by_candidate: Mapping[tuple[Any, ...], Mapping[str, Mapping[str, Any]]],
) -> list[dict[str, Any]]:
    """Each pair of reviewers, compared on only the candidates both reviewed.

    A candidate is one reviewer task and repeat, keyed by its type first: a
    planted passage, or one model's rewrite with the hash of the reviewed text. `with_losses` counts the candidates with something to find,
    and `a_found_all` and `b_found_all` how many of those each reviewer found in
    full. False alarms are summed over every shared candidate, kept apart from
    recall, so a reviewer that flags everything does not win on recall alone.
    """
    stats: dict[tuple[str, str, str], dict[str, Any]] = {}
    for key, scores in sorted(by_candidate.items(), key=lambda kv: str(kv[0])):
        rtype = key[0]
        names = sorted(scores)
        for i, a in enumerate(names):
            for b in names[i + 1 :]:
                sa, sb = scores[a], scores[b]
                row = stats.setdefault(
                    (rtype, a, b),
                    {
                        "type": rtype,
                        "a": a,
                        "b": b,
                        "candidates": 0,
                        "with_losses": 0,
                        "a_found_all": 0,
                        "b_found_all": 0,
                        "a_false_alarms": 0,
                        "b_false_alarms": 0,
                    },
                )
                row["candidates"] += 1
                row["a_false_alarms"] += sa.get("false_alarms", 0)
                row["b_false_alarms"] += sb.get("false_alarms", 0)
                if sa.get("planted") and sb.get("planted"):
                    row["with_losses"] += 1
                    row["a_found_all"] += sa["found"] == sa["planted"]
                    row["b_found_all"] += sb["found"] == sb["planted"]
    return [stats[k] for k in sorted(stats)]


RECOMMENDATIONS_SCHEMA = 3


def matched_rates(results: Mapping[str, Any]) -> dict[str, dict[str, Any]]:
    """Each reviewer's success rate over the candidates all reviewers of a type share.

    The rule: per review type, the shared set is the candidates (`candidate_key`)
    that every reviewer of that type scored, damaged and clean alike. Each
    reviewer's rate is its success over the damaged candidates of that set (an
    authored candidate with nothing lost has no success to score), repeats of a
    task averaged first as in `summarize`. An exclusive candidate, such as a
    rewrite only one family may review, counts for no one, so an easy exclusive
    candidate cannot lift one reviewer above another. When the reviewers share
    no damaged candidate, the type has no rates: `comparable` is False and
    `rates` empty.
    """
    ids = candidate_ids(results)
    graded: dict[str, dict[str, dict[tuple[Any, ...], list[float]]]] = defaultdict(
        lambda: defaultdict(lambda: defaultdict(list))
    )
    clean: set[tuple[Any, ...]] = set()
    for index, run in enumerate(results["runs"]):
        score = run["score"]
        if run["role"] != "reviewer" or score is None:
            continue
        key = candidate_key(run, index, ids)
        if run.get("variant") == "authored" and not score["planted"]:
            clean.add(key)
        graded[run["type"]][run["model"]][key].append(1.0 if score["success"] else 0.0)
    out: dict[str, dict[str, Any]] = {}
    for rtype, by_model in graded.items():
        # The reviewer set and the shared candidates come from every review first;
        # only then are the clean candidates set aside.
        shared = set.intersection(*(set(keys) for keys in by_model.values())) - clean
        rates: dict[str, dict[str, Any]] = {}
        for model, keys in by_model.items():
            per_task: dict[str, list[float]] = defaultdict(list)
            for key in shared:
                per_task[key[1]].extend(keys[key])
            means = [sum(v) / len(v) for v in per_task.values()]
            if means:
                rates[model] = {
                    "success_rate": sum(means) / len(means),
                    "tasks": len(per_task),
                    "runs": sum(len(v) for v in per_task.values()),
                }
        out[rtype] = {"comparable": bool(shared), "shared": len(shared), "rates": rates}
    return out


def recommendations(
    results: Mapping[str, Any], *, publish: bool = False
) -> dict[str, Any]:
    """Reviewer rows for `crates/slopvac-agents/data/model-evals.json`.

    The agents crate ranks reviewer models per review type from this file. Each
    row names a reviewer, and its `success_rate`, `tasks` and `runs` are those of
    `matched_rates`: the candidates every reviewer of the type reviewed, never
    the reviewer's own pool, so the rows of one type are comparable. When the
    reviewers of a type share no candidate, each row has `comparable: false`
    and no `success_rate`, and the agents crate ranks none of them. Review types
    with no reviewer task in the results have no rows.

    Nothing is published unless the caller asks: without `publish` the file has
    status `pending-reevaluation` and no rows, so a results file whose scorer is
    under review feeds no recommendation. `publish` writes the rows with status
    `published`.
    """
    if not publish:
        return {
            "schema_version": RECOMMENDATIONS_SCHEMA,
            "status": "pending-reevaluation",
            "date": results["date"],
            "repeats": results["repeats"],
            "rows": [],
        }
    summary = summarize(results, resamples=1)
    matched = matched_rates(results)
    rows = []
    for r in summary["rows"]:
        if r["role"] != "reviewer":
            continue
        typed = matched.get(r["type"], {"comparable": False, "rates": {}})
        rate = typed["rates"].get(r["model"])
        rows.append(
            {
                "review_type": r["type"],
                "family": r["family"],
                "tier": r["tier"],
                "model": r["model"],
                "comparable": rate is not None,
                "success_rate": round(rate["success_rate"], 4) if rate else None,
                "tasks": rate["tasks"] if rate else 0,
                "runs": rate["runs"] if rate else 0,
            }
        )
    return {
        "schema_version": RECOMMENDATIONS_SCHEMA,
        "status": "published",
        "date": results["date"],
        "repeats": results["repeats"],
        "rows": rows,
    }


def _run_key(run: Mapping[str, Any]) -> tuple[Any, ...]:
    return (run["task"], run["model"], run.get("repeat", 0), run.get("variant"))


def _reviewer_runs(doc: Mapping[str, Any], kind: str) -> list[Mapping[str, Any]]:
    """The reviewer runs of `kind` in one file, each authored review naming its
    candidate (`candidate_sha256`) from this file's author rows and pool, so the
    author rows themselves can be left behind."""
    ids = candidate_ids(doc)
    out: list[Mapping[str, Any]] = []
    for run in doc["runs"]:
        if run["type"] != kind or run["role"] != "reviewer":
            continue
        if run.get("variant") == "authored" and "candidate_sha256" not in run:
            known = ids.get((run["task"], run.get("repeat", 0)))
            run = run | {"candidate_sha256": known}
        out.append(run)
    return out


def _measured_runs(
    docs: Sequence[Mapping[str, Any]], kind: str
) -> dict[str | None, list[Mapping[str, Any]]]:
    """Per task-set hash, the newest reviewer runs of `kind`, as one file each.

    Only reviewer jobs count: a file that ran only authors of `kind` measured no
    reviewer of it. The files of a task set are walked newest first, and every
    reviewer job any of them ran is observed, whether or not it was kept. A job
    is kept only from the newest file that ran it, so an earlier run's score of
    a job a later file reran never returns, even through a file that is itself
    partly rerun. Two files of one date that ran the same job raise.
    """
    shards: dict[str | None, dict[str, list[Mapping[str, Any]]]] = {}
    for doc in docs:
        runs = _reviewer_runs(doc, kind)
        if runs:
            by_date = shards.setdefault(doc.get("tasks_sha256"), {})
            by_date.setdefault(doc["date"], []).append({**doc, "runs": runs})
    accepted: dict[str | None, list[Mapping[str, Any]]] = {}
    for digest, by_date in shards.items():
        observed: set[tuple[Any, ...]] = set()
        for date in sorted(by_date, reverse=True):
            same = by_date[date]
            keys = [{_run_key(r) for r in shard["runs"]} for shard in same]
            if len(set().union(*keys)) < sum(len(k) for k in keys):
                raise model_error("recommend-tie", date=date, kind=kind)
            for shard in same:
                runs = [r for r in shard["runs"] if _run_key(r) not in observed]
                if runs:
                    accepted.setdefault(digest, []).append({**shard, "runs": runs})
            observed.update(*keys)
    return accepted


def _separated_rows(
    rows: Sequence[Mapping[str, Any]], separated: Sequence[str]
) -> list[dict[str, str]]:
    """`TYPE:HIGHER>LOWER` flags as rows, each checked against the reviewer rows."""
    rates = {
        (r["review_type"], r["model"]): r["success_rate"]
        for r in rows
        if r["success_rate"] is not None
    }
    out = []
    for value in separated:
        kind, _, pair = value.partition(":")
        higher, _, lower = pair.partition(">")
        high, low = rates.get((kind, higher)), rates.get((kind, lower))
        if high is None or low is None or high <= low:
            raise model_error("recommend-separated", value=value)
        out.append({"review_type": kind, "higher": higher, "lower": lower})
    return out


def combined_recommendations(
    docs: Sequence[Mapping[str, Any]],
    *,
    publish: bool = False,
    rescored: str | None = None,
    separated: Sequence[str] = (),
) -> dict[str, Any]:
    """`recommendations` over several results files.

    Each review type takes its rows from the newest reviewer runs of that type,
    job by job, so a later run of some types or jobs replaces an earlier run's
    rows for those only (`_measured_runs`); a file of author runs alone changes
    nothing. The
    header carries the newest date among the types and the fewest repeats. Each
    type also records the dates of the files behind it, and `rescored` when every file behind it was
    rescored from a journal. `separated` names the reviewer pairs
    (`TYPE:HIGHER>LOWER`) whose gap a paired resample put outside noise.
    """
    if not docs:
        raise model_error("recommend-empty")
    if not publish:
        newest = max(docs, key=lambda d: d["date"])
        return recommendations(newest, publish=False) | {
            "repeats": min(d["repeats"] for d in docs)
        }
    rows: list[dict[str, Any]] = []
    types: dict[str, dict[str, Any]] = {}
    repeats: list[int] = []
    for kind in TYPES:
        groups = _measured_runs(docs, kind)
        if not groups:
            continue
        joined = [
            (merge_results(*g) if len(g) > 1 else g[0], g) for g in groups.values()
        ]
        newest = max(j["date"] for j, _ in joined)
        latest = [(j, g) for j, g in joined if j["date"] == newest]
        if len(latest) > 1:
            raise model_error("recommend-tie", date=newest, kind=kind)
        doc, shards = latest[0]
        part = recommendations(doc, publish=True)
        rows.extend(part["rows"])
        repeats.append(part["repeats"])
        entry: dict[str, Any] = {"dates": sorted({s["date"] for s in shards})}
        if rescored and all("rescored_from" in s for s in shards):
            entry["rescored"] = rescored
        types[kind] = entry
    return {
        "schema_version": RECOMMENDATIONS_SCHEMA,
        "status": "published",
        "date": max(t["dates"][-1] for t in types.values()),
        "repeats": min(repeats),
        "types": types,
        "separated": _separated_rows(rows, separated),
        "rows": rows,
    }


# --- token usage and cost ----------------------------------------------------------

PRICES_PATH = lib.EVALS_DIR / "prices.json"
CACHE_KINDS = ("cache_read", "cache_write")
UNKNOWN_MODEL = "(unknown)"


def load_usage_records(path: Path) -> list[tuple[str, dict[str, int] | None]]:
    """(model, usage) per execution from a results file or a `.journal.jsonl`.

    The unit is the execution, not the score row. Every journal line is one
    execution and each is spend: a job asked again after a failure has several,
    and a job whose answer was superseded (a review of an empty candidate, then the
    author resumed) has a line but no row. One execution can also back several
    rows. So a results file carries an `executions` section, copied from the
    journal, and the cost comes from that. A results file without it (written
    before it existed) falls back to one execution per row, which can miss
    superseded work. Lines without `usage` or `model` come from older runs.
    For a `<run>.journal.jsonl` the sibling `<run>.ledger.jsonl` adds the
    reservations that never reached the journal (an interrupted call).
    """
    if path.suffix == ".jsonl":
        entries = [
            e
            for e in (json.loads(x) for x in path.read_text("utf-8").splitlines() if x)
            if e.get("kind") not in ("score", "scorer")
        ]
        stem = path.name.removesuffix(".journal.jsonl")
        ledger = path.with_name(stem + ".ledger.jsonl")
        if path.name.endswith(".journal.jsonl") and ledger.is_file():
            entries += unjournaled(entries, ledger_reservations(ledger))
    else:
        data = load(path)
        entries = data["executions"] if "executions" in data else data["runs"]
    return [(e.get("model") or UNKNOWN_MODEL, e.get("usage")) for e in entries]


def load_prices(path: Path) -> dict[str, Any]:
    try:
        prices = json.loads(path.read_text("utf-8"))
        table = prices["models"]
        for price in table.values():
            float(price["input"]), float(price["output"])
            for kind in CACHE_KINDS:
                if kind in price:
                    float(price[kind])
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        raise ModelEvalError(f"{path}: not a usable price list ({exc})") from None
    return prices


def estimate_cost(
    records: Iterable[tuple[str, Mapping[str, int] | None]], prices: Mapping[str, Any]
) -> dict[str, Any]:
    """Tokens and an estimated list-price cost per model.

    Cost is input tokens at the input price plus output and reasoning tokens at
    the output price, per million, plus cache read and write tokens at their own
    prices when the model has them. A model is `complete` only when every one of
    its invocations reported usage, the price list names it, and every kind of
    cache token it used has a price; any gap makes the total incomplete too.
    """
    table = prices["models"]
    per: dict[str, dict[str, Any]] = {}
    for model, usage in records:
        row = per.setdefault(
            model, {"invocations": 0, "missing_usage": 0, "tokens": {}}
        )
        row["invocations"] += 1
        if usage is None:
            row["missing_usage"] += 1
            continue
        for key, value in usage.items():
            row["tokens"][key] = row["tokens"].get(key, 0) + value
    total_cost, complete = 0.0, True
    for model, row in sorted(per.items()):
        price = table.get(model)
        tokens = row["tokens"]
        cache_priced = True
        if price is None:
            row["cost_usd"] = None
        else:
            billed_out = tokens.get("output", 0) + tokens.get("reasoning", 0)
            cost = tokens.get("input", 0) * float(price["input"]) + billed_out * float(
                price["output"]
            )
            for kind in CACHE_KINDS:
                if not tokens.get(kind):
                    continue
                if kind in price:
                    cost += tokens[kind] * float(price[kind])
                else:
                    cache_priced = False  # cache tokens with no price to bill them at
            row["cost_usd"] = round(cost / 1_000_000, 6)
            total_cost += row["cost_usd"]
        row["complete"] = (
            price is not None and row["missing_usage"] == 0 and cache_priced
        )
        complete = complete and row["complete"]
    return {
        "source": prices.get("source"),
        "models": dict(sorted(per.items())),
        "total_cost_usd": round(total_cost, 6),
        "complete": complete,
    }


def today() -> str:
    return dt.date.today().isoformat()


def default_output(date: str) -> Path:
    return RESULTS_DIR / f"{date}.json"


def load(path: Path) -> dict[str, Any]:
    data = json.loads(path.read_text("utf-8"))
    if data.get("schema") != RESULTS_SCHEMA:
        raise ModelEvalError(f"{path}: unsupported schema {data.get('schema')!r}")
    return data


def dump(data: Mapping[str, Any], path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")


def families(models: Iterable[Mapping[str, Any]]) -> set[str]:
    return {m["family"] for m in models}
