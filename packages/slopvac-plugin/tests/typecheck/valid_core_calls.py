"""List arguments the native `_core.Builder` accepts; pyright must report no error here."""

from slopvac_plugin._core import Builder

builder = Builder("demo", "1.0.0", False, ["a"], [], 1, 1024, 1)
builder.hook("tagger", "demo-hook", ["x", "y"], lambda *args: None)
