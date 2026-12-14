"""Score `slopvac claims` against the planted edits of the rewrite-pair documents.

A rewrite pair is a human document with fact edits planted by `build_derived`
(`source.edits`: kind, line, detail, original sentence). `slopvac claims
--original <parent> <pair>` must list each planted edit. An edit counts as listed
when the report holds a `changed` claim whose `original` sentence is the planted
one, or a `dropped` entry with that text. A planted edit that the aligner turns
into a drop plus an added sentence still counts, since a reviewer sees the lost
claim. Sentences are compared with runs of whitespace collapsed.

`run_claims` produces the input file once per round, offline (no model runs):

    python -m evals claims --engine <venv>/bin/slopvac --out claims.json

`python -m evals check --claims claims.json` scores it.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
from collections import defaultdict
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from . import runner

CLAIMS_SCHEMA = 1


def _norm(text: str) -> str:
    return " ".join(text.split())


def _engine_output(engine: runner.Engine, *args: str, cwd: Path) -> str:
    proc = subprocess.run(
        [*engine.command, *args], capture_output=True, text=True, cwd=cwd, check=False
    )
    if proc.returncode != 0:
        raise runner.EngineError(
            f"{engine.name} {' '.join(args)} exited {proc.returncode}"
        )
    return proc.stdout


def engine_identity(engine: runner.Engine, cwd: Path) -> dict[str, Any]:
    """Name, command and version, the identity that `evals run` records in results."""
    words = _engine_output(engine, "--version", cwd=cwd).split()
    if not words:
        raise runner.EngineError(f"{engine.name} --version printed nothing")
    return {
        "name": engine.name,
        "command": list(engine.command),
        "version": words[-1],
        "sha256": runner.binary_digest(engine.command),
    }


def engine_rules(engine: runner.Engine, cwd: Path) -> list[dict[str, Any]]:
    """Id, severity and `ai_signal` of every rule, from `slopvac rules --format json`."""
    try:
        report = json.loads(_engine_output(engine, "rules", "--format", "json", cwd=cwd))
        rules = report["rules"]
        return [
            {"id": r["id"], "severity": r["severity"], "ai_signal": r.get("ai_signal")}
            for r in rules
        ]
    except (json.JSONDecodeError, KeyError, TypeError) as exc:
        raise runner.EngineError(f"{engine.name} rules printed no usable rule list") from exc


def run_claims(
    engine: runner.Engine, manifest: Mapping[str, Any], cache: Path
) -> dict[str, Any]:
    """Run `claims` on every rewrite pair and return the stored input of `check`."""
    docs = {d["id"]: d for d in manifest["documents"]}
    reports: dict[str, Any] = {}
    with tempfile.TemporaryDirectory(prefix="slopvac-claims-") as tmp:
        stage = Path(tmp)
        identity = engine_identity(engine, stage)
        rules = engine_rules(engine, stage)
        for doc in manifest["documents"]:
            if doc["origin"] != "rewrite-pair":
                continue
            parent = docs[doc["source"]["parents"][0]]
            suffix = runner.PROSE_SUFFIX.get(doc["format"], ".txt")
            original, revised = stage / f"original{suffix}", stage / f"revised{suffix}"
            shutil.copyfile(runner.text_path(parent, cache), original)
            shutil.copyfile(runner.text_path(doc, cache), revised)
            proc = subprocess.run(
                [
                    *engine.command,
                    "claims",
                    "--original",
                    str(original),
                    "--format",
                    "json",
                    str(revised),
                ],
                capture_output=True,
                text=True,
                cwd=stage,
                check=False,
            )
            try:
                report = json.loads(proc.stdout)
            except json.JSONDecodeError as exc:
                raise runner.EngineError(
                    f"{engine.name} claims for {doc['id']} exited {proc.returncode} "
                    "with no report"
                ) from exc
            try:
                validate_report(report, doc["id"])
            except runner.EngineError as exc:
                raise runner.EngineError(f"{engine.name} claims: {exc}") from exc
            reports[doc["id"]] = report
    return {
        "schema": CLAIMS_SCHEMA,
        "engine": identity,
        "rules": rules,
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": reports,
    }


def load_claims(path: Path) -> dict[str, Any]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or data.get("schema") != CLAIMS_SCHEMA:
        raise runner.EngineError(
            f"{path}: field schema must be {CLAIMS_SCHEMA}, not "
            f"{data.get('schema') if isinstance(data, dict) else data!r}"
        )
    if not isinstance(data.get("documents"), dict):
        raise runner.EngineError(f"{path}: field documents must be an object")
    for doc_id, report in data["documents"].items():
        try:
            validate_report(report, doc_id)
        except runner.EngineError as exc:
            raise runner.EngineError(f"{path}: {exc}") from exc
    return data


def dump_claims(data: Mapping[str, Any], path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")


def validate_report(report: Any, doc_id: str) -> None:
    """Raise EngineError naming the document and field when a claims report is malformed."""
    where = f"report for {doc_id}"
    if not isinstance(report, dict):
        raise runner.EngineError(f"{where} is not an object")
    for key in ("claims", "dropped"):
        if not isinstance(report.get(key), list):
            raise runner.EngineError(f"{where}: field {key} must be an array")
    for i, claim in enumerate(report["claims"]):
        if not isinstance(claim, dict) or claim.get("change") not in ("changed", "added"):
            raise runner.EngineError(f"{where}: claims[{i}].change must be changed or added")
        if not isinstance(claim.get("text"), str):
            raise runner.EngineError(f"{where}: claims[{i}].text must be a string")
        if claim["change"] == "changed" and not isinstance(claim.get("original"), str):
            raise runner.EngineError(f"{where}: claims[{i}].original must be a string")
    for i, dropped in enumerate(report["dropped"]):
        if not isinstance(dropped, dict) or not isinstance(dropped.get("text"), str):
            raise runner.EngineError(f"{where}: dropped[{i}].text must be a string")


def check_identity(claims: Mapping[str, Any], results: Mapping[str, Any]) -> None:
    """Refuse a claims file that another engine produced than the results file's.

    Both files record the engine name, command, version and binary SHA-256. A
    mismatch or a missing value means the claims evidence may belong to another
    candidate.
    """
    mine, theirs = claims.get("engine"), results.get("engine")
    if not isinstance(mine, dict) or not isinstance(theirs, dict):
        raise runner.EngineError("claims and results must both record the engine")
    for key in ("name", "command", "version", "sha256"):
        if mine.get(key) is None or theirs.get(key) is None:
            raise runner.EngineError(
                f"engine {key} is missing from the {'claims' if mine.get(key) is None else 'results'} "
                "file; run `evals claims` and `evals run` again with this version of the harness"
            )
        if mine[key] != theirs[key]:
            raise runner.EngineError(
                f"claims engine {key} {mine.get(key)!r} differs from the results' "
                f"{theirs.get(key)!r}; run `evals claims` with the engine of `evals run`"
            )


def score_claims(manifest: Mapping[str, Any], claims: Mapping[str, Any]) -> dict[str, Any]:
    """Return recall over all planted edits and per edit kind.

    Raises `runner.EngineError` naming a rewrite pair that has no report.
    """
    recorded = (claims.get("corpus") or {}).get("manifest_sha256")
    if recorded != runner.manifest_digest(manifest):
        raise runner.EngineError(
            "claims were recorded against a different manifest; run `evals claims` again"
        )
    reports = claims["documents"]
    by_kind: dict[str, list[int]] = defaultdict(lambda: [0, 0])
    missed: list[dict[str, Any]] = []
    for doc in manifest["documents"]:
        if doc["origin"] != "rewrite-pair":
            continue
        report = reports.get(doc["id"])
        if report is None:
            raise runner.EngineError(
                f"claims input has no report for rewrite pair {doc['id']}"
            )
        validate_report(report, doc["id"])
        seen = {
            _norm(c["original"])
            for c in report.get("claims", [])
            if c.get("change") == "changed" and "original" in c
        } | {_norm(d["text"]) for d in report.get("dropped", [])}
        for edit in doc["source"]["edits"]:
            cell = by_kind[edit["kind"]]
            cell[1] += 1
            if _norm(edit["original_sentence"]) in seen:
                cell[0] += 1
            else:
                missed.append({"document": doc["id"], "kind": edit["kind"], "line": edit["line"]})
    listed = sum(h for h, _ in by_kind.values())
    total = sum(n for _, n in by_kind.values())
    return {
        "edits": total,
        "listed": listed,
        "recall": listed / total if total else None,
        "kinds": {
            k: {"edits": n, "listed": h, "recall": h / n} for k, (h, n) in sorted(by_kind.items())
        },
        "missed": missed,
    }
