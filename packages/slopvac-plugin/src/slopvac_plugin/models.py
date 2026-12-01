"""Pydantic v2 models of every plugin protocol v1 message, generated from the published schema.

The core SDK uses only the standard library. These models need Pydantic, which the `models`
extra installs:

    pip install "slopvac-plugin[models]"

Each `$defs` entry of `plugin-protocol.schema.json` is a class here under the same name, for
example `TagParams`, `TagResult` and `InitializeResult`. Validate a decoded message with
`TagParams.model_validate(params)`. The models check the shape and the field constraints of the
schema. They do not express the conditional rules of the schema (`if`/`then`), so the JSON
Schema stays the full check, as the conformance suite runs it.
"""

from __future__ import annotations

try:
    import pydantic as _pydantic
except ImportError as exc:  # pragma: no cover - the test runs it in a subprocess
    raise ImportError(
        "slopvac_plugin.models needs Pydantic v2; install the `models` extra: "
        'pip install "slopvac-plugin[models]"'
    ) from exc

if not _pydantic.VERSION.startswith("2."):
    raise ImportError(
        f"slopvac_plugin.models needs Pydantic v2, found {_pydantic.VERSION}; install the "
        '`models` extra: pip install "slopvac-plugin[models]"'
    )

from ._models import *
