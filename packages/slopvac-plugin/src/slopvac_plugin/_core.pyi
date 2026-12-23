"""The native driver of the SDK, built from ``crates/slopvac-plugin-py``.

Authors use ``slopvac_plugin.Plugin``; this module is its engine.
"""

from collections.abc import Callable
from typing import Any, BinaryIO

class Request:
    """The view of one request that ``Context`` reads."""

    @property
    def request_id(self) -> int: ...
    @property
    def offline(self) -> bool: ...
    @property
    def features(self) -> list[str]: ...
    def is_set(self) -> bool:
        """Whether the host cancelled the request."""

class Builder:
    """The driver's plugin builder. Each refusal raises ``ValueError``."""

    def __init__(
        self,
        name: str,
        version: str,
        network: bool,
        required: list[str],
        optional: list[str],
        max_in_flight: int,
        max_message_bytes: int,
        max_batch_documents: int,
    ) -> None: ...
    def hook(
        self, kind: str, id: str, values: list[str], call: Callable[..., Any]
    ) -> None:
        """Register a bridge function as the hook ``kind``/``id``."""
    def run(self) -> None:
        """Serve on the process streams and exit; returns only when stdout cannot be taken."""
    def serve(self, stdin: BinaryIO, stdout: BinaryIO) -> int:
        """Serve on two binary file objects and return the exit status."""
