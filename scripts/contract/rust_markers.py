"""Read the `/// <Word>: <id>[, <id>]` doc lines that tag Rust tests.

Two tags share this reader: `/// Conformance:` inside `mod conformance { ... }` and
`/// Compat:` inside `mod compat { mod preserve { ... } }`. A `TagSpec` names the word, the
module nesting and the pattern of one id. The release gate selects tests by module path
prefix, so a tag counts only on a test that sits directly in the innermost module.

A tag documents the item it belongs to: the contiguous block of doc comments and attributes
around the tag, and the first line after that block, which must be a `fn`. Any other item
there, or a blank line, is a tag that is not on a test function. Attributes above the tag count
as much as those below it. Above the tag, the reader also reads outer attributes across blank
lines and comments, as Rust attaches them, up to the end of the previous item.

A tag counts only on a runnable test: a `#[test]` or `#[rstest]` function with no `#[ignore]`.
The reader matches attribute names, so `#[ignore]` inside a string value, such as a
`#[doc = "..."]`, is not an ignore.
A test limited with `#[cfg(...)]` counts only when the cfg admits Linux, the OS of the gate. The
reader evaluates three conditions exactly: `unix`, `test` and `target_os = "linux"`. Any other
cfg (`not(...)`, `all(...)`, `any(...)`, a feature, another OS) is false for Linux, so it fails
closed. The cfgs it reads are the `#![cfg(..)]` lines of the file and the `#[cfg(..)]` lines on
each module of the nesting. Whitespace around the name and the parentheses is allowed. A
`#[cfg_attr(..)]` counts only when its predicate is `windows` or another OS than Linux, which
applies nothing on Linux; any other `cfg_attr` could add an `#[ignore]` or a `#[cfg]`, so it is
false for Linux.

A `strict` spec adds two rules. The tag must name a row id, and a runnable test in the module
without a tag is listed by `untagged_tests`. Every spec refuses a tag whose comma-separated
list holds an entry that is not an id, such as `N1, n2`, instead of crediting the ids it can
read.

Every spec counts a tag only in a Cargo test target that nextest can select by name: a
top-level `crates/<crate>/tests/<name>.rs` file whose `[[test]]` entry, if any, keeps the default
harness. Cargo compiles a file in a subdirectory of `tests/` only when a module declares it, so
the reader cannot tell whether that file's tests run.
"""

from __future__ import annotations

import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

