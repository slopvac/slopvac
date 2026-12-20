"""Shared fixtures for the repository-root tests."""

from __future__ import annotations

import signal
from collections.abc import Iterator

import pytest


@pytest.fixture
def sigint_raises() -> Iterator[None]:
    """Make SIGINT raise KeyboardInterrupt in this test, as it does at a terminal.

    A shell starts a background job (`cmd &`, `setsid ... &`) with SIGINT ignored,
    and Python keeps an ignored SIGINT ignored. A Ctrl-C test run that way sends its
    signal into nothing and waits out its command's sleep. This fixture installs
    Python's default handler for the test and restores the inherited one after it.
    """
    inherited = signal.signal(signal.SIGINT, signal.default_int_handler)
    try:
        yield
    finally:
        signal.signal(signal.SIGINT, inherited)
