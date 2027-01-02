#!/usr/bin/env python3
"""Per-rule hit rates and labelling samples of one installed slopvac, and their comparison.

`record` lints three sides with the binary it is given: the committed `human` and
`stated-llm` documents of the eval corpus (staged and linted by `evals.runner`), and this
repository's own docs at one git revision under that revision's `slopvac.toml`. It writes
`baseline.json` and `summary.md`: per rule and side the findings, the findings per 1,000
words, the documents hit and a fixed-seed sample to label, and the installed rule list. The
engine runs with a scratch HOME and XDG directories, offline, so no user config, state or
trust record reaches a run. A run that is not complete writes nothing.

`compare` reads two `baseline.json` files and writes `compare.json` and `compare.md`: the
per-rule deltas, the findings that one run has and the other does not, the severity changes
and the rules added to or removed from the installed list.

Two runs report the same finding when its file, source line text, column and match agree, so
a line inserted above it changes nothing. The sample takes the findings with the lowest hash
of the seed, the rule and that identity, so two versions sample the same finding alike.

The rst documents need the converter setup of `evals/README.md` (Rust ratchet): set
SLOPVAC_RST_CONVERTER to an interpreter with the pinned docutils.

Usage:
  uv run python scripts/evals/rule_baseline.py record --slopvac PATH --out DIR [--docs-ref REV]
  uv run python scripts/evals/rule_baseline.py compare BEFORE.json AFTER.json --out DIR

To compare two versions, give both `record` runs the same checkout and the same --docs-ref.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import tomllib
from collections import Counter
from collections.abc import Iterable, Mapping
from dataclasses import replace
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator, validators
from referencing import Registry, Resource

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from evals import corpuslib as lib  # noqa: E402
from evals import runner  # noqa: E402

SCHEMA = 2
CORPUS_ORIGINS = ("human", "stated-llm")
REPO_SIDE = "repo-docs"
SIDES = (*CORPUS_ORIGINS, REPO_SIDE)
TEXT_LIMIT = 300
# The only gaps a run may have: the comment rules that code-comments mode cannot run.
CODE_COMMENT_GAPS = frozenset({"comment-rules-not-run", "comment-rule-named-not-run"})
MAX_SAMPLE = 1000
MAX_RECORD_BYTES = 128 * 1024 * 1024
# The rules that the part-of-speech work changes and that are off by default. Both
# configs turn them on, so each has a hit rate and a sample; no other rule's findings change.
OPT_IN_RULES = (
    "core:ste-nouns.multiword-noun-too-long",
    "core:ste-practices.omitted-conjunction-that",
    "core:ste-practices.unclear-demonstrative-this",
    "core:ste-procedural.instruction-not-imperative",
    "core:ste-punctuation.hyphen-missing-in-compound-modifier",
    "core:ste-sentences.complex-text-not-in-vertical-list",
    "core:ste-sentences.omitted-subject",
    "core:ste-verbs.complex-tense",
    "core:ste-verbs.passive-voice",
    "core:ste-words.verb-used-as-noun",
)


class BaselineError(Exception):
    """The run or the input cannot give a complete, comparable record."""


# --- the record --------------------------------------------------------------------------


def _digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8", "surrogatepass")).hexdigest()


def _excerpt(lines: list[str], line: int, column: int) -> str:
    """The source line of a finding, cut to a window around its column when it is long."""
    text = lines[line - 1] if 0 < line <= len(lines) else ""
    if len(text) <= TEXT_LIMIT:
        return text
    start = max(0, min(column - TEXT_LIMIT // 2, len(text) - TEXT_LIMIT))
    return text[start : start + TEXT_LIMIT]


def _identity(hit: Mapping[str, Any]) -> tuple[str, str, int, str]:
    """What identifies a finding in two runs; its line number does not."""
    return hit["file"], hit["anchor"], hit["column"], hit["match"]


def _sample(
    rule: str, found: Iterable[dict[str, Any]], seed: int, size: int
) -> list[dict[str, Any]]:
    def rank(hit: Mapping[str, Any]) -> tuple[str, int]:
        parts = (seed, rule, *_identity(hit))
        return _digest("\0".join(map(str, parts))), hit["line"]

    chosen = sorted(found, key=rank)[:size]
    return sorted(chosen, key=lambda f: (f["file"], f["line"], f["column"]))


def _side_findings(docs: list[dict[str, Any]]) -> dict[str, list[dict[str, Any]]]:
    """Every finding of one side by rule, with its file, source anchor and source line."""
    by_rule: dict[str, list[dict[str, Any]]] = {}
    for doc in docs:
        lines = doc["text"].split("\n")
        for finding in doc["findings"]:
            line, column = finding["line"], finding.get("column") or 0
            match = finding.get("match", "")
            source = lines[line - 1] if 0 < line <= len(lines) else ""
            # A document-wide finding sits on line 1 without a match, and no line is its own.
            document_wide = line == 1 and not match
            by_rule.setdefault(finding["rule"], []).append(
                {
                    "file": doc["file"],
                    "line": line,
                    "column": column,
                    "match": match,
                    "severity": finding["severity"],
                    "anchor": "" if document_wide else _digest(source)[:16],
                    "text": _excerpt(lines, line, column),
                }
            )
    return by_rule


def _side_summary(docs: list[dict[str, Any]]) -> dict[str, Any]:
    texts = sorted((doc["file"], _digest(doc["text"])) for doc in docs)
    return {
        "documents": len(docs),
        "words": sum(doc["words"] for doc in docs),
        "corpus_sha256": _digest(json.dumps(texts)),
    }


def _rate(findings: int, words: int) -> float:
    return round(findings * 1000 / words, 4) if words else 0.0


def build_record(
    sides: Mapping[str, list[dict[str, Any]]],
    *,
    seed: int,
    sample_size: int,
    inventory: Iterable[str],
) -> dict[str, Any]:
    """The record of one run, from each side's documents, findings and the rule list."""
    summaries = {side: _side_summary(docs) for side, docs in sides.items()}
    rules: dict[str, dict[str, Any]] = {}
    for side, docs in sides.items():
        for rule, found in _side_findings(docs).items():
            rules.setdefault(rule, {})[side] = {
                "findings": len(found),
                "per_1000_words": _rate(len(found), summaries[side]["words"]),
                "documents_hit": len({f["file"] for f in found}),
                "hits": found,
                "sample": _sample(rule, found, seed, sample_size),
            }
    return {
        "schema": SCHEMA,
        "seed": seed,
        "sample_size": sample_size,
        "inventory": sorted(inventory),
        "sides": summaries,
        "rules": dict(sorted(rules.items())),
    }


