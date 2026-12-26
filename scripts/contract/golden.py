"""Check the slopvac 3.0 golden suite against its recorded runs.

The suite fixes what a 3.0 binary must reproduce. Three modes share one set of
inputs and one projection of the lint report:

- ``parity``: a 3.0 binary, run with the reference-equivalent legacy configuration
  (the generated ``core:legacy-<profile>`` style), matches the Python 2.x reference
  output, recorded under ``tests/golden/v3/parity/<profile>/<input>.json`` with the
  run records in ``runs/<profile>.json``.
- ``preserve``: the same expectations, reached through the config that
  ``migrate --preserve-behavior`` writes.
- ``policy``: the 3.0 default styles. The expectation is the parity output plus the
  reviewed deltas in ``tests/golden/v3/policy/deltas.toml``.

    python scripts/contract/golden.py check  --candidate <command> [--mode parity]
    python scripts/contract/golden.py diff   --a <command> --b <command> [--mode parity]
    python scripts/contract/golden.py inputs        # rewrite the generated rule-example inputs

A ``<command>`` is a shell-split program prefix. The runner appends
``lint <file>... --config <config> --format json --mode <surface>``
for each surface and language (the format comes from the real file extension; 2.x
accepts ``--language`` only with ``--stdin``), and ``--profile`` only with ``--flavor 2x`` (a 3.0
binary takes the profile from its config). Exit codes 0, 1 and 2 all carry a report.
The run's exit status and summary are compared apart from the document gates. A golden file changes only with an approved reason (see
``tests/golden/v3/README.md``).
"""

from __future__ import annotations

import argparse
import functools
import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GOLDEN = ROOT / "tests" / "golden" / "v3"
INPUTS_TOML = GOLDEN / "inputs.toml"
DELTAS_TOML = GOLDEN / "policy" / "deltas.toml"
RESIDUE_TOML = GOLDEN / "policy" / "residue.toml"
RULE_EXAMPLES = GOLDEN / "inputs" / "rule-examples"
LEGACY_STYLES = ROOT / "docs" / "contract" / "compat" / "profiles"
PROFILES = ("strict", "normal", "relaxed")
MODES = ("parity", "preserve", "policy")
BOM = "\ufeff".encode()
LINE_BREAK = re.compile(r"\r\n|\r|\n")

# Fixture inputs that live outside tests/golden. Each is pinned by sha256 in inputs.toml.
FIXTURE_ROOT = "tests/golden/v3/inputs/regression"
FIXTURE_FILES = {
    "stacklok-before": f"{FIXTURE_ROOT}/stacklok/permissions-and-posture.before.md",
    "stacklok-after": f"{FIXTURE_ROOT}/stacklok/permissions-and-posture.after.md",
    "issue-252": f"{FIXTURE_ROOT}/issues/252-judgement-checklist-config.md",
    "issue-253": f"{FIXTURE_ROOT}/issues/253-diff-base-symlink.md",
    "issue-254": f"{FIXTURE_ROOT}/issues/254-condition-after-command.md",
    "issue-255": f"{FIXTURE_ROOT}/issues/255-history-narration-current-state.md",
    "issue-256": f"{FIXTURE_ROOT}/issues/256-versioned-change-note.md",
    "issue-257": f"{FIXTURE_ROOT}/issues/257-title-case-proper-nouns.md",
}

# Format fixtures staged with their real extension. `surface` picks `--mode`, and
# `language` names the format that the extension selects.
FORMAT_ROOT = "tests/golden/v3/inputs/formats"
FORMAT_FILES = {
    "format-mdx": ("sample.mdx", "prose", "mdx"),
    "format-html": ("sample.html", "prose", "html"),
    "format-rst": ("sample.rst", "prose", "rst"),
    "format-python-comments": ("sample.py", "code-comments", "python"),
    "format-javascript-comments": ("sample.js", "code-comments", "javascript"),
}

# Eval-corpus tier: a deterministic subset of the committed human Markdown documents
# in evals/manifest.json, linted in place. The files end in `.corpus`, so the runner
# stages them as `.md`. The subset rule is in tests/golden/v3/README.md.
EVALS_MANIFEST = ROOT / "evals" / "manifest.json"
CORPUS_MAX_BYTES = 4096
CORPUS_STRIDE = 3
# Genres that stay out of the tier. `vendor-docs` came after the goldens were
# recorded and serves the rule-accuracy labels, so it must not shift the subset.
CORPUS_EXCLUDED_GENRES = frozenset({"vendor-docs"})


# --- inputs ----------------------------------------------------------------


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def corpus_documents() -> list[dict]:
    """The manifest documents of the corpus tier.

    Human Markdown documents that the repository commits, at most 4096 bytes,
    outside CORPUS_EXCLUDED_GENRES, sorted by manifest id, taking every third
    one from the first.
    """
    documents = json.loads(EVALS_MANIFEST.read_text(encoding="utf-8"))["documents"]
    eligible = sorted(
        (
            d
            for d in documents
            if d["origin"] == "human"
            and d["format"] == "markdown"
            and d["committed"]
            and d["bytes"] <= CORPUS_MAX_BYTES
            and d["genre"] not in CORPUS_EXCLUDED_GENRES
        ),
        key=lambda d: d["id"],
    )
    return eligible[::CORPUS_STRIDE]


def staged_name(entry: dict) -> str:
    """The file name a run stages an input under: the format comes from the extension."""
    suffix = Path(entry["path"]).suffix
    return f"{entry['id']}{'.md' if suffix == '.corpus' else suffix}"


def input_entries() -> list[dict]:
    entries = []
    for path in sorted(RULE_EXAMPLES.glob("*.md")):
        entries.append(
            {
                "id": f"rule-examples-{path.stem}",
                "tier": "rule-examples",
                "path": path.relative_to(ROOT).as_posix(),
                "sha256": sha256(path),
                "surface": "prose",
                "language": "markdown",
            }
        )
    for doc_id, rel in FIXTURE_FILES.items():
        entries.append(
            {
                "id": doc_id,
                "tier": "stacklok" if doc_id.startswith("stacklok") else "issues",
                "path": rel,
                "sha256": sha256(ROOT / rel),
                "surface": "prose",
                "language": "markdown",
            }
        )
    for doc_id, (name, surface, language) in FORMAT_FILES.items():
        rel = f"{FORMAT_ROOT}/{name}"
        entries.append(
            {
                "id": doc_id,
                "tier": "formats",
                "path": rel,
                "sha256": sha256(ROOT / rel),
                "surface": surface,
                "language": language,
            }
        )
    for doc in corpus_documents():
        rel = f"evals/{doc['path']}"
        entries.append(
            {
                "id": f"corpus-{doc['id']}",
                "tier": "corpus",
                "path": rel,
                "sha256": sha256(ROOT / rel),
                "surface": "prose",
                "language": "markdown",
            }
        )
    return entries


def render_inputs(entries: list[dict]) -> str:
    lines = [
        "# Generated by scripts/contract/golden.py. Do not edit.",
        "# Each input is linted once per profile. `path` is relative to the repository root.",
        "# `surface` selects --mode. `language` names the format that the file extension selects.",
        "",
    ]
    for e in entries:
        lines += [
            "[[input]]",
            f'id = "{e["id"]}"',
            f'tier = "{e["tier"]}"',
            f'path = "{e["path"]}"',
            f'sha256 = "{e["sha256"]}"',
            f'surface = "{e["surface"]}"',
            f'language = "{e["language"]}"',
            "",
        ]
    return "\n".join(lines)


def load_inputs() -> list[dict]:
    return tomllib.loads(INPUTS_TOML.read_text(encoding="utf-8"))["input"]


# --- projection ------------------------------------------------------------


def split_lines(data: bytes) -> list[bytes]:
    """Lines by the position contract: LF, CRLF and a lone CR end a line."""
    text = data.decode("utf-8")
    parts = LINE_BREAK.split(text)
    return [p.encode("utf-8") for p in parts]


def line_starts(data: bytes) -> list[int]:
    starts = [0]
    for m in re.finditer(rb"\r\n|\r|\n", data):
        starts.append(m.end())
    return starts


