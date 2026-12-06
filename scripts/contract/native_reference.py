"""The 2.x reference that records the v3 golden suite: the 2.x CLI with every rule
in the native engine.

The 2.x CLI runs most mechanical rules in Vale, which ignores some rule settings
that the native engine honours (`text_type`, `match_all_caps`, metric positions,
matches across line breaks). The 3.x engine follows the native engine, so the
golden records the native one (slopvac-8l4.6.8). Vale does not run.

    python scripts/contract/native_reference.py lint <file>... [options]
"""

from __future__ import annotations

import functools

from slopvac import cli, pipeline

if __name__ == "__main__":
    # `cli` imports `run_lint` from `pipeline` when it runs, so it gets this one.
    pipeline.run_lint = functools.partial(pipeline.run_lint, native=True)
    cli.main()
