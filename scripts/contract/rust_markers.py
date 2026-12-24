"""Read the `/// <Word>: <id>[, <id>]` doc lines that tag Rust tests.

Two tags share this reader: `/// Conformance:` inside `mod conformance { ... }` and
`/// Compat:` inside `mod compat { mod preserve { ... } }`. A `TagSpec` names the word, the
module nesting and the pattern of one id. The release gate selects tests by module path
prefix, so a tag counts only on a test that sits directly in the innermost module.

The reader lexes each file once. The lexer blanks every comment and every string, byte string,
raw string and char literal with spaces, and keeps newlines and offsets. The reader finds items
and attributes in that blanked code only, and balances the brackets of an attribute there, so
an attribute or a bracket inside a comment or a literal is never read. A `cfg` value is read
from the same offsets in a second copy that keeps the literals.

A tag documents the item that follows it: the reader skips comments and attributes after the
tag, and the next item must be a `fn`. A tag line counts only when its `///` opens an outer doc
comment that the lexer recorded, so the same text inside an ordinary comment or a literal is
not a tag. Any other item there, or a blank line, is a tag that is
not on a test function. The outer attributes of an item are the ones Rust attaches to it: every
outer attribute above it, across blank lines, comments and other attributes, up to the end of
the previous item or an inner attribute. Modules and functions use the same scan, so an
attribute above the tag counts as much as one below it.

A tag counts only on a runnable test: a `#[test]` or `#[rstest]` function with no `#[ignore]`.
The reader matches attribute names, so `#[ignore]` inside a string value, such as a
`#[doc = "..."]`, is not an ignore.
A test limited with `#[cfg(...)]` counts only when the cfg admits Linux, the OS of the gate. The
reader evaluates three conditions exactly: `unix`, `test` and `target_os = "linux"`. Any other
cfg (`not(...)`, `all(...)`, `any(...)`, a feature, another OS) is false for Linux, so it fails
closed. The cfgs it reads are the inner attributes of each scope that encloses the test, the
outer attributes of each module of the nesting and those of the test. An inner attribute
applies to the scope it sits in, by brace depth in the blanked code: at depth 0 the file, inside
`mod x { ... }` only that module. One inside the test itself also counts, and one in a sibling
scope does not. Whitespace around the name and the parentheses is
allowed. A `#[cfg_attr(..)]` counts only when its predicate is `windows` or another OS than
Linux, which applies nothing on Linux; any other `cfg_attr` could add an `#[ignore]` or a
`#[cfg]`, so it is false for Linux. An attribute whose brackets never close is false for Linux.

A `strict` spec adds two rules. The tag must name a row id, and a runnable test in the module
without a tag is listed by `untagged_tests`. Every spec refuses a tag whose comma-separated
list holds an entry that is not an id, such as `N1, n2`, instead of crediting the ids it can
read.

Every spec counts a tag only in a file that a Cargo test target with the default harness
compiles, because only then can nextest select its tests by name. That file is the root of a
test target: a top-level `crates/<crate>/tests/<name>.rs` or `tests/<name>/main.rs` that Cargo
discovers, or the `path` of a `[[test]]` entry. It may also be the file of a module that the
target root declares with `mod <name>;` at its top level: `<name>.rs` or `<name>/mod.rs` beside
the root. The declaration must carry no `#[path]` and its cfgs must admit Linux. A tag in any
other file under `tests/`, such as an undeclared sibling, does not count, because Cargo never
compiles it.
"""

from __future__ import annotations

import bisect
import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