def derive_span(
    data: bytes, line: int, column: int, end_line: int, end_column: int
) -> dict | None:
    """Byte span for code-point columns, or None when the position leaves the file."""
    starts = line_starts(data)
    text = data.decode("utf-8")
    lines_text = LINE_BREAK.split(text)
    if text.startswith("\ufeff"):
        # A leading BOM counts in byte offsets but is no column (positions.md).
        starts[0] = len(BOM)
        lines_text[0] = lines_text[0][1:]
    try:
        start = starts[line - 1] + len(
            lines_text[line - 1][: column - 1].encode("utf-8")
        )
        end = starts[end_line - 1] + len(
            lines_text[end_line - 1][: end_column - 1].encode("utf-8")
        )
    except IndexError:
        return None
    return {"start": start, "end": end}


def _finding_2x(f: dict, data: bytes) -> dict:
    matched = f["matched_text"]
    extra = matched.count("\n")
    end_line = f["line"] + extra
    if extra:
        end_column = len(matched.rsplit("\n", 1)[1]) + 1
    else:
        end_column = f.get("end_column") or f["column"] + len(matched)
    rule_id, category = "core:" + f["rule_id"], f["category"]
    span = derive_span(data, f["line"], f["column"], end_line, end_column)
    if span is None or data[span["start"] : span["end"]].decode("utf-8") != matched:
        # 2.x masks code spans and folds whitespace in matched_text, so the end of
        # this match cannot be proved from the source. Keep line and column only.
        span, end_line, end_column = None, None, None
    return {
        "rule_id": rule_id,
        "category": category,
        "severity": f["severity"],
        "line": f["line"],
        "column": f["column"],
        "end_line": end_line,
        "end_column": end_column,
        "span": span,
        "matched_text": matched,
        "message": f["message"],
        "ai_signal": f["ai_signal"],
        "replacement": f.get("replacement"),
    }


def _finding_3(f: dict, data: bytes) -> dict:
    fix = f.get("fix")
    replacement = None
    if fix:
        edits = fix["edits"]
        if len(edits) != 1:
            raise ValueError(f"{f['rule_id']}: a multi-edit fix has no 2.x replacement")
        replacement = edits[0]["text"]
    span = f.get("span")
    end_line, end_column = f.get("end_line", f["line"]), f.get("end_column")
    if span is None and end_column is None:
        # A finding without a range (a metric) is a point: positions.md gives an empty
        # span at the byte offset of its line and column.
        span = derive_span(data, f["line"], f["column"], f["line"], f["column"])
        if span is not None:
            end_line, end_column = f["line"], f["column"]
    return {
        "rule_id": f["rule_id"],
        "category": f["category"],
        "severity": f["severity"],
        "line": f["line"],
        "column": f["column"],
        "end_line": end_line if end_column is not None else None,
        "end_column": end_column,
        "span": span,
        "matched_text": f["matched_text"],
        "message": f["message"],
        "ai_signal": f["ai_signal"],
        "replacement": replacement,
    }


def _sort_key(f: dict) -> tuple:
    return (
        f["line"],
        f["column"],
        f["end_line"] or 0,
        f["end_column"] or 0,
        f["rule_id"],
    )


def _unchecked(items: list) -> list[str]:
    return [i if isinstance(i, str) else i["message"] for i in items]


# Categories that only a 3.x report holds. The 2.x reference cannot ground them, so the
# projection drops them from the document and summary category lists. Their goldens are
# separate work (tests/golden/v3/README.md).
V3_ONLY_CATEGORIES = frozenset({"terms", "diagram"})


def _shared_categories(categories: list[dict]) -> list[dict]:
    return [c for c in categories if c["category"] not in V3_ONLY_CATEGORIES]


def _document_categories(doc: dict) -> list[dict]:
    return _shared_categories(doc["categories"])


def project_document(doc: dict, data: bytes, schema_version: int) -> dict:
    if schema_version == 3:
        findings = [_finding_3(f, data) for f in doc["findings"]]
        gate = {
            "passed": doc["gate"]["passed"],
            "reasons": list(doc["gate"]["reasons"]),
        }
    else:
        findings = [_finding_2x(f, data) for f in doc["findings"]]
        gate = {"passed": doc["passed"], "reasons": list(doc["failure_reasons"])}
    findings.sort(key=_sort_key)
    return {
        "path": doc["path"],
        "profile": doc["profile"],
        "words": doc["words"],
        "sentences": doc["sentences"],
        "paragraphs": doc["paragraphs"],
        "total_findings": doc["total_findings"],
        "errors": doc["errors"],
        "warnings": doc["warnings"],
        "suggestions": doc["suggestions"],
        "per_100_words": doc["per_100_words"],
        "score": doc["score"],
        "gate": gate,
        "categories": sorted(
            _document_categories(doc),
            key=lambda c: c["category"],
        ),
        "unchecked": _unchecked(doc["unchecked"]),
        "ai_register": doc["ai_register"],
        "prose": doc["prose"],
        "findings": findings,
    }


def project_report(report: dict, exit_code: int, files: dict[str, bytes]) -> dict:
    """Reduce a 2.x or v3 report to the fields both can state.

    Keys that only 3.0 produces (genre, contexts, config sources, provenance, pack)
    are outside the projection: the 2.x reference cannot ground them. So are the
    categories in ``V3_ONLY_CATEGORIES``, in the documents and in the summary.
    """
    version = report["schema_version"]
    documents = sorted(
        (project_document(d, files[d["path"]], version) for d in report["documents"]),
        key=lambda d: d["path"],
    )
    summary = report["summary"]
    if "categories" in summary:
        summary = {**summary, "categories": _shared_categories(summary["categories"])}
    return {
        "exit_code": exit_code,
        "summary": summary,
        "documents": documents,
    }


# --- running a binary ------------------------------------------------------

FLAVORS = ("2x", "3x")


def config_text(mode: str, profile: str) -> str:
    """The 3.0 config a candidate runs with in each mode.

    ``parity`` and ``preserve`` run the reference-equivalent legacy configuration:
    the profile and the generated ``core:legacy-<profile>`` style, which carries the
    2.x category dials, rule defaults and STE tiers (docs/contract/profiles.md).
    ``preserve`` is the config that ``migrate --preserve-behavior`` writes for
    ``profile = "<profile>"``. ``policy`` runs the 3.0 default styles.
    """
    if mode in ("parity", "preserve"):
        return (
            f'schema_version = 3\nprofile = "{profile}"\n'
            f'styles = ["core:legacy-{profile}"]\n'
        )
    return f'schema_version = 3\nprofile = "{profile}"\n'


# The 2.x config of the reference runs. 3.0 removed the locale spelling rule (rule 134), so
# the reference runs with it off and its findings, counts and scores state what 3.0 can match.
CONFIG_2X = '[rules]\n"ste-words.spelling" = "off"\n'


def config_for(mode: str, profile: str, flavor: str, scratch: Path) -> Path:
    """Write the run's config. A 2.x binary takes its own config and ``--profile``."""
    path = scratch / f"{flavor}-{mode}-{profile}.toml"
    path.write_text(
        config_text(mode, profile) if flavor == "3x" else CONFIG_2X, encoding="utf-8"
    )
    return path


def incomplete(entry: str | dict) -> bool:
    """Whether an unchecked entry makes its document incomplete.

    A 2.x entry is a plain string, and 2.x exits 2 on any of them. A 3.x entry is a
    notice with a level, and it leaves the document complete only when the level is
    exactly ``"info"``, as for ``comment-rules-not-run`` or ``vocabulary-no-blocklist``
    (docs/contract/policies.md, section 3.5). A warning, a missing or null level, an
    unknown string and a non-string all make it incomplete: an entry this harness
    cannot read must not pass as complete.
    """
    if isinstance(entry, str):
        return True
    return entry.get("level") != "info"


def exit_for(doc: dict) -> int:
    """Exit status of a document alone: 2 when a check did not run, else its gate."""
    if any(incomplete(entry) for entry in doc["unchecked"]):
        return 2
    return 0 if doc["gate"]["passed"] else 1


def group_key(entry: dict) -> str:
    return f"{entry['surface']}:{entry['language']}"


