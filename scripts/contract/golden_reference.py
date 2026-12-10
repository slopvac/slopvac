"""The 2.x reference that records the v3 golden suite.

The 2.x CLI runs most mechanical rules in Vale, which ignores some rule settings
that the native engine honours. The 3.x engine follows the native engine. So in
prose mode this reference runs every metric rule and every rule with a
`text_type` natively, and drops the all-caps Vale matches of rules with
`match_all_caps: false` (`slopvac.pipeline.run_lint`, `reference`). Code-comment
mode runs as the 2.x CLI does (slopvac-8l4.6.8).

    python scripts/contract/golden_reference.py lint <file>... [options]

`--print-slopvac-source` prints the directory of the slopvac package this run
imports and exits, so `golden.py record` can check it against the checkout.
"""

from __future__ import annotations

import functools
import sys
from pathlib import Path

from slopvac import cli, pipeline

if __name__ == "__main__":
    if sys.argv[1:] == ["--print-slopvac-source"]:
        print(Path(cli.__file__).parent)
        raise SystemExit(0)
    # `cli` imports `run_lint` from `pipeline` when it runs, so it gets this one.
    pipeline.run_lint = functools.partial(pipeline.run_lint, reference=True)
    cli.main()
