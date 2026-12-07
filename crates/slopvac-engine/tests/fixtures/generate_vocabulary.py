"""Regenerate the slopvac-engine vocabulary parity fixture from Vale.

Run from the repository root:

    mise exec -- uv run --extra dev python crates/slopvac-engine/tests/fixtures/generate_vocabulary.py [--check]

The golden suite records no vocabulary findings, because its reference runs with an empty
config and so without a word blocklist. This fixture stays the only check of the sweep. 2.x has no native vocabulary check: it compiles the
shipped example blocklist into Vale ``sequence`` rules (one per part of speech) and runs
Vale, so Vale is the oracle. This fixture keeps those recorded results for the documents in
``vocabulary-parity.json``. ``vocabulary_parity.rs``
compares the native sweep with them.

The findings come from Vale 3.27 or later, the version that ``slopvac-pos`` is validated
against. Point ``SLOPVAC_VALE`` at it when ``vale`` on PATH is older. Without a usable Vale,
``--check`` replays the findings stored in the fixture and checks that the file still has
the form this script writes. With ``SLOPVAC_REQUIRE_VALE=1``, as CI sets it, ``--check``
fails instead of replaying, so a stale fixture cannot pass there. It also fails when Vale
left a document unchecked, such as after a timeout, because the empty findings of an
incomplete run would otherwise read as a clean fixture.
"""

from __future__ import annotations

import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

from slopvac.compile_vale import compile_ruleset
from slopvac.config import Config, VocabularySettings, resolve_for
from slopvac.pipeline import lint_one, vale_levels
from slopvac.rules import load_ruleset
from slopvac.vale import run_compiled_vale
from slopvac.vale_probe import vale_version
from slopvac.vocabulary import load_blocklist

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
FIXTURE = HERE / "vocabulary-parity.json"
BLOCKLIST = ROOT / "packages/slopvac-lint/examples/blocklist.toml"
OWNER = "ste-words.word-outside-controlled-vocabulary"
VALE = os.environ.get("SLOPVAC_VALE", "vale")
VALE_MINIMUM = (3, 27)
REQUIRE_VALE = os.environ.get("SLOPVAC_REQUIRE_VALE") == "1"


def to_2x(text: str) -> str:
    """The 3.0 directive form to the 2.x form: ``rule=core:cat.id`` to ``rule=cat.id``."""
    return text.replace("rule=core:", "rule=")


def vale_problem() -> str | None:
    """Why ``VALE`` cannot regenerate the findings, or None when it can.

    A missing executable, one whose ``--version`` fails or prints no version, and one
    older than ``VALE_MINIMUM`` each get their own reason, so a message names the cause.
    """
    minimum = f"{VALE_MINIMUM[0]}.{VALE_MINIMUM[1]}"
    resolved = shutil.which(VALE)
    if resolved is None:
        return f"{VALE} is missing; point SLOPVAC_VALE at Vale {minimum} or later"
    version = vale_version(resolved)
    if version is None:
        return (
            f"the Vale at {resolved} is unusable: `{resolved} --version` failed or"
            " printed no version number"
        )
    if version[:2] < VALE_MINIMUM:
        found = ".".join(map(str, version))
        return (
            f"{resolved} is Vale {found}, older than Vale {minimum};"
            f" point SLOPVAC_VALE at Vale {minimum} or later"
        )
    return None


def vocabulary_findings(
    rules, docs: list[tuple[str, str]]
) -> tuple[dict[str, list], list[str]]:
    """The findings of the vocabulary sweep for each document, as 2.x reports them.

    This is the pipeline of ``slopvac lint`` with the example blocklist and Vale. Native
    rules are switched off (``only=set()``), so what is left is the sweep and the directive
    checks; only the sweep's findings are kept. The second item is Vale's unchecked notes,
    with each scratch path replaced by its document name.
    """
    sample = Path("fixture.md")
    base = Config(vocabulary=VocabularySettings(path=str(BLOCKLIST)))
    with tempfile.TemporaryDirectory() as tmp:
        paths = {}
        for index, (name, text) in enumerate(docs):
            paths[name] = Path(tmp) / f"{index:04}.md"
            paths[name].write_text(to_2x(text), encoding="utf-8")
        compiled = compile_ruleset(
            rules,
            resolve_for(base, sample),
            binary=VALE,
            validate=True,
            vocabulary=load_blocklist(BLOCKLIST),
        )
        severities, categories = vale_levels(compiled, rules, base, sample)
        result = run_compiled_vale(
            list(paths.values()), compiled, severities, categories, binary=VALE
        )
        unchecked = list(result.unchecked)
        for name, path in paths.items():
            unchecked = [note.replace(str(path), name) for note in unchecked]
        findings = {
            name: [
                f
                for f in lint_one(path, base, rules, result, None, set()).findings
                if f.rule_id == OWNER
            ]
            for name, path in paths.items()
        }
        return findings, unchecked