def run_binary(
    command: str, mode: str, profile: str, inputs: list[dict], flavor: str = "3x"
) -> tuple[dict[str, dict], dict[str, dict]]:
    """Lint the inputs, one process for each surface and language.

    Returns the projection per input id and the run record per group: the process
    exit status and the run summary, which the document gates do not determine.
    """
    groups: dict[str, list[dict]] = {}
    for entry in inputs:
        groups.setdefault(group_key(entry), []).append(entry)
    results: dict[str, dict] = {}
    runs: dict[str, dict] = {}
    for key, entries in sorted(groups.items()):
        with tempfile.TemporaryDirectory(prefix="golden-") as tmp:
            scratch = Path(tmp)
            files: dict[str, bytes] = {}
            names: dict[str, str] = {}
            for entry in entries:
                name = staged_name(entry)
                shutil.copyfile(ROOT / entry["path"], scratch / name)
                files[name] = (ROOT / entry["path"]).read_bytes()
                names[name] = entry["id"]
            config = config_for(mode, profile, flavor, scratch)
            argv = [
                *shlex.split(command),
                "lint",
                *names,
                "--config",
                config.name,
                "--format",
                "json",
                "--mode",
                entries[0]["surface"],
            ]
            if flavor == "2x":
                argv += ["--profile", profile]
            proc = subprocess.run(
                argv,
                cwd=scratch,
                capture_output=True,
                text=True,
                check=False,
                env=execution_env(),
            )
            if proc.returncode not in (0, 1, 2) or not proc.stdout.strip():
                raise SystemExit(f"{command}: exit {proc.returncode}\n{proc.stderr}")
            report = json.loads(proc.stdout)
            projected = project_report(report, proc.returncode, files)
            # The projection keeps only the message of an unchecked entry, so the exit
            # status reads the report's own entries, where a 3.x notice has its level.
            unchecked = {d["path"]: d["unchecked"] for d in report["documents"]}
            for doc in projected["documents"]:
                results[names[doc["path"]]] = {
                    "exit_code": exit_for({**doc, "unchecked": unchecked[doc["path"]]}),
                    "document": doc,
                }
            runs[key] = {
                "exit_code": proc.returncode,
                "summary": projected["summary"],
            }
    return results, runs


# --- golden files ----------------------------------------------------------


def golden_path(profile: str, input_id: str) -> Path:
    return GOLDEN / "parity" / profile / f"{input_id}.json"


def runs_path(profile: str) -> Path:
    return GOLDEN / "runs" / f"{profile}.json"


def render_golden(value: dict) -> str:
    return json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


def load_deltas() -> list[dict]:
    if not DELTAS_TOML.is_file():
        return []
    return tomllib.loads(DELTAS_TOML.read_text(encoding="utf-8")).get("delta", [])


DEFAULT_DELTA_MODES = ["policy"]
# The top-level keys each delta kind takes, besides the ones every kind takes.
COMMON_DELTA_KEYS = ("input", "profile", "kind", "reason", "approved_by", "modes")
COMMON_DELTA_KEYS += ("document", "run")
DELTA_KEYS = {
    "removed": ("rule_id", "line", "column"),
    "changed": ("rule_id", "line", "column", "set", "clear"),
    "added": ("finding", "clear"),
    "document": ("exit_code", "baseline"),
}
# The range keys mark an unverifiable 2.x range when null, so no delta clears them.
RANGE_KEYS = ("span", "end_line", "end_column")
# A rule delta names no input: it moves every finding of one rule or rule prefix.
RULE_DELTA_KEYS = ("profile", "kind", "reason", "approved_by", "modes")
RULE_DELTA_KEYS += ("rule_id", "rule_prefix", "removed", "set")
SEVERITIES = ("error", "warning", "suggestion")


def check_rule_delta(delta: dict) -> None:
    """Refuse a rule delta without one profile, one selector and one action."""
    for key in delta:
        if key not in RULE_DELTA_KEYS:
            raise ValueError(f"a rule delta does not take key `{key}`: {delta}")
    if delta.get("profile") not in PROFILES:
        raise ValueError(
            f"delta names unknown profile {delta.get('profile')!r}: {delta}"
        )
    if ("rule_id" in delta) == ("rule_prefix" in delta):
        raise ValueError(
            f"a rule delta needs exactly one of `rule_id` and `rule_prefix`: {delta}"
        )
    selector = "rule_id" if "rule_id" in delta else "rule_prefix"
    if not isinstance(delta[selector], str) or not delta[selector]:
        raise ValueError(f"a rule delta `{selector}` is not a nonempty string: {delta}")
    if ("removed" in delta) == ("set" in delta):
        raise ValueError(
            f"a rule delta needs exactly one of `removed` and `set`: {delta}"
        )
    if "removed" in delta and delta["removed"] is not True:
        raise ValueError(f"a rule delta takes only `removed = true`: {delta}")
    if "set" in delta and (
        not isinstance(delta["set"], dict) or set(delta["set"]) != {"severity"}
    ):
        raise ValueError(f"a rule delta `set` takes only `severity`: {delta}")
    if delta.get("set", {}).get("severity", "error") not in SEVERITIES:
        raise ValueError(f"a rule delta sets an unknown severity: {delta}")


def rule_matches(delta: dict, finding: dict) -> bool:
    if "rule_id" in delta:
        return finding["rule_id"] == delta["rule_id"]
    return finding["rule_id"].startswith(delta["rule_prefix"])


def check_reason(delta: dict) -> None:
    """Refuse a delta with no reason, or one that is blank."""
    reason = delta.get("reason")
    if not isinstance(reason, str) or not reason.strip():
        raise ValueError(f"delta has an empty reason: {delta}")


def check_approved_by(delta: dict) -> None:
    """Refuse an ``approved_by`` that is not a nonempty string, such as a TOML date."""
    if "approved_by" not in delta:
        return
    approver = delta["approved_by"]
    if not isinstance(approver, str) or not approver.strip():
        raise ValueError(f"delta `approved_by` is not a nonempty string: {delta}")


def _targets(delta: dict) -> list[tuple]:
    """The finding of one case a case delta moves, which no other delta may also move.

    Rule deltas have their own check (``_check_rule_overlaps``). Document and run values
    are not targets: each removal carries the document values it moves, and the deltas
    of one case stack on them in file order.
    """
    if delta["kind"] in ("rule", "document"):
        return []
    case = ("case", delta["input"], delta["profile"])
    if delta["kind"] == "added":
        return [(*case, "added", json.dumps(delta["finding"], sort_keys=True))]
    return [(*case, delta["rule_id"], delta.get("line"), delta.get("column"))]


def _modes(delta: dict) -> set[str]:
    return set(delta.get("modes", DEFAULT_DELTA_MODES))


def _rule_selectors_overlap(a: dict, b: dict) -> bool:
    """Whether some rule ID matches the selectors of both rule deltas.

    Two rule IDs overlap when they are equal, a rule ID and a prefix when the prefix
    starts the ID, and two prefixes when one starts the other.
    """
    first, second = (d["rule_id"] if "rule_id" in d else d["rule_prefix"] for d in (a, b))
    if "rule_id" in a and "rule_id" in b:
        return first == second
    if "rule_id" in a:
        return first.startswith(second)
    if "rule_id" in b:
        return second.startswith(first)
    return first.startswith(second) or second.startswith(first)


def _check_repeats(deltas: list[dict]) -> None:
    seen: set[str] = set()
    for delta in deltas:
        # ``default=repr`` keeps a TOML date or time in a payload from raising.
        key = json.dumps(delta, sort_keys=True, default=repr)
        if key in seen:
            raise ValueError(f"duplicate delta: {delta}")
        seen.add(key)


def _check_case_conflicts(deltas: list[dict]) -> None:
    seen: dict[tuple, list[dict]] = {}
    for delta in deltas:
        for target in _targets(delta):
            for other in seen.get(target, []):
                if _modes(delta) & _modes(other):
                    raise ValueError(f"conflicting deltas: {other} and {delta}")
            seen.setdefault(target, []).append(delta)


def _check_rule_overlaps(deltas: list[dict]) -> None:
    groups: dict[tuple, list[dict]] = {}
    for delta in (d for d in deltas if d["kind"] == "rule"):
        action = "removed" if "removed" in delta else "set"
        group = groups.setdefault((delta["profile"], action), [])
        for other in group:
            if _modes(delta) & _modes(other) and _rule_selectors_overlap(delta, other):
                raise ValueError(f"conflicting deltas: {other} and {delta}")
        group.append(delta)


def check_delta_set(deltas: list[dict]) -> None:
    """Refuse two deltas that repeat each other or fight over one target.

    A repeat is the same delta twice, of any kind. A conflict is two different deltas
    that apply in a common mode to one finding of one case, or that take one action
    in one profile with rule selectors that match a common rule ID. Each reads as
    valid alone and one of them silently wins.
    """
    _check_repeats(deltas)
    _check_case_conflicts(deltas)
    _check_rule_overlaps(deltas)


def check_modes(delta: dict) -> None:
    """Refuse a `modes` that is not a nonempty list of known mode names."""
    if "modes" not in delta:
        return
    modes = delta["modes"]
    if (
        not isinstance(modes, list)
        or not modes
        or not all(isinstance(m, str) and m in MODES for m in modes)
    ):
        raise ValueError(f"delta `modes` is not a nonempty list of {MODES}: {delta}")


