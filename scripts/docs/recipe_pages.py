"""The plugin recipe guide, rendered from the gated scenarios.

A section exists only when its host-test gate is open (``host_gates``). The commands, exit
codes and checked facts come from the scenario fixtures that the test suite runs, so the page
states nothing that no run produced. The page is left out when no gate is open.
"""

from __future__ import annotations

from collections.abc import Collection, Mapping

import scenarios

PAGE = "guides/plugin-recipes.md"
# The sections in page order: the scenario of each, which waits for the gate of the same name.
SECTIONS = ("recipe-preview-check", "recipe-apply")

INTRO = (
    "A plugin recipe plans the files that set up a harness. Without `--apply` the host writes "
    "none of the files in the plan, and it checks each path before it writes under `--apply`. A "
    "preview still runs the plugin program, with your rights and no sandbox. Select a recipe "
    "as `slopvac setup <plugin>:<harness>`. Each of the following sections is a recorded run that "
    "the test suite repeats against the built binary."
)


def generate_recipe_pages(
    all_scenarios: Mapping[str, scenarios.Scenario], open_gates: Collection[str]
) -> dict[str, str]:
    chosen = [
        all_scenarios[sid]
        for sid in SECTIONS
        if sid in all_scenarios and all_scenarios[sid].gate in open_gates
    ]
    if not chosen:
        return {}
    lines = ["# Plugin recipes", "", INTRO, ""]
    for scenario in chosen:
        lines += [scenarios.render_scenario(scenario, 2).rstrip("\n"), ""]
    return {PAGE: "\n".join(lines).rstrip("\n") + "\n"}