# The only notes Vale's runner ties to one document (slopvac/vale.py:261 and :288). Every
# other note covers the whole run, even a failure whose stderr quotes a document
# (vale.py:230). A form that drifts from vale.py reads as run-wide, so it over-reports.
PER_DOCUMENT = (
    "Vale returned invalid alerts for {}.",
    "Vale returned a malformed alert for {}.",
)


def incomplete(names: list[str], unchecked: list[str], lead: str | None = None) -> str:
    """The refusal for a Vale run that left documents unchecked.

    A note in a ``PER_DOCUMENT`` form covers that document. Any other note covers the
    run, so it leaves every document unchecked. Every note is kept as a cause. ``lead``
    names why the run must be complete; it defaults to the strict-run reason.
    """
    per_document = {form.format(n): n for n in names for form in PER_DOCUMENT}
    covered = {per_document.get(note) for note in unchecked}
    named = names if None in covered else [n for n in names if n in covered]
    return (
        f"{lead or 'SLOPVAC_REQUIRE_VALE=1'}, but Vale left these documents of"
        f" vocabulary-parity.json unchecked: {', '.join(named)}."
        f" Cause: {' '.join(unchecked)}"
    )


def row(finding) -> dict:
    return {
        "rule": f"core:{OWNER}",
        "line": finding.line,
        "column": finding.column,
        "end_column": finding.end_column,
        "severity": finding.severity.value,
        "matched": finding.matched_text,
    }


def render(docs: list[dict]) -> str:
    lines = [json.dumps(d, ensure_ascii=False, sort_keys=True) for d in docs]
    return '{"documents":[\n' + ",\n".join(lines) + "\n]}\n"


def main() -> None:
    stored = json.loads(FIXTURE.read_text(encoding="utf-8"))["documents"]
    pairs = [(d["name"], d["text"]) for d in stored]
    check = "--check" in sys.argv
    problem = vale_problem()
    if problem is not None:
        minimum = f"{VALE_MINIMUM[0]}.{VALE_MINIMUM[1]}"
        if REQUIRE_VALE:
            raise SystemExit(f"SLOPVAC_REQUIRE_VALE=1, but {problem}")
        if not check:
            raise SystemExit(
                f"the vocabulary findings need Vale {minimum} or later; set SLOPVAC_VALE"
            )
        # Replay: the stored findings stand in for Vale, and the file must round-trip.
        found = {d["name"]: d["findings"] for d in stored}
    else:
        rules = load_ruleset()
        swept, unchecked = vocabulary_findings(rules, pairs)
        # The strict run and a write refuse an incomplete result, which would overwrite
        # the fixture with partial findings. A non-strict --check still compares it.
        if unchecked and (REQUIRE_VALE or not check):
            lead = None if REQUIRE_VALE else "refusing to write the fixture"
            raise SystemExit(incomplete([n for n, _ in pairs], unchecked, lead))
        found = {name: [row(f) for f in findings] for name, findings in swept.items()}
    docs = [{"name": n, "text": t, "findings": found[n]} for n, t in pairs]
    text = render(docs)
    if check:
        if FIXTURE.read_text(encoding="utf-8") != text:
            raise SystemExit(
                "vocabulary-parity.json is stale; regenerate with generate_vocabulary.py and commit the result"
            )
        return
    FIXTURE.write_text(text, encoding="utf-8")
    print(f"{len(docs)} documents")


if __name__ == "__main__":
    main()
