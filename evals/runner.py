"""Engine adapters and result storage for the eval harness.

An engine is any command that takes `lint <paths> --format json` and prints a
lint report. The Python reference and the Rust binary share that contract, so
the harness runs either one by changing the command.

    python -m evals run --engine python --out results.json
    python -m evals run --engine ./target/release/slopvac --out rust.json

The runner stages every document under a name with the right extension, in a
temporary directory outside the repository. Committed corpus files end in
`.corpus` so prose gates skip them, and the repository config excludes their
directory, so linting them in place would find nothing or fail.

Results are plain JSON. The offline tier scores a stored results file and never
starts an engine.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from . import corpuslib as lib
from . import procs, strings

# Version 2 adds per-document `unchecked_entries` and the run-level `batches`
# and `config`. Version 1 files stay readable; `unchecked` is still a count.
RESULTS_SCHEMA = 2
READABLE_SCHEMAS = frozenset({1, 2})
BATCH = 50
# Rules that code-comment linting does not run (it reads only tokens, pattern,
# substitution and capitalization rules) and that evals/eval.toml enables by name.
# Qualified, so a plugin rule with the same local id cannot make `--disable` ambiguous.
COMMENT_UNRUN_RULES = ("core:ste-words.word-outside-controlled-vocabulary",)
MAX_KIND = 256  # a notice kind is a diagram format or a relative container member
REPO_ROOT = lib.EVALS_DIR.parent

# The Python reference is the engine until cutover; pass the Rust binary to
# --engine afterwards, since the command line is the same.
PYTHON_FALLBACK = f"uv run --project {shlex.quote(str(REPO_ROOT / 'packages/slopvac-lint'))} --offline slopvac"


def python_reference() -> tuple[str, ...]:
    """Command for the Python reference.

    Use the interpreter that runs the harness when it can import slopvac, so CI
    and `uv run` need no second tool. Otherwise ask uv for the package project.
    """
    if importlib.util.find_spec("slopvac"):
        return (sys.executable, "-c", "from slopvac.cli import main; main()")
    return tuple(shlex.split(PYTHON_FALLBACK))


# The reference reads prose and source comments only. Diagram and structured
# string extractors arrive with the Rust engine.
PYTHON_UNSUPPORTED = frozenset({"drawio", "json", "ini"})

PROSE_SUFFIX = {
    "markdown": ".md",
    "mermaid-markdown": ".md",
    "pull-request": ".md",
    "rst": ".rst",
    "commit-message": ".txt",
}
SOURCE_SUFFIX = {
    "rust": ".rs",
    "python": ".py",
    "go": ".go",
    "c": ".c",
    "javascript": ".js",
    "typescript": ".ts",
}


class EngineError(Exception):
    pass


class MissingText(EngineError):
    """A document text is neither committed nor in the cache."""


def _resolve_executable(name: str) -> str:
    """Make a relative path absolute now, because the engine runs from another directory.

    A bare name stays as it is and is found on PATH at run time.
    """
    if os.sep in name or name.startswith("."):
        return str(Path(name).resolve())
    return name


@dataclass(frozen=True)
class Engine:
    name: str
    command: tuple[str, ...]
    cwd: Path | None = None
    unsupported: frozenset[str] = frozenset()
    extra_args: tuple[str, ...] = field(default=())
    reads_config: bool = True  # the Python reference cannot read a 3.x config

    @classmethod
    def parse(cls, spec: str, cwd: Path | None = None) -> Engine:
        if spec == "python":
            return cls(
                "python", python_reference(), cwd, PYTHON_UNSUPPORTED, reads_config=False
            )
        command = shlex.split(spec)
        return cls(
            Path(command[0]).name, (_resolve_executable(command[0]), *command[1:]), cwd
        )

    def lint(self, paths: Iterable[Path], extra: Iterable[str] = ()) -> dict[str, Any]:
        return self.lint_run(paths, extra)[0]

    def lint_run(
        self,
        paths: Iterable[Path],
        extra: Iterable[str] = (),
        stdin: str | None = None,
    ) -> tuple[dict[str, Any], int]:
        """Lint `paths`, or the text `stdin`, and return the report with the exit status."""
        argv = [
            *self.command,
            "lint",
            *map(str, paths),
            "--format",
            "json",
            *self.extra_args,
            *extra,
        ]
        proc = subprocess.run(
            argv,
            capture_output=True,
            text=True,
            encoding="utf-8",  # not the host locale: an answer may hold any character
            cwd=self.cwd,
            check=False,
            input=stdin,
        )
        # Exit 1 means a gate failed, which is normal for slop. Exit 2 means the run
        # was incomplete, for example rules that cannot run on code comments. That
        # still yields findings, so keep them and record the gap per document.
        # Anything else, or exit 2 without a report, is an engine failure.
        stderr = procs.redact(proc.stderr.strip())[:500]
        try:
            report = json.loads(proc.stdout)
        except json.JSONDecodeError as exc:
            raise EngineError(
                f"{self.name} exited {proc.returncode} with no report: {stderr or exc}"
            ) from exc
        if proc.returncode not in (0, 1, 2) or "documents" not in report:
            raise EngineError(f"{self.name} exited {proc.returncode}: {stderr}")
        return report, proc.returncode


def binary_digest(command: tuple[str, ...]) -> str | None:
    """SHA-256 of the engine executable, or None when the command is not a file path."""
    path = Path(command[0])
    if not path.is_file():
        path = Path(shutil.which(command[0]) or "")
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None


def text_path(doc: Mapping[str, Any], cache: Path) -> Path:
    """Where a document's text lives: committed, derived in the cache, or a twin."""
    if doc.get("committed"):
        return lib.committed_file(doc)
    folder = "twins" if doc["origin"] == "model-twin" else "docs"
    path = cache / folder / f"{doc['id']}.txt"
    if not path.is_file():
        hint = (
            "run `python -m evals.twins generate` and `record`"
            if folder == "twins"
            else "run `python -m evals.fetch` and `python -m evals.build_derived --materialise`"
        )
        raise MissingText(f"{doc['id']} is not in the cache; {hint}")
    return path


