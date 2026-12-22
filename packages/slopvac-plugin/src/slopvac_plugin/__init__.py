"""Python SDK for slopvac plugin protocol v1, on the slopvac-plugin Rust driver.

Register hooks on a ``Plugin`` with its decorators, then call ``Plugin.run()``. The
values hooks receive and return are frozen dataclasses generated from the protocol
schema. ``Plugin`` loads the native module ``slopvac_plugin._core`` on first use, so the
pure-Python conformance suite (``slopvac_plugin.conformance``) imports without it.
"""

from typing import TYPE_CHECKING, Any

from .errors import (
    BinaryError,
    Budget,
    Declined,
    DocumentInvalid,
    Encrypted,
    Malformed,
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

if TYPE_CHECKING:
    from .plugin import Plugin

__all__ = [
    "BinaryDocument",
    "BinaryError",
    "BinarySegment",
    "BinaryUnsupported",
    "Budget",
    "Completion",
    "Context",
    "Declined",
    "Document",
    "DocumentInvalid",
    "Edit",
    "Empty",
    "Encrypted",
    "Extracted",
    "Finding",
    "Item",
    "Malformed",
    "NoSource",
    "Plugin",
    "RecipeFile",
    "Rendered",
    "RequestCancelled",
    "RpcError",
    "Segment",
    "Span",
    "Tag",
]


def __getattr__(name: str) -> Any:
    if name == "Plugin":
        from .plugin import Plugin

        globals()["Plugin"] = Plugin
        return Plugin
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