def check_finding_name(delta: dict) -> None:
    """Refuse a removed or changed delta whose finding name is not a nonempty rule ID and
    positive coordinates.

    The name is a set key and is compared with recorded findings, so a list or a boolean
    there would raise a ``TypeError`` or match the wrong finding.
    """
    if delta.get("kind") not in ("removed", "changed"):
        return
    rule_id = delta.get("rule_id")
    if not isinstance(rule_id, str) or not rule_id:
        raise ValueError(f"delta `rule_id` is not a nonempty string: {delta}")
    for key in ("line", "column"):
        value = delta.get(key)
        if isinstance(value, bool) or not isinstance(value, int) or value < 1:
            raise ValueError(f"delta `{key}` is not a positive integer: {delta}")


def check_delta(delta: dict, input_ids: set[str]) -> None:
    """Refuse a delta whose shape or target this harness cannot apply as written."""
    check_reason(delta)
    check_approved_by(delta)
    check_modes(delta)
    kind = delta.get("kind")
    if kind == "rule":
        return check_rule_delta(delta)
    if kind not in DELTA_KEYS:
        raise ValueError(f"delta has unknown kind {kind!r}: {delta}")
    for key in delta:
        if key not in COMMON_DELTA_KEYS + DELTA_KEYS[kind]:
            raise ValueError(f"a {kind} delta does not take key `{key}`: {delta}")
    if delta.get("input") not in input_ids:
        raise ValueError(f"delta names unknown input {delta.get('input')!r}: {delta}")
    if delta.get("profile") not in PROFILES:
        raise ValueError(
            f"delta names unknown profile {delta.get('profile')!r}: {delta}"
        )
    check_finding_name(delta)
    clear = delta.get("clear", [])
    if not isinstance(clear, list) or not all(isinstance(k, str) for k in clear):
        raise ValueError(f"delta key `clear` is not a list of strings: {delta}")
    for key in RANGE_KEYS:
        if key in clear:
            raise ValueError(f"delta must not clear the range key `{key}`: {delta}")
    if kind == "changed" and not (delta.get("set") or clear):
        raise ValueError(f"a changed delta needs a nonempty `set` or `clear`: {delta}")
    if "findings" in delta.get("document", {}):
        raise ValueError(f"delta key `document` must not hold `findings`: {delta}")
    # The payload tables may set only the facts the comparison reads.
    for key, known in (("set", FINDING_KEYS), ("finding", FINDING_KEYS)) + (
        ("document", DOCUMENT_KEYS),
    ):
        if key in delta and not isinstance(delta[key], dict):
            raise ValueError(f"delta key `{key}` is not a table: {delta}")
        if unknown := set(delta.get(key, {})) - known:
            raise ValueError(
                f"delta key `{key}` has unknown keys {sorted(unknown)}: {delta}"
            )
    if both := set(delta.get("set", {})) & set(clear):
        raise ValueError(
            f"delta lists {sorted(both)} both as a value and in clear: {delta}"
        )
    check_category_patches(delta.get("document", {}).get("categories"))
    run = delta.get("run", {})
    summary = run.get("summary", {}) if isinstance(run, dict) else {}
    if isinstance(summary, dict):
        check_category_patches(summary.get("categories"))


# The keys a keyed category patch may set, besides ``clear``: every key of a
# recorded category entry but its name.
CATEGORY_KEYS = frozenset(
    {"budget", "errors", "findings", "gating_per_100_words", "over_budget"}
    | {"per_100_words", "score", "suggestions", "warnings"}
)
# The category keys a keyed patch may set to null with ``clear``: TOML has no null.
CLEARABLE_CATEGORY_KEYS = ("budget",)


def check_category_patches(table: object) -> None:
    """Refuse a keyed ``categories`` table that ``merged`` cannot apply as written.

    A list replaces the recorded entries and is not checked here. Each patch of a
    table sets only ``CATEGORY_KEYS``, and its ``clear`` is a list of
    ``CLEARABLE_CATEGORY_KEYS`` that the patch does not also set.
    """
    if not isinstance(table, dict):
        return
    for name, patch in table.items():
        if not isinstance(patch, dict):
            # A ValueError, like every other malformed delta, so callers catch one type.
            msg = f"category patch of {name!r} is not a table: {patch!r}"
            raise ValueError(msg)
        clear = patch.get("clear", [])
        if not isinstance(clear, list) or not all(isinstance(k, str) for k in clear):
            raise ValueError(f"category patch of {name!r}: `clear` clears only a list")
        if bad := set(clear) - set(CLEARABLE_CATEGORY_KEYS):
            raise ValueError(
                f"a category patch clears only {CLEARABLE_CATEGORY_KEYS}, "
                f"not {sorted(bad)} of {name!r}"
            )
        if unknown := set(patch) - CATEGORY_KEYS - {"clear"}:
            raise ValueError(f"delta sets unknown key {sorted(unknown)} of {name!r}")
        if both := set(patch) & set(clear):
            raise ValueError(
                f"category patch of {name!r} lists {sorted(both)} both as a value "
                "and in clear"
            )


# The document facts the comparison reads, which a ``document`` table may set.
DOCUMENT_KEYS = frozenset(
    {"words", "sentences", "paragraphs", "total_findings", "errors", "warnings"}
    | {"suggestions", "per_100_words", "score", "gate", "categories"}
    | {"unchecked", "ai_register", "prose"}
)


def deltas_for(
    mode: str, flavor: str, reviewed: list[dict] | None = None
) -> list[dict]:
    """The reviewed deltas that move the expectation for ``mode``.

    A delta lists the modes it applies to in ``modes`` (default ``["policy"]``).
    The 2.x reference never gets a delta: it produces the parity output by
    definition, and a delta describes how a 3.0 binary differs from it. Every
    delta is checked first, whatever its modes (``check_delta``). ``reviewed``
    replaces the deltas of deltas.toml, as ``derive`` passes them.
    """
    if flavor == "2x":
        return []
    deltas = load_deltas() if reviewed is None else reviewed
    return select_deltas(mode, check_deltas(deltas))


def check_deltas(deltas: list[dict]) -> list[dict]:
    """Check every delta and the set, once, and return them."""
    input_ids = {e["id"] for e in load_inputs()}
    for d in deltas:
        check_delta(d, input_ids)
        if d["kind"] != "rule" and not golden_path(d["profile"], d["input"]).is_file():
            raise ValueError(f"delta names a missing golden case: {d}")
    check_delta_set(deltas)
    return deltas


def select_deltas(mode: str, checked: list[dict]) -> list[dict]:
    """The deltas of ``checked`` that apply in ``mode``."""
    return [d for d in checked if mode in d.get("modes", DEFAULT_DELTA_MODES)]


def mode_selections(reviewed: list[dict]) -> dict[str, list[dict]]:
    """The checked ``reviewed`` deltas of each mode, from one validation."""
    checked = check_deltas(reviewed)
    return {mode: select_deltas(mode, checked) for mode in MODES}


def expected(
    mode: str,
    profile: str,
    input_id: str,
    flavor: str = "3x",
    reviewed: list[dict] | None = None,
    selected: list[dict] | None = None,
) -> dict:
    """The expectation of one case.

    ``selected`` holds deltas already checked and selected for ``mode`` (``mode_selections``),
    so a caller that reads many cases validates once; it replaces ``reviewed``.
    """
    if selected is None:
        selected = deltas_for(mode, flavor, reviewed)
    return expected_with(profile, input_id, flavor, selected)


def expected_with(profile: str, input_id: str, flavor: str, deltas: list[dict]) -> dict:
    """``expected`` with ``deltas`` already checked and selected by ``deltas_for``."""
    base = json.loads(golden_path(profile, input_id).read_text(encoding="utf-8"))
    result = apply_deltas(base, profile, input_id, deltas)
    if flavor == "3x":
        recase_replacements(result)
    return result


_ASCII_UPPER = str.maketrans("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ")


def _ascii_upper(text: str) -> str:
    """Upper-case the ASCII letters of ``text`` and leave every other character."""
    return text.translate(_ASCII_UPPER)


