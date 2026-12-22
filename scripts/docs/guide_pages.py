"""Assemble the guides under ``docs/guides/`` into ``guides/<slug>.md`` pages.

Each guide keeps its narrative. The assembler runs after every generated page and
fragment exists, and it does three things:

- A line ``<!-- embed: <id> -->`` becomes the generated fragment with that id. An
  unknown id stops the build.
- A relative link goes to a guide page, then to a published site route, and only
  when neither exists to the file on the repository at the release tag. It never
  points at ``blob/main``. A route that names a page missing from the inventory
  stops the build.
- The provenance gate: a fenced block that shows a command, config, manifest,
  workflow or API must not be hand-written. A guide holds only the blocks of its
  recorded baseline in ``provenance-baseline.toml``, and the baseline can only fall.

The page ``guides/index.md`` lists every ``guides/*.md`` page of the inventory.
"""

from __future__ import annotations

import posixpath
import re
import tomllib
from collections.abc import Collection, Mapping
from pathlib import Path

import mdlinks

Pages = dict[str, str]

_TITLE = re.compile(r"\A# (.+)\n")


def _title(path: Path, text: str) -> str:
    match = _TITLE.match(text)
    if not match:
        raise SystemExit(f"{path}: a guide must start with a '# Title' line")
    return match[1].strip()


_CODE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$|(`+).*?\2", re.S | re.M)
_ANGLE_DESTINATION = re.compile(r"\]\(\s*<")


def _refuse_angle_destinations(path: Path, text: str) -> None:
    if _ANGLE_DESTINATION.search(_CODE.sub("", text)):
        raise SystemExit(
            f"{path}: a guide link must use a plain relative path, not an "
            "angle-bracket destination such as [text](<file.md>)"
        )


_EMBED = re.compile(r"^<!-- embed: ([A-Za-z0-9_./-]+) -->[ \t]*$", re.M)
_FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})[ \t]*([^\n`]*)\n.*?^ {0,3}\1[ \t]*$", re.S | re.M)
# Fence languages that carry no command, config or API: plain output and prose.
_INERT = frozenset({"text", "markdown", "md", "diff"})
# The order of the guide index: start, integrate, extend. Other guides follow by slug.
GUIDE_ORDER = (
    "quick-start", "examples", "ci", "agent-integration", "agent-setup",
    "writing-plugins", "publishing-plugins",
)
BASELINE = "provenance-baseline.toml"


def hand_written_fences(text: str) -> int:
    """Fenced blocks in the source that show something runnable and are not generated."""
    return sum(
        1 for m in _FENCE.finditer(_EMBED.sub("", text))
        if m[2].strip().split(" ")[0].lower() not in _INERT
    )


def provenance_problems(counts: Mapping[str, int], baseline: Mapping[str, int]) -> list[str]:
    problems = []
    for slug in sorted(set(counts) | set(baseline)):
        have, allowed = counts.get(slug, 0), baseline.get(slug, 0)
        if have > allowed:
            problems.append(
                f"{slug}: {have} hand-written fenced block(s), baseline allows {allowed}; "
                "embed a generated fragment or scenario instead"
            )
        elif have < allowed:
            problems.append(f"{slug}: baseline allows {allowed} but only {have} remain; lower it")
    return problems


def load_baseline(guides_dir: Path) -> dict[str, int]:
    path = guides_dir / BASELINE
    return dict(tomllib.loads(path.read_text())) if path.exists() else {}


def _target(
    resolved: str, source: str, slugs: frozenset[str], routes: Mapping[str, str],
    inventory: Collection[str], repo_url: str, tag: str,
) -> str:
    if posixpath.dirname(resolved) == "docs/guides" and resolved.endswith(".md") and (
        posixpath.basename(resolved).removesuffix(".md") in slugs
    ):
        return posixpath.basename(resolved)
    page = routes.get(resolved)
    if page is not None:
        if page not in inventory:
            raise SystemExit(f"{source}: route {resolved} names {page}, which is not published")
        return posixpath.relpath(page, "guides")
    return f"{repo_url}/blob/{tag}/{resolved}"


def _rewrite(
    text: str, source: str, slugs: frozenset[str], routes: Mapping[str, str],
    inventory: Collection[str], repo_url: str, tag: str,
) -> str:
    """Point each relative link at a guide page, a site route or the file at the tag."""
    for link in reversed(mdlinks.find_links(text, any_target=True)):
        resolved = posixpath.normpath(posixpath.join(posixpath.dirname(source), link.target))
        if resolved.startswith("../"):
            raise SystemExit(f"{source}: link {link.target} leaves the repository")
        target = _target(resolved, source, slugs, routes, inventory, repo_url, tag)
        text = text[: link.start] + f"]({target}{link.fragment}{link.title})" + text[link.end :]
    return text


def _expand(text: str, source: str, embeds: Mapping[str, str]) -> str:
    def replace(match: re.Match[str]) -> str:
        key = match[1]
        if key not in embeds:
            raise SystemExit(f"{source}: unknown embed {key!r}")
        return embeds[key].rstrip("\n")

    return _EMBED.sub(replace, text)


def _order(slug: str) -> tuple[int, str]:
    return (GUIDE_ORDER.index(slug), slug) if slug in GUIDE_ORDER else (len(GUIDE_ORDER), slug)


def guide_index(titles: Mapping[str, str]) -> str:
    lines = ["# Guides", "", "Task-oriented guides for using and extending slopvac.", ""]
    lines += [f"- [{titles[slug]}]({slug}.md)" for slug in sorted(titles, key=_order)]
    return "\n".join(lines) + "\n"


def generate_guides(
    guides_dir: Path,
    repo_url: str,
    *,
    tag: str,
    embeds: Mapping[str, str] | None = None,
    routes: Mapping[str, str] | None = None,
    inventory: Collection[str] = (),
    extra: Mapping[str, str] | None = None,
    enforce_provenance: bool = True,
) -> Pages:
    """The guide pages and their index, keyed by site path. No guides give no pages.

    ``extra`` holds generated ``guides/*.md`` pages (the examples). They appear in the index.
    """
    embeds, routes, extra = embeds or {}, routes or {}, extra or {}
    files = sorted(guides_dir.glob("*.md"))
    for path in files:
        if path.is_symlink():
            raise SystemExit(f"{path}: a guide must not be a symlink")
        if path.stem == "index":
            raise SystemExit(
                f"{path}: the slug 'index' is reserved for the generated guide index"
            )
    if not files and not extra:
        return {}
    slugs = frozenset(path.stem for path in files) | frozenset(
        posixpath.basename(p).removesuffix(".md") for p in extra
    )
    known = set(inventory) | {f"guides/{p.name}" for p in files} | set(extra) | {"guides/index.md"}
    pages: Pages = dict(extra)
    titles = {posixpath.basename(p).removesuffix(".md"): _title(Path(p), t) for p, t in extra.items()}
    counts: dict[str, int] = {}
    for path in files:
        text = path.read_text().lstrip("\n")
        _refuse_angle_destinations(path, text)
        titles[path.stem] = _title(path, text)
        counts[path.stem] = hand_written_fences(text)
        source = f"docs/guides/{path.name}"
        rewritten = _rewrite(text, source, slugs, routes, known, repo_url, tag)
        pages[f"guides/{path.name}"] = _expand(rewritten, source, embeds)
    if enforce_provenance:
        problems = provenance_problems(counts, load_baseline(guides_dir))
        if problems:
            raise SystemExit("provenance gate:\n" + "\n".join(problems))
    pages["guides/index.md"] = guide_index(titles)
    return pages