# --- compare -----------------------------------------------------------------------------

EMPTY: dict[str, Any] = {
    "findings": 0,
    "per_1000_words": 0.0,
    "documents_hit": 0,
    "hits": [],
    "sample": [],
}
MEASURES = ("findings", "per_1000_words", "documents_hit")
CHANGES = ("new", "lost", "severity_changed")


def _delta(before: float, after: float) -> dict[str, float]:
    return {"before": before, "after": after, "delta": round(after - before, 4)}


def _grouped(
    hits: Iterable[dict[str, Any]],
) -> dict[tuple[str, str, int, str], list[dict[str, Any]]]:
    groups: dict[tuple[str, str, int, str], list[dict[str, Any]]] = {}
    for hit in hits:
        groups.setdefault(_identity(hit), []).append(hit)
    return groups


def _changes(
    before: Iterable[dict[str, Any]], after: Iterable[dict[str, Any]]
) -> dict[str, list[dict[str, Any]]]:
    """Every new, lost and re-graded finding, counting each repeat of one identity."""
    old, new = _grouped(before), _grouped(after)
    out: dict[str, list[dict[str, Any]]] = {name: [] for name in CHANGES}
    for key in sorted(set(old) | set(new)):
        gone, came = list(old.get(key, [])), []
        for hit in new.get(key, []):
            same = next((h for h in gone if h["severity"] == hit["severity"]), None)
            if same is None:
                came.append(hit)
            else:
                gone.remove(same)
        paired = min(len(gone), len(came))
        out["severity_changed"] += [
            {**hit, "was": was["severity"]} for was, hit in zip(gone, came)
        ]
        out["new"] += came[paired:]
        out["lost"] += gone[paired:]
    return out


