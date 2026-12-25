"""One loader for the workflow files under .github/workflows, shared by the CI tests.

BaseLoader builds no objects and keeps every scalar a string, so the `on` key stays a
string and `1.0` stays `"1.0"`. The C loader is the same grammar as the Python one and
parses test.yml about ten times faster; libyaml-less builds fall back to the Python one.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"

_BASE_LOADER = getattr(yaml, "CBaseLoader", yaml.BaseLoader)


def load(name: str) -> dict[str, Any]:
    """The parsed workflow `name`, for example `test.yml`, with every scalar a string."""
    return yaml.load((WORKFLOWS / name).read_text(), Loader=_BASE_LOADER)
