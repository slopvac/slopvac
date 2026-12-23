"""Bare strings the native module rejects at run time with `TypeError`.

PyO3 refuses a `str` for a `Vec<String>` parameter, so the stub must say `list[str]` and
pyright must report each call marked below.
"""

from slopvac_plugin._core import Builder

builder = Builder("demo", "1.0.0", False, [], [], 1, 1024, 1)
Builder("demo", "1.0.0", False, "a", [], 1, 1024, 1)  # expect-error: required
Builder("demo", "1.0.0", False, [], "a", 1, 1024, 1)  # expect-error: optional
builder.hook("tagger", "demo-hook", "x", print)  # expect-error: values
