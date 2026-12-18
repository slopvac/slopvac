"""A small evaluator for GitHub Actions ``if:`` expressions and job routing.

It covers the subset the repository's workflows use: ``!``, ``==``, ``!=``, ``&&``,
``||``, parentheses, string literals, the ``true``, ``false`` and ``null`` literals, dotted context lookups, ``format()`` and the status
functions. Tests use it to run the real conditions from the workflow files.
"""

from __future__ import annotations

import math
import re
from collections.abc import Mapping

_TOKEN = re.compile(
    r"\s*(?:(?P<op>&&|\|\||==|!=|!|\(|\)|,)"
    r"|'(?P<str>(?:[^']|'')*)'"
    r"|(?P<member>\.[\w.-]+)"
    r"|(?P<call>[A-Za-z]+)\("
    r"|(?P<name>[A-Za-z_][\w.-]*))"
)
_LITERALS: dict[str, object] = {"true": True, "false": False, "null": None}
_STATUS = re.compile(r"\b(?:always|cancelled|success|failure)\(\)")
_PLACEHOLDER = re.compile(r"\{\{|\}\}|\{(\d+)\}")
_TEMPLATE = re.compile(r"\$\{\{(.*?)\}\}", re.DOTALL)


def _tokens(text: str) -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    pos = 0
    text = text.rstrip()
    while pos < len(text):
        match = _TOKEN.match(text, pos)
        if match is None or match.end() == pos:
            raise ValueError(f"cannot read the expression at {text[pos:]!r}")
        kind = match.lastgroup or ""
        value = match.group(kind)
        out.append((kind, value.replace("''", "'") if kind == "str" else value))
        pos = match.end()
    return out


def _truthy(value: object) -> bool:
    if isinstance(value, float):
        return value != 0 and not math.isnan(value)
    return bool(value)


def _string(value: object) -> str:
    """Coerce a value to a string, as Actions does in ``format()`` and templates."""
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    return str(value)


def _format(template: object, args: list[object]) -> str:
    if not isinstance(template, str):
        raise TypeError("format() needs a string literal first")

    def replace(match: re.Match[str]) -> str:
        if match.group(1) is None:
            return match.group(0)[0]
        index = int(match.group(1))
        if index >= len(args):
            raise ValueError(f"format() has no argument {index}")
        return _string(args[index])

    return _PLACEHOLDER.sub(replace, template)


def _number(value: object) -> float:
    if value is None or value == "":
        return 0.0
    if isinstance(value, bool):
        return float(value)
    try:
        return float(value)  # type: ignore[arg-type]
    except ValueError:
        return math.nan


def _equal(left: object, right: object) -> bool:
    if isinstance(left, str) and isinstance(right, str):
        return left.lower() == right.lower()
    if left is None and right is None:
        return True
    return _number(left) == _number(right)


class _Parser:
    def __init__(
        self,
        text: str,
        context: Mapping[str, object],
        status: str,
        opaque: bool = True,
    ) -> None:
        self.opaque = opaque
        self.tokens = _tokens(text)
        self.at = 0
        self.context = context
        self.status = status

    def peek(self) -> tuple[str, str] | None:
        return self.tokens[self.at] if self.at < len(self.tokens) else None

    def take(self) -> tuple[str, str]:
        token = self.peek()
        if token is None:
            raise ValueError("the expression ends too early")
        self.at += 1
        return token

    def is_op(self, op: str) -> bool:
        token = self.peek()
        return token is not None and token == ("op", op)

    def parse(self) -> object:
        value = self.or_()
        if self.peek() is not None:
            raise ValueError(f"unexpected {self.peek()!r}")
        return value

    def or_(self) -> object:
        value = self.and_()
        while self.is_op("||"):
            self.take()
            right = self.and_()
            value = value if _truthy(value) else right
        return value

    def and_(self) -> object:
        value = self.compare()
        while self.is_op("&&"):
            self.take()
            right = self.compare()
            value = right if _truthy(value) else value
        return value

    def compare(self) -> object:
        left = self.unary()
        for op in ("==", "!="):
            if self.is_op(op):
                self.take()
                same = _equal(left, self.unary())
                return same if op == "==" else not same
        return left

    def unary(self) -> object:
        if self.is_op("!"):
            self.take()
            return not _truthy(self.unary())
        return self.primary()

    def primary(self) -> object:
        kind, value = self.take()
        if kind == "op" and value == "(":
            inner = self.or_()
            if self.take() != ("op", ")"):
                raise ValueError("missing )")
            return inner
        if kind == "str":
            return value
        if kind == "call":
            args = self.arguments()
            if value == "fromJson":
                # The JSON is not known to a test: read the call and its member
                # path as one opaque value, so the rest of the condition still runs.
                while (token := self.peek()) is not None and token[0] == "member":
                    self.take()
                return self.opaque
            if value == "format":
                if not args:
                    raise ValueError("format() needs arguments")
                return _format(args[0], args[1:])
            if args:
                raise ValueError(f"{value}() takes no arguments")
            if value == "always":
                return True
            if value not in ("cancelled", "success", "failure"):
                raise ValueError(f"unknown function {value}()")
            return self.status == value
        if kind == "name":
            if value in _LITERALS:
                return _LITERALS[value]
            return self.context.get(value)
        raise ValueError(f"unexpected {value!r}")

    def arguments(self) -> list[object]:
        args: list[object] = []
        if self.is_op(")"):
            self.take()
            return args
        while True:
            args.append(self.or_())
            token = self.take()
            if token == ("op", ")"):
                return args
            if token != ("op", ","):
                raise ValueError(f"unexpected {token!r} in the arguments")