def compare(before: Mapping[str, Any], after: Mapping[str, Any]) -> dict[str, Any]:
    """The per-rule deltas from `before` to `after`, with examples of the changed findings.

    The counts cover every finding; `after`'s seed and sample size choose the examples.
    """
    changed_sides = [
        side
        for side in sorted(set(before["sides"]) | set(after["sides"]))
        if before["sides"].get(side, {}).get("corpus_sha256")
        != after["sides"].get(side, {}).get("corpus_sha256")
    ]
    rules: dict[str, dict[str, Any]] = {}
    for rule in sorted(set(before["rules"]) | set(after["rules"])):
        old_sides = before["rules"].get(rule, {})
        new_sides = after["rules"].get(rule, {})
        for side in sorted(set(old_sides) | set(new_sides)):
            old, new = old_sides.get(side, EMPTY), new_sides.get(side, EMPTY)
            changes = _changes(old["hits"], new["hits"])
            rules.setdefault(rule, {})[side] = {
                **{name: _delta(old[name], new[name]) for name in MEASURES},
                "counts": {name: len(found) for name, found in changes.items()},
                **{
                    name: _sample(rule, found, after["seed"], after["sample_size"])
                    for name, found in changes.items()
                },
            }
    return {
        "schema": SCHEMA,
        "versions": {
            "before": before.get("slopvac", {}).get("version"),
            "after": after.get("slopvac", {}).get("version"),
        },
        "corpus_changed": changed_sides,
        "rules_added": sorted(set(after["inventory"]) - set(before["inventory"])),
        "rules_removed": sorted(set(before["inventory"]) - set(after["inventory"])),
        "rules": rules,
    }


# --- Markdown ----------------------------------------------------------------------------


def _code(text: str) -> str:
    return "`" + text.replace("`", "'").replace("|", "\\|").strip() + "`"


def _cell(entry: Mapping[str, Any] | None) -> str:
    if not entry:
        return "0"
    return (
        f"{entry['findings']} ({entry['per_1000_words']:.3f}, {entry['documents_hit']})"
    )


def summary_markdown(record: Mapping[str, Any]) -> str:
    sides = [side for side in SIDES if side in record["sides"]]
    out = [
        f"# Rule baseline: slopvac {record.get('slopvac', {}).get('version')}",
        "",
        f"Docs revision: `{record.get('docs_ref')}`. Sample seed: {record['seed']}.",
        "",
        "| Side | Documents | Words | Findings |",
        "| --- | ---: | ---: | ---: |",
    ]
    for side in sides:
        total = sum(r.get(side, EMPTY)["findings"] for r in record["rules"].values())
        info = record["sides"][side]
        out.append(f"| {side} | {info['documents']} | {info['words']} | {total} |")
    out += [
        "",
        "Each cell: findings (findings per 1,000 words, documents hit).",
        "",
        "| Rule | " + " | ".join(sides) + " |",
        "| --- |" + " ---: |" * len(sides),
    ]
    rules = sorted(
        record["rules"].items(),
        key=lambda item: (-sum(e["findings"] for e in item[1].values()), item[0]),
    )
    out += [
        f"| `{name}` | " + " | ".join(_cell(entry.get(side)) for side in sides) + " |"
        for name, entry in rules
    ]
    return "\n".join(out) + "\n"


def _changed_rows(result: Mapping[str, Any]) -> list[tuple[str, str, dict[str, Any]]]:
    rows = [
        (rule, side, entry)
        for rule, sides in result["rules"].items()
        for side, entry in sides.items()
        if any(entry[name]["delta"] for name in MEASURES)
        or any(entry["counts"].values())
    ]
    return sorted(
        rows, key=lambda row: (-abs(row[2]["findings"]["delta"]), row[0], row[1])
    )


def _arrow(value: Mapping[str, Any], spec: str = "") -> str:
    return f"{value['before']:{spec}} → {value['after']:{spec}}"


def _sample_lines(entry: Mapping[str, Any]) -> list[str]:
    labels = {"new": "new", "lost": "lost", "severity_changed": "severity"}
    return [
        f"- {label}"
        + (f" {f['was']} → {f['severity']}" if name == "severity_changed" else "")
        + f": `{f['file']}:{f['line']}` {_code(f['match'])} in {_code(f['text'])}"
        for name, label in labels.items()
        for f in entry[name]
    ]


