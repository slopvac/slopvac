"""Render a lint report as a JSON summary for a dashboard: the gate, and findings by rule.

The output is one JSON object: `passed` from the report summary, `documents`, the count of
`findings`, and `by_rule`, the count of findings of each rule id, sorted by id.
"""

import json
from collections import Counter
from typing import Any

from slopvac_plugin import Context, Plugin, Rendered

plugin = Plugin("py-counts-reporter", "1.0.0")


@plugin.reporter("counts")
def counts(report: dict[str, Any], options: dict[str, Any], ctx: Context) -> Rendered:
    documents = report.get("documents", [])
    rules = Counter(
        finding["rule_id"] for doc in documents for finding in doc.get("findings", [])
    )
    summary = {
        "passed": report.get("summary", {}).get("passed"),
        "documents": len(documents),
        "findings": sum(rules.values()),
        "by_rule": dict(sorted(rules.items())),
    }
    return Rendered(json.dumps(summary, separators=(",", ":")), "application/json")


if __name__ == "__main__":
    plugin.run()
