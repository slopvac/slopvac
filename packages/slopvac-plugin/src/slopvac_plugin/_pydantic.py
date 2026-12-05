"""Fail the import of `slopvac_plugin.models` with a clear message when Pydantic is unusable.

The generated models set `regex_engine="python-re"`, which Pydantic added in 2.5, so the models
need Pydantic 2.5 or later in the 2.x line. The `models` extra installs it.
"""

from __future__ import annotations

HINT = 'install the `models` extra: pip install "slopvac-plugin[models]"'

try:
    import pydantic as _pydantic
except ImportError as exc:  # pragma: no cover - the test runs it in a subprocess
    raise ImportError(f"slopvac_plugin.models needs Pydantic 2.5 or later; {HINT}") from exc


def supported(version: str) -> bool:
    """Whether a Pydantic version is 2.5 or later in the 2.x line."""
    major, _, rest = version.partition(".")
    minor = rest.split(".", 1)[0]
    return major == "2" and minor.isdigit() and int(minor) >= 5


if not supported(_pydantic.VERSION):
    raise ImportError(
        f"slopvac_plugin.models needs Pydantic 2.5 or later in 2.x, found "
        f"{_pydantic.VERSION}; {HINT}"
    )