_FN = re.compile(r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(?P<name>\w+)")
_RUNNABLE = re.compile(r"#\[\s*(?:rstest(?:::rstest)?|test)\s*[\](]")
_IGNORED = re.compile(r"#\[\s*ignore\s*[\](=]")
_CFG_START = re.compile(r"#\[\s*cfg(?:_attr)?\s*\(")
# The only conditions the reader evaluates exactly. Each holds on Linux.
_CFG_LINUX = re.compile(r'#\[\s*cfg\s*\(\s*(?:unix|test|target_os\s*=\s*"linux")\s*\)\s*\]')
# A `cfg_attr` whose predicate is false on Linux applies nothing there. Any other `cfg_attr`
# could add an `#[ignore]` or a `#[cfg]`, so the reader fails closed on it. A value with an escape
# (`"\x6cinux"`) is not decoded, so it is never inert.
_CFG_ATTR_INERT = re.compile(
    r'#\[\s*cfg_attr\s*\(\s*(?:windows|target_os\s*=\s*"(?!linux")[^"\\]*")\s*,'
)
# An attribute that never closes: it admits nothing.
_UNCLOSED = "#[cfg(unclosed)]"
_ATTR_OPEN = re.compile(r"#\s*(?P<inner>!?)\s*\[")
_BRACKET = re.compile(r"[\[\]]")
_INDENT = "    "
_CHAR = re.compile(r"'(?:\\u\{[0-9a-fA-F]{1,6}\}|\\.|[^'\\\n])'")
# The opening of a raw string, raw byte string or raw C string: a prefix, `r`, any number of
# `#`, then a quote.
_RAW_START = re.compile(r'[bc]?r(?P<hashes>#*)"')
# Where a comment or a literal may start.
_LEX_START = re.compile(r"//|/\*|[\"']|[bc]?r#*\"")
_MODULE = re.compile(r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*[{;]")

NOT_A_TEST = "the tag is not on a test function"
NO_ID = "the tag names no row id"
BAD_ID = "the tag lists an entry that is not a row id"
NOT_A_TARGET = (
    "the file is neither the root of a crates/<crate>/tests test target nor a module its root declares"
)
NO_HARNESS = "the test target has no harness, so nextest cannot select its tests by name"
NO_DISCOVERY = "the crate sets autotests = false and no [[test]] entry builds the file"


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


def _blank(text: str) -> str:
    """`text` as spaces, with its newlines kept."""
    return re.sub(r"[^\n]", " ", text)


def _block_comment_end(text: str, i: int) -> int:
    """The index after the block comment that opens at `i`, nested comments included."""
    depth, i, n = 1, i + 2, len(text)
    while i < n and depth:
        if text.startswith("/*", i):
            depth, i = depth + 1, i + 2
        elif text.startswith("*/", i):
            depth, i = depth - 1, i + 2
        else:
            i += 1
    return i


def _string_end(text: str, i: int) -> int:
    """The index after the string literal whose quote is at `i`, or the end of an unclosed one."""
    n = len(text)
    i += 1
    while i < n:
        if text[i] == "\\":
            i += 2
        elif text[i] == '"':
            return i + 1
        else:
            i += 1
    return n


def _literal_end(text: str, i: int) -> int | None:
    """The index after the literal that starts at `i`, or None when no literal starts there."""
    after_ident = i > 0 and (text[i - 1].isalnum() or text[i - 1] == "_")
    raw = None if after_ident else _RAW_START.match(text, i)
    if raw:
        close = '"' + raw["hashes"]
        end = text.find(close, raw.end())
        return len(text) if end < 0 else end + len(close)
    if text[i] == '"':
        return _string_end(text, i)
    char = _CHAR.match(text, i) if text[i] == "'" else None
    return char.end() if char else None


def _lex(text: str) -> tuple[str, str, list[tuple[int, int]]]:
    """Two copies of `text` with its offsets and newlines, `code` and `kept`, and its doc spans.

    `code` has every comment and literal as spaces. `kept` has every comment as spaces and keeps
    the literals, so a `cfg` can compare its values. The lexer reads line comments, nested block
    comments, string and byte string literals with escapes, raw strings of any number of `#`,
    and char literals. A quote inside a raw string does not end it, and an unclosed literal or
    comment runs to the end of the file. The spans are the start and end offsets of each outer
    doc comment, `///` or `/** */`; `////`, `/***` and `/**/` are ordinary comments.
    """
    code: list[str] = []
    kept: list[str] = []
    docs: list[tuple[int, int]] = []
    i, n = 0, len(text)
    while i < n:
        nxt = _LEX_START.search(text, i)
        if not nxt:
            code.append(text[i:])
            kept.append(text[i:])
            break
        if nxt.start() > i:
            code.append(text[i : nxt.start()])
            kept.append(text[i : nxt.start()])
            i = nxt.start()
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            if text.startswith("///", i) and not text.startswith("////", i):
                docs.append((i, end))
            code.append(" " * (end - i))
            kept.append(" " * (end - i))
            i = end
            continue
        if text.startswith("/*", i):
            end = _block_comment_end(text, i)
            if text.startswith("/**", i) and not text.startswith(("/***", "/**/"), i):
                docs.append((i, end))
            code.append(_blank(text[i:end]))
            kept.append(_blank(text[i:end]))
            i = end
            continue
        end = _literal_end(text, i)
        if end is not None:
            code.append(_blank(text[i:end]))
            kept.append(text[i:end])
            i = end
            continue
        code.append(text[i])
        kept.append(text[i])
        i += 1
    return "".join(code), "".join(kept), docs


@dataclass(frozen=True)
class _Attr:
    """One attribute: its span in the file, whether it is inner, and its text as `#[..]`."""

    start: int
    end: int
    inner: bool
    code: str
    kept: str


def _attributes(code: str, kept: str) -> list[_Attr]:
    """Every `#[..]` and `#![..]` in the code, with its brackets balanced in the code.

    Each text is normalised to `#[<content>]`. An attribute that never closes runs to the end of
    the file and reads as a cfg that admits nothing.
    """
    found: list[_Attr] = []
    pos = 0
    while True:
        m = _ATTR_OPEN.search(code, pos)
        if not m:
            return found
        depth, k = 1, m.end()
        for bracket in _BRACKET.finditer(code, m.end()):
            depth += 1 if bracket[0] == "[" else -1
            if not depth:
                k = bracket.end()
                break
        inner = bool(m["inner"])
        if depth:
            found.append(_Attr(m.start(), len(code), inner, _UNCLOSED, _UNCLOSED))
            return found
        body = slice(m.end(), k - 1)
        found.append(_Attr(m.start(), k, inner, f"#[{code[body]}]", f"#[{kept[body]}]"))
        pos = k


def _brace_pairs(code: str) -> list[tuple[int, int]]:
    """The offsets of each `{` and its matching `}` in the blanked code, sorted by the `{`.

    A brace that never closes runs to the end of the file. A stray `}` closes nothing.
    """
    pairs: list[tuple[int, int]] = []
    stack: list[int] = []
    for m in re.finditer(r"[{}]", code):
        if m[0] == "{":
            stack.append(m.start())
        elif stack:
            pairs.append((stack.pop(), m.start()))
    pairs.extend((o, len(code)) for o in stack)
    return sorted(pairs)


class _Source:
    """One file, lexed once: its lines, its blanked code and its attributes."""

    def __init__(self, text: str) -> None:
        self.text = text
        self.lines = text.split("\n")
        self.code, self.kept, self.docs = _lex(text)
        self.doc_starts = {start for start, _ in self.docs}
        self.code_lines = self.code.split("\n")
        self.line_starts = [0]
        for line in self.lines[:-1]:
            self.line_starts.append(self.line_starts[-1] + len(line) + 1)
        self.attrs = _attributes(self.code, self.kept)
        self.outer_by_start = {a.start: a for a in self.attrs if not a.inner}
        self.outer_by_end = {a.end: a for a in self.attrs if not a.inner}
        self.braces = _brace_pairs(self.code)

    def scope_of(self, offset: int) -> tuple[int, int]:
        """The innermost brace pair around `offset`, or the whole file when none is."""
        inside = [(o, c) for o, c in self.braces if o < offset < c]
        return max(inside, default=(-1, len(self.code) + 1))

    def item_end(self, offset: int) -> int:
        """The closing brace of the first block after `offset`, or the end of the file."""
        return next((c for o, c in self.braces if o >= offset), len(self.code))

    def line_of(self, offset: int) -> int:
        return bisect.bisect_right(self.line_starts, offset) - 1

    def item_offset(self, line: int) -> int:
        """The offset of the first code character on `line`."""
        row = self.code_lines[line]
        return self.line_starts[line] + len(row) - len(row.lstrip())

    def outer_attrs(self, offset: int) -> list[_Attr]:
        """The outer attributes Rust attaches to the item that starts at `offset`.

        It reads up across white space, which holds every blank line and comment, and across
        other outer attributes. It stops at anything else, such as the end of the previous item
        or an inner attribute.
        """
        found: list[_Attr] = []
        while True:
            k = offset
            while k > 0 and self.code[k - 1].isspace():
                k -= 1
            attr = self.outer_by_end.get(k)
            if attr is None:
                return found[::-1]
            found.append(attr)
            offset = attr.start

    def item_after(self, line: int) -> int | None:
        """The offset of the item that a doc comment on `line` documents.

        It skips comments and outer attributes. None when a blank line or the end of the file
        comes first.
        """
        k = self.line_starts[line] + len(self.lines[line])
        n = len(self.code)
        while k < n:
            if self.code[k] == "\n":
                if not self.lines[self.line_of(k) + 1].strip():
                    return None
                k += 1
            elif self.code[k].isspace():
                k += 1
            elif k in self.outer_by_start:
                k = self.outer_by_start[k].end
            else:
                return k
        return None


def _join(attrs: list[_Attr]) -> tuple[str, str]:
    return "\n".join(a.code for a in attrs), "\n".join(a.kept for a in attrs)


def admits_linux(code: str, kept: str) -> bool:
    """True only when every `cfg` is a condition the reader evaluates exactly, and it holds on Linux.

    `code` and `kept` are the same attribute text, with literals blanked and kept. Anything else
    is false for Linux: `not(...)`, `all(...)`, `any(...)`, a feature or another OS. A cfg the
    reader cannot evaluate must not credit a row.
    """
    return all(
        _CFG_LINUX.match(kept, m.start()) or _CFG_ATTR_INERT.match(kept, m.start())
        for m in _CFG_START.finditer(code)
    )


def _runnable(code: str) -> bool:
    return bool(_RUNNABLE.search(code)) and not _IGNORED.search(code)


def _module_spans(src: _Source, module: tuple[str, ...]) -> list[tuple[int, int]] | None:
    """Zero-based line numbers of each module's opening line and closing brace, outermost first.

    Level `k` opens with `mod <name> {` and closes with `}`, both indented by `k` steps, read in
    the blanked code. A module with no closing brace runs to the end of its parent. None when a
    level is missing.
    """
    lines = [line.rstrip() for line in src.code_lines]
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


def _scope_attrs(
    src: _Source, spans: list[tuple[int, int]] | None, offset: int
) -> list[_Attr]:
    """The inner attributes that reach the item at `offset`, and the outer ones of each module.

    An inner attribute applies to the scope it sits in: the whole file at depth 0, else the
    innermost braces around it. It reaches the item when that scope encloses the item, or when
    it sits inside the item itself. One in a sibling scope does not reach it.
    """
    end = src.item_end(offset)
    found = [a for a in src.attrs if a.inner and _reaches(src, a, offset, end)]
    for start, _ in spans or []:
        found.extend(src.outer_attrs(src.item_offset(start)))
    return found


def _reaches(src: _Source, attr: _Attr, offset: int, end: int) -> bool:
    opening, closing = src.scope_of(attr.start)
    return opening < offset < closing or offset <= attr.start <= end


def _marker(spec: TagSpec) -> re.Pattern[str]:
    return re.compile(rf"^\s*(?P<doc>///)\s*{spec.word}:(?P<rest>.*)$")


_DECLARED = re.compile(r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*;")
_PATH_ATTR = re.compile(r"#\[\s*path\s*=")


def _targets(manifest: Path) -> tuple[dict[Path, bool], bool]:
    """Each explicit `[[test]]` root of the crate with whether it keeps the harness, and autotests."""
    crate = manifest.parent
    data = tomllib.loads(manifest.read_text(encoding="utf-8")) if manifest.exists() else {}
    roots: dict[Path, bool] = {}
    for target in data.get("test", []):
        if "path" in target:
            paths = [crate / target["path"]]
        elif "name" in target:
            name = target["name"]
            paths = [crate / "tests" / f"{name}.rs", crate / "tests" / name / "main.rs"]
        else:
            continue
        for path in paths:
            roots[path.resolve()] = target.get("harness", True) is not False
    return roots, data.get("package", {}).get("autotests") is not False


def _nested(code: str, offset: int) -> bool:
    """Whether `offset` in the blanked code sits inside any `{`, `(` or `[`, such as a macro body."""
    head = code[:offset]
    return sum(head.count(c) for c in "{([") > sum(head.count(c) for c in "})]")


def declared_modules(root_file: Path) -> set[Path]:
    """The files of the modules a test target root declares at its top level, resolved.

    A declaration inside any delimiter, such as an uninvoked `macro_rules!` body, is left out.
    A declaration with a `#[path]` or a cfg that the reader cannot show admits Linux is left out,
    so a tag in its file does not count.
    """
    if not root_file.is_file():
        return set()
    src = _Source(root_file.read_text(encoding="utf-8"))
    found: set[Path] = set()
    for j, row in enumerate(src.code_lines):
        decl = _DECLARED.match(row)
        if not decl:
            continue
        offset = src.item_offset(j)
        if _nested(src.code, offset):
            continue
        own = src.outer_attrs(offset)
        if any(_PATH_ATTR.match(a.code) for a in own):
            continue
        if not admits_linux(*_join(_scope_attrs(src, None, offset) + own)):
            continue
        base = root_file.parent
        found.add((base / f"{decl['name']}.rs").resolve())
        found.add((base / decl["name"] / "mod.rs").resolve())
    return found


def target_problem(root: Path, path: Path) -> str:
    """Why nextest cannot select by name the tests of this file, or an empty string."""
    parts = path.relative_to(root).parts
    if len(parts) < 4 or parts[0] != "crates" or parts[2] != "tests" or path.suffix != ".rs":
        return NOT_A_TARGET
    crate = root / "crates" / parts[1]
    roots, autotests = _targets(crate / "Cargo.toml")
    if autotests:
        tests = crate / "tests"
        for found in [*tests.glob("*.rs"), *tests.glob("*/main.rs")]:
            roots.setdefault(found.resolve(), True)
    here = path.resolve()
    if here in roots:
        return "" if roots[here] else NO_HARNESS
    harnessed = [r for r, harness in roots.items() if harness]
    if any(here in declared_modules(r) for r in harnessed):
        return ""
    if not autotests and len(parts) == 4:
        return NO_DISCOVERY
    return NOT_A_TARGET


def _files(root: Path) -> list[Path]:
    return sorted(root.glob("crates/*/tests/**/*.rs"))


def markers(root: Path, spec: TagSpec) -> list[Marked]:
    """Every tag doc line under `root/crates/*/tests`, with the test it sits on."""
    found: list[Marked] = []
    for path in _files(root):
        found.extend(_file_markers(root, path, spec, _Source(path.read_text(encoding="utf-8"))))
    return found


def _file_markers(root: Path, path: Path, spec: TagSpec, src: _Source) -> list[Marked]:
    marker = _marker(spec)
    spans = _module_spans(src, spec.module)
    target = target_problem(root, path)
    found: list[Marked] = []
    for i, line in enumerate(src.lines):
        tag = marker.match(line)
        # Only a `///` doc comment the lexer recorded is a tag: never text inside another
        # comment or a literal.
        if not tag or src.line_starts[i] + tag.start("doc") not in src.doc_starts:
            continue
        ids = tuple(spec.id_pattern.findall(tag["rest"]))
        entries = [entry.strip() for entry in tag["rest"].split(",")]
        bad = any(entries) and not all(spec.id_pattern.fullmatch(entry) for entry in entries)
        where = {"path": path, "ids": ids, "tag_line": i + 1, "module": spec.module_text}
        offset = src.item_after(i)
        end = src.line_of(offset) if offset is not None else None
        fn = _FN.match(src.code_lines[end]) if end is not None else None
        if offset is None or end is None or not fn or offset != src.item_offset(end):
            name = "<no test follows>" if i + 1 >= len(src.lines) else "<not a test function>"
            found.append(Marked(line=i + 1, test=name, inside=False, problem=target or NOT_A_TEST, **where))
            continue
        inside = (
            spans is not None
            and spans[-1][0] < end < spans[-1][1]
            and fn["indent"] == _INDENT * len(spec.module)
        )
        own = src.outer_attrs(offset)
        problem = target or (BAD_ID if bad else "") or (NO_ID if spec.strict and not ids else "")
        found.append(
            Marked(
                line=end + 1,
                test=fn["name"],
                inside=inside,
                runnable=_runnable(_join(own)[0]),
                on_linux=admits_linux(*_join(_scope_attrs(src, spans, offset) + own)),
                problem=problem,
                **where,
            )
        )
    return found


def untagged_tests(root: Path, spec: TagSpec) -> list[tuple[Path, int, str]]:
    """Runnable tests in the spec's module, in files the gate can select, that carry no tag."""
    found: list[tuple[Path, int, str]] = []
    for path in _files(root):
        if target_problem(root, path):
            continue
        src = _Source(path.read_text(encoding="utf-8"))
        spans = _module_spans(src, spec.module)
        if spans is None:
            continue
        tagged = {m.line for m in _file_markers(root, path, spec, src) if not m.test.startswith("<")}
        for j in range(spans[-1][0] + 1, min(spans[-1][1], len(src.lines))):
            fn = _FN.match(src.code_lines[j])
            if not fn or fn["indent"] != _INDENT * len(spec.module):
                continue
            offset = src.item_offset(j)
            own = src.outer_attrs(offset)
            scope = _scope_attrs(src, spans, offset)
            if _runnable(_join(own)[0]) and admits_linux(*_join(scope + own)) and j + 1 not in tagged:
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
        src = _Source(path.read_text(encoding="utf-8"))
        spans = _module_spans(src, spec.module)
        if spans is None:
            continue
        for j in range(spans[-1][0] + 1, min(spans[-1][1], len(src.lines))):
            child = _MODULE.match(src.code_lines[j])
            if child and child["indent"] == _INDENT * len(spec.module):
                found.append((path, j + 1, child["name"]))
    return found