def _slim(finding: Mapping[str, Any]) -> dict[str, Any]:
    out = {
        "rule": finding["rule_id"],
        "line": finding["line"],
        "severity": finding.get("severity"),
    }
    for name in ("column", "end_line", "end_column"):
        if finding.get(name) is not None:
            out[name] = finding[name]
    if finding.get("matched_text") is not None:
        out["text"] = procs.redact_credentials(str(finding["matched_text"]))
    return out


# Lint report schema (schemas/v3/lint-report.schema.json, `Notice`): a code is
# kebab-case, a level is `info` or `warning`.
CODE_PATTERN = re.compile(r"[a-z][a-z0-9]*(-[a-z0-9]+)*")
LEVELS = frozenset({"info", "warning"})
# A rule id is `<pack>:<id>` (schemas/v3/common.schema.json, `RuleId`, for
# `core:<category>.<rule>` and a plugin's ids) or the unqualified
# `<category>.<rule>` that the Python reference emits.
RULE_ID_PATTERN = re.compile(r"([a-z][a-z0-9-]*:)?[A-Za-z0-9][A-Za-z0-9._-]*")


def _code_and_level(entry: Mapping[str, Any], what: str) -> tuple[str, str]:
    code, level = entry.get("code"), entry.get("level")
    if not isinstance(code, str) or not CODE_PATTERN.fullmatch(code):
        raise EngineError(f"report holds {what} with a malformed code")
    if level not in LEVELS:
        raise EngineError(f"report holds {what} with a level that is not known")
    return code, level


def _unchecked_entry(entry: Any, *, legacy: bool = False) -> dict[str, Any]:
    """Keep an unchecked entry's code and `data.rules`, never its message.

    The 2.x Python reference reports each unchecked entry as a plain string. With
    `legacy` set, a string stays an entry that names no code and no rules.
    """
    if legacy and isinstance(entry, str):
        return {"code": None, "rules": []}
    if not isinstance(entry, Mapping):
        raise EngineError("report holds an unchecked entry that is not an object")
    code, _ = _code_and_level(entry, "an unchecked entry")
    data = entry.get("data")
    if data is not None and not isinstance(data, Mapping):
        raise EngineError("report holds an unchecked entry whose data is not an object")
    # An absent `rules` means the entry names no rules; a malformed one is an error.
    rules = [] if data is None else data.get("rules", [])
    if not isinstance(rules, list) or not all(
        isinstance(r, str) and RULE_ID_PATTERN.fullmatch(r) for r in rules
    ):
        raise EngineError("report holds an unchecked entry with malformed data.rules")
    return {"code": code, "rules": sorted(rules)}


