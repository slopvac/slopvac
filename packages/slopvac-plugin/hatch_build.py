"""Copy the protocol schemas into the slopvac-plugin wheel.

The schemas are the contract and live in the repository's ``schemas/v3``. The
sdist carries a copy under ``schemas/``, because a wheel built from the sdist
cannot reach the repository. The hook takes the sdist copy when it exists and
the repository files otherwise.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

SCHEMAS = (
    "plugin-protocol.schema.json",
    "common.schema.json",
    # The vectors that conformance cases P21 and P23 send.
    "conformance/plugin-protocol/binary-extractor-inputs.json",
    "conformance/plugin-protocol/binary-unknown-format.json",
)


class SchemaHook(BuildHookInterface):
    PLUGIN_NAME = "custom"

    def initialize(self, version: str, build_data: dict[str, Any]) -> None:
        # An editable install reads the repository schemas through schema_dir().
        if version == "editable":
            return
        root = Path(self.root)
        sources = (root / "schemas", root.parent.parent / "schemas" / "v3")
        source = next(
            (s for s in sources if all((s / name).is_file() for name in SCHEMAS)),
            None,
        )
        if source is None:
            raise FileNotFoundError(
                f"protocol schemas not found in {' or '.join(map(str, sources))}"
            )
        for name in SCHEMAS:
            build_data["force_include"][str(source / name)] = (
                f"slopvac_plugin/schemas/{name}"
            )
