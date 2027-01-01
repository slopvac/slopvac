"""The site navigation: one ordered tree that the index page and the sidebar both render.

The tree has five sections in reader order: get started, guides, concepts, reference
and contributing. A page joins a section through its metadata:

- A hand-written guide declares it in front matter at the top of its source file::

      ---
      section: get-started
      order: 20
      label: Quick start
      ---

  ``section`` names one of ``SECTIONS``, ``order`` sorts the entries of a section and
  ``label`` (optional) replaces the page title in the navigation. A guide without front
  matter goes to the guides section after every ordered entry.
- A page that a generator writes has no source file, so its generator's metadata lives in
  ``GENERATED``.
- ``links`` adds the entries that are no page of the site: an anchor and the
  repository's contributor documents.

A reference entry whose page is ``<dir>/index.md`` gets every page under ``<dir>/`` as
its children, so the sidebar reaches each generated page. ``unplaced`` names the pages
the tree misses; the build refuses them.
"""

from __future__ import annotations

import posixpath
import re
from collections.abc import Collection, Mapping, Sequence
from dataclasses import dataclass, field

SECTIONS = (
    ("get-started", "Get started"),
    ("guides", "Guides"),
    ("concepts", "Concepts"),
    ("reference", "Reference"),
    ("contributing", "Contributing"),
)
_RANK = {key: n for n, (key, _) in enumerate(SECTIONS)}
# The order of a guide that declares none: after every ordered entry of its section.
UNORDERED = 10_000
# The page that holds the navigation itself: the site index lists every entry.
NAV_PAGES = frozenset({"index.md"})
NAV_FILE = "nav.json"


@dataclass(frozen=True)
class Meta:
    """Where a page sits in the navigation."""

    section: str
    order: int
    label: str | None = None

    def __post_init__(self) -> None:
        if self.section not in _RANK:
            raise ValueError(f"unknown nav section {self.section!r}")

    def key(self, name: str) -> tuple[int, int, str]:
        return (_RANK[self.section], self.order, name)


DEFAULT = Meta("guides", UNORDERED)

GENERATED: Mapping[str, Meta] = {
    "guides/install.md": Meta("get-started", 10),
    "guides/index.md": Meta("guides", 5, "All guides"),
    "guides/examples.md": Meta("guides", 10),
    "guides/plugin-recipes.md": Meta("guides", 90),
    "guides/validation-plugins.md": Meta("guides", 100),
    "cli/index.md": Meta("reference", 10, "Command line"),
    "config/index.md": Meta("reference", 20, "Configuration"),
    "rules/index.md": Meta("reference", 30, "Rules"),
    "styles/index.md": Meta("reference", 40, "Styles"),
    "genres/index.md": Meta("reference", 50, "Genres"),
    "terms/index.md": Meta("reference", 60, "Built-in terms"),
    "reference/error-codes.md": Meta("reference", 70, "Error codes"),
    "plugins/protocol.md": Meta("reference", 80, "Plugin protocol"),
    "plugins/manifest.md": Meta("reference", 90, "Plugin manifest"),
    "plugins/bundled/index.md": Meta("reference", 100, "Bundled plugins"),
    "schemas/index.md": Meta("reference", 110, "Schemas"),
    "sdk/index.md": Meta("reference", 120, "SDKs"),
}


@dataclass(frozen=True)
class Link:
    """A navigation entry that is no page of the site."""

    meta: Meta
    label: str
    target: str


def links(repo_url: str, tag: str) -> tuple[Link, ...]:
    """The entries that point at an anchor or at the repository, at the release ``tag``."""
    blob = f"{repo_url}/blob/{tag}"
    return (
        Link(Meta("get-started", 30), "Create a config", "guides/quick-start.md#step-1-create-a-config"),
        Link(Meta("get-started", 90), "Migrate from 2.x", f"{blob}/docs/migrate-2-to-3.md"),
        Link(Meta("contributing", 10), "Contributing guide", f"{blob}/CONTRIBUTING.md"),
        Link(Meta("contributing", 20), "Code of conduct", f"{blob}/CODE_OF_CONDUCT.md"),
        Link(Meta("contributing", 30), "Security policy", f"{blob}/SECURITY.md"),
    )


# --- front matter ----------------------------------------------------------------------

_FRONT = re.compile(r"\A---\n(.*?)\n---\n", re.S)
_LINE = re.compile(r"([a-z]+): *(.*\S)")


def split_front_matter(source: str, text: str) -> tuple[Meta | None, str]:
    """The nav metadata of a guide's front matter and the text after it.

    The block holds ``key: value`` lines only: ``section``, ``order`` and ``label``.
    Anything else stops the build, so a typo never drops a guide from its place.
    """
    match = _FRONT.match(text)
    if not match:
        return None, text
    values: dict[str, str] = {}
    for line in match[1].split("\n"):
        parsed = _LINE.fullmatch(line)
        if not parsed or parsed[1] not in {"section", "order", "label"} or parsed[1] in values:
            raise SystemExit(f"{source}: front matter takes one each of section, order and label: {line!r}")
        values[parsed[1]] = parsed[2]
    if "section" not in values or not values.get("order", "").isdigit():
        raise SystemExit(f"{source}: front matter needs a section and a whole-number order")
    try:
        meta = Meta(values["section"], int(values["order"]), values.get("label"))
    except ValueError as err:
        raise SystemExit(f"{source}: {err}") from None
    return meta, text[match.end():].lstrip("\n")


