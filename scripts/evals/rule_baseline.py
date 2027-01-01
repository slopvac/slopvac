#!/usr/bin/env python3
"""Per-rule hit rates and labelling samples of one installed slopvac, and their comparison.

`record` lints three sides with the binary it is given: the committed `human` and
`stated-llm` documents of the eval corpus (staged and linted by `evals.runner`), and this
repository's own docs at one git revision under that revision's `slopvac.toml`. It writes
`baseline.json` and `summary.md`: per rule and side the findings, the findings per 1,000
words, the documents hit and a fixed-seed sample to label. The engine runs with a scratch
HOME and XDG directories, offline, so no user config, state or trust record reaches a run.

`compare` reads two `baseline.json` files and writes `compare.json` and `compare.md`: the
per-rule deltas, and the sample findings that one run has and the other does not.

The sample takes the findings with the lowest hash of the seed, the rule and the finding,
so two versions that report the same finding sample it alike. Each record also keeps the key
of every finding, so a finding counts as new or lost only when the other run does not report
it at all.

The rst documents need the converter setup of `evals/README.md` (Rust ratchet): set
SLOPVAC_RST_CONVERTER to an interpreter with the pinned docutils.

Usage:
  python3 scripts/evals/rule_baseline.py record --slopvac PATH --out DIR [--docs-ref REV]
  python3 scripts/evals/rule_baseline.py compare BEFORE.json AFTER.json --out DIR

To compare two versions, give both `record` runs the same checkout and the same --docs-ref.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shlex
import subprocess
import sys
import tempfile
from collections import Counter
from collections.abc import Mapping
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from evals import corpuslib as lib  # noqa: E402
from evals import runner  # noqa: E402

SCHEMA = 1
CORPUS_ORIGINS = ("human", "stated-llm")
REPO_SIDE = "repo-docs"
SIDES = (*CORPUS_ORIGINS, REPO_SIDE)
# The targets of the repository's prose gate (the `fast-checks` job of test.yml).
REPO_TARGETS = (
    "README.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "THREAT_MODEL.md",
    "AGENTS.md",
    "SUPPORT.md",
    "docs",
)
TEXT_LIMIT = 300
UNREAD_CODES = frozenset({"rst-converter-missing", "rst-unchecked"})
# The rules that rc.19's part-of-speech work changes and that are off by default. Both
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


def finding_key(file: str, finding: Mapping[str, Any]) -> str:
    """What identifies a finding in two runs over the same text."""
    match = _digest(finding.get("match", ""))[:8]
    return f"{file}:{finding['line']}:{finding.get('column') or 0}:{match}"


def _excerpt(lines: list[str], line: int, column: int) -> str:
    """The source line of a finding, cut to a window around its column when it is long."""
    text = lines[line - 1] if 0 < line <= len(lines) else ""
    if len(text) <= TEXT_LIMIT:
        return text
    start = max(0, min(column - TEXT_LIMIT // 2, len(text) - TEXT_LIMIT))
    return text[start : start + TEXT_LIMIT]


def _sample(
    rule: str, found: list[dict[str, Any]], seed: int, size: int
) -> list[dict[str, Any]]:
    ranked = sorted(found, key=lambda f: _digest(f"{seed}\0{rule}\0{f['key']}"))
    return sorted(ranked[:size], key=lambda f: (f["file"], f["line"], f["column"]))


def _side_findings(docs: list[dict[str, Any]]) -> dict[str, list[dict[str, Any]]]:
    """Every finding of one side by rule, with its file, key and source line."""
    by_rule: dict[str, list[dict[str, Any]]] = {}
    for doc in docs:
        lines = doc["text"].split("\n")
        for finding in doc["findings"]:
            column = finding.get("column") or 0
            by_rule.setdefault(finding["rule"], []).append(
                {
                    "key": finding_key(doc["file"], finding),
                    "file": doc["file"],
                    "line": finding["line"],
                    "column": column,
                    "match": finding.get("match", ""),
                    "text": _excerpt(lines, finding["line"], column),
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
    sides: Mapping[str, list[dict[str, Any]]], *, seed: int, sample_size: int
) -> dict[str, Any]:
    """The record of one run, from each side's documents and their findings."""
    summaries = {side: _side_summary(docs) for side, docs in sides.items()}
    rules: dict[str, dict[str, Any]] = {}
    for side, docs in sides.items():
        for rule, found in _side_findings(docs).items():
            rules.setdefault(rule, {})[side] = {
                "findings": len(found),
                "per_1000_words": _rate(len(found), summaries[side]["words"]),
                "documents_hit": len({f["file"] for f in found}),
                "keys": sorted(f["key"] for f in found),
                "sample": _sample(rule, found, seed, sample_size),
            }
    return {
        "schema": SCHEMA,
        "seed": seed,
        "sample_size": sample_size,
        "sides": summaries,
        "rules": dict(sorted(rules.items())),
    }


