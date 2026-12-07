"""The 2.x reference that records the v3 golden suite.

The 2.x CLI runs most mechanical rules in Vale, which ignores some rule settings
that the native engine honours. The 3.x engine follows the native engine. So in
prose mode this reference runs every metric rule and every rule with a
`text_type` natively, and drops the all-caps Vale matches of rules with
`match_all_caps: false` (`slopvac.pipeline.run_lint`, `reference`). Code-comment
mode runs as the 2.x CLI does (slopvac-8l4.6.8).

    python scripts/contract/golden_reference.py lint <file>... [options]
"""

from __future__ import annotations

import functools

from slopvac import cli, pipeline

if __name__ == "__main__":
    # `cli` imports `run_lint` from `pipeline` when it runs, so it gets this one.
    pipeline.run_lint = functools.partial(pipeline.run_lint, reference=True)
    cli.main()