def compare_markdown(result: Mapping[str, Any]) -> str:
    versions = result["versions"]
    out = [f"# Rule baseline: {versions['before']} → {versions['after']}", ""]
    if result["corpus_changed"]:
        sides = ", ".join(result["corpus_changed"])
        out += [f"**Warning:** the documents differ between the runs: {sides}.", ""]
    for label, name in (("added", "rules_added"), ("removed", "rules_removed")):
        if result[name]:
            listed = ", ".join(f"`{rule}`" for rule in result[name])
            out += [f"Rules {label}: {listed}.", ""]
    rows = _changed_rows(result)
    out += [
        "Rules and sides with no change are left out.",
        "",
        "| Rule | Side | Findings | Delta | Per 1,000 words | Documents hit "
        "| New | Lost | Severity changed |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    out += [
        f"| `{rule}` | {side} | {_arrow(e['findings'])} | {e['findings']['delta']:+} | "
        f"{_arrow(e['per_1000_words'], '.3f')} | {_arrow(e['documents_hit'])} | "
        + " | ".join(str(e["counts"][name]) for name in CHANGES)
        + " |"
        for rule, side, e in rows
    ]
    for rule, side, entry in rows:
        lines = _sample_lines(entry)
        if lines:
            out += ["", f"## `{rule}`, {side}", "", *lines]
    return "\n".join(out) + "\n"


# --- collect -----------------------------------------------------------------------------


def _toml(value: Any) -> str:
    """A `tomllib` value as one inline TOML value; no TOML writer is locked in uv.lock."""
    if isinstance(value, dict):
        pairs = (f"{_toml(key)} = {_toml(item)}" for key, item in value.items())
        return "{" + ", ".join(pairs) + "}"
    if isinstance(value, list):
        return "[" + ", ".join(map(_toml, value)) + "]"
    if isinstance(value, str):
        # A JSON string is a TOML basic string, except that TOML also escapes DEL.
        return json.dumps(value, ensure_ascii=False).replace("\x7f", "\\u007f")
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (datetime.date, datetime.time)):
        return value.isoformat()
    return repr(value)


def _opt_in_config(base: str) -> str:
    """The settings of `base` with the opt-in rules at `warning`."""
    try:
        config = tomllib.loads(base)
    except tomllib.TOMLDecodeError as exc:
        raise BaselineError(f"cannot turn the opt-in rules on: {exc}") from exc
    rules = config.get("rules", {})
    if not isinstance(rules, dict):
        raise BaselineError("cannot turn the opt-in rules on: `rules` is not a table")
    config["rules"] = rules | dict.fromkeys(OPT_IN_RULES, "warning")
    return "".join(f"{_toml(key)} = {_toml(item)}\n" for key, item in config.items())


def _isolate(scratch: Path) -> None:
    """Point the engine at scratch HOME and XDG directories, offline."""
    converter = os.environ.get("SLOPVAC_RST_CONVERTER")
    for name in [n for n in os.environ if n.startswith("SLOPVAC_")]:
        del os.environ[name]
    dirs = {
        "HOME": scratch / "home",
        "XDG_CONFIG_HOME": scratch / "config",
        "XDG_CACHE_HOME": scratch / "cache",
        "XDG_STATE_HOME": scratch / "state",
        "XDG_DATA_HOME": scratch / "data",
    }
    for name, path in dirs.items():
        path.mkdir(parents=True, exist_ok=True)
        os.environ[name] = str(path)
    os.environ["SLOPVAC_OFFLINE"] = "1"
    os.environ["SLOPVAC_NO_UPDATE_CHECK"] = "1"
    if converter:
        os.environ["SLOPVAC_RST_CONVERTER"] = converter
        # `evals.runner` stages rst only when it finds rst2html on PATH.
        bin_dir = str(Path(converter).parent)
        os.environ["PATH"] = bin_dir + os.pathsep + os.environ.get("PATH", "")