# --- compare -----------------------------------------------------------------------------

EMPTY: dict[str, Any] = {
    "findings": 0,
    "per_1000_words": 0.0,
    "documents_hit": 0,
    "keys": [],
    "sample": [],
}


def _delta(before: float, after: float) -> dict[str, float]:
    return {"before": before, "after": after, "delta": round(after - before, 4)}


def _compare_side(before: Mapping[str, Any], after: Mapping[str, Any]) -> dict[str, Any]:
    old_keys, new_keys = set(before["keys"]), set(after["keys"])
    return {
        **{
            name: _delta(before[name], after[name])
            for name in ("findings", "per_1000_words", "documents_hit")
        },
        "new": [f for f in after["sample"] if f["key"] not in old_keys],
        "lost": [f for f in before["sample"] if f["key"] not in new_keys],
    }


def _compare_rule(before: Mapping[str, Any], after: Mapping[str, Any]) -> dict[str, Any]:
    return {
        side: _compare_side(before.get(side, EMPTY), after.get(side, EMPTY))
        for side in sorted(set(before) | set(after))
    }


def compare(before: Mapping[str, Any], after: Mapping[str, Any]) -> dict[str, Any]:
    """Per-rule deltas from `before` to `after`, and the new or lost sample findings."""
    changed = [
        side
        for side in sorted(set(before["sides"]) | set(after["sides"]))
        if before["sides"].get(side, {}).get("corpus_sha256")
        != after["sides"].get(side, {}).get("corpus_sha256")
    ]
    names = sorted(set(before["rules"]) | set(after["rules"]))
    return {
        "schema": SCHEMA,
        "versions": {
            "before": before.get("slopvac", {}).get("version"),
            "after": after.get("slopvac", {}).get("version"),
        },
        "corpus_changed": changed,
        "rules": {
            name: _compare_rule(
                before["rules"].get(name, {}), after["rules"].get(name, {})
            )
            for name in names
        },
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
        if entry["findings"]["delta"] or entry["new"] or entry["lost"]
    ]
    return sorted(
        rows, key=lambda row: (-abs(row[2]["findings"]["delta"]), row[0], row[1])
    )


def _arrow(value: Mapping[str, Any], spec: str = "") -> str:
    return f"{value['before']:{spec}} → {value['after']:{spec}}"


def _sample_lines(entry: Mapping[str, Any]) -> list[str]:
    return [
        f"- {label}: `{f['file']}:{f['line']}` {_code(f['match'])} in {_code(f['text'])}"
        for label in ("new", "lost")
        for f in entry[label]
    ]


def compare_markdown(result: Mapping[str, Any]) -> str:
    versions = result["versions"]
    out = [f"# Rule baseline: {versions['before']} → {versions['after']}", ""]
    if result["corpus_changed"]:
        sides = ", ".join(result["corpus_changed"])
        out += [f"**Warning:** the documents differ between the runs: {sides}.", ""]
    rows = _changed_rows(result)
    out += [
        "Rules and sides with no change are left out.",
        "",
        "| Rule | Side | Findings | Delta | Per 1,000 words | Documents hit |",
        "| --- | --- | ---: | ---: | ---: | ---: |",
    ]
    out += [
        f"| `{rule}` | {side} | {_arrow(e['findings'])} | {e['findings']['delta']:+} | "
        f"{_arrow(e['per_1000_words'], '.3f')} | {_arrow(e['documents_hit'])} |"
        for rule, side, e in rows
    ]
    for rule, side, entry in rows:
        lines = _sample_lines(entry)
        if lines:
            out += ["", f"## `{rule}`, {side}", "", *lines]
    return "\n".join(out) + "\n"


# --- collect -----------------------------------------------------------------------------


def _opt_in_config(base: str) -> str:
    """`base` with the opt-in rules on. A `base` with its own [rules] table fails to parse."""
    levels = "".join(f'"{rule}" = "warning"\n' for rule in OPT_IN_RULES)
    return f"{base}\n[rules]\n{levels}"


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


def _doc(file: str, path: Path, findings: list[dict[str, Any]]) -> dict[str, Any]:
    text = path.read_text(encoding="utf-8", errors="replace")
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
    unread = sorted(
        doc_id
        for doc_id, result in results["documents"].items()
        if any(u["code"] in UNREAD_CODES for u in result.get("unchecked_entries", []))
    )
    if unread:
        raise BaselineError(
            f"{len(unread)} corpus documents were not read, first {unread[0]}"
        )