def evaluate(
    condition: str,
    context: Mapping[str, object],
    *,
    status: str = "success",
    opaque: bool = True,
) -> bool:
    """Evaluate ``condition`` against dotted ``context`` keys, as Actions does.

    ``status`` is what the status functions report. A key that is not in
    ``context`` reads as null. Each ``fromJson(...)`` call, with its member path, is an
    opaque value that reads as ``opaque``; run the condition with both values to cover it.
    """
    text = " ".join(condition.split())
    if text.startswith("${{") and text.endswith("}}"):
        text = text[3:-2]
    return _truthy(_Parser(text, context, status, opaque).parse())


def render(template: str, context: Mapping[str, object]) -> str:
    """Expand each ``${{ expression }}`` in ``template`` to its value, as a string.

    Use it for values that are not conditions, such as a concurrency group or a
    checkout ref. A key that is not in ``context`` reads as null.
    """
    return _TEMPLATE.sub(
        lambda match: _string(
            _Parser(" ".join(match.group(1).split()), context, "success").parse()
        ),
        template,
    )


def _needs(job: Mapping[str, object]) -> list[str]:
    needs = job.get("needs", [])
    return [needs] if isinstance(needs, str) else list(needs)  # type: ignore[arg-type]


def run_jobs(
    jobs: Mapping[str, Mapping[str, object]],
    context: Mapping[str, object],
    outputs: Mapping[str, Mapping[str, object]],
    *,
    fail: frozenset[str] = frozenset(),
    opaque: bool = True,
) -> set[str]:
    """Return the jobs that run, when every job that runs succeeds except ``fail``.

    A job with no status function in its ``if`` gets an implicit ``success()``: it is
    skipped when any needed job, direct or indirect, did not succeed. A job that
    names a status function, such as ``!cancelled()``, decides alone.
    A job only sees the jobs in its own ``needs``.
    """
    results: dict[str, str] = {}
    ancestors: dict[str, set[str]] = {}
    pending = dict(jobs)
    while pending:
        progressed = False
        for name, job in list(pending.items()):
            needs = _needs(job)
            if any(n not in results for n in needs):
                continue
            ancestors[name] = set(needs).union(*(ancestors[n] for n in needs))
            scope = dict(context)
            for need in needs:
                scope[f"needs.{need}.result"] = results[need]
                for key, value in outputs.get(need, {}).items():
                    scope[f"needs.{need}.outputs.{key}"] = value
            condition = job.get("if")
            if condition is not None and _STATUS.search(str(condition)):
                runs = evaluate(str(condition), scope, opaque=opaque)
            else:
                runs = all(results[n] == "success" for n in ancestors[name]) and (
                    condition is None or evaluate(str(condition), scope, opaque=opaque)
                )
            results[name] = (
                ("failure" if name in fail else "success") if runs else "skipped"
            )
            del pending[name]
            progressed = True
        if not progressed:
            raise ValueError(f"jobs need each other: {sorted(pending)}")
    return {name for name, result in results.items() if result != "skipped"}