def _is_corpus(doc: Mapping[str, Any]) -> bool:
    """The committed human and stated-llm documents, as the accuracy baseline reads them."""
    return bool(doc.get("committed")) and doc["origin"] in CORPUS_ORIGINS


# JSON Schema reads 1.0 as an integer, but a count or a slice bound here must be an int.
_Validator = validators.extend(
    Draft202012Validator,
    type_checker=Draft202012Validator.TYPE_CHECKER.redefine(
        "integer", lambda _, value: type(value) is int
    ),
)


def _validator(schema: Mapping[str, Any]) -> Draft202012Validator:
    published = [
        json.loads(path.read_text(encoding="utf-8"))
        for path in (ROOT / "schemas" / "v3").glob("*.schema.json")
    ]
    registry = Registry().with_resources(
        (s["$id"], Resource.from_contents(s)) for s in published
    )
    return _Validator(schema, registry=registry)


def _validate(data: Any, schema: Mapping[str, Any], what: str) -> None:
    error = next(_validator(schema).iter_errors(data), None)
    if error is not None:
        # The path and keyword only: the message would repeat the data.
        raise BaselineError(
            f"{what} breaks its schema at {error.json_path} ({error.validator})"
        )


def _validate_output(data: Any, name: str) -> None:
    """Check engine output against the published schema `name` of this checkout."""
    path = ROOT / "schemas" / "v3" / f"{name}.schema.json"
    _validate(data, json.loads(path.read_text(encoding="utf-8")), f"the {name} output")


class _CheckedEngine(runner.Engine):
    """An engine whose every lint report must match the lint report schema."""

    def lint_run(
        self,
        paths: Iterable[Path],
        extra: Iterable[str] = (),
        stdin: str | None = None,
    ) -> tuple[dict[str, Any], int]:
        try:
            report, status = super().lint_run(paths, extra, stdin)
        except TypeError as exc:
            raise BaselineError("lint printed JSON that is not a report") from exc
        _validate_output(report, "lint-report")
        return report, status


