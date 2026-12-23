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

# The per-language SDK publication gate. The page teaches the SDKs, so it joins the public site
# only when every SDK language of the index is open here; flip a language when its SDK ships.
SDK_PUBLISHED = {"rust": False, "typescript": False, "python": False}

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
        if "managed_bug_code" in e:
            refusal += f"; the managed install is expected to fail today: `{e['managed_bug_code']}`"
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


def publishable(index: Path = INDEX, gate: dict[str, bool] | None = None) -> bool:
    """Whether every SDK language that the index uses has published its SDK."""
    gate = SDK_PUBLISHED if gate is None else gate
    entries = tomllib.loads(index.read_text(encoding="utf-8"))["plugin"]
    languages = {e["language"] for e in entries} - {"data"}
    return all(gate.get(language, False) for language in languages)


def generate_validation_plugins(index: Path = INDEX) -> Pages:
    lines = [
        "# Validation plugins",
        "",
        "These packs, under `examples/validation-plugins` in the repository, cover every plugin "
        "surface: the data-only `provides` slots and the eight hook kinds of the Rust, "
        "TypeScript and Python SDKs. Each has a valid sentinel. Each also has one refusal, except the packs whose refusal column "
        "says `none`, which have a sentinel only. The fixture of a pack holds the exact exit codes and JSON fields "
        "that the test suite checks against the built binary.",
        "",
        "| " + " | ".join(COLUMNS) + " |",
        "|" + "---|" * len(COLUMNS),
    ]
    lines += ["| " + " | ".join(_cell(c) for c in row) + " |" for row in rows(index)]
    return {"guides/validation-plugins.md": "\n".join(lines) + "\n"}
