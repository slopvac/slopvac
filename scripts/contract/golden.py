"""Generate the input list of the slopvac 3.0 golden suite.

    python scripts/contract/golden.py inputs   # rewrite tests/golden/v3/inputs.toml

``inputs.toml`` lists every golden input with its tier, SHA-256, surface and format.
``crates/slopvac/tests/it/golden.rs`` lints each one with the built binary and compares
the output with its ``insta`` snapshot (``tests/golden/v3/README.md``).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GOLDEN = ROOT / "tests" / "golden" / "v3"
INPUTS_TOML = GOLDEN / "inputs.toml"
RULE_EXAMPLES = GOLDEN / "inputs" / "rule-examples"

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


def cmd_inputs(_: argparse.Namespace) -> int:
    INPUTS_TOML.write_text(render_inputs(input_entries()), encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("inputs").set_defaults(func=cmd_inputs)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
