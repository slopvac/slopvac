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
  recorded baseline in ``provenance-baseline.toml``, pinned by content digest. The
  baseline can only shrink: ``growth_problems`` checks it against the merge base.

The page ``guides/index.md`` lists every ``guides/*.md`` page of the inventory, in the
order of the site navigation (``nav.py``). A guide's front matter places it there; the
assembler strips it from the page.
"""

from __future__ import annotations

import hashlib
import posixpath
import re
import subprocess
import tomllib
from collections import Counter
from collections.abc import Collection, Mapping, Sequence
from pathlib import Path

import mdlinks
import nav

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
_FENCE_OPEN = re.compile(r"^ {0,3}(`{3,}|~{3,})[ \t]*([^\n]*)$")
# Fence languages that carry no command, config or API: plain output and prose.
_INERT = frozenset({"text", "markdown", "md", "diff"})
BASELINE = "provenance-baseline.toml"


# A line that runs something, even in a block that is labelled as plain output.
_COMMANDISH = re.compile(r"^\s*(?:\$\s|slopvac(?:\s|$)|pip\s|npm\s|cargo\s|uv\s)", re.M)


def _normalized(block: str) -> str:
    lines = [line.rstrip() for line in block.replace("\r\n", "\n").split("\n")]
    return "\n".join(lines).strip()


def hand_written_fences(text: str) -> list[str]:
    """Digests of the fenced blocks in the source that show something runnable.

    A block counts unless it is generated (an embed) or labelled as plain output with no
    command in it. The digest covers the whole block, so a replaced block changes it.
    """
    found = []
    for label, block in _fenced_blocks(_EMBED.sub("", text)):
        if label in _INERT and not _COMMANDISH.search(block):
            continue
        found.append("sha256:" + hashlib.sha256(_normalized(block).encode()).hexdigest())
    return found


def _fenced_blocks(text: str) -> list[tuple[str, str]]:
    """``(language label, block text)`` of each fenced block, read as CommonMark reads fences.

    A closing fence uses the opener's character, is at least as long, and holds nothing
    else. A block that never closes runs to the end of the text.
    """
    blocks: list[tuple[str, str]] = []
    open_block: tuple[str, int, str, list[str]] | None = None
    for line in text.split("\n"):
        if open_block is None:
            opening = _FENCE_OPEN.match(line)
            if opening and not (opening[1][0] == "`" and "`" in opening[2]):
                label = opening[2].strip().split(" ")[0].lower()
                open_block = (opening[1][0], len(opening[1]), label, [line])
            continue
        char, length, label, lines = open_block
        lines.append(line)
        if re.fullmatch(rf" {{0,3}}{re.escape(char)}{{{length},}}[ \t]*", line):
            blocks.append((label, "\n".join(lines)))
            open_block = None
    if open_block is not None:
        blocks.append((open_block[2], "\n".join(open_block[3])))
    return blocks


def provenance_problems(
    fences: Mapping[str, Sequence[str]], baseline: Mapping[str, Sequence[str]]
) -> list[str]:
    """Each hand-written block must be pinned by digest, and no pin may outlive its block."""
    problems = []
    for slug in sorted(set(fences) | set(baseline)):
        have, pinned = Counter(fences.get(slug, ())), Counter(baseline.get(slug, ()))
        for digest in sorted((have - pinned).elements()):
            problems.append(
                f"{slug}: hand-written fenced block {digest} is not in the baseline; "
                "embed a generated fragment or scenario instead"
            )
        for digest in sorted((pinned - have).elements()):
            problems.append(f"{slug}: baseline pins {digest}, which no block matches; remove it")
    return problems


def growth_problems(
    baseline: Mapping[str, Sequence[str]], at_base: Mapping[str, Sequence[str]]
) -> list[str]:
    """Pins that the merge base did not hold as hand-written blocks: the baseline only shrinks."""
    problems = []
    for slug in sorted(baseline):
        added = Counter(baseline[slug]) - Counter(at_base.get(slug, ()))
        problems.extend(
            f"{slug}: baseline pins {digest}, which the merge base does not hold; "
            "a new hand-written block cannot be grandfathered"
            for digest in sorted(added.elements())
        )
    return problems


def load_baseline(guides_dir: Path) -> dict[str, list[str]]:
    path = guides_dir / BASELINE
    return {k: list(v) for k, v in tomllib.loads(path.read_text()).items()} if path.exists() else {}


def base_fences(repo: Path, slugs: Collection[str], ref: str) -> dict[str, list[str]]:
    """The hand-written blocks of each guide as ``ref`` holds it (none for a guide it lacks)."""
    found: dict[str, list[str]] = {}
    for slug in sorted(slugs):
        shown = subprocess.run(
            ["git", "-C", str(repo), "show", f"{ref}:docs/guides/{slug}.md"],
            capture_output=True, text=True, check=False,
        )
        found[slug] = hand_written_fences(shown.stdout.lstrip("\n")) if shown.returncode == 0 else []
    return found


def merge_base(repo: Path, ref: str) -> str | None:
    done = subprocess.run(
        ["git", "-C", str(repo), "merge-base", "HEAD", ref],
        capture_output=True, text=True, check=False,
    )
    return done.stdout.strip() if done.returncode == 0 and done.stdout.strip() else None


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


_EMBED_LIKE = re.compile(r"^[ \t]*<!--\s*embed\b.*$", re.M)


def _expand(text: str, source: str, embeds: Mapping[str, str]) -> str:
    # A line that looks like a marker but misses the grammar would survive as a comment.
    for line in _EMBED_LIKE.finditer(text):
        if not _EMBED.fullmatch(line[0]):
            raise SystemExit(f"{source}: malformed embed marker {line[0].strip()!r}")
    def replace(match: re.Match[str]) -> str:
        key = match[1]
        if key not in embeds:
            raise SystemExit(f"{source}: unknown embed {key!r}")
        return embeds[key].rstrip("\n")

    return _EMBED.sub(replace, text)


SDK_LANGUAGES = ("rust", "python", "typescript")


def sdk_gate_problems(pages: Collection[str], published: Collection[str]) -> list[str]:
    """The per-language publication gate: ``sdk/<lang>.md`` exists exactly when ``lang`` is published.

    ``sdk/index.md`` exists exactly when some language is published.
    """
    problems = [
        f"sdk: {lang!r} is not a known SDK language"
        for lang in sorted(set(published) - set(SDK_LANGUAGES))
    ]
    for lang in SDK_LANGUAGES:
        have, want = f"sdk/{lang}.md" in pages, lang in published
        if have and not want:
            problems.append(f"sdk/{lang}.md: the {lang} SDK is not published; remove its section")
        if want and not have:
            problems.append(f"sdk/{lang}.md: the {lang} SDK is published but has no section")
    if ("sdk/index.md" in pages) != bool(published):
        problems.append("sdk/index.md: it must exist exactly when an SDK is published")
    return problems


def guide_meta(guides_dir: Path) -> dict[str, nav.Meta]:
    """The nav metadata that each guide's front matter declares, keyed by page path."""
    found = {}
    for path in sorted(guides_dir.glob("*.md")):
        meta, _ = nav.split_front_matter(str(path), path.read_text().lstrip("\n"))
        if meta is not None:
            found[f"guides/{path.name}"] = meta
    return found


def order_key(page: str, metas: Mapping[str, nav.Meta]) -> tuple[int, int, str]:
    """Where the guide ``page`` sorts: by its front matter, its generator's entry, or last."""
    return (metas.get(page) or nav.GENERATED.get(page) or nav.DEFAULT).key(page)


def guide_index(titles: Mapping[str, str], metas: Mapping[str, nav.Meta] | None = None) -> str:
    metas = metas or {}
    lines = ["# Guides", "", "Task-oriented guides for using and extending slopvac.", ""]
    ordered = sorted(titles, key=lambda slug: order_key(f"guides/{slug}.md", metas))
    for slug in ordered:
        meta = metas.get(f"guides/{slug}.md")
        lines.append(f"- [{(meta and meta.label) or titles[slug]}]({slug}.md)")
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
    base_blocks: Mapping[str, Sequence[str]] | None = None,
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
    counts: dict[str, list[str]] = {}
    for path in files:
        _, text = nav.split_front_matter(str(path), path.read_text().lstrip("\n"))
        _refuse_angle_destinations(path, text)
        titles[path.stem] = _title(path, text)
        counts[path.stem] = hand_written_fences(text)
        source = f"docs/guides/{path.name}"
        rewritten = _rewrite(text, source, slugs, routes, known, repo_url, tag)
        pages[f"guides/{path.name}"] = _expand(rewritten, source, embeds)
    if enforce_provenance:
        baseline = load_baseline(guides_dir)
        problems = provenance_problems(counts, baseline)
        if base_blocks is not None:
            problems += growth_problems(baseline, base_blocks)
        if problems:
            raise SystemExit("provenance gate:\n" + "\n".join(problems))
    pages["guides/index.md"] = guide_index(titles, guide_meta(guides_dir))
    return pages
