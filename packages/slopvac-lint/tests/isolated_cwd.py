"""A working directory of its own for a test."""

from __future__ import annotations

import contextlib
import os
import tempfile
from collections.abc import Iterator


@contextlib.contextmanager
def isolated_cwd() -> Iterator[str]:
    """Run in a new empty directory, then return to the old one and delete it.

    Replaces `CliRunner.isolated_filesystem`, which Click deprecated; this is the
    `tempfile.TemporaryDirectory` plus `os.chdir` its deprecation notice names.
    """
    previous = os.getcwd()
    with tempfile.TemporaryDirectory() as directory:
        os.chdir(directory)
        try:
            yield directory
        finally:
            os.chdir(previous)