def _to_source(finding: dict[str, Any], extracted: strings.Extracted | None) -> dict[str, Any]:
    """Point a finding on extracted text at the source document's lines."""
    # A document-wide finding has no matched text, no end line and sits on line 1.
    # It belongs to no value, so it keeps line 1.
    document_wide = (
        finding["line"] == 1 and not finding.get("text") and "end_line" not in finding
    )
    if extracted is not None and not document_wide:
        for field_name in ("line", "end_line"):
            if field_name in finding:
                finding[field_name] = extracted.source_line(finding[field_name])
    return finding


def _is_kind(kind: str) -> bool:
    """A diagram format or a relative container member name such as `word/x.bin`."""
    return not (
        len(kind) > MAX_KIND
        or kind.startswith(("/", "\\", "~"))
        or "\\" in kind
        or re.match(r"[A-Za-z]:", kind)
        or ".." in kind.split("/")
        or any(ord(c) < 32 or ord(c) == 127 for c in kind)
    )


def _notice(notice: Any, cwd: Path | None, by_path: Mapping[str, Any]) -> dict[str, Any]:
    """Keep a root notice's code, level, document id and kind.

    Only the documented fields are stored. `data.document` is a path the engine
    printed, so it is mapped to the manifest document id when it names a staged
    file, else stored as null. Malformed fields raise a path-free error.
    """
    if not isinstance(notice, Mapping):
        raise EngineError("report holds a notice that is not an object")
    data = notice.get("data")
    if data is None:
        data = {}
    if not isinstance(data, Mapping):
        raise EngineError("report holds a notice whose data is not an object")
    code, level = _code_and_level(notice, "a notice")
    document, kind = data.get("document"), data.get("kind")
    for value in (document, kind):
        if value is not None and not isinstance(value, str):
            raise EngineError("report holds a notice with a non-string field")
    if kind is not None and not _is_kind(kind):
        raise EngineError("report holds a notice with a malformed kind")
    doc_id = None
    if document is not None:
        try:
            resolved = ((cwd or Path.cwd()) / document).resolve()
        except (ValueError, OSError) as exc:
            raise EngineError("report holds a notice with an unusable document") from exc
        found = by_path.get(str(resolved))
        doc_id = found["id"] if found else None
    return {
        "code": code,
        "level": level,
        "document": doc_id,
        "kind": kind,
    }


