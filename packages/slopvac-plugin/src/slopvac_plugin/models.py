"""Pydantic models of every plugin protocol v1 message, generated from the published schema.

The core SDK uses only the standard library. These models need Pydantic 2.5 or later in the 2.x
line, which the `models` extra installs:

    pip install "slopvac-plugin[models]"

Each `$defs` entry of `plugin-protocol.schema.json` is a class here under the same name, for
example `TagParams`, `TagResult` and `InitializeResult`. Validate a decoded message with
`TagParams.model_validate(params)`. The models check the shape and the field constraints of the
schema. They do not express the conditional rules of the schema (`if`/`then`), so the JSON
Schema stays the full check, as the conformance suite runs it.
"""

from __future__ import annotations

# Fails the import when Pydantic is missing or too old, before the models need it.
from . import _pydantic  # noqa: F401
from ._models import *
