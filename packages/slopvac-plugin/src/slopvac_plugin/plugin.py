"""The plugin object: identity, limits and hooks, served by the native slopvac-plugin driver."""

from __future__ import annotations

import logging
import os
import sys
from collections.abc import Callable, Iterable
from typing import Any, BinaryIO, NoReturn

from . import _core
from ._bridge import BRIDGES

DEFAULT_MAX_BATCH_DOCUMENTS = 64
DEFAULT_MAX_IN_FLIGHT = 1
DEFAULT_MAX_MESSAGE_BYTES = 16 * 1024 * 1024

Handler = Callable[..., Any]


class Plugin:
    """Register hooks with the decorators, then call ``run()``.

    ``network`` must equal the ``network`` value of the manifest declaration. Hooks
    offered must be a subset of the declared hooks. ``max_in_flight`` is 1 to 16; a
    host that keeps more requests pending than it allows ends the plugin with exit
    status 1 (plugin-protocol.md section 6.1). The constructor and the decorators
    raise ``ValueError`` for a value the protocol refuses.
    """

    def __init__(
        self,
        name: str,
        version: str,
        *,
        network: bool = False,
        required_features: tuple[str, ...] = (),
        optional_features: tuple[str, ...] = (),
        max_in_flight: int = DEFAULT_MAX_IN_FLIGHT,
        max_message_bytes: int = DEFAULT_MAX_MESSAGE_BYTES,
        max_batch_documents: int = DEFAULT_MAX_BATCH_DOCUMENTS,
    ) -> None:
        limits = (
            ("maxInFlight", max_in_flight),
            ("maxMessageBytes", max_message_bytes),
            ("maxBatchDocuments", max_batch_documents),
        )
        for limit_name, limit in limits:
            # The driver checks each range. A value that does not fit its unsigned argument
            # (negative, or past 64 bits) would fail there with `OverflowError` and no name.
            if type(limit) is not int or not 0 <= limit < 1 << 64:
                raise ValueError(f"limit {limit_name} out of range")
        self.name, self.version, self.network = name, version, network
        self.required_features = tuple(required_features)
        self.optional_features = tuple(optional_features)
        self.max_in_flight = max_in_flight
        self.max_message_bytes = max_message_bytes
        self.max_batch_documents = max_batch_documents
        self._core = _core.Builder(
            name,
            version,
            network,
            list(self.required_features),
            list(self.optional_features),
            max_in_flight,
            max_message_bytes,
            max_batch_documents,
        )

    # Registration ---------------------------------------------------------

    def hook(
        self, kind: str, hook_id: str, values: Iterable[str] = ()
    ) -> Callable[[Handler], Handler]:
        """Register a handler for one hook kind. The kind-named decorators call this.

        ``values`` are the tags, suffixes, harnesses or formats the hook's manifest
        entry lists; a binary extractor must list its formats.
        """
        bridge = BRIDGES.get(kind)
        if bridge is None:
            raise ValueError(f"unknown hook kind: {kind!r}")
        listed = [values] if isinstance(values, str) else list(values)

        def register(fn: Handler) -> Handler:
            self._core.hook(kind, hook_id, listed, bridge(fn))
            return fn

        return register

    def tagger(self, hook_id: str, *, tags: Iterable[str] = ()):
        """``fn(doc: Document, ctx: Context) -> Iterable[Tag]``."""
        return self.hook("tagger", hook_id, tags)

    def extractor(self, hook_id: str, *, suffixes: Iterable[str] = ()):
        """``fn(doc: Document, ctx: Context) -> Iterable[Segment]``."""
        return self.hook("extractor", hook_id, suffixes)

    def reporter(self, hook_id: str):
        """``fn(report: dict, options: dict, ctx: Context) -> Rendered``."""
        return self.hook("reporter", hook_id)

    def fixer(self, hook_id: str):
        """``fn(doc: Document, findings: list[Finding], ctx: Context) -> Iterable[Edit]``."""
        return self.hook("fixer", hook_id)

    def scorer(self, hook_id: str):
        """``fn(doc: Document, findings: list[Finding], ctx: Context) -> float``."""
        return self.hook("scorer", hook_id)

    def provider(self, hook_id: str):
        """``fn(item: Item, task: str, model: str, ctx: Context) -> Completion``."""
        return self.hook("provider", hook_id)

    def recipe(self, hook_id: str, *, harnesses: Iterable[str] = ()):
        """``fn(harness: str, options: dict, ctx: Context) -> Iterable[RecipeFile]``."""
        return self.hook("recipe", hook_id, harnesses)

    def binary_extractor(self, hook_id: str, *, formats: Iterable[str]):
        """``fn(doc: BinaryDocument, ctx: Context) -> Extracted | Empty | NoSource``.

        ``formats`` are ids of the 3.0 format list, such as ``"docx"``. The handler may
        raise ``Declined``, ``Encrypted``, ``Malformed`` or ``Budget`` to fail one
        document; the other documents of the request stand.
        """
        return self.hook("binary-extractor", hook_id, formats)

    # Entry points ---------------------------------------------------------

    def run(self) -> NoReturn:
        """Serve on the process streams and exit with the protocol's exit status.

        Standard output carries frames only: the driver keeps the real descriptor for
        frames, and descriptor 1 and ``sys.stdout`` point at standard error, so
        ``print``, logging to stdout, C extensions and child processes cannot corrupt
        a frame. The process exits without interpreter teardown: 0 after ``shutdown``
        and then ``exit`` or end of input, 1 otherwise. It never returns. It raises
        ``OSError`` when standard output cannot be taken, and ``RuntimeError`` when the
        plugin already served or failed to register a hook.
        """
        sys.stdout.flush()
        sys.stdout = sys.stderr
        logging.basicConfig(stream=sys.stderr, level=logging.INFO)
        self._core.run()
        # Unreachable: run() exits or raises. This keeps NoReturn for type checkers.
        os._exit(1)

    def serve(self, stdin: BinaryIO, stdout: BinaryIO) -> int:
        """Run the lifecycle on the given binary streams and return the exit status.

        For tests: it returns at ``exit``, at end of input and at a host fault, while
        handler threads may still run.
        """
        return self._core.serve(stdin, stdout)
