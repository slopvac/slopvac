"""The ``guides/validation-plugins.md`` page, rendered from ``examples/validation-plugins/index.toml``.

The table lists every validation plugin with its type, language, hook kind, sentinel, refusal,
the walk-through cards it serves and its fixture. ``crates/slopvac/tests/it/validation_plugins.rs``
runs the same index entry by entry, so the page lists only what the tests run.
"""

from __future__ import annotations

import tomllib
from collections.abc import Collection
from pathlib import Path

Pages = dict[str, str]

INDEX = (
    Path(__file__).resolve().parents[2] / "examples" / "validation-plugins" / "index.toml"
)

# The per-language SDK publication gate is `[sdk]` in docs/site.toml: the page teaches each SDK
# whose package is on its registry and says only "not published yet" about the others.

LANGUAGE_NAMES = {"rust": "Rust", "typescript": "TypeScript", "python": "Python"}

COLUMNS = ("Plugin", "Type", "Language", "Hook kind", "Sentinel", "Refusal", "Cards")
# With a repository URL, the page adds a column that links the fixture of each pack.
PAGE_COLUMNS = (*COLUMNS, "Fixture")
# Where a plugin or fixture path of the index is in the repository.
PACKS = "examples/validation-plugins"


def _cell(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def rows(index: Path = INDEX, language: str | None = None) -> list[tuple[str, ...]]:
    """One row per ``[[plugin]]`` entry of ``language`` (every entry when None), in index order."""
    entries = tomllib.loads(index.read_text(encoding="utf-8"))["plugin"]
    out = []
    for e in entries:
        if language is not None and e["language"] != language:
            continue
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


def published_languages(
    published: Collection[str], index: Path = INDEX
) -> tuple[list[str], list[str]]:
    """The SDK languages of the index, split into (published, unpublished), in index order."""
    entries = tomllib.loads(index.read_text(encoding="utf-8"))["plugin"]
    languages = list(dict.fromkeys(e["language"] for e in entries if e["language"] != "data"))
    return (
        [x for x in languages if x in published],
        [x for x in languages if x not in published],
    )


def _table(index: Path, language: str, source_url: str | None = None) -> list[str]:
    if not source_url:
        return [
            "| " + " | ".join(COLUMNS) + " |",
            "|" + "---|" * len(COLUMNS),
            *("| " + " | ".join(_cell(c) for c in row) + " |" for row in rows(index, language)),
        ]
    entries = tomllib.loads(index.read_text(encoding="utf-8"))["plugin"]
    entries = [e for e in entries if e["language"] == language]
    linked = []
    for entry, row in zip(entries, rows(index, language), strict=True):
        cells = [_cell(c) for c in row]
        cells[0] = f"[{cells[0]}]({source_url}/{PACKS}/{entry['path']})"
        fixture = entry["fixture"]
        cells.append(f"[`{fixture}`]({source_url}/{PACKS}/fixtures/{fixture})")
        linked.append("| " + " | ".join(cells) + " |")
    return ["| " + " | ".join(PAGE_COLUMNS) + " |", "|" + "---|" * len(PAGE_COLUMNS), *linked]


def _names(languages: list[str]) -> str:
    names = [LANGUAGE_NAMES[x] for x in languages]
    return " and ".join(names) if len(names) < 3 else ", ".join(names[:-1]) + " and " + names[-1]


def generate_validation_plugins(
    published: Collection[str], index: Path = INDEX, source_url: str | None = None
) -> Pages:
    """The page, or no page when no SDK is published."""
    published, unpublished = published_languages(published, index)
    if not published:
        return {}
    lines = [
        "# Validation plugins",
        "",
        "These packs, under `examples/validation-plugins` in the repository, cover the plugin "
        "surface: the data-only `provides` slots and the eight hook kinds of "
        f"the {_names(published)} SDK{'s' if len(published) > 1 else ''}. "
        "Each has a valid sentinel. Each also has one refusal, except the packs whose refusal "
        "column says `none`, which have a sentinel only. The fixture of a pack holds the exact "
        "exit codes and JSON fields that the test suite checks against the built binary. The "
        "Cards column names the walk-through cards of the release test that use the pack.",
    ]
    if source_url:
        lines += [
            "",
            f"The [packs]({source_url}/examples/validation-plugins) and their "
            f"[fixtures]({source_url}/examples/validation-plugins/fixtures) are in the repository.",
        ]
    if unpublished:
        # The llms.txt gate refuses "<language> SDK" for an unpublished language.
        if len(unpublished) == 1:
            notice = f"The SDK for {_names(unpublished)} is not published yet."
        else:
            notice = f"The {_names(unpublished)} SDKs are not published yet."
        lines += ["", notice]
    for language in published:
        lines += ["", f"## {LANGUAGE_NAMES[language]}", "", *_table(index, language, source_url)]
    lines += ["", "## Data-only packs", "", *_table(index, "data")]
    return {"guides/validation-plugins.md": "\n".join(lines) + "\n"}