def _read(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


def _doc(file: str, text: str, findings: list[dict[str, Any]]) -> dict[str, Any]:
    return {
        "file": file,
        "text": text,
        "words": len(text.split()),
        "findings": findings,
    }


def _require_complete(results: Mapping[str, Any]) -> None:
    if results["skipped"]:
        first = next(iter(results["skipped"].items()))
        raise BaselineError(
            f"{len(results['skipped'])} corpus documents were skipped, first {first[0]}: "
            f"{first[1]} (rst needs SLOPVAC_RST_CONVERTER, see evals/README.md)"
        )
    for batch in results["batches"]:
        gaps = {
            entry["code"]
            for doc_id in batch["documents"]
            for entry in results["documents"][doc_id].get("unchecked_entries", [])
        }
        allowed = CODE_COMMENT_GAPS if batch["kind"] == "code" else frozenset()
        # Exit 2 is complete only when the documented gaps are all that explain it.
        explained = batch["exit"] == 2 and gaps and not batch["notices"]
        if gaps - allowed or not (batch["exit"] in (0, 1) or explained):
            raise BaselineError(
                f"the lint of {batch['documents'][0]} and its batch was incomplete: "
                f"exit {batch['exit']}, unchecked {sorted(gaps)}"
            )


def _slim(finding: Mapping[str, Any], match: str) -> dict[str, Any]:
    return {
        "rule": finding.get("rule") or finding["rule_id"],
        "line": finding["line"],
        "column": finding.get("column") or 0,
        "match": finding.get(match) or "",
        "severity": finding["severity"],
    }


def corpus_sides(
    engine: runner.Engine, scratch: Path
) -> dict[str, list[dict[str, Any]]]:
    manifest = lib.load_manifest()
    corpus = [doc for doc in manifest["documents"] if _is_corpus(doc)]
    texts = {doc["id"]: _read(lib.committed_file(doc)) for doc in corpus}
    stage_root = scratch / "stage"
    stage_root.mkdir()
    # The nearest config of every staged file, so none above the scratch directory applies.
    _ = (stage_root / "slopvac.toml").write_text(
        _opt_in_config("schema_version = 3\n"), encoding="utf-8"
    )
    results = runner.run_engine(
        engine, manifest, lib.DEFAULT_CACHE, select=_is_corpus, stage_root=stage_root
    )
    _require_complete(results)
    sides: dict[str, list[dict[str, Any]]] = {origin: [] for origin in CORPUS_ORIGINS}
    for doc in corpus:
        # The findings belong to the text the engine read, so a later edit ends the run.
        if _read(lib.committed_file(doc)) != texts[doc["id"]]:
            raise BaselineError(f"{doc['id']} changed during the run")
        found = results["documents"][doc["id"]]["findings"]
        sides[doc["origin"]].append(
            _doc(
                f"evals/{doc['path']}",
                texts[doc["id"]],
                [_slim(f, "text") for f in found],
            )
        )
    return sides


def _run(argv: list[str], **kwargs: Any) -> str:
    proc = subprocess.run(argv, capture_output=True, text=True, check=False, **kwargs)
    if proc.returncode != 0:
        raise BaselineError(
            f"{Path(argv[0]).name} exited {proc.returncode}: {proc.stderr.strip()[:500]}"
        )
    return proc.stdout.strip()


def export_revision(ref: str, scratch: Path) -> tuple[str, Path]:
    """The commit of `ref` and a copy of its tree, which later commits cannot change."""
    git = ["git", "-C", str(ROOT)]
    commit = _run(
        [*git, "rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}"]
    )
    archive, tree = scratch / "repo.tar", scratch / "repo"
    _run([*git, "archive", "--format=tar", "-o", str(archive), commit])
    tree.mkdir()
    _run(["tar", "-x", "-f", str(archive), "-C", str(tree)])
    return commit, tree


def _trust(tree: Path) -> dict[str, str]:
    """`SLOPVAC_TRUST` for the revision's own `terms` plugin, from its validated pin."""
    pin = tree / ".slopvac" / "ci-trust.txt"
    if not pin.is_file():
        return {}
    reader = ROOT / "scripts" / "ci" / "terms_trust.py"
    digest = _run([sys.executable, str(reader), "--print-validated", str(pin)])
    return {"SLOPVAC_TRUST": digest}


def prose_targets() -> list[str]:
    """The targets of the repository's prose gate, from the workflow that runs it."""
    workflow = _read(ROOT / ".github" / "workflows" / "test.yml")
    found = re.findall(r"^ +targets=\(([^)$\"]+)\)$", workflow, re.MULTILINE)
    if len(found) != 1:
        raise BaselineError("test.yml does not define one prose `targets=(...)` list")
    return found[0].split()


def _markdown(tree: Path, targets: list[str]) -> list[str]:
    """Every Markdown file of `targets`, excluded or not."""
    files: set[str] = set()
    for target in targets:
        path = tree / target
        found = [path] if path.is_file() else path.rglob("*.md")
        files.update(p.relative_to(tree).as_posix() for p in found)
    return sorted(files)


def _lint_docs(
    engine: runner.Engine, tree: Path, paths: list[str]
) -> list[dict[str, Any]]:
    """The documents of one complete lint of `paths` in `tree`."""
    report, status = replace(engine, cwd=tree).lint_run([Path(p) for p in paths])
    # 1 is a failed gate, which still reports every finding; 2 is an incomplete run.
    unchecked = [d["path"] for d in report["documents"] if d["unchecked"]]
    if status not in (0, 1) or unchecked:
        raise BaselineError(
            f"lint of the repo docs was incomplete: exit {status}, "
            f"{len(unchecked)} documents with unchecked entries"
        )
    return report["documents"]


def repo_side(engine: runner.Engine, tree: Path) -> list[dict[str, Any]]:
    config = tree / "slopvac.toml"
    _ = config.write_text(_opt_in_config(_read(config)), encoding="utf-8")
    targets = [t for t in prose_targets() if (tree / t).exists()]
    if not targets:
        raise BaselineError("the docs revision holds none of the prose targets")
    documents = _lint_docs(engine, tree, targets)
    reported = [entry["path"] for entry in documents]
    # slopvac applies `exclude` to a named file too, so naming every file gives the set
    # that the lint of the targets must report, by slopvac's own rules.
    named = _lint_docs(engine, tree, _markdown(tree, targets))
    missing = sorted({entry["path"] for entry in named} - set(reported))
    if missing or len(reported) != len(set(reported)):
        raise BaselineError(
            f"lint of the repo docs reported {len(reported)} documents and left out "
            f"{len(missing)}, first {missing[:1]}"
        )
    return [
        _doc(
            entry["path"],
            _read(tree / entry["path"]),
            [_slim(f, "matched_text") for f in entry["findings"]],
        )
        for entry in documents
    ]


def rule_inventory(slopvac: Path, tree: Path) -> list[str]:
    """The ids of every rule the installed binary lists in the docs revision."""
    out = _run([str(slopvac), "rules", "--format", "json"], cwd=tree)
    try:
        data = json.loads(out)
    except ValueError as exc:
        raise BaselineError(f"slopvac rules printed no JSON: {exc}") from exc
    _validate_output(data, "rules-output")
    return [rule["id"] for rule in data["rules"]]


def record(slopvac: Path, ref: str, *, seed: int, sample_size: int) -> dict[str, Any]:
    """Lint all three sides with `slopvac`. Changes this process's environment."""
    if not 1 <= sample_size <= MAX_SAMPLE:
        raise BaselineError(f"--sample must be from 1 to {MAX_SAMPLE}")
    if not slopvac.is_file():
        raise BaselineError(f"--slopvac {slopvac} is not a file")
    # A version manager's shim is a link to the manager, which needs the user's HOME.
    if not slopvac.resolve().name.startswith("slopvac"):
        raise BaselineError(
            f"--slopvac {slopvac} is a shim for {slopvac.resolve().name}; pass the "
            "installed binary, such as the path `mise which slopvac` prints"
        )
    engine = _CheckedEngine.parse(shlex.quote(str(slopvac)))
    with tempfile.TemporaryDirectory(prefix="slopvac-baseline-") as tmp:
        scratch = Path(tmp).resolve()
        commit, tree = export_revision(ref, scratch)
        _isolate(scratch)
        version = _run([str(slopvac), "--version"])
        if not version.startswith("slopvac "):
            raise BaselineError(f"--slopvac {slopvac} --version does not name slopvac")
        sides = corpus_sides(engine, scratch)
        os.environ.update(_trust(tree))
        sides[REPO_SIDE] = repo_side(engine, tree)
        out = build_record(
            sides,
            seed=seed,
            sample_size=sample_size,
            inventory=rule_inventory(slopvac, tree),
        )
    out["slopvac"] = {
        "version": version.removeprefix("slopvac "),
        "sha256": hashlib.sha256(slopvac.read_bytes()).hexdigest(),
    }
    out["docs_ref"] = commit
    out["opt_in_rules"] = list(OPT_IN_RULES)
    check_record(out, "this run")
    return out


# --- a stored record ---------------------------------------------------------------------


def _object(**properties: Any) -> dict[str, Any]:
    return {"type": "object", "required": list(properties), "properties": properties}


_COUNT: dict[str, Any] = {"type": "integer", "minimum": 0}
_TEXT: dict[str, Any] = {"type": "string"}
_HITS: dict[str, Any] = {"type": "array", "items": {"$ref": "#/$defs/hit"}}
RECORD_SCHEMA: dict[str, Any] = {
    **_object(
        schema={"const": SCHEMA},
        seed={"type": "integer"},
        sample_size={"type": "integer", "minimum": 1, "maximum": MAX_SAMPLE},
        inventory={"type": "array", "items": _TEXT, "minItems": 1},
        slopvac=_object(version=_TEXT),
        sides=_object(**{side: {"$ref": "#/$defs/side"} for side in SIDES}),
        rules={
            "type": "object",
            "additionalProperties": {
                "type": "object",
                "propertyNames": {"enum": list(SIDES)},
                "additionalProperties": {"$ref": "#/$defs/measured"},
            },
        },
    ),
    "$defs": {
        "side": _object(
            documents={"type": "integer", "minimum": 1},
            words={"type": "integer", "minimum": 1},
            corpus_sha256=_TEXT,
        ),
        "measured": _object(
            findings=_COUNT,
            per_1000_words={"type": "number", "minimum": 0},
            documents_hit=_COUNT,
            hits=_HITS,
            sample=_HITS,
        ),
        "hit": _object(
            file=_TEXT,
            line=_COUNT,
            column=_COUNT,
            match=_TEXT,
            severity=_TEXT,
            anchor=_TEXT,
            text=_TEXT,
        ),
    },
}


def check_record(data: Any, what: str) -> None:
    """Refuse a record whose shape, counts or sample do not agree with its findings."""
    _validate(data, RECORD_SCHEMA, what)
    for rule, sides in data["rules"].items():
        for side, entry in sides.items():
            hits = entry["hits"]
            counted = (
                len(hits),
                _rate(len(hits), data["sides"][side]["words"]),
                len({hit["file"] for hit in hits}),
            )
            sample = _sample(rule, hits, data["seed"], data["sample_size"])
            if tuple(entry[name] for name in MEASURES) != counted or (
                entry["sample"] != sample
            ):
                raise BaselineError(
                    f"{what}: the counts or sample of {rule}, {side} do not match its hits"
                )


# --- command line ------------------------------------------------------------------------


def _check_out(out: Path) -> None:
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        raise BaselineError(f"--out {out} already holds something; name a new directory")


def _write(out: Path, files: Mapping[str, str]) -> None:
    """Publish `files` as the new directory `out`, all of them or none."""
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".rule-baseline-") as tmp:
        staged = Path(tmp) / "out"
        staged.mkdir()
        for name, text in files.items():
            _ = (staged / name).write_text(text, encoding="utf-8")
        # One rename, which fails when `out` gained content meanwhile.
        _ = staged.rename(out)


