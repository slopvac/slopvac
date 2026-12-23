"""Bridge functions between the native driver and the author's handlers.

The driver calls one bridge function per request document or item with plain values:
strings, integers, bytes and tuples. The bridge builds the value dataclasses, calls the
handler, checks the types it returns, and answers with a ``(tag, payload)`` pair of plain
values. ``tag`` is ``"ok"`` or names the error the handler raised. The driver checks every
rule of the reply itself, so this module checks only the Python types.
"""

from __future__ import annotations

import json
import logging
import traceback
from collections.abc import Callable, Iterable
from typing import Any

from .errors import (
    Budget,
    Declined,
    DocumentInvalid,
    Encrypted,
    Malformed,
    OutputInvalid,
    RequestCancelled,
    RpcError,
)
from .types import (
    BinaryDocument,
    BinarySegment,
    BinaryUnsupported,
    Completion,
    Context,
    Document,
    Edit,
    Empty,
    Extracted,
    Finding,
    Item,
    NoSource,
    RecipeFile,
    Rendered,
    Segment,
    Span,
    Tag,
)

log = logging.getLogger("slopvac_plugin")

Answer = tuple[str, Any]
Bridge = Callable[..., Answer]


def _context(request: Any) -> Context:
    return Context(
        request.request_id, request.offline, frozenset(request.features), request
    )


def _answer(produce: Callable[[], Any]) -> Answer:
    """Run ``produce`` and classify what it raised."""
    try:
        return ("ok", produce())
    except RequestCancelled:
        return ("cancelled", None)
    except DocumentInvalid as exc:
        return ("invalid", exc.message)
    except RpcError as exc:
        try:
            data = json.dumps(exc.data, allow_nan=False)
        except (TypeError, ValueError) as err:
            log.error("refusing to send error data that is not JSON: %s", err)
            return ("failed", None)
        return ("plugin", (exc.code, exc.slopvac_code, exc.message, data))
    except Declined:
        return ("declined", None)
    except Encrypted:
        return ("encrypted", None)
    except Malformed:
        return ("malformed", None)
    except Budget as exc:
        return ("budget", (exc.budget, exc.limit))
    except OutputInvalid as exc:
        log.error("refusing to send invalid output: %s", exc)
        return ("failed", None)
    except Exception as exc:
        # Log the location only: an exception message may quote document text.
        frame = traceback.extract_tb(exc.__traceback__)[-1]
        log.error(
            "hook failed: %s at %s:%d", type(exc).__name__, frame.filename, frame.lineno
        )
        return ("failed", None)


def _list(value: Iterable[Any] | None, cls: type, what: str) -> list[Any]:
    if value is None:
        return []
    try:
        items = list(value)
    except TypeError as exc:
        raise OutputInvalid(f"{what} must be an iterable") from exc
    for item in items:
        if not isinstance(item, cls):
            raise OutputInvalid(f"{what} must be {cls.__name__} values")
    return items


def _span(span: Any) -> tuple[int, int]:
    if not isinstance(span, tuple) or len(span) != 2:
        raise OutputInvalid("a span is a Span(start, end)")
    return (span[0], span[1])


def _number(value: Any, what: str) -> float:
    if isinstance(value, bool) or not isinstance(value, int | float):
        raise OutputInvalid(f"{what} must be a number")
    return float(value)


def _findings(raw: list[tuple[str, str, int, int, str]]) -> list[Finding]:
    return [Finding(rule, sev, Span(s, e), msg) for rule, sev, s, e, msg in raw]


def tagger(fn: Callable[..., Any]) -> Bridge:
    def call(id_: str, text: str, media: str | None, path: str | None, request: Any):
        def produce() -> Any:
            tags = _list(fn(Document(id_, text, media, path), _context(request)), Tag, "tags")
            return [
                (t.kind, _span(t.span), _number(t.confidence, "confidence"), t.evidence)
                for t in tags
            ]

        return _answer(produce)

    return call


