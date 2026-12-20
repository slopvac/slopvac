"""A small evaluator for GitHub Actions ``if:`` expressions and job routing.

It covers the subset the repository's workflows use: ``!``, ``==``, ``!=``, ``&&``,
``||``, parentheses, string literals, the ``true``, ``false`` and ``null`` literals,
dotted context lookups, ``format()``, ``fromJson()``, ``startsWith()``, ``contains()``,
the ``['key']`` index of an object, the ``needs.*.result`` filter and the status
functions. Tests use it to run the real conditions from the workflow files.

``fromJson(...)`` parses its argument for real, so a test gives the job outputs it
reads concrete JSON. A field the JSON does not have raises, where Actions would read
null: a missing fixture field never passes as false.
"""

from __future__ import annotations

import json
import math
import re
from collections.abc import Callable, Mapping

_TOKEN = re.compile(
    r"\s*(?:(?P<op>&&|\|\||==|!=|!|\(|\)|,|\[|\])"
    r"|'(?P<str>(?:[^']|'')*)'"
    r"|(?P<member>\.[\w.-]+)"
    r"|(?P<call>[A-Za-z]+)\("
    r"|(?P<name>[A-Za-z_][\w.*-]*))"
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
    if isinstance(value, (dict, list)):
        return True  # Actions treats every array and object as truthy, even empty.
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
    if isinstance(left, (dict, list)) or isinstance(right, (dict, list)):
        return False  # Actions compares objects and arrays by reference.
    return _number(left) == _number(right)


class _Parser:
    def __init__(
        self,
        text: str,
        context: Mapping[str, object],
        status: str,
    ) -> None:
        self.tokens = _tokens(text)
        self.at = 0
        self.context = context
        self.status = status
        self.live = True  # False while parsing an operand that short-circuits away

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
            value = self.operand(self.and_, decided=_truthy(value), left=value)
        return value

    def and_(self) -> object:
        value = self.compare()
        while self.is_op("&&"):
            self.take()
            value = self.operand(self.compare, decided=not _truthy(value), left=value)
        return value

    def operand(
        self, parse: Callable[[], object], *, decided: bool, left: object
    ) -> object:
        """Parse the right operand; evaluate it only when the left one does not decide."""
        outer = self.live
        self.live = outer and not decided
        try:
            right = parse()
        finally:
            self.live = outer
        return left if decided else right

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
        value = self.atom()
        while self.is_op("["):
            self.take()
            key = self.or_()
            if self.take() != ("op", "]"):
                raise ValueError("missing ]")
            value = self.index(value, key)
        return value

    @staticmethod
    def index(container: object, key: object) -> object:
        """``container[key]``: an object's field in any case, else null, as Actions reads it."""
        if not isinstance(container, dict) or not isinstance(key, str):
            return None
        for name, field in container.items():
            if name.lower() == key.lower():
                return field
        return None

    def wildcard(self, pattern: str) -> list[object]:
        """``needs.*.result``: the context values whose key matches, ``*`` for one segment."""
        found = re.compile(re.escape(pattern).replace(r"\*", r"[^.]+"))
        return [v for k, v in self.context.items() if found.fullmatch(k)]

    def atom(self) -> object:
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
            value = value.lower()  # Actions matches function names in any case.
            if value == "fromjson":
                path = self.members()
                return self.from_json(args, path) if self.live else None
            if value == "contains":
                if len(args) != 2:
                    raise ValueError("contains() takes two arguments")
                if isinstance(args[0], list):
                    return any(_equal(item, args[1]) for item in args[0])
                return _string(args[1]).lower() in _string(args[0]).lower()
            if value == "startswith":
                if len(args) != 2:
                    raise ValueError("startsWith() takes two arguments")
                # Actions compares the strings in any case.
                return _string(args[0]).lower().startswith(_string(args[1]).lower())
            if value == "format":
                if not args:
                    raise ValueError("format() needs arguments")
                if not self.live:
                    return None  # skipped branch: check the syntax, run nothing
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
            if "*" in value:
                return self.wildcard(value)
            return self.context.get(value)
        raise ValueError(f"unexpected {value!r}")

    def members(self) -> list[str]:
        path: list[str] = []
        while (token := self.peek()) is not None and token[0] == "member":
            path.extend(self.take()[1].split(".")[1:])
        return path

    @staticmethod
    def from_json(args: list[object], path: list[str]) -> object:
        if len(args) != 1 or not isinstance(args[0], str) or not args[0]:
            raise ValueError(f"fromJson() needs one JSON string, got {args!r}")
        value = json.loads(args[0])
        for at, key in enumerate(path):
            if not isinstance(value, dict) or key not in value:
                raise ValueError(
                    f"the JSON has no field {'.'.join(path[: at + 1])!r}; "
                    "add it to the fixture"
                )
            value = value[key]
        return value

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


def value(
    expression: str,
    context: Mapping[str, object],
    *,
    status: str = "success",
) -> object:
    """The typed value of ``expression``, such as the runner list a ``runs-on`` names.

    The ``${{ }}`` wrapper is optional. ``status``, ``context`` and ``fromJson(...)``
    behave as in ``evaluate``.
    """
    text = " ".join(expression.split())
    if text.startswith("${{") and text.endswith("}}"):
        text = text[3:-2]
    return _Parser(text, context, status).parse()


def evaluate(
    condition: str,
    context: Mapping[str, object],
    *,
    status: str = "success",
) -> bool:
    """Evaluate ``condition`` against dotted ``context`` keys, as Actions does.

    ``status`` is what the status functions report. A key that is not in
    ``context`` reads as null. A ``fromJson(...)`` call, with its member path, reads
    the JSON for real and raises on a field it lacks.
    """
    return _truthy(value(condition, context, status=status))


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


def _status(results: Mapping[str, str], ancestors: set[str]) -> str:
    """The status Actions reports to a job, from its dependency closure."""
    if any(results[n] == "failure" for n in ancestors):
        return "failure"
    if any(results[n] == "cancelled" for n in ancestors):
        return "cancelled"
    return "success"


def run_jobs(
    jobs: Mapping[str, Mapping[str, object]],
    context: Mapping[str, object],
    outputs: Mapping[str, Mapping[str, object]],
    *,
    fail: frozenset[str] = frozenset(),
) -> set[str]:
    """Return the jobs that run, when every job that runs succeeds except ``fail``.

    A job with no status function in its ``if`` gets an implicit ``success()``: it is
    skipped when any needed job, direct or indirect, did not succeed. A job that
    names a status function, such as ``!cancelled()``, decides alone, with success(),
    failure() and cancelled() read from the results of its dependency closure.
    A job only sees the jobs in its own ``needs``, and no outputs of a skipped one.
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
                if results[need] == "skipped":
                    continue  # a skipped job has no outputs
                for key, value in outputs.get(need, {}).items():
                    scope[f"needs.{need}.outputs.{key}"] = value
            condition = job.get("if")
            if condition is not None and _STATUS.search(str(condition)):
                runs = evaluate(
                    str(condition), scope, status=_status(results, ancestors[name])
                )
            else:
                runs = all(results[n] == "success" for n in ancestors[name]) and (
                    condition is None or evaluate(str(condition), scope)
                )
            results[name] = (
                ("failure" if name in fail else "success") if runs else "skipped"
            )
            del pending[name]
            progressed = True
        if not progressed:
            raise ValueError(f"jobs need each other: {sorted(pending)}")
    return {name for name, result in results.items() if result != "skipped"}
