"""Extract the user-visible string values of a `ui-strings` document.

The Rust engine has no JSON or INI extractor, so the harness lints the values
only, never the keys, section names, braces or quotes. `extract` returns the
values as one paragraph each, plus a map from every extracted line back to the
source line of its value, so a finding can be reported against the corpus file.

Choices:

- JSON is validated with `json.loads`, then scanned for string tokens. In valid
  JSON a quote occurs only in a string token, so a regular expression finds each
  token and its line without a hand-written tokenizer, and `json.loads` decodes
  it. A token followed by `:` is a key and is dropped. `json.loads` alone would
  lose the line of each value.
- INI is validated with `configparser` (no interpolation, no duplicate check),
  and keys before the first section parse under a synthetic section header.
  Its own `SECTCRE` and `OPTCRE` patterns then find sections and options line by
  line, because the parser keeps no line numbers and a duplicate option would
  overwrite the first value.
- The INI scan splits physical lines on `\\n` only, as `configparser` does, so a
  vertical tab or form feed inside a value never starts a line.
- Placeholders such as `{count}`, `%s` and `%(name)s` stay in the text. They are
  part of what a reader sees and the engine reads them as ordinary words.
- An embedded newline becomes a space, so one value is one line. A blank line
  inside a value starts a new paragraph. Every paragraph of a value maps to the
  line where the value starts.
"""

from __future__ import annotations

import configparser
import io
import json
import re
from dataclasses import dataclass
from pathlib import Path

# Bump when extraction changes what is linted. The runner records it, so results
# from the old raw-text staging or an older extractor are not mixed with new ones.
EXTRACTOR_VERSION = 2

FORMATS = frozenset({"json", "ini"})

_TOP_SECTION = "top-level"
_STRING_TOKEN = re.compile(r'"(?:[^"\\]|\\.)*"', re.DOTALL)
_KEY_FOLLOWS = re.compile(r"\s*:")
_BLANK_LINE = re.compile(r"\n[ \t]*\n\s*")
_NEWLINE = re.compile(r"[ \t]*\n[ \t]*")


class StringsError(ValueError):
    """The document does not parse. The message never holds the path or the text."""


@dataclass(frozen=True)
class Extracted:
    text: str
    # `lines[i]` is the source line of extracted line `i + 1`.
    lines: tuple[int, ...]

    def source_line(self, line: int) -> int:
        """Map an extracted line to its source line; a line past the end maps to the last."""
        if not self.lines:
            return line
        return self.lines[min(max(line, 1), len(self.lines)) - 1]


def _paragraphs(value: str) -> list[str]:
    value = value.replace("\r\n", "\n").replace("\r", "\n")
    parts = (_NEWLINE.sub(" ", p).strip() for p in _BLANK_LINE.split(value))
    return [p for p in parts if p]


def _assemble(values: list[tuple[int, str]]) -> Extracted:
    chunks: list[str] = []
    lines: list[int] = []
    for source_line, value in values:
        for paragraph in _paragraphs(value):
            if chunks:
                lines.append(lines[-1])  # the blank separator line
            chunks.append(paragraph)
            lines.append(source_line)
    return Extracted("\n\n".join(chunks) + "\n" if chunks else "", tuple(lines))


def _json_values(text: str) -> list[tuple[int, str]]:
    try:
        json.loads(text)
    except ValueError as exc:
        raise StringsError("not valid JSON") from exc
    values = []
    for token in _STRING_TOKEN.finditer(text):
        if _KEY_FOLLOWS.match(text, token.end()):
            continue
        values.append((text.count("\n", 0, token.start()) + 1, json.loads(token[0])))
    return values


def _is_assignment(parser: configparser.RawConfigParser, line: str) -> bool:
    """True for a line with `=` or `:` that is not a well-formed `[...]` header."""
    return not parser.SECTCRE.match(line) and ("=" in line or ":" in line)


def _ini_values(text: str) -> list[tuple[int, str]]:
    parser = configparser.RawConfigParser(
        interpolation=None, allow_no_value=True, strict=False
    )
    try:
        parser.read_string(text)
    except AttributeError as exc:
        # Python 3.12 raises AttributeError for a valueless key before an indented line.
        raise StringsError("not valid INI") from exc
    except configparser.MissingSectionHeaderError as exc:
        # A file may open with keys before any section, as gitea's locale does.
        # A first line that starts a section header stays malformed.
        first = exc.line.strip()
        if first.startswith("[") and not _is_assignment(parser, first):
            raise StringsError("not valid INI") from exc
        try:
            parser.read_string(f"[{_TOP_SECTION}]\n{text}")
        except (configparser.Error, AttributeError) as inner:
            # Python 3.12 raises AttributeError for a valueless key before an indented line.
            raise StringsError("not valid INI") from inner
    except configparser.Error as exc:
        raise StringsError("not valid INI") from exc
    values: list[tuple[int, str]] = []
    current: tuple[int, list[str]] | None = None
    indent_of_current = 0
    blank_pending = False

    def close() -> None:
        if current:
            values.append((current[0], "\n".join(current[1])))

    for number, raw in enumerate(io.StringIO(text), 1):
        stripped = raw.strip()
        if not stripped:
            blank_pending = current is not None
            continue
        if stripped[0] in "#;":
            continue
        indent = len(raw) - len(raw.lstrip())
        if current is not None and indent > indent_of_current:
            if blank_pending:
                current[1].append("")
            current[1].append(stripped)
            blank_pending = False
            continue
        blank_pending = False
        close()
        current = None
        if parser.SECTCRE.match(stripped):
            continue
        if stripped.startswith("[") and not _is_assignment(parser, stripped):
            raise StringsError("not valid INI")
        option = parser.OPTCRE.match(stripped)
        if option:
            current = (number, [option["value"].strip()])
            indent_of_current = indent
    close()
    return values


def extract(fmt: str, text: str) -> Extracted:
    """The string values of a `json` or `ini` document, or `StringsError`."""
    if fmt == "json":
        out = _assemble(_json_values(text))
    elif fmt == "ini":
        out = _assemble(_ini_values(text))
    else:
        raise StringsError(f"no string extractor for {fmt}")
    try:
        out.text.encode("utf-8")
    except UnicodeEncodeError as exc:
        # `json.loads` accepts an escaped lone surrogate, which no file can hold.
        raise StringsError("holds a lone surrogate") from exc
    return out


def extract_file(fmt: str, path: Path) -> Extracted:
    """Like `extract`, for a file; malformed UTF-8 is a `StringsError` too."""
    try:
        text = path.read_bytes().decode("utf-8")
    except UnicodeDecodeError as exc:
        raise StringsError("not valid UTF-8") from exc
    return extract(fmt, text)