def extractor(fn: Callable[..., Any]) -> Bridge:
    def call(id_: str, text: str, media: str | None, path: str | None, request: Any):
        def produce() -> Any:
            doc = Document(id_, text, media, path)
            segments = _list(fn(doc, _context(request)), Segment, "segments")
            return [(_span(s.span), s.context, s.text) for s in segments]

        return _answer(produce)

    return call


def fixer(fn: Callable[..., Any]) -> Bridge:
    def call(
        id_: str,
        text: str,
        media: str | None,
        path: str | None,
        findings: list[Any],
        request: Any,
    ):
        def produce() -> Any:
            doc = Document(id_, text, media, path)
            edits = _list(fn(doc, _findings(findings), _context(request)), Edit, "edits")
            return [(e.finding, _span(e.span), e.text) for e in edits]

        return _answer(produce)

    return call


def scorer(fn: Callable[..., Any]) -> Bridge:
    def call(
        id_: str,
        text: str,
        media: str | None,
        path: str | None,
        findings: list[Any],
        request: Any,
    ):
        def produce() -> Any:
            doc = Document(id_, text, media, path)
            return _number(fn(doc, _findings(findings), _context(request)), "a score")

        return _answer(produce)

    return call


def reporter(fn: Callable[..., Any]) -> Bridge:
    def call(report: str, options: str, request: Any):
        def produce() -> Any:
            rendered = fn(json.loads(report), json.loads(options), _context(request))
            if not isinstance(rendered, Rendered) or not isinstance(rendered.output, str):
                raise OutputInvalid("a reporter returns Rendered(output, media_type)")
            return (rendered.output, rendered.media_type)

        return _answer(produce)

    return call


def provider(fn: Callable[..., Any]) -> Bridge:
    def call(
        id_: str, text: str, instruction: str | None, task: str, model: str, request: Any
    ):
        def produce() -> Any:
            done = fn(Item(id_, text, instruction), task, model, _context(request))
            if not isinstance(done, Completion):
                raise OutputInvalid("a provider returns Completion(text, model)")
            return (done.text, done.model)

        return _answer(produce)

    return call


def recipe(fn: Callable[..., Any]) -> Bridge:
    def call(harness: str, options: str, request: Any):
        def produce() -> Any:
            files = _list(
                fn(harness, json.loads(options), _context(request)), RecipeFile, "files"
            )
            return [(f.path, f.action, f.content) for f in files]

        return _answer(produce)

    return call


def _unsupported(items: Any) -> list[tuple[str, str | None, str | None]]:
    return [
        (u.part, u.locator, u.media_type)
        for u in _list(items, BinaryUnsupported, "unsupported")
    ]


def binary_extractor(fn: Callable[..., Any]) -> Bridge:
    def call(
        id_: str,
        format_: str,
        data: bytes,
        media: str | None,
        path: str | None,
        request: Any,
    ):
        def produce() -> Any:
            doc = BinaryDocument(id_, format_, data, media, path)
            outcome = fn(doc, _context(request))
            if isinstance(outcome, Extracted):
                segments = _list(outcome.segments, BinarySegment, "segments")
                return (
                    "extracted",
                    [
                        (s.part, s.locator, _span(s.span), s.text, s.context, s.role, s.kind)
                        for s in segments
                    ],
                    _unsupported(outcome.unsupported),
                )
            if isinstance(outcome, Empty):
                return ("empty", [], _unsupported(outcome.unsupported))
            if isinstance(outcome, NoSource):
                return ("no-source", [], [])
            raise OutputInvalid(
                "a binary extractor returns Extracted, Empty or NoSource"
            )

        return _answer(produce)

    return call


BRIDGES: dict[str, Callable[[Callable[..., Any]], Bridge]] = {
    "tagger": tagger,
    "extractor": extractor,
    "fixer": fixer,
    "scorer": scorer,
    "reporter": reporter,
    "provider": provider,
    "recipe": recipe,
    "binary-extractor": binary_extractor,
}
