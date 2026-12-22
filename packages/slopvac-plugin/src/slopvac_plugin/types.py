"""Values hooks receive and return.

The value dataclasses are generated from ``schemas/v3`` into ``_values.py``. This module
adds the request ``Context`` and the outcomes of a binary extractor.
"""

from __future__ import annotations

import threading
from dataclasses import dataclass, field
from typing import Protocol

from ._text import Span
from ._values import (
    BinaryDocument,
    BinarySegment,
    BinaryUnsupported,
    Completion,
    Document,
    Edit,
    Finding,
    Item,
    RecipeFile,
    Rendered,
    Segment,
    Tag,
)

__all__ = [
    "BinaryDocument",
    "BinarySegment",
    "BinaryUnsupported",
    "Completion",
    "Context",
    "Document",
    "Edit",
    "Empty",
    "Extracted",
    "Finding",
    "Item",
    "NoSource",
    "RecipeFile",
    "Rendered",
    "Segment",
    "Span",
    "Tag",
]


class _Flag(Protocol):
    def is_set(self) -> bool: ...


@dataclass
class Context:
    """Per-request view of the session.

    Cancellation is cooperative: the SDK answers a cancelled request at once, and a
    handler that reads ``cancelled`` may stop early.
    """

    request_id: int
    offline: bool
    features: frozenset[str]
    _cancelled: _Flag = field(default_factory=threading.Event, repr=False)

    @property
    def cancelled(self) -> bool:
        """Whether the host cancelled this request."""
        return self._cancelled.is_set()

    def raise_if_cancelled(self) -> None:
        """Raise ``RequestCancelled`` once the host cancelled this request."""
        from .errors import RequestCancelled

        if self.cancelled:
            raise RequestCancelled


@dataclass(frozen=True)
class Extracted:
    """A binary document that holds prose: one or more segments in reading order."""

    segments: tuple[BinarySegment, ...] | list[BinarySegment]
    unsupported: tuple[BinaryUnsupported, ...] | list[BinaryUnsupported] = ()


@dataclass(frozen=True)
class Empty:
    """A valid binary document with no prose."""

    unsupported: tuple[BinaryUnsupported, ...] | list[BinaryUnsupported] = ()


@dataclass(frozen=True)
class NoSource:
    """A valid container with no embedded source for its format."""
