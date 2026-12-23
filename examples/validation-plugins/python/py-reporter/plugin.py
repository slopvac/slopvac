"""Validation plugin `py-reporter`: the reporter sentinel and its refusal on the Python SDK.

The hook `probe` renders `{"passed":<bool>,"producer":"VP"}` from the report summary. The hook
`bytes` renders an ESC byte and a line that starts with `::`, which the host escapes on
standard output and writes raw to an `--out` file.
"""

import json
from typing import Any

from slopvac_plugin import Context, Plugin, Rendered

plugin = Plugin("py-reporter", "1.0.0")


@plugin.reporter("probe")
def probe(report: dict[str, Any], options: dict[str, Any], ctx: Context) -> Rendered:
    passed = report.get("summary", {}).get("passed")
    output = json.dumps({"passed": passed, "producer": "VP"}, separators=(",", ":"))
    return Rendered(output, "application/json")


@plugin.reporter("bytes")
def raw_bytes(report: dict[str, Any], options: dict[str, Any], ctx: Context) -> Rendered:
    return Rendered("vp\x1b\n::x\n")


if __name__ == "__main__":
    plugin.run()