def _slim(finding: Mapping[str, Any], match: str) -> dict[str, Any]:
    return {
        "rule": finding.get("rule") or finding["rule_id"],
        "line": finding["line"],
        "column": finding.get("column") or 0,
        "match": finding.get(match) or "",
    }


def corpus_sides(slopvac: Path, scratch: Path) -> dict[str, list[dict[str, Any]]]:
    manifest = lib.load_manifest()
    stage_root = scratch / "stage"
    stage_root.mkdir()
    # The nearest config of every staged file, so none above the scratch directory applies.
    _ = (stage_root / "slopvac.toml").write_text(
        _opt_in_config("schema_version = 3\n"), encoding="utf-8"
    )
    results = runner.run_engine(
        runner.Engine.parse(shlex.quote(str(slopvac))),
        manifest,
        lib.DEFAULT_CACHE,
        select=_is_corpus,
        stage_root=stage_root,
    )
    _require_complete(results)
    sides: dict[str, list[dict[str, Any]]] = {origin: [] for origin in CORPUS_ORIGINS}
    for doc in filter(_is_corpus, manifest["documents"]):
        found = results["documents"][doc["id"]]["findings"]
        sides[doc["origin"]].append(
            _doc(
                f"evals/{doc['path']}",
                lib.committed_file(doc),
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


def repo_side(slopvac: Path, tree: Path) -> list[dict[str, Any]]:
    config = tree / "slopvac.toml"
    _ = config.write_text(
        _opt_in_config(config.read_text(encoding="utf-8")), encoding="utf-8"
    )
    targets = [t for t in REPO_TARGETS if (tree / t).exists()]
    proc = subprocess.run(
        [str(slopvac), "lint", *targets, "--format", "json"],
        cwd=tree,
        env={**os.environ, **_trust(tree)},
        capture_output=True,
        text=True,
        check=False,
    )
    # 1 is a failed gate, which still reports every finding; 2 is an incomplete run.
    if proc.returncode not in (0, 1):
        detail = proc.stderr.strip() or proc.stdout.strip()[-500:]
        raise BaselineError(
            f"lint of the repo docs exited {proc.returncode}: {detail[:500]}"
        )
    return [
        _doc(
            entry["path"],
            tree / entry["path"],
            [_slim(f, "matched_text") for f in entry["findings"]],
        )
        for entry in json.loads(proc.stdout)["documents"]
    ]


def record(slopvac: Path, ref: str, *, seed: int, sample_size: int) -> dict[str, Any]:
    """Lint all three sides with `slopvac`. Changes this process's environment."""
    if not slopvac.is_file():
        raise BaselineError(f"--slopvac {slopvac} is not a file")
    with tempfile.TemporaryDirectory(prefix="slopvac-baseline-") as tmp:
        scratch = Path(tmp).resolve()
        commit, tree = export_revision(ref, scratch)
        _isolate(scratch)
        version = _run([str(slopvac), "--version"])
        sides = corpus_sides(slopvac, scratch)
        sides[REPO_SIDE] = repo_side(slopvac, tree)
        out = build_record(sides, seed=seed, sample_size=sample_size)
    out["slopvac"] = {
        "version": version.removeprefix("slopvac "),
        "sha256": hashlib.sha256(slopvac.read_bytes()).hexdigest(),
    }
    out["docs_ref"] = commit
    out["opt_in_rules"] = list(OPT_IN_RULES)
    return out


# --- command line ------------------------------------------------------------------------


def _write(out: Path, name: str, data: Mapping[str, Any], md: str, text: str) -> None:
    out.mkdir(parents=True, exist_ok=True)
    (out / name).write_text(
        json.dumps(data, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    (out / md).write_text(text, encoding="utf-8")


def _load(path: Path) -> dict[str, Any]:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        raise BaselineError(f"cannot read {path}: {exc}") from exc
    if not isinstance(data, dict) or data.get("schema") != SCHEMA or "rules" not in data:
        raise BaselineError(f"{path} is not a rule baseline of schema {SCHEMA}")
    return data


def cmd_record(args: argparse.Namespace) -> None:
    data = record(
        Path(args.slopvac).resolve(),
        args.docs_ref,
        seed=args.seed,
        sample_size=args.sample,
    )
    _write(Path(args.out), "baseline.json", data, "summary.md", summary_markdown(data))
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
    result = compare(_load(Path(args.before)), _load(Path(args.after)))
    _write(Path(args.out), "compare.json", result, "compare.md", compare_markdown(result))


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
    except (BaselineError, runner.EngineError) as exc:
        print(f"rule_baseline: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