# --- the tree --------------------------------------------------------------------------


@dataclass(frozen=True)
class Item:
    label: str
    # A page path of the site, with an optional ``#fragment``, or an absolute URL.
    target: str
    children: tuple[Item, ...] = field(default=())

    def as_json(self) -> dict:
        out: dict = {"label": self.label, "target": self.target}
        if self.children:
            out["children"] = [c.as_json() for c in self.children]
        return out


def title(text: str) -> str:
    first = text.split("\n", 1)[0]
    return first.removeprefix("# ").strip() if first.startswith("# ") else ""


def _children(directory: str, pages: Mapping[str, str]) -> tuple[Item, ...]:
    """The pages under ``directory``: its own pages by path, then each subdirectory."""
    leaves, subdirs = [], set()
    for path in sorted(p for p in pages if p.endswith(".md") and p.startswith(directory + "/")):
        rest = path[len(directory) + 1:]
        if "/" in rest:
            subdirs.add(rest.split("/", 1)[0])
        elif rest != "index.md":
            leaves.append(Item(title(pages[path]), path))
    groups = []
    for sub in sorted(subdirs):
        index = f"{directory}/{sub}/index.md"
        label = title(pages[index]) if index in pages else sub
        groups.append(Item(label, index if index in pages else "", _children(f"{directory}/{sub}", pages)))
    return (*leaves, *groups)


def _page_meta(path: str, guide_meta: Mapping[str, Meta]) -> Meta | None:
    """A page's nav metadata: its front matter, then ``GENERATED``, then the guide default."""
    if path in NAV_PAGES or not path.endswith(".md"):
        return None
    meta = guide_meta.get(path) or GENERATED.get(path)
    if meta is None and posixpath.dirname(path) == "guides":
        meta = DEFAULT
    return meta


def _page_item(path: str, meta: Meta, pages: Mapping[str, str]) -> Item:
    """A page's nav entry; a reference section index carries its directory's pages."""
    children = (
        _children(posixpath.dirname(path), pages)
        if meta.section == "reference" and posixpath.basename(path) == "index.md"
        else ()
    )
    return Item(meta.label or title(pages[path]), path, children)


def _placed(
    pages: Mapping[str, str], guide_meta: Mapping[str, Meta], extra_links: Sequence[Link]
) -> list[tuple[tuple[int, int, str], Item]]:
    """Every nav entry with its sort key, sorted into reader order."""
    placed: list[tuple[tuple[int, int, str], Item]] = []
    for path in pages:
        meta = _page_meta(path, guide_meta)
        if meta is not None:
            placed.append((meta.key(path), _page_item(path, meta, pages)))
    for link in extra_links:
        page = link.target.split("#", 1)[0]
        if "://" in link.target or page in pages:
            placed.append((link.meta.key(link.target), Item(link.label, link.target)))
    placed.sort(key=lambda pair: pair[0])
    return placed


def tree(
    pages: Mapping[str, str],
    guide_meta: Mapping[str, Meta],
    extra_links: Sequence[Link] = (),
) -> list[tuple[str, str, list[Item]]]:
    """``(section id, section label, items)`` in reader order; empty sections are left out.

    ``guide_meta`` maps a guide's page path to the metadata of its front matter. The
    other pages take theirs from ``GENERATED``.
    """
    placed = _placed(pages, guide_meta, extra_links)
    out = []
    for key, label in SECTIONS:
        items = [item for (rank, _, _), item in placed if rank == _RANK[key]]
        if items:
            out.append((key, label, items))
    return out


def _walk(items: Sequence[Item]):
    for item in items:
        yield item
        yield from _walk(item.children)


def unplaced(pages: Collection[str], sections: Sequence[tuple[str, str, list[Item]]]) -> list[str]:
    """The Markdown pages that no entry of the tree reaches."""
    reached = {item.target for _, _, items in sections for item in _walk(items)}
    return sorted(p for p in pages if p.endswith(".md") and p not in NAV_PAGES and p not in reached)


def as_json(sections: Sequence[tuple[str, str, list[Item]]]) -> dict:
    return {
        "sections": [
            {"id": key, "label": label, "items": [i.as_json() for i in items]}
            for key, label, items in sections
        ]
    }


def index_page(sections: Sequence[tuple[str, str, list[Item]]]) -> str:
    """The site index: each section and its entries, in the order of the sidebar."""
    lines = ["# slopvac documentation", ""]
    for _, label, items in sections:
        lines += [f"## {label}", ""]
        lines += [f"- [{item.label}]({item.target})" for item in items]
        lines.append("")
    return "\n".join(lines).rstrip("\n") + "\n"
