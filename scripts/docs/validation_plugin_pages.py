"""The ``guides/validation-plugins.md`` page, rendered from ``examples/validation-plugins/index.toml``.

The table lists every validation plugin with its type, language, hook kind, sentinel, refusal and
the walk-through cards it serves. ``crates/slopvac/tests/validation_plugins.rs`` runs the same
index entry by entry, so the page lists only what the tests run.
"""

from __future__ import annotations

import tomllib
from pathlib import Path

Pages = dict[str, str]

INDEX = (
    Path(__file__).resolve().parents[2] / "examples" / "validation-plugins" / "index.toml"
)

COLUMNS = ("Plugin", "Type", "Language", "Hook kind", "Sentinel", "Refusal", "Cards")


def _cell(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def rows(index: Path = INDEX) -> list[tuple[str, ...]]:
    """One row per ``[[plugin]]`` entry, in index order."""
    entries = tomllib.loads(index.read_text(encoding="utf-8"))["plugin"]
    out = []
    for e in entries:
        refusal = e["refusal"]
        if "known_bug_code" in e:
            refusal += f"; expected to fail today: `{e['known_bug_code']}`"
        out.append(
            (
                f"`{e['id']}`",
                e["type"],
                e["language"],
                "none" if e["decorator"] == "none" else f"`{e['decorator']}`",
                e["sentinel"],
                refusal,
                ", ".join(e["cards"]),
            )
        )
    return out


def generate_validation_plugins(index: Path = INDEX) -> Pages:
    lines = [
        "# Validation plugins",
        "",
        "These packs, under `examples/validation-plugins` in the repository, cover every plugin "
        "surface: the data-only `provides` slots and the eight hook kinds of the Rust and "
        "TypeScript SDKs. Each has a valid sentinel and one refusal, and its fixture holds the "
        "exact exit codes and JSON fields that the test suite checks against the built binary.",
        "",
        "| " + " | ".join(COLUMNS) + " |",
        "|" + "---|" * len(COLUMNS),
    ]
    lines += ["| " + " | ".join(_cell(c) for c in row) + " |" for row in rows(index)]
    return {"guides/validation-plugins.md": "\n".join(lines) + "\n"}
