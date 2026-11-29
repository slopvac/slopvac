"""Read the `/// <Word>: <id>[, <id>]` doc lines that tag Rust tests.

Two tags share this reader: `/// Conformance:` inside `mod conformance { ... }` and
`/// Compat:` inside `mod compat { mod preserve { ... } }`. A `TagSpec` names the word, the
module nesting and the pattern of one id. The release gate selects tests by module path
prefix, so a tag counts only on a test that sits directly in the innermost module.

A tag counts only on a runnable test: a `#[test]` or `#[rstest]` function with no `#[ignore]`.
A test limited with `#[cfg(...)]` counts only when the cfg admits Linux, the OS of the gate. The
reader evaluates three conditions exactly: `unix`, `test` and `target_os = "linux"`. Any other
cfg (`not(...)`, `all(...)`, `any(...)`, a feature, another OS) is false for Linux, so it fails
closed. The cfgs it reads are the `#![cfg(..)]` lines of the file and the `#[cfg(..)]` lines on
each module of the nesting.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path

_FN = re.compile(r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(?P<name>\w+)")
_RUNNABLE = re.compile(r"#\[(?:rstest(?:::rstest)?|test)\b")
_IGNORED = re.compile(r"#\[ignore\b")
_CFG_START = re.compile(r"#!?\[cfg\(")
# The only conditions the reader evaluates exactly. Each holds on Linux.
_CFG_LINUX = re.compile(r'#!?\[cfg\(\s*(?:unix|test|target_os\s*=\s*"linux")\s*\)\]')
_INDENT = "    "


@dataclass(frozen=True)
class TagSpec:
    """One tag: its word, the modules it must sit in (outermost first) and the shape of an id."""

    word: str
    module: tuple[str, ...]
    id_pattern: re.Pattern[str]


CONFORMANCE = TagSpec("Conformance", ("conformance",), re.compile(r"[A-Z]+[0-9]+"))
# A matrix row id holds colons, dashes and sometimes a space (`cmd:rules list`), so an id is
# any run between commas, trimmed.
COMPAT = TagSpec("Compat", ("compat", "preserve"), re.compile(r"[^,\s](?:[^,]*[^,\s])?"))


@dataclass(frozen=True)
class Marked:
    """One tag doc line and the test that follows it."""

    path: Path
    line: int
    test: str
    ids: tuple[str, ...]
    inside: bool
    runnable: bool = True
    on_linux: bool = True

    @property
    def why(self) -> str:  # STUB(red run): the real reason follows in the next commit
        return ""

    @property
    def counts(self) -> bool:
        return self.inside and self.runnable and self.on_linux


def admits_linux(attrs: str) -> bool:
    """True only when every `cfg` is a condition the reader evaluates exactly, and it holds on Linux.

    Anything else is false for Linux: `not(...)`, `all(...)`, `any(...)`, a feature or another
    OS. A cfg the reader cannot evaluate must not credit a row.
    """
    return all(_CFG_LINUX.match(attrs, m.start()) for m in _CFG_START.finditer(attrs))


def _module_spans(lines: list[str], module: tuple[str, ...]) -> list[tuple[int, int]] | None:
    """Zero-based line numbers of each module's opening line and closing brace, outermost first.

    Level `k` opens with `mod <name> {` and closes with `}`, both indented by `k` steps. A
    module with no closing brace runs to the end of its parent. None when a level is missing.
    """
    spans: list[tuple[int, int]] = []
    first, last = 0, len(lines)
    for depth, name in enumerate(module):
        indent = _INDENT * depth
        opening, closing = f"{indent}mod {name} {{", f"{indent}}}"
        start = next((i for i in range(first, last) if lines[i] == opening), None)
        if start is None:
            return None
        end = next((j for j in range(start + 1, last) if lines[j] == closing), last)
        spans.append((start, end))
        first, last = start + 1, end
    return spans


def _scope_attrs(lines: list[str], spans: list[tuple[int, int]] | None) -> str:
    """The `#![cfg(..)]` lines of the file and the `#[cfg(..)]` lines on each module."""
    found = [line for line in lines if line.startswith("#![cfg(")]
    for depth, (start, _) in enumerate(spans or []):
        k = start
        while k > 0 and lines[k - 1].startswith(_INDENT * depth + "#["):
            k -= 1
            found.append(lines[k])
    return "\n".join(found).replace("#![", "#[")


def markers(root: Path, spec: TagSpec) -> list[Marked]:
    """Every tag doc line under `root/crates/*/tests`, with the test it sits on."""
    marker = re.compile(rf"^\s*///\s*{spec.word}:(?P<rest>.*)$")
    found: list[Marked] = []
    for path in sorted(root.glob("crates/*/tests/**/*.rs")):
        lines = path.read_text(encoding="utf-8").split("\n")
        spans = _module_spans(lines, spec.module)
        scope_attrs = _scope_attrs(lines, spans)
        for i, line in enumerate(lines):
            tag = marker.match(line)
            if not tag:
                continue
            ids = tuple(spec.id_pattern.findall(tag["rest"]))
            for j in range(i + 1, len(lines)):
                fn = _FN.match(lines[j])
                if fn:
                    inside = (
                        spans is not None
                        and spans[-1][0] < j < spans[-1][1]
                        and fn["indent"] == _INDENT * len(spec.module)
                    )
                    attrs = "\n".join(lines[i + 1 : j])
                    cfg_attrs = scope_attrs + "\n" + attrs
                    runnable = bool(_RUNNABLE.search(attrs)) and not _IGNORED.search(attrs)
                    found.append(
                        Marked(path, j + 1, fn["name"], ids, inside, runnable, admits_linux(cfg_attrs))
                    )
                    break
            else:
                found.append(Marked(path, i + 1, "<no test follows>", ids, False))
    return found
