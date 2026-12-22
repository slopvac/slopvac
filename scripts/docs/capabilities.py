"""What this release ships, read from the code, so the published pages can be checked.

A guide must not teach a plugin hook that nothing calls yet. The list of hook kinds
comes from ``HookKind`` in ``crates/slopvac-plugins/src/protocol.rs``. A kind counts as
wired when code outside the plugin API itself uses it: a ``HookKind::<Kind>`` reference
or a call of the ``PluginApi`` method that serves it (``api.rs`` maps method to kind).
The plugin crate's definition, message and test files do not count as a use.
"""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_PLUGINS = Path("crates/slopvac-plugins/src")
# Definition, wire and message files of the plugin crate: they name every kind by design.
_DEFINITION_FILES = frozenset(
    {"api.rs", "hooks.rs", "protocol.rs", "protocol_corpus.rs", "lib.rs"}
)
_DEFINITION_DIRS = frozenset({"protocol", "messages"})
_ENUM = re.compile(r"pub enum HookKind \{(.*?)\n\}", re.S)
_VARIANT = re.compile(r"^\s+([A-Z][A-Za-z]+),", re.M)
PLUGIN_TYPE = re.compile(r"\bPlugin\b")
_METHOD = re.compile(r"(?m)^\s*pub fn (\w+)")


def hook_kinds(root: Path = ROOT) -> list[str]:
    """Every hook kind the host knows, in declaration order."""
    text = (root / _PLUGINS / "protocol.rs").read_text()
    match = _ENUM.search(text)
    if not match:
        raise SystemExit("capabilities: HookKind enum not found in protocol.rs")
    return _VARIANT.findall(re.sub(r"(?m)^\s*///.*$", "", match[1]))


def _methods_by_kind(root: Path) -> dict[str, set[str]]:
    parts = _METHOD.split((root / _PLUGINS / "api.rs").read_text())
    found: dict[str, set[str]] = {}
    for name, body in zip(parts[1::2], parts[2::2], strict=True):
        for kind in set(re.findall(r"HookKind::(\w+)", body.split("\n    }\n")[0])):
            found.setdefault(kind, set()).add(name)
    return found


def _user_sources(root: Path) -> list[str]:
    texts = []
    for path in sorted((root / "crates").glob("*/src/**/*.rs")):
        rel = path.relative_to(root)
        if rel.parent == _PLUGINS or _PLUGINS in rel.parents:
            inside = rel.relative_to(_PLUGINS)
            if inside.name in _DEFINITION_FILES or inside.parts[0] in _DEFINITION_DIRS:
                continue
        texts.append(path.read_text())
    return texts


def _route_kinds_called(root: Path) -> tuple[set[str], set[str]] | None:
    """The route kinds of the host, and those the host calls, from `RouteKind::is_called`.

    The host refuses a config route of a kind it does not call yet (`config-hook-unsupported`),
    so for these kinds that match arm is the answer, not a use of the name elsewhere. ``None``
    when the host has no route table, as in older trees.
    """
    path = root / "crates/slopvac/src/plugin_host.rs"
    if not path.is_file():
        return None
    text = re.sub(r"(?m)^\s*//.*$", "", path.read_text())
    enum = re.search(r"enum RouteKind \{(.*?)\n\}", text, re.S)
    called = re.search(r"fn is_called\(self\) -> bool \{\s*match self \{(.*?)\n\s*\}\n\s*\}", text, re.S)
    if not enum or not called:
        raise SystemExit("capabilities: RouteKind or RouteKind::is_called not found in plugin_host.rs")
    kinds = set(_VARIANT.findall(enum[1]))
    yes: set[str] = set()
    for arm in re.finditer(r"((?:\|?\s*Self::\w+\s*)+)=>\s*\{?\s*(true|false)", called[1]):
        if arm[2] == "true":
            yes.update(re.findall(r"Self::(\w+)", arm[1]))
    return kinds, yes


def wired_hook_kinds(root: Path = ROOT) -> set[str]:
    """The kinds the host calls.

    A kind the host routes from config is wired when `RouteKind::is_called` says so. Any other
    kind counts as wired when code outside the plugin API definition uses it.
    """
    routes = _route_kinds_called(root)
    methods = _methods_by_kind(root)
    sources = _user_sources(root)
    wired = set()
    for kind in hook_kinds(root):
        if routes is not None and kind in routes[0]:
            if kind in routes[1]:
                wired.add(kind)
            continue
        calls = "|".join(re.escape(m) for m in sorted(methods.get(kind, ())))
        direct = re.compile(rf"HookKind::{kind}\b")
        called = re.compile(rf"\.(?:{calls})\(") if calls else None
        for text in sources:
            # A method call counts only in a file that uses the `Plugin` type of the plugin crate.
            if direct.search(text) or (
                called and "slopvac_plugins" in text and PLUGIN_TYPE.search(text) and called.search(text)
            ):
                wired.add(kind)
                break
    return wired


_WORDS = {"BinaryExtractor": "binary extractor"}
_ALL_KIND_WORDS = r"(?:tagger|extractor|reporter|fixer|scorer|provider|recipe)"


def unwired_kind_patterns(root: Path = ROOT) -> list[re.Pattern[str]]:
    """Patterns that name a hook kind no code uses yet, as a hook, a plugin or in a list."""
    wired = wired_hook_kinds(root)
    patterns = []
    for kind in hook_kinds(root):
        if kind in wired:
            continue
        word = _WORDS.get(kind, kind.lower())
        patterns += [
            # "binary-extractor plugin" names the wired BinaryExtractor kind, not Extractor.
            re.compile(rf"(?<!binary-)(?<!binary )\b{word}s?\s+(?:hook|plugin)s?\b", re.I),
            re.compile(rf"\b(?:hook|plugin)s?\s+(?:kind\s+)?{word}s?\b", re.I),
            re.compile(rf"\b{_ALL_KIND_WORDS}s?,?\s+(?:or\s+|and\s+)?{word}s?\b", re.I),
            re.compile(rf"\b{word}s?,?\s+(?:or\s+|and\s+)?{_ALL_KIND_WORDS}s?\b", re.I),
        ]
        # A literal manifest value: `kind = "fixer"`, also in snake or kebab case.
        spelled = re.sub(r"(?<=[a-z])(?=[A-Z])", r"[_-]?", kind).lower()
        patterns.append(re.compile(rf"""\bkind\s*=\s*["']{spelled}["']""", re.I))
        if kind == "Recipe":
            patterns.append(re.compile(r"\brecipes?\b", re.I))
    return patterns