def _json(data: Mapping[str, Any]) -> str:
    return json.dumps(data, indent=1, ensure_ascii=False) + "\n"


def _load(path: Path) -> dict[str, Any]:
    try:
        with path.open("rb") as stream:
            raw = stream.read(MAX_RECORD_BYTES + 1)
        if len(raw) > MAX_RECORD_BYTES:
            raise BaselineError(f"{path} is over {MAX_RECORD_BYTES} bytes")
        data = json.loads(raw.decode("utf-8"))
    except (ValueError, RecursionError) as exc:
        raise BaselineError(f"cannot read {path}: {exc}") from exc
    check_record(data, str(path))
    return data


def cmd_record(args: argparse.Namespace) -> None:
    out = Path(args.out)
    _check_out(out)
    data = record(
        # Not `resolve`: a shim must be seen as the link it is.
        Path(args.slopvac).absolute(),
        args.docs_ref,
        seed=args.seed,
        sample_size=args.sample,
    )
    _write(out, {"baseline.json": _json(data), "summary.md": summary_markdown(data)})
    totals = Counter(
        {
            side: sum(r.get(side, EMPTY)["findings"] for r in data["rules"].values())
            for side in data["sides"]
        }
    )
    print(
        f"slopvac {data['slopvac']['version']}: {dict(totals)} findings, "
        f"{len(data['rules'])} rules; wrote {args.out}"
    )


def cmd_compare(args: argparse.Namespace) -> None:
    out = Path(args.out)
    _check_out(out)
    result = compare(_load(Path(args.before)), _load(Path(args.after)))
    _write(
        out, {"compare.json": _json(result), "compare.md": compare_markdown(result)}
    )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    sub = parser.add_subparsers(required=True)
    rec = sub.add_parser("record", help="lint with one installed binary")
    rec.add_argument("--slopvac", required=True, help="the installed slopvac binary")
    rec.add_argument("--out", required=True, help="output directory")
    rec.add_argument("--docs-ref", default="HEAD", help="revision of the repo docs")
    rec.add_argument("--seed", type=int, default=1)
    rec.add_argument("--sample", type=int, default=20)
    rec.set_defaults(func=cmd_record)
    cmp_ = sub.add_parser("compare", help="compare two baseline.json files")
    cmp_.add_argument("before")
    cmp_.add_argument("after")
    cmp_.add_argument("--out", required=True, help="output directory")
    cmp_.set_defaults(func=cmd_compare)
    args = parser.parse_args(argv)
    try:
        args.func(args)
    except (BaselineError, runner.EngineError, OSError) as exc:
        print(f"rule_baseline: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