_FN = re.compile(r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(?P<name>\w+)")
_RUNNABLE = re.compile(r"#\[\s*(?:rstest(?:::rstest)?|test)\s*[\](]")
_IGNORED = re.compile(r"#\[\s*ignore\s*[\](=]")
_CFG_START = re.compile(r"#!?\[\s*cfg(?:_attr)?\s*\(")
# The only conditions the reader evaluates exactly. Each holds on Linux.
_CFG_LINUX = re.compile(r'#!?\[\s*cfg\s*\(\s*(?:unix|test|target_os\s*=\s*"linux")\s*\)\s*\]')
# A `cfg_attr` whose predicate is false on Linux applies nothing there. Any other `cfg_attr`
# could add an `#[ignore]` or a `#[cfg]`, so the reader fails closed on it. A value with an escape
# (`"\x6cinux"`) is not decoded, so it is never inert.
_CFG_ATTR_INERT = re.compile(
    r'#!?\[\s*cfg_attr\s*\(\s*(?:windows|target_os\s*=\s*"(?!linux")[^"\\]*")\s*,'
)
_CFG_SCOPE_LINE = re.compile(r"#!\[\s*cfg(?:_attr)?\s*\(")
_INDENT = "    "
_LITERAL = re.compile(r"\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\])'")
# The opening of a raw string or raw byte string: `r`, any number of `#`, then a quote.
_RAW_START = re.compile(r'b?r(?P<hashes>#*)"')
_MODULE = re.compile(r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*[{;]")

NOT_A_TEST = "the tag is not on a test function"
NO_ID = "the tag names no row id"
BAD_ID = "the tag lists an entry that is not a row id"
NOT_A_TARGET = "the file is not a top-level crates/<crate>/tests/<name>.rs test target"
NO_HARNESS = "the test target has no harness, so nextest cannot select its tests by name"
NO_DISCOVERY = "the crate sets autotests = false, so the reader cannot tell which files are test targets"


def _net_close(line: str) -> tuple[int, str]:
    """Closing minus opening brackets of a line, outside string and char literals, and the line."""
    bare = _LITERAL.sub("", line)
    return bare.count("]") - bare.count("["), bare


@dataclass(frozen=True)
class TagSpec:
    """One tag: its word, the modules it must sit in (outermost first) and the shape of an id."""

    word: str
    module: tuple[str, ...]
    id_pattern: re.Pattern[str]
    strict: bool = False

    @property
    def module_text(self) -> str:
        opens = " ".join(f"mod {name} {{" for name in self.module)
        closes = " ".join("}" for _ in self.module)
        return f"{opens} … {closes}"


CONFORMANCE = TagSpec("Conformance", ("conformance",), re.compile(r"[A-Z]+[0-9]+"))
# A matrix row id holds colons, dashes and sometimes a space (`cmd:rules list`), so an id is
# any run between commas, trimmed.
COMPAT = TagSpec(
    "Compat", ("compat", "preserve"), re.compile(r"[^,\s](?:[^,]*[^,\s])?"), strict=True
)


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
    problem: str = ""
    tag_line: int = 0
    module: str = ""

    @property
    def counts(self) -> bool:
        return self.inside and self.runnable and self.on_linux and not self.problem

    @property
    def why(self) -> str:
        """Why the tag does not count, or an empty string when it does."""
        if self.problem:
            return self.problem
        if not self.inside:
            return f"the test is not directly in {self.module}"
        if not self.runnable:
            return "the item is not a runnable test (it needs #[test] or #[rstest] and no #[ignore])"
        if not self.on_linux:
            return "the test is not admitted on Linux, the OS of the gate"
        return ""


def admits_linux(attrs: str) -> bool:
    """True only when every `cfg` is a condition the reader evaluates exactly, and it holds on Linux.

    Anything else is false for Linux: `not(...)`, `all(...)`, `any(...)`, a feature or another
    OS. A cfg the reader cannot evaluate must not credit a row.
    """
    # Find attribute starts in code only: the masked text keeps the offsets of `attrs` but has
    # no literal content, so `"#[cfg_attr(unix, ignore)]"` inside a string is not an attribute.
    masked = _strip(attrs, literals=True, fill=True)
    return all(
        _CFG_LINUX.match(attrs, m.start()) or _CFG_ATTR_INERT.match(attrs, m.start())
        for m in _CFG_START.finditer(masked)
    )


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
    """The complete `#![cfg(..)]` attributes of the file and the attributes on each module.

    An attribute may span lines: the scan reads on until its brackets balance.
    """
    found: list[str] = []
    i = 0
    while i < len(lines):
        if not _CFG_SCOPE_LINE.match(lines[i]):
            i += 1
            continue
        depth = 0
        while i < len(lines):
            found.append(lines[i])
            depth -= _net_close(lines[i])[0]
            i += 1
            if depth <= 0:
                break
    for start, _ in spans or []:
        found.extend(lines[_block_start(lines, start) : start])
    return _attrs(found).replace("#!", "#")


def _block_start(lines: list[str], i: int) -> int:
    """The first line of the doc comments and attributes that end just above line `i`.

    A multi-line attribute ends in a line that closes more brackets than it opens, and ends
    with `]`. The scan goes up until the brackets balance again.
    """
    depth = 0
    k = i
    while k > 0:
        s = lines[k - 1].strip()
        if s.startswith("//"):
            k -= 1
            continue
        net, bare = _net_close(s)
        if depth > 0 or s.startswith(("#[", "#![")) or (net > 0 and bare.endswith("]")):
            depth = max(depth + net, 0)
            k -= 1
            continue
        break
    return k


def _block_end(lines: list[str], i: int) -> int:
    """The first line after the doc comments and attributes that start just below line `i`."""
    depth = 0
    k = i + 1
    while k < len(lines):
        s = lines[k].strip()
        if s.startswith("//"):
            k += 1
            continue
        if depth > 0 or s.startswith(("#[", "#![")):
            depth = max(depth - _net_close(s)[0], 0)
            k += 1
            continue
        break
    return k


def _attrs(block: list[str]) -> str:
    """The attribute text of a block, with every Rust comment removed.

    Line comments (doc comments included) and block comments, nested or across lines, become
    white space, so an attribute written inside a comment is not read. String and char
    literals stay: a `cfg` compares its values.
    """
    return _strip("\n".join(block), literals=False)


def _block_comment_end(text: str, i: int, out: list[str]) -> int:
    """The index after the block comment that opens at `i`, nested comments included.

    It writes a space for the comment to `out`, and keeps its newlines so lines still count.
    """
    depth, i, n = 1, i + 2, len(text)
    while i < n and depth:
        if text.startswith("/*", i):
            depth, i = depth + 1, i + 2
        elif text.startswith("*/", i):
            depth, i = depth - 1, i + 2
        else:
            if text[i] == "\n":
                out.append("\n")
            i += 1
    out.append(" ")
    return i


def _blank(literal: str, literals: bool, fill: bool) -> str:
    if not literals:
        return literal
    return "_" * len(literal) if fill else '""'


def _strip(text: str, *, literals: bool, fill: bool = False) -> str:
    """`text` with Rust comments removed, and with each literal as `""` when `literals` is set.

    With `fill`, a literal becomes `_` characters of its own length, so offsets stay put.

    It reads Rust tokens far enough to tell code from comments and literals: line comments,
    nested block comments, string and byte string literals with escapes, raw strings of any
    number of `#`, and char literals. A quote inside a raw string does not end it.
    """
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        if text.startswith("//", i):
            end = text.find("\n", i)
            i = n if end < 0 else end
            continue
        if text.startswith("/*", i):
            i = _block_comment_end(text, i, out)
            continue
        raw = _RAW_START.match(text, i)
        if raw and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            close = '"' + raw["hashes"]
            end = text.find(close, raw.end())
            end = n if end < 0 else end + len(close)
            out.append(_blank(text[i:end], literals, fill))
            i = end
            continue
        literal = _LITERAL.match(text, i)
        if literal:
            out.append(_blank(literal[0], literals, fill))
            i = literal.end()
            continue
        out.append(text[i])
        i += 1
    return "".join(out)


def _attr_start(lines: list[str], i: int) -> int:
    """The first line of the outer attributes that Rust attaches to the item whose block ends at `i`.

    It starts at the contiguous block above line `i`, then keeps reading up across blank lines,
    line comments and block comments, as long as an outer attribute block lies above them. It
    stops at anything else, such as the end of the previous item or an inner attribute.
    """
    k = _block_start(lines, i)
    while True:
        j = k
        while j > 0:
            s = lines[j - 1].strip()
            if not s or s.startswith("//"):
                j -= 1
            elif s.endswith("*/"):
                # A block comment: go up to the line that opens it.
                while j > 0 and "/*" not in lines[j - 1]:
                    j -= 1
                j -= 1
            else:
                break
        if j == 0 or not lines[j - 1].strip().endswith("]"):
            return k
        start = _block_start(lines, j)
        if not any(line.strip().startswith("#[") for line in lines[start:j]):
            return k
        k = start


def _names(attrs: str) -> str:
    """The attribute text with every string and char literal removed, so only names remain."""
    return _strip(attrs, literals=True)


def _runnable(attrs: str) -> bool:
    names = _names(attrs)
    return bool(_RUNNABLE.search(names)) and not _IGNORED.search(names)


def _marker(spec: TagSpec) -> re.Pattern[str]:
    return re.compile(rf"^\s*///\s*{spec.word}:(?P<rest>.*)$")


def target_problem(root: Path, path: Path) -> str:
    """Why nextest cannot select by name the tests of this file, or an empty string."""
    parts = path.relative_to(root).parts
    if len(parts) != 4 or parts[0] != "crates" or parts[2] != "tests" or path.suffix != ".rs":
        return NOT_A_TARGET
    manifest = root / "crates" / parts[1] / "Cargo.toml"
    if manifest.exists():
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        if data.get("package", {}).get("autotests") is False:
            return NO_DISCOVERY
        for target in data.get("test", []):
            same_path = "path" in target and (manifest.parent / target["path"]).resolve() == path.resolve()
            if target.get("harness") is False and (target.get("name") == path.stem or same_path):
                return NO_HARNESS
    return ""


def _files(root: Path) -> list[Path]:
    return sorted(root.glob("crates/*/tests/**/*.rs"))


def markers(root: Path, spec: TagSpec) -> list[Marked]:
    """Every tag doc line under `root/crates/*/tests`, with the test it sits on."""
    marker = _marker(spec)
    found: list[Marked] = []
    for path in _files(root):
        lines = path.read_text(encoding="utf-8").split("\n")
        spans = _module_spans(lines, spec.module)
        scope_attrs = _scope_attrs(lines, spans)
        target = target_problem(root, path)
        for i, line in enumerate(lines):
            tag = marker.match(line)
            if not tag:
                continue
            ids = tuple(spec.id_pattern.findall(tag["rest"]))
            entries = [entry.strip() for entry in tag["rest"].split(",")]
            bad = any(entries) and not all(spec.id_pattern.fullmatch(entry) for entry in entries)
            where = {"path": path, "ids": ids, "tag_line": i + 1, "module": spec.module_text}
            end = _block_end(lines, i)
            fn = _FN.match(lines[end]) if end < len(lines) else None
            if not fn:
                name = "<no test follows>" if end >= len(lines) else "<not a test function>"
                found.append(Marked(line=i + 1, test=name, inside=False, problem=target or NOT_A_TEST, **where))
                continue
            inside = (
                spans is not None
                and spans[-1][0] < end < spans[-1][1]
                and fn["indent"] == _INDENT * len(spec.module)
            )
            attrs = _attrs(lines[_attr_start(lines, i) : end])
            runnable = _runnable(attrs)
            problem = target or (BAD_ID if bad else "") or (NO_ID if spec.strict and not ids else "")
            found.append(
                Marked(
                    line=end + 1,
                    test=fn["name"],
                    inside=inside,
                    runnable=runnable,
                    on_linux=admits_linux(scope_attrs + "\n" + attrs),
                    problem=problem,
                    **where,
                )
            )
    return found


def untagged_tests(root: Path, spec: TagSpec) -> list[tuple[Path, int, str]]:
    """Runnable tests in the spec's module, in files the gate can select, that carry no tag."""
    marker = _marker(spec)
    found: list[tuple[Path, int, str]] = []
    for path in _files(root):
        if target_problem(root, path):
            continue
        lines = path.read_text(encoding="utf-8").split("\n")
        spans = _module_spans(lines, spec.module)
        if spans is None:
            continue
        scope_attrs = _scope_attrs(lines, spans)
        for j in range(spans[-1][0] + 1, min(spans[-1][1], len(lines))):
            fn = _FN.match(lines[j])
            if not fn or fn["indent"] != _INDENT * len(spec.module):
                continue
            block = lines[_block_start(lines, j) : j]
            attrs = _attrs(lines[_attr_start(lines, j) : j])
            runnable = _runnable(attrs)
            tagged = any(marker.match(line) for line in block)
            if runnable and admits_linux(scope_attrs + "\n" + attrs) and not tagged:
                found.append((path, j + 1, fn["name"]))
    return found


def nested_modules(root: Path, spec: TagSpec) -> list[tuple[Path, int, str]]:
    """Modules declared directly in the spec's innermost module, in files the gate can select.

    The name filter selects by prefix, so it also selects tests in a child module. Those tests
    are never at the module's own indent, so neither the tag check nor the untagged check sees
    them.
    """
    found: list[tuple[Path, int, str]] = []
    for path in _files(root):
        if target_problem(root, path):
            continue
        lines = path.read_text(encoding="utf-8").split("\n")
        spans = _module_spans(lines, spec.module)
        if spans is None:
            continue
        for j in range(spans[-1][0] + 1, min(spans[-1][1], len(lines))):
            child = _MODULE.match(lines[j])
            if child and child["indent"] == _INDENT * len(spec.module):
                found.append((path, j + 1, child["name"]))
    return found
