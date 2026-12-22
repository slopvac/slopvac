"""The ``guides/examples.md`` page, rendered from the curated scenarios.

The page shows the input, the argv, the checked result, the fix and the re-lint of each
scenario marked ``example``, and names the hook that ran. The tests run the same fixtures.
"""

from __future__ import annotations

from collections.abc import Mapping

import scenarios

Pages = dict[str, str]


def generate_examples(all_scenarios: Mapping[str, scenarios.Scenario]) -> Pages:
    chosen = [s for s in all_scenarios.values() if s.example]
    if not chosen:
        return {}
    lines = [
        "# Examples",
        "",
        "Each example is a recorded run. The commands, exit codes and checked fields come from "
        "the fixtures that the test suite runs against the built binary, so the page cannot "
        "drift from the tool.",
        "",
    ]
    for scenario in chosen:
        lines += [scenarios.render_scenario(scenario, 2).rstrip("\n"), ""]
    return {"guides/examples.md": "\n".join(lines).rstrip("\n") + "\n"}