def config_record(config: Path | None) -> dict[str, Any] | None:
    """Name and digest of the config the run used, or None for the engine default.

    `blocklists` gives the name and digest of each file in the config's
    `terms.blocklists`, resolved against the directory of the canonical config path,
    as lint resolves them, in config order. The runner does not reimplement config
    inheritance, so a config with `extends`, one whose overrides set
    `terms.blocklists`, or one that names a list that is not a file, raises
    EngineError, as does a config that cannot be read or parsed. The caller passes
    the canonical path it gives lint.
    """
    if config is None:
        return None
    try:
        text = config.read_text("utf-8")
        data = tomllib.loads(text)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        raise EngineError(f"config {config} cannot be read: {exc}") from exc
    if "extends" in data:
        raise EngineError(
            f"config {config.name} uses extends; the eval runner supports only a self-contained config"
        )
    for table in ("overrides", "genres"):
        entries = data.get(table, [])
        if not isinstance(entries, list) or not all(isinstance(e, dict) for e in entries):
            raise EngineError(f"config {config.name}: {table} must be an array of tables")
        if any("blocklists" in _table(e.get("terms"), config, table) for e in entries):
            raise EngineError(
                f"config {config.name} sets terms.blocklists in {table}; the eval runner"
                " supports only a self-contained config with no per-path blocklists"
            )
    names = _table(data.get("terms"), config, "terms").get("blocklists", [])
    if not isinstance(names, list) or not all(isinstance(n, str) for n in names):
        raise EngineError(f"config {config.name}: terms.blocklists must be an array of strings")
    blocklists = []
    for name in names:
        path = config.parent / name
        if not path.is_file():
            raise EngineError(
                f"config {config.name} names blocklist {name}, which is not a file beside it;"
                " the eval runner supports only a self-contained config"
            )
        try:
            list_text = path.read_text("utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            raise EngineError(f"blocklist {path} cannot be read: {exc}") from exc
        blocklists.append({"name": name, "sha256": lib.sha256_text(list_text)})
    return {"name": config.name, "sha256": lib.sha256_text(text), "blocklists": blocklists}


def _table(value: Any, config: Path, where: str) -> Mapping[str, Any]:
    """`value` when it is a TOML table, an empty table when absent; EngineError otherwise."""
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise EngineError(f"config {config.name}: {where} must be a table")
    return value


def check_config_unchanged(config: Path | None, before: Mapping[str, Any] | None) -> None:
    """Raise EngineError when the config or a blocklist changed since `before` was read."""
    if config_record(config) != before:
        raise EngineError("the config or a blocklist changed during the run; run again")


def check_config_current(results: Mapping[str, Any], where: str) -> None:
    """Raise EngineError when stored results name a config whose digests differ from
    the file of that name in `evals/` and its blocklists today."""
    recorded = results.get("config")
    if recorded is None:
        return
    if not isinstance(recorded, dict):
        raise EngineError(f"{where}: config must be an object or null")
    current = (lib.EVALS_DIR / str(recorded.get("name"))).resolve()
    if not current.is_file() or config_record(current) != recorded:
        raise EngineError(
            f"{where}: the recorded config or blocklist digests differ from the current files"
        )



def default_selector(doc: Mapping[str, Any]) -> bool:
    return doc["origin"] != "model-twin" or doc.get("status") == "generated"


def missing_twins(manifest: Mapping[str, Any], cache: Path) -> list[str]:
    """Ids of generated twins that the default selector picks but the cache lacks."""
    missing = []
    for doc in manifest["documents"]:
        if doc["origin"] != "model-twin" or not default_selector(doc):
            continue
        try:
            text_path(doc, cache)
        except MissingText:
            missing.append(doc["id"])
    return missing


def available_selector(cache: Path) -> Callable[[Mapping[str, Any]], bool]:
    """Select documents whose text is committed or cached, so CI can run a subset."""

    def select(doc: Mapping[str, Any]) -> bool:
        if not default_selector(doc):
            return False
        if doc.get("committed"):
            return True
        try:
            text_path(doc, cache)
        except MissingText:
            return False
        return True

    return select


def _rst_available() -> bool:
    return bool(shutil.which("rst2html") or shutil.which("rst2html.py"))


def classify(doc: Mapping[str, Any], engine: Engine) -> tuple[str, str] | str:
    """Return (kind, suffix) for a lintable document, else the reason it is skipped."""
    fmt = doc["format"]
    if fmt in engine.unsupported:
        return f"format {fmt!r} has no extractor in this engine"
    if fmt in SOURCE_SUFFIX:
        return "code", SOURCE_SUFFIX[fmt]
    if fmt in strings.FORMATS:
        return "strings", ".txt"
    if fmt == "rst" and not _rst_available():
        return "rst converter (docutils) is not installed"
    return "prose", PROSE_SUFFIX.get(fmt, ".txt")


@dataclass
class Staged:
    """Documents copied into a staging directory, grouped by how the engine lints them."""

    groups: dict[str, dict[str, Mapping[str, Any]]]  # kind -> staged path -> document
    line_maps: dict[
        str, strings.Extracted
    ]  # extracted line -> source line, by staged path
    skipped: dict[str, str]  # document id -> reason


def stage_documents(
    docs: Iterable[Mapping[str, Any]],
    engine: Engine,
    cache: Path,
    stage: Path,
    *,
    skip_missing: bool = False,
) -> Staged:
    """Stage every document under a name with the right extension.

    `run_engine` and `evals differential` both stage through this function, so the two
    commands lint the same text. A missing text raises `MissingText`, or with
    `skip_missing` is listed under `skipped`.
    """
    staged = Staged({"prose": {}, "code": {}, "strings": {}}, {}, {})
    for doc in docs:
        plan = classify(doc, engine)
        if isinstance(plan, str):
            staged.skipped[doc["id"]] = plan
            continue
        kind, suffix = plan
        target = stage / f"{doc['id']}{suffix}"
        try:
            source = text_path(doc, cache)
        except MissingText as exc:
            if not skip_missing:
                raise
            staged.skipped[doc["id"]] = str(exc)
            continue
        if kind == "strings":
            try:
                extracted = strings.extract_file(doc["format"], source)
            except strings.StringsError as exc:
                staged.skipped[doc["id"]] = str(exc)
                continue
            target.write_text(extracted.text, encoding="utf-8")
            staged.line_maps[str(target.resolve())] = extracted
        else:
            shutil.copyfile(source, target)
        staged.groups[kind][str(target.resolve())] = doc
    return staged


def code_comment_args(config: Path | None) -> tuple[str, ...]:
    """The extra `lint` arguments of a code-comments batch under `config`.

    Code-comment linting does not run the rules in `COMMENT_UNRUN_RULES`, and a rule
    the config enables by name that does not run makes the run incomplete (the
    engine's `comment-rule-named-not-run` notice). So a run with a config disables
    them for code comments only, and prose keeps them. A run without a config, such
    as the Python reference, gets only the mode.
    """
    disabled = (
        tuple(arg for rule in COMMENT_UNRUN_RULES for arg in ("--disable", rule))
        if config is not None
        else ()
    )
    return ("--mode", "code-comments", *disabled)


def staged_engine_for(engine: Engine, stage: Path, config: Path | None) -> Engine:
    """The engine as the run invokes it: from the staging directory, with the config.

    The repository's own slopvac.toml excludes the corpus, so the engine runs away
    from the repository.
    """
    return Engine(
        engine.name,
        engine.command,
        engine.cwd or stage,
        engine.unsupported,
        (
            *engine.extra_args,
            *(("--config", str(config)) if config else ()),
        ),
    )


def run_engine(
    engine: Engine,
    manifest: Mapping[str, Any],
    cache: Path,
    *,
    select: Callable[[Mapping[str, Any]], bool] = default_selector,
    batch: int = BATCH,
    stage_root: Path | None = None,
    config: Path | None = None,
) -> dict[str, Any]:
    """Lint every selected document and return a results record."""
    docs = [d for d in manifest["documents"] if select(d)]
    skipped: dict[str, str] = {}
    results: dict[str, Any] = {}
    version: str | None = None
    batches: list[dict[str, Any]] = []
    if config is not None and not engine.reads_config:
        raise EngineError(
            f"{engine.name} cannot read a 3.x config; run it without --config"
        )
    if config is not None and not config.is_file():
        raise EngineError(f"config {config} is not a file")
    if config is not None:
        config = config.resolve()
    recorded_config = config_record(config)
    with tempfile.TemporaryDirectory(prefix="slopvac-evals-", dir=stage_root) as tmp:
        stage = Path(tmp)
        staged = stage_documents(docs, engine, cache, stage)
        groups, line_maps, skipped = staged.groups, staged.line_maps, staged.skipped
        staged_engine = staged_engine_for(engine, stage, config)
        for kind, by_path in groups.items():
            extra = code_comment_args(config) if kind == "code" else ()
            paths = list(by_path)
            for start in range(0, len(paths), batch):
                chunk = paths[start : start + batch]
                report, status = staged_engine.lint_run([Path(p) for p in chunk], extra)
                version = (
                    report.get("slopvac_version") or report.get("version") or version
                )
                # An absent `notices` is an empty list; any other non-array is an error.
                notices = report.get("notices", [])
                if not isinstance(notices, list):
                    raise EngineError("report holds notices that are not an array")
                in_chunk = set(chunk)
                batch_docs = sorted(by_path[p]["id"] for p in chunk)
                seen: set[str] = set()
                for entry in report.get("documents", []):
                    # Adapters may report paths relative to their working directory.
                    reported = (staged_engine.cwd or Path.cwd()) / entry["path"]
                    key = str(reported.resolve())
                    doc = by_path.get(key)
                    if doc is None or key not in in_chunk:
                        # The path is engine output and may name private
                        # directories, so the error does not repeat it.
                        raise EngineError(
                            "report names an unknown path that this run did not stage"
                        )
                    if key in seen:
                        raise EngineError("report lists one document twice")
                    seen.add(key)
                    results[doc["id"]] = {
                        "words": entry.get("words", 0),
                        "findings": [
                            _to_source(_slim(f), line_maps.get(key))
                            for f in entry.get("findings", [])
                        ],
                    }
                    if entry.get("unchecked"):
                        results[doc["id"]]["unchecked"] = len(entry["unchecked"])
                        results[doc["id"]]["unchecked_entries"] = [
                            _unchecked_entry(u, legacy=not engine.reads_config)
                            for u in entry["unchecked"]
                        ]
                batches.append(
                    {
                        "kind": kind,
                        "exit": status,
                        "documents": batch_docs,
                        "notices": [
                            _notice(n, staged_engine.cwd, by_path) for n in notices
                        ],
                    }
                )
    missing = sorted(
        d["id"] for d in docs if d["id"] not in results and d["id"] not in skipped
    )
    if missing:
        raise EngineError(
            f"engine returned no report for {len(missing)} documents: {missing[:3]}"
        )
    check_config_unchanged(config, recorded_config)
    return {
        "schema": RESULTS_SCHEMA,
        "engine": {
            "name": engine.name,
            "command": list(engine.command),
            "version": version,
            "sha256": binary_digest(engine.command),
        },
        "corpus": {"manifest_sha256": manifest_digest(manifest)},
        "config": recorded_config,
        "staging": {"ui_strings_extractor": strings.EXTRACTOR_VERSION},
        "batches": batches,
        "skipped": dict(sorted(skipped.items())),
        "documents": results,
    }


# Fields that record when something was checked, not what was found. A later
# re-check must not invalidate results. Every other field, including the
# licence, date and per-document `provenance`, is part of corpus identity.
BOOKKEEPING_REPO_FIELDS = ("public_checked_at",)


def manifest_digest(manifest: Mapping[str, Any]) -> str:
    """Corpus identity: the manifest minus re-check dates.

    Licence, date, licence revision, licence basis and date source all count,
    so the gate rejects a baseline recorded against different evidence.
    """
    identity = {
        **manifest,
        "repos": {
            name: {k: v for k, v in repo.items() if k not in BOOKKEEPING_REPO_FIELDS}
            for name, repo in manifest.get("repos", {}).items()
        },
    }
    return lib.sha256_text(json.dumps(identity, sort_keys=True, separators=(",", ":")))


def strings_staging(results: Mapping[str, Any], manifest: Mapping[str, Any]) -> int | None:
    """The ui-strings extractor version behind a run, or None when it lints no JSON or INI.

    A run recorded before the field existed staged these documents as raw text,
    which is version 0.
    """
    docs = {d["id"]: d for d in manifest["documents"]}
    if not any(
        docs.get(i, {}).get("format") in strings.FORMATS for i in results["documents"]
    ):
        return None
    return int((results.get("staging") or {}).get("ui_strings_extractor", 0))


def check_staging(a: int | None, b: int | None, *, what: str = "runs") -> None:
    """Refuse to compare results staged with different ui-strings extractors."""
    if a != b:
        raise EngineError(
            f"the {what} staged ui-strings documents differently "
            f"(extractor {a} and {b}); run the engine again"
        )


def check_corpus(results: Mapping[str, Any], manifest: Mapping[str, Any]) -> None:
    """Reject results recorded against a different manifest."""
    recorded = (results.get("corpus") or {}).get("manifest_sha256")
    if recorded != manifest_digest(manifest):
        raise EngineError(
            "results were recorded against a different manifest "
            f"({str(recorded)[:12]} vs {manifest_digest(manifest)[:12]}); run the engine again"
        )


def load_results(path: Path) -> dict[str, Any]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("schema") not in READABLE_SCHEMAS:
        raise EngineError(f"{path}: unsupported results schema {data.get('schema')!r}")
    return data


def dump_results(results: Mapping[str, Any], path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(results, indent=1, sort_keys=True) + "\n", encoding="utf-8"
    )
