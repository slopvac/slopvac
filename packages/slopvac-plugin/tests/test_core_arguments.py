"""The exceptions the native `_core` module raises for a bad argument.

Each argument of `Builder` and `Builder.hook` extracts through a wrapper type that only exists
to give the stub its type. The wrapper must raise exactly what the plain parameter raised: the
same exception type and message, with no `TypeError` wrapped around it.
"""

from __future__ import annotations

import io
from collections.abc import Callable, Iterator, Sequence

import pytest
from slopvac_plugin import _core


class _Raising(Sequence[str]):
    """A sequence whose item access raises an exception that is not a `TypeError`."""

    def __len__(self) -> int:
        return 1

    def __getitem__(self, _index):
        raise LookupError("boom")


def _generator() -> Iterator[str]:
    yield "a"


NOT_A_SEQUENCE = "'generator' object is not an instance of 'Sequence'"
BAD_LISTS: list[tuple[str, Callable[[], object], type[BaseException], str]] = [
    ("bare str", lambda: "x", TypeError, "Can't extract `str` to `Vec`"),
    ("generator", _generator, TypeError, NOT_A_SEQUENCE),
    ("raising sequence", _Raising, LookupError, "boom"),
]


def _builder(required: object = (), optional: object = ()) -> _core.Builder:
    return _core.Builder("p", "1.0.0", False, required, optional, 1, 1 << 20, 1)  # pyright: ignore[reportArgumentType]


def _hook(values: object) -> None:
    _builder().hook("tagger", "t", values, lambda *_: None)  # pyright: ignore[reportArgumentType]


CALLS: list[tuple[str, Callable[[object], object]]] = [
    ("required", lambda v: _builder(required=v)),
    ("optional", lambda v: _builder(optional=v)),
    ("hook values", _hook),
]


@pytest.mark.parametrize(("argument", "call"), CALLS, ids=[c[0] for c in CALLS])
@pytest.mark.parametrize(
    ("value", "kind", "message"),
    [case[1:] for case in BAD_LISTS],
    ids=[case[0] for case in BAD_LISTS],
)
def test_a_bad_list_raises_the_plain_extraction_error(
    argument: str,
    call: Callable[[object], object],
    value: Callable[[], object],
    kind: type[BaseException],
    message: str,
) -> None:
    with pytest.raises(BaseException) as caught:
        _ = call(value())
    assert type(caught.value) is kind, argument
    assert str(caught.value) == message
    assert caught.value.__cause__ is None


@pytest.mark.parametrize("call", [c[1] for c in CALLS], ids=[c[0] for c in CALLS])
def test_a_tuple_is_accepted(call: Callable[[object], object]) -> None:
    _ = call(("a",))


def test_a_non_callable_hook_is_accepted_at_registration() -> None:
    assert _builder().hook("tagger", "t", ["a"], 5) is None  # pyright: ignore[reportArgumentType]


@pytest.mark.parametrize(
    "streams",
    [(io.StringIO(""), io.StringIO()), (5, 6)],
    ids=["text files", "ints"],
)
def test_non_binary_streams_end_serve_with_status_1(
    streams: tuple[object, object],
) -> None:
    assert _builder().serve(*streams) == 1  # pyright: ignore[reportArgumentType]
