"""Vulture allowlist: names that look unused to a static scan but are used.

Run: uvx vulture==2.16 --min-confidence 100 --exclude packages/slopvac-lint packages tests scripts evals vulture_allowlist.py
Each line names one false positive and gives the reason. Names are matched
repository-wide, so list only names that are fixtures. packages/slopvac-lint is frozen
and hash-pinned, so the scan excludes it.
"""

# ruff: noqa: B018
from typing import Any

_: Any = None

_.ast_grep  # pytest fixture requested for its skip-if-missing side effect
_.small_suite  # pytest fixture requested for its side effect (builds the suite)
_.spawn_log  # pytest fixture requested for its side effect (patches the spawner)
_.task  # plugin test fixtures: a hook parameter the SDK passes by keyword, unused by the fixture body
_.index  # plugin conformance test: a loop variable that only counts
