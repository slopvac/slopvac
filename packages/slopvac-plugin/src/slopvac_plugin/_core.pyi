"""
The native driver of the SDK, built from `crates/slopvac-plugin-py`.

Authors use `slopvac_plugin.Plugin`; this module is its engine.
"""

from collections.abc import Callable
from typing import Any, BinaryIO, NoReturn, SupportsIndex, final

__all__ = ["Builder", "Request"]

@final
class Builder:
    """
    A plugin under construction: the driver's `Plugin` builder, which the Python `Plugin`
    fills as its decorators run, until `run` or `serve` takes it. A setup the driver refuses (a bad name, version,
    limit or hook) raises `ValueError`. A builder that `run` or `serve` has already taken, or
    that a failed `hook` call consumed, raises `RuntimeError`.
    """
    def __new__(cls, /, name: str, version: str, network: bool, required: list[str], optional: list[str], max_in_flight: SupportsIndex, max_message_bytes: SupportsIndex, max_batch_documents: SupportsIndex) -> Builder: ...
    def hook(self, /, kind: str, id: str, values: list[str], call: Callable[..., Any]) -> None:
        """
        Register `call`, a bridge function, as the hook `kind`/`id`. `values` are the tags,
        suffixes, harnesses or formats its declaration lists.
        """
    def run(self, /) -> NoReturn:
        """
        Serve on the process's standard streams and exit the process with the protocol's
        status. It never returns: it raises `OSError` when standard output cannot be taken,
        and `RuntimeError` when this builder is already consumed, because it served or a hook
        failed to register.
        """
    def serve(self, /, stdin: BinaryIO, stdout: BinaryIO) -> int:
        """
        Serve on two Python binary file objects and return the exit status.
        """

@final
class Request:
    """
    The view of one request that a Python `Context` reads: its id, the session's offline mode
    and features, and the cancel flag (`is_set`, as on `threading.Event`).
    """
    @property
    def features(self, /) -> list[str]:
        """
        The features the host granted.
        """
    def is_set(self, /) -> bool:
        """
        Whether the host cancelled the request.
        """
    @property
    def offline(self, /) -> bool:
        """
        Whether the host runs in offline mode.
        """
    @property
    def request_id(self, /) -> int:
        """
        The request id.
        """