def recased(matched: str, replacement: str) -> str:
    """The replacement in the case of its match, as 2.x cased it when it applied a fix.

    A match with an ASCII upper-case letter and no ASCII lower-case one gives the
    replacement with its ASCII letters upper-cased, a match that starts with an ASCII
    upper-case letter gives one whose first character is ASCII upper-cased, and any
    other match gives the replacement as it is.

    The rule is ASCII-only on purpose. Python 3.14 ships Unicode 16 case data and the
    pinned Rust ships Unicode 17, so Unicode-aware casing would make the two harnesses
    disagree. The recorded goldens hold no non-ASCII match or replacement, so the
    rule loses nothing today. A future golden with a non-ASCII match can make the
    harness differ from the engine's own ``preserve_case``: a loud false fail, not a
    false pass.
    """
    ascii_upper = any("A" <= c <= "Z" for c in matched)
    ascii_lower = any("a" <= c <= "z" for c in matched)
    if ascii_upper and not ascii_lower:
        return _ascii_upper(replacement)
    if matched[:1] and "A" <= matched[0] <= "Z":
        return _ascii_upper(replacement[:1]) + replacement[1:]
    return replacement


def recase_replacements(result: dict) -> None:
    """Case each recorded replacement like its match, for a 3.x candidate.

    2.x recorded a substitution's replacement as the rule gives it, and a 3.x binary
    reports it in its final case. The golden file stays as recorded.
    """
    for f in result["document"]["findings"]:
        if f.get("replacement") is not None:
            f["replacement"] = recased(f["matched_text"], f["replacement"])


def expected_runs(
    mode: str,
    profile: str,
    flavor: str = "3x",
    reviewed: list[dict] | None = None,
    selected: list[dict] | None = None,
) -> dict:
    """The run expectation of one profile; ``selected`` is as for ``expected``."""
    if selected is None:
        selected = deltas_for(mode, flavor, reviewed)
    return expected_runs_with(profile, selected)


def expected_runs_with(profile: str, deltas: list[dict]) -> dict:
    """``expected_runs`` with ``deltas`` already checked and selected by ``deltas_for``."""
    base = json.loads(runs_path(profile).read_text(encoding="utf-8"))
    return apply_run_deltas(base, profile, deltas)


def apply_deltas(base: dict, profile: str, input_id: str, deltas: list[dict]) -> dict:
    """Policy expectation: parity output with reviewed per-finding deltas applied.

    A delta names one finding by rule id, line and column. ``removed`` drops it,
    ``added`` inserts ``finding``, and ``changed`` merges ``set`` into it. Counts,
    scores and gates are not patched here: a delta set that moves them records the
    new document-level values under ``document``. The expected exit status follows
    the resulting gate, so a delta that flips a gate flips the exit status too.

    A ``document`` delta names no finding: it moves only the ``document`` values, and
    its optional ``exit_code`` replaces the exit status. It records a change to the
    counts, the unchecked notes or the exit that no single finding causes.

    A ``rule`` delta names no input. After the other deltas, it removes, or sets the
    severity of, every finding of its rule (or rule prefix) in its profile. It moves
    no document value: ``golden.py derive`` writes those as ``document`` deltas.
    """
    result = json.loads(json.dumps(base))
    doc = result["document"]
    exit_code = None
    for d in deltas:
        if d["kind"] == "rule" or d["input"] != input_id or d["profile"] != profile:
            continue
        findings = doc["findings"]
        if d["kind"] == "document":
            exit_code = d.get("exit_code", exit_code)
        elif d["kind"] == "added":
            findings.append(patched({}, d["finding"], d))
        else:
            if "column" not in d:
                raise ValueError(f"delta needs a column: {d}")
            hit = [
                f
                for f in findings
                if f["rule_id"] == d["rule_id"]
                and f["line"] == d["line"]
                and f["column"] == d["column"]
            ]
            if len(hit) != 1:
                raise ValueError(f"delta does not match one finding: {d}")
            if d["kind"] == "removed":
                findings.remove(hit[0])
            else:
                hit[0].update(patched(hit[0], d.get("set", {}), d))
        doc.update(merged(d.get("document", {}), doc))
        findings.sort(key=_sort_key)
    for d in deltas:
        if d["kind"] != "rule" or d["profile"] != profile:
            continue
        hits = [f for f in doc["findings"] if rule_matches(d, f)]
        if d.get("removed"):
            doc["findings"] = [f for f in doc["findings"] if f not in hits]
        for f in hits:
            f.update(d.get("set", {}))
    result["exit_code"] = exit_for(doc) if exit_code is None else exit_code
    return result


def merged(values: dict, recorded: dict) -> dict:
    """``values`` with a keyed ``categories`` table merged into the recorded entries.

    A ``categories`` list replaces the recorded one. A table keyed by category name
    merges each entry into the recorded entry of that name, so the keys it leaves out
    (a null ``budget`` among them) stay as recorded, and the keys its ``clear`` list
    names become null. Every patch is checked before any applies
    (``check_category_patches``); an unknown name or key is an error.
    """
    table = values.get("categories")
    if not isinstance(table, dict):
        return values
    check_category_patches(table)
    entries = {c["category"]: c for c in recorded["categories"]}
    patches = {}
    added = []
    for name, patch in table.items():
        patch = dict(patch)
        clear = patch.pop("clear", [])
        if name not in entries:
            # A category the recorded output cannot hold, such as `spelling` beside a
            # 2.x report that scored it inside `ste-words`: the patch is the whole row.
            row = {"category": name, **patch, **dict.fromkeys(clear)}
            if not entries or set(row) != set(next(iter(entries.values()))):
                raise ValueError(f"delta names unknown category {name!r}")
            added.append(row)
            continue
        if unknown := set(patch) - set(entries[name]):
            raise ValueError(f"delta sets unknown key {sorted(unknown)} of {name!r}")
        patches[name] = {**patch, **dict.fromkeys(clear)}
    categories = [
        {**c, **patches.get(c["category"], {})} for c in recorded["categories"]
    ]
    categories = sorted([*categories, *added], key=lambda c: c["category"])
    return {**values, "categories": categories}


# The keys of a finding in the projection (``_finding_3``).
FINDING_KEYS = frozenset(
    {
        "rule_id",
        "category",
        "severity",
        "line",
        "column",
        "end_line",
        "end_column",
        "span",
        "matched_text",
        "message",
        "ai_signal",
        "replacement",
    }
)


def patched(finding: dict, values: dict, delta: dict) -> dict:
    """``finding`` with ``values`` merged in, then each key of ``clear`` set to null.

    ``values`` is the ``set`` of a ``changed`` delta or the ``finding`` of an ``added``
    one. TOML has no null, so ``clear`` lists the keys to null. A key in both, or one
    outside the projection, is an error.
    """
    clear = delta.get("clear", [])
    if both := set(values) & set(clear):
        raise ValueError(
            f"delta lists {sorted(both)} both as a value and in clear: {delta}"
        )
    if unknown := set(clear) - FINDING_KEYS:
        raise ValueError(f"delta clears unknown finding key {sorted(unknown)}: {delta}")
    return {**finding, **values, **dict.fromkeys(clear)}


def apply_run_deltas(base: dict, profile: str, deltas: list[dict]) -> dict:
    """Patch the run record of a group with the ``run`` table of a delta."""
    result = json.loads(json.dumps(base))
    for d in deltas:
        if d["profile"] != profile or "run" not in d:
            continue
        patch = d["run"]
        group = result[patch["group"]]
        if "exit_code" in patch:
            group["exit_code"] = patch["exit_code"]
        group["summary"].update(merged(patch.get("summary", {}), group["summary"]))
    return result


# --- run environment -------------------------------------------------------


def execution_env() -> dict[str, str]:
    """The environment every reference and candidate run uses.

    The Python directory comes first, so the entry points of the reference (and
    ``rst2html`` from docutils) resolve there before anything else on ``PATH``.
    """
    path = os.pathsep.join([str(Path(sys.executable).parent), os.environ["PATH"]])
    return {**os.environ, "PATH": path}


# The launcher sets the reference switch, so a change to it changes what `record` writes.



# The reference `record` runs by default: the 2.x CLI with the metric and text-type
# rules in the native engine, where Vale ignores their settings (slopvac-8l4.6.8).


# --- commands --------------------------------------------------------------

# How long the reference may take to report its slopvac source.


