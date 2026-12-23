"""Vulture allowlist: names that look unused to a static scan but are used.

Run: uvx vulture==2.16 --min-confidence 100 packages tests scripts evals vulture_allowlist.py
Each line names one false positive and gives the reason. Names are matched
repository-wide, so list only names that are fixtures or fixed signatures.
"""

# ruff: noqa: B018
from typing import Any

_: Any = None

_.ast_grep  # pytest fixture requested for its skip-if-missing side effect
_.small_suite  # pytest fixture requested for its side effect (builds the suite)
_.spawn_log  # pytest fixture requested for its side effect (patches the spawner)
_.prof  # parameter of a monkeypatched run_binary stand-in; the signature must match
_.ins  # parameter of a monkeypatched run_binary stand-in; the signature must match
_.inode  # frozen 2.x packages/slopvac-lint (hash-pinned by python_src_sha256): tuple unpack
_.mtime_ns  # frozen 2.x packages/slopvac-lint (hash-pinned by python_src_sha256): tuple unpack
_.should_find  # frozen 2.x packages/slopvac-lint test parameter, kept for the case table