def fingerprint(want: object, got: object) -> str:
    """A sha256 over the canonical JSON of the expected and actual values of a line."""
    text = json.dumps([want, got], sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(text.encode()).hexdigest()


def compare(
    mode: str, command: str, only_profile: str | None = None, flavor: str = "3x"
) -> list[str]:
    return [line for line, _ in differences(mode, command, only_profile, flavor)]


CORE_CATEGORIES = ROOT / "crates" / "slopvac-plugin-loader" / "core" / "categories"


@functools.cache
def metric_rule_ids() -> frozenset[str]:
    """The qualified ids of the core metric rules, read once per process."""
    ids = set()
    for path in sorted(CORE_CATEGORIES.glob("*.json")):
        category = json.loads(path.read_text(encoding="utf-8"))
        for rule in category["rules"]:
            if rule.get("match", {}).get("kind") == "metric":
                ids.add(f"core:{category['id']}.{rule['id']}")
    return frozenset(ids)


# The position fields of a finding. Every other field, such as the rule, message and
# severity, stays in the comparison.
METRIC_POSITION_FIELDS = {
    "line": 0,
    "column": 0,
    "end_line": None,
    "end_column": None,
    "span": None,
    "matched_text": "",
}


def without_metric_positions(result: dict) -> dict:
    """``result`` with every position field of each metric finding left out.

    2.x reports a metric finding as a point on the line where its sentence starts, and 3.x
    reports the span of the sentence, paragraph or noun stack it measured
    (slopvac-8l4.24.54). A noun stack on the second line of a sentence starts on that line,
    so the two cannot agree on line, column, end, span or matched text. Lexical findings
    keep all their fields.
    """
    result = json.loads(json.dumps(result))
    metrics = metric_rule_ids()
    findings = result["document"]["findings"]
    for f in findings:
        if f["rule_id"] in metrics:
            f.update(METRIC_POSITION_FIELDS)
    # The full finding breaks ties, so equal metric findings sort the same on both sides.
    findings.sort(key=lambda f: (_sort_key(f), json.dumps(f, sort_keys=True)))
    return result


def differences(
    mode: str, command: str, only_profile: str | None = None, flavor: str = "3x"
) -> list[tuple[str, str]]:
    """Each check line with the fingerprint of the full difference it describes."""
    inputs = load_inputs()
    # Checked and selected once: every case and run of the comparison reads the same set.
    deltas = deltas_for(mode, flavor)
    problems: list[tuple[str, str]] = []
    for profile in PROFILES:
        if only_profile and profile != only_profile:
            continue
        results, runs = run_binary(command, mode, profile, inputs, flavor)
        for entry in inputs:
            want = without_metric_positions(
                expected_with(profile, entry["id"], flavor, deltas)
            )
            got = results.get(entry["id"])
            got = mask_unverified(
                want, None if got is None else without_metric_positions(got)
            )
            if got != want:
                problems.append(
                    (
                        f"{mode}/{profile}/{entry['id']}: {describe(want, got)}",
                        fingerprint(want, got),
                    )
                )
        problems += run_differences(
            f"{mode}/{profile}", expected_runs_with(profile, deltas), runs
        )
    return problems


def describe_runs(where: str, want: dict, got: dict) -> list[str]:
    return [line for line, _ in run_differences(where, want, got)]


def run_differences(where: str, want: dict, got: dict) -> list[tuple[str, str]]:
    problems = []
    for key in sorted(set(want) | set(got)):
        w, g = want.get(key), got.get(key)
        fp = fingerprint(w, g)
        if w is None or g is None:
            problems.append(
                (
                    f"{where}: run {key} is {'missing' if g is None else 'unexpected'}",
                    fp,
                )
            )
            continue
        if w["exit_code"] != g["exit_code"]:
            problems.append(
                (
                    f"{where}: run {key} exit status {g['exit_code']}, expected {w['exit_code']}",
                    fp,
                )
            )
        if w["summary"] != g["summary"]:
            keys = sorted(
                k
                for k in set(w["summary"]) | set(g["summary"])
                if w["summary"].get(k) != g["summary"].get(k)
            )
            problems.append((f"{where}: run {key} summary differs in {keys}", fp))
    return problems


def mask_unverified(want: dict, got: dict | None) -> dict | None:
    """Drop the end position from findings whose golden end was unverifiable."""
    if got is None:
        return None
    result = json.loads(json.dumps(got))
    keyed = {
        (f["rule_id"], f["line"], f["column"]): f
        for f in result["document"]["findings"]
    }
    for f in want["document"]["findings"]:
        if f["span"] is None and (
            hit := keyed.get((f["rule_id"], f["line"], f["column"]))
        ):
            hit.update(span=None, end_line=None, end_column=None)
    return result


def describe(want: dict, got: dict | None) -> str:
    if got is None:
        return "no document in the report"
    w, g = want["document"], got["document"]
    keys = sorted(k for k in set(w) | set(g) if w.get(k) != g.get(k))
    if "findings" in keys:
        wf = {(f["rule_id"], f["line"], f["column"]) for f in w["findings"]}
        gf = {(f["rule_id"], f["line"], f["column"]) for f in g["findings"]}
        return f"differs in {keys}; missing {sorted(wf - gf)[:3]}, extra {sorted(gf - wf)[:3]}"
    if want["exit_code"] != got["exit_code"]:
        keys.append("exit_code")
    return f"differs in {keys}"


# --- residue ---------------------------------------------------------------

RESIDUE_CLASSES = ("vale", "block-position")
RESIDUE_KEYS = ("line", "fingerprint", "class", "reason", "modes")
FINGERPRINT = re.compile(r"[0-9a-f]{64}")


def load_residue() -> list[dict]:
    """The ``[[residue]]`` entries; any other top-level key is refused."""
    if not RESIDUE_TOML.is_file():
        return []
    data = tomllib.loads(RESIDUE_TOML.read_text(encoding="utf-8"))
    if unknown := sorted(set(data) - {"residue"}):
        raise ValueError(f"residue.toml has unknown top-level keys {unknown}")
    entries = data.get("residue", [])
    if not isinstance(entries, list) or not all(isinstance(e, dict) for e in entries):
        raise ValueError("residue.toml key `residue` must be an array of tables")
    return entries


def check_residue(entry: dict) -> None:
    """Refuse a residue entry that does not name one line, its class and its modes."""
    for key in entry:
        if key not in RESIDUE_KEYS:
            raise ValueError(f"residue entry does not take key `{key}`: {entry}")
    for key in ("line", "reason"):
        if not isinstance(entry.get(key), str) or not entry[key].strip():
            raise ValueError(f"residue key `{key}` must be a nonempty string: {entry}")
    if not FINGERPRINT.fullmatch(str(entry.get("fingerprint", ""))):
        raise ValueError(f"residue key `fingerprint` must be a sha256 hex: {entry}")
    modes = entry.get("modes")
    if (
        not isinstance(modes, list)
        or not modes
        or not all(isinstance(m, str) and m in MODES for m in modes)
    ):
        raise ValueError(f"residue key `modes` must list modes of {MODES}: {entry}")
    classes = entry.get("class")
    classes = [classes] if isinstance(classes, str) else classes
    if (
        not isinstance(classes, list)
        or not classes
        or not all(isinstance(c, str) for c in classes)
        or len(set(classes)) != len(classes)
        or not set(classes) <= set(RESIDUE_CLASSES)
    ):
        raise ValueError(
            f"residue key `class` must be one of {RESIDUE_CLASSES} or a list of "
            f"distinct ones: {entry}"
        )


def residue_for(mode: str, flavor: str) -> list[dict]:
    """The residue entries of ``mode``: diagnosed check lines that are not deltas.

    An entry names a check line without its mode prefix, so one entry can cover
    several modes. The 2.x reference gets none. Every entry is checked first.
    """
    if flavor == "2x":
        return []
    entries = load_residue()
    for entry in entries:
        check_residue(entry)
    seen: set[tuple[str, str]] = set()
    for entry in entries:
        for m in entry["modes"]:
            if (m, entry["line"]) in seen:
                raise ValueError(f"duplicate residue line for {m}: {entry['line']}")
            seen.add((m, entry["line"]))
    return [e for e in entries if mode in e["modes"]]


def classify(
    mode: str, problems: list[tuple[str, str]], residue: list[dict]
) -> list[str]:
    """Label each check line as residue or unclassified, then name stale entries.

    An entry matches a line only when its text and the fingerprint of the full
    difference both agree, so a new change behind the same text is unclassified.
    """
    entries = {e["line"]: e for e in residue}
    lines, matched = [], set()
    for problem, fp in problems:
        entry = entries.get(problem.removeprefix(f"{mode}/"))
        if entry is None or entry["fingerprint"] != fp:
            lines.append(f"unclassified: {problem} [fingerprint {fp}]")
            continue
        matched.add(entry["line"])
        classes = entry["class"]
        classes = [classes] if isinstance(classes, str) else classes
        lines.append(f"residue [{', '.join(classes)}]: {problem}")
    lines += [
        f"stale residue entry for {mode}: {line}"
        for line in entries
        if line not in matched
    ]
    return lines


def cmd_check(args: argparse.Namespace) -> int:
    residue = residue_for(args.mode, args.flavor)
    # A derived delta's approval counts only for the transition it was reviewed for.
    stale = stale_baselines(DELTAS_TOML.read_text(encoding="utf-8"))
    problems = differences(args.mode, args.candidate, flavor=args.flavor)
    lines = stale + classify(args.mode, problems, residue)
    for line in lines:
        print(line, file=sys.stderr)
    listed = sum(line.startswith("residue ") for line in lines)
    failing = len(lines) - listed
    print(f"{args.mode}: {listed} residue lines, {failing} failing", file=sys.stderr)
    return 1 if failing else 0


# --- derived document deltas -----------------------------------------------

DERIVED_MARKER = (
    "# --- derived by `golden.py derive`: rewritten on each run, review before commit"
)
DERIVED_REASON = (
    "Derived by `golden.py derive` from the candidate: the counts, scores, gates, "
    "unchecked notes and exit status that the rule and finding deltas above move."
)


# What the reason of a delta that a change adds or alters must cite: the approval.
RULING_CITATION = "lead ruling"

# The keys of a derived delta that name it rather than state the values it moves.
DERIVED_META_KEYS = frozenset({"input", "profile", "kind", "reason", "approved_by", "modes"})


def unsigned_zero(value: object) -> object:
    """``value`` with each ``-0.0`` read as ``0.0``, so a digest or identity sees one zero.

    A score or rate can serialize as ``-0.0`` from one run and ``0.0`` from another; the two
    compare equal, so a transition between them is the same transition.
    """
    if isinstance(value, float) and value == 0.0:
        return 0.0
    if isinstance(value, dict):
        return {k: unsigned_zero(v) for k, v in value.items()}
    if isinstance(value, list):
        return [unsigned_zero(v) for v in value]
    return value


def _derived_key(input_id: str, profile: str, values: dict) -> str:
    """The identity of a derived delta: where it applies and the transition it makes.

    The body holds the values the delta moves to and its ``baseline``, the digest of the
    reviewed values it moves away from, so a ruling binds to both ends of the transition.
    """
    body = {k: v for k, v in values.items() if k not in DERIVED_META_KEYS}
    return json.dumps(unsigned_zero([input_id, profile, body]), sort_keys=True)


def baseline_digest(values: object) -> str:
    """A short digest of the reviewed ``values`` a derived delta moves away from."""
    text = json.dumps(unsigned_zero(values), sort_keys=True, ensure_ascii=False)
    return "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def _moved_from(want: object, moved: dict) -> object:
    """The values of ``want`` at the keys ``moved`` sets or clears, recursing into tables.

    A list of category rows is read as a table keyed by category name, as the patch is, so
    a category the delta does not touch leaves the baseline as it is.
    """
    if isinstance(want, list) and all(isinstance(c, dict) and "category" in c for c in want):
        want = {c["category"]: c for c in want}
    if not isinstance(want, dict):
        return want
    out: dict = {}
    for k, v in moved.items():
        if k == "clear" and isinstance(v, list):
            out["clear"] = {c: want.get(c) for c in v}
        elif isinstance(v, dict):
            out[k] = _moved_from(want.get(k), v)
        else:
            out[k] = want.get(k)
    return out


def _reviewed_reasons(derived: list[dict]) -> dict[str, str]:
    """The reasons a reviewer wrote into derived deltas, keyed by the values they move.

    ``derive`` writes ``DERIVED_REASON``, which cites no ruling. A reviewer who approves a
    derived delta replaces its reason with one that cites the ruling. A rerun keeps that
    reason only while the delta moves the same values, so a new or changed delta always
    starts uncited and ``uncited_deltas`` reports it.
    """
    return {
        _derived_key(d["input"], d["profile"], d): d["reason"]
        for d in derived
        if d.get("reason") != DERIVED_REASON
    }


def uncited_deltas(
    base: list[dict], head: list[dict], citation: str = RULING_CITATION
) -> list[dict]:
    """The deltas of ``head`` that ``base`` lacks or holds in another form, with no citation.

    ``base`` and ``head`` are the parsed `delta` arrays of two versions of deltas.toml.
    A delta that is new or changed needs ``citation`` in its reason. A derived delta carries
    the ``baseline`` digest of the values it moves away from, so a new baseline under an
    unchanged target is a new delta too. A ``base`` that predates the digest (no delta of it
    has one) is compared without it, once, so the change that adds the digest can keep the
    rulings of the transitions it does not move.
    """
    legacy = not any("baseline" in d for d in base)

    def shown(d: dict) -> str:
        kept = {k: v for k, v in d.items() if not (legacy and k == "baseline")}
        return json.dumps(unsigned_zero(kept), sort_keys=True)

    held = {shown(d) for d in base}
    return [
        d
        for d in head
        if shown(d) not in held
        and citation not in d.get("reason", "")
    ]


def with_baselines(text: str) -> list[dict]:
    """The deltas of deltas.toml ``text``, each derived one with the ``baseline`` it moves from.

    For a file that predates the digest: the baseline is read from the reviewed deltas of
    ``text`` and the goldens under ``GOLDEN``, which must be the goldens of the same revision.
    """
    reviewed, derived = baseline_values(text)
    return reviewed + [d | {"baseline": baseline_digest(moved)} for d, moved in derived]


def split_derived(text: str) -> tuple[str, str]:
    """The reviewed part of deltas.toml ``text`` and its derived part, split at
    ``DERIVED_MARKER``.

    ``text`` must hold the marker exactly once, and no delta above it may carry a
    ``baseline``, which only a derived delta has. An edited, deleted or repeated marker
    would otherwise leave the derived part empty, so the checks that read it would pass
    over deltas that still apply.
    """
    lines = text.split("\n")
    found = lines.count(DERIVED_MARKER)
    if found != 1:
        raise ValueError(
            f"deltas.toml holds the derived marker {found} times, not once: {DERIVED_MARKER!r}"
        )
    at = lines.index(DERIVED_MARKER)
    head, tail = "\n".join(lines[:at]), "\n".join(lines[at + 1 :])
    for d in tomllib.loads(head).get("delta", []):
        if "baseline" in d:
            where = d.get("run", {}).get("group", d.get("input"))
            raise ValueError(
                f"deltas.toml holds derived delta {d.get('profile')}/{where} "
                "above the derived marker"
            )
    return head, tail


def baseline_values(text: str) -> tuple[list[dict], list[tuple[dict, object]]]:
    """The reviewed deltas of deltas.toml ``text``, and each derived one with the values it
    moves away from, read from the reviewed deltas and the goldens under ``GOLDEN``."""
    head, tail = split_derived(text)
    reviewed = tomllib.loads(head).get("delta", [])
    runs: dict[str, dict] = {}
    derived = []
    for d in tomllib.loads(tail).get("delta", []):
        if "run" in d:
            if d["profile"] not in runs:
                runs[d["profile"]] = expected_runs("policy", d["profile"], reviewed=reviewed)
            want = runs[d["profile"]][d["run"]["group"]]
            run = {k: v for k, v in d["run"].items() if k != "group"}
            moved = _moved_from({"summary": want["summary"], "exit_code": want["exit_code"]}, run)
        else:
            want = expected("policy", d["profile"], d["input"], reviewed=reviewed)
            moved = _moved_from(want, {k: d[k] for k in ("document", "exit_code") if k in d})
        derived.append((d, moved))
    return reviewed, derived


def stale_baselines(text: str) -> list[str]:
    """A line for each derived delta of ``text`` whose stored ``baseline`` is not the digest
    of the reviewed values it moves away from, as the goldens under ``GOLDEN`` now hold them.

    A ruling approves one transition. When a golden or a reviewed delta moves the values a
    derived delta starts from, the stored digest no longer names them, and the delta must be
    derived and reviewed again before its approval counts.
    """
    try:
        derived = baseline_values(text)[1]
    except ValueError as error:
        return [str(error)]
    out = []
    for d, moved in derived:
        stored, want = d.get("baseline"), baseline_digest(moved)
        if stored != want:
            where = d.get("run", {}).get("group", d["input"])
            out.append(
                f"stale baseline {d['profile']}/{where}: stored {stored}, the goldens give {want}"
            )
    return out


# A ruling a reason cites, by its date.
RULING_PATTERN = re.compile(r"lead ruling \d{4}-\d{2}-\d{2}")


def misattributed_rulings(base: list[dict], head: list[dict]) -> list[dict]:
    """The deltas of ``head`` that ``base`` holds unchanged but whose reason cites a new ruling.

    A ruling approves the deltas a change moves. A delta whose input, profile, run group,
    payload and baseline stay as they were moves nothing, so it keeps the reason it had; a
    ruling it acquires is credited to a change it does not show. ``base`` that predates the
    ``baseline`` digest is compared without it, as in ``uncited_deltas``.
    """
    legacy = not any("baseline" in d for d in base)
    ignored = {"reason", "approved_by"} | ({"baseline"} if legacy else set())

    def payload(d: dict) -> str:
        kept = {k: v for k, v in d.items() if k not in ignored}
        return json.dumps(unsigned_zero(kept), sort_keys=True)

    cited: dict[str, set[str]] = {}
    for d in base:
        cited.setdefault(payload(d), set()).update(RULING_PATTERN.findall(d.get("reason", "")))
    return [
        d
        for d in head
        if payload(d) in cited
        and set(RULING_PATTERN.findall(d.get("reason", ""))) - cited[payload(d)]
    ]


def toml_value(value: object) -> str:
    """``value`` as an inline TOML value; TOML has no null, so None is an error."""
    if isinstance(value, dict):
        body = ", ".join(f"{k} = {toml_value(v)}" for k, v in value.items())
        return f"{{ {body} }}" if body else "{}"
    if isinstance(value, list):
        return "[" + ", ".join(toml_value(v) for v in value) + "]"
    if value is None:
        raise ValueError("a derived value is null, which TOML cannot hold")
    return json.dumps(value, ensure_ascii=False)


def changed_values(want: dict, got: dict, keys: frozenset = DOCUMENT_KEYS) -> dict:
    """The values of ``got`` that differ from ``want``, with categories keyed by name."""
    out = {k: got[k] for k in sorted(keys & set(want)) if want[k] != got[k]}
    named = {c["category"]: c for c in want.get("categories", [])}
    if "categories" in out and set(named) <= {c["category"] for c in got["categories"]}:
        out["categories"] = {
            c["category"]: category_patch(named.get(c["category"], {}), c)
            for c in got["categories"]
            if c != named.get(c["category"])
        }
    return out


def category_patch(want: dict, got: dict) -> dict:
    """The keyed patch that moves category ``want`` to ``got``; a null goes in ``clear``."""
    # A category that ``want`` lacks is a whole row: every key of it is a value.
    patch = changed_values(want, got, frozenset(got)) if want else got.copy()
    patch.pop("category", None)
    if cleared := sorted(k for k, v in patch.items() if v is None):
        patch = {k: v for k, v in patch.items() if v is not None} | {"clear": cleared}
    return patch


def derived_deltas(candidate: str, reviewed: list[dict]) -> list[tuple[str, str, dict]]:
    """Per document and run group, the policy values the candidate moves.

    The expectation applies only the ``reviewed`` deltas, never the derived ones.
    """
    inputs = load_inputs()
    policy = mode_selections(reviewed)["policy"]
    out = []
    for profile in PROFILES:
        results, runs = run_binary(candidate, "policy", profile, inputs)
        for entry in inputs:
            want = expected("policy", profile, entry["id"], selected=policy)
            got = results[entry["id"]]
            delta: dict = {"document": changed_values(want["document"], got["document"])}
            if want["exit_code"] != got["exit_code"]:
                delta["exit_code"] = got["exit_code"]
            if not delta["document"]:
                del delta["document"]
            if delta:
                delta["baseline"] = baseline_digest(_moved_from(want, delta))
            out.append((entry["id"], profile, delta))
        out += _run_group_deltas(
            "policy", profile, runs, results, policy, DOCUMENT_KEYS
        )
    return out


def _run_group_deltas(
    mode: str,
    profile: str,
    runs: dict,
    results: dict,
    selected: list[dict],
    keys: frozenset,
) -> list[tuple[str, str, dict]]:
    """The run-summary deltas of one profile, each on the first input of its group.

    ``selected`` holds the checked deltas of ``mode``.
    """
    first = {}
    for entry in load_inputs():
        first.setdefault(group_key(entry), entry["id"])
    out = []
    for key, want in expected_runs(mode, profile, selected=selected).items():
        summary = want["summary"]
        got = runs[key]["summary"]
        run = {
            "summary": changed_values(
                summary, got, frozenset(summary) if keys == DOCUMENT_KEYS else keys
            )
        }
        if mode == "policy" and want["exit_code"] != runs[key]["exit_code"]:
            run["exit_code"] = runs[key]["exit_code"]
        if run["summary"] or "exit_code" in run:
            moved = _moved_from(
                {"summary": summary, "exit_code": want["exit_code"]}, run
            )
            out.append(
                (
                    first[key],
                    profile,
                    {"run": {"group": key, **run}, "baseline": baseline_digest(moved)},
                )
            )
    return out


def cmd_derive(args: argparse.Namespace) -> int:
    """Rewrite the derived document deltas from the candidate output.

    Everything below ``DERIVED_MARKER`` in deltas.toml is replaced. The rest of the
    file is the reviewed input, so a rerun after a rule delta changes starts over. A derived
    delta gets ``DERIVED_REASON``, which cites no ruling, unless the file held one that moves
    the same values with a reason a reviewer wrote (``_reviewed_reasons``).
    The `policy` deltas come from the 3.0 default styles. The replacement is rendered in memory and
    swapped in atomically, so a failed candidate run leaves the file as it was.
    """
    text = DELTAS_TOML.read_text(encoding="utf-8")
    head, _ = split_derived(text)
    reviewed = tomllib.loads(head).get("delta", [])
    kept = _reviewed_reasons(tomllib.loads(text).get("delta", [])[len(reviewed) :])
    lines = [head.rstrip("\n"), "", DERIVED_MARKER]
    for input_id, profile, delta in derived_deltas(args.candidate, reviewed):
        delta = {k: v for k, v in delta.items() if v != {}}
        if not delta:
            continue
        reason = kept.get(_derived_key(input_id, profile, delta), DERIVED_REASON)
        lines += ["", "[[delta]]", f'input = "{input_id}"', f'profile = "{profile}"']
        lines += ['kind = "document"', f"reason = {toml_value(reason)}"]
        lines += ['approved_by = "lead"']
        lines += [f"{k} = {toml_value(v)}" for k, v in delta.items()]
    write_atomically(DELTAS_TOML, "\n".join(lines) + "\n")
    return 0


def write_atomically(path: Path, text: str) -> None:
    """Replace ``path`` with ``text`` through a temporary file in the same directory."""
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        if path.exists():
            os.chmod(tmp, path.stat().st_mode & 0o7777)
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
        os.replace(tmp, path)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def cmd_diff(args: argparse.Namespace) -> int:
    inputs = load_inputs()
    problems = []
    for profile in PROFILES:
        a, runs_a = run_binary(args.a, args.mode, profile, inputs, args.flavor)
        b, runs_b = run_binary(args.b, args.mode, profile, inputs, args.flavor)
        for entry in inputs:
            if a.get(entry["id"]) != b.get(entry["id"]):
                problems.append(
                    f"{args.mode}/{profile}/{entry['id']}: "
                    f"{describe(a[entry['id']], b.get(entry['id']))}"
                )
        problems += describe_runs(f"{args.mode}/{profile}", runs_a, runs_b)
    for p in problems:
        print(p)
    return 1 if problems else 0


def cmd_inputs(_: argparse.Namespace) -> int:
    INPUTS_TOML.write_text(render_inputs(input_entries()), encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("check")
    p.add_argument("--candidate", required=True)
    p.add_argument("--mode", choices=MODES, default="parity")
    p.add_argument("--flavor", choices=FLAVORS, default="3x")
    p.set_defaults(func=cmd_check)
    p = sub.add_parser("derive")
    p.add_argument("--candidate", required=True)
    p.set_defaults(func=cmd_derive)
    p = sub.add_parser("diff")
    p.add_argument("--a", required=True)
    p.add_argument("--b", required=True)
    p.add_argument("--mode", choices=MODES, default="parity")
    p.add_argument("--flavor", choices=FLAVORS, default="3x")
    p.set_defaults(func=cmd_diff)
    sub.add_parser("inputs").set_defaults(func=cmd_inputs)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
