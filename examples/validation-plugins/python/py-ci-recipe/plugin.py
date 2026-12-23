"""A setup recipe that adds a GitHub Actions workflow running `slopvac lint`.

For the harness `github-actions` it plans `.github/workflows/slopvac.yml`, a workflow that lints
the project's Markdown on each pull request. The workflow installs the pinned `slopvac` CLI
with `pipx run`. The option `paths`, a string of space-separated relative paths, replaces the
default `docs`. Each path is checked against a safe character set and written as one quoted
argument, so no option text reaches the YAML or the shell as syntax. A workflow file sits on the `--allow-path` rows of the setup deny
list, so `--apply` writes it only with `--allow-path .github/workflows/slopvac.yml`.
"""

import re
from typing import Any

from slopvac_plugin import Context, Plugin, RecipeFile

plugin = Plugin("py-ci-recipe", "1.0.0")

WORKFLOW = """name: Prose lint
on: pull_request
permissions:
  contents: read
jobs:
  slopvac:
    runs-on: ubuntu-24.04
    steps:
      # Pin the action to a full commit SHA before you use the workflow.
      - uses: actions/checkout@v6
        with:
          persist-credentials: false
      # Pinned CLI: the hosted runner has pipx, and the version is the one this workflow was written for.
      - run: pipx run --spec slopvac==3.0.0 slopvac lint {paths}
"""

SAFE_PATH = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._/-]*")


@plugin.recipe("workflow", harnesses=["github-actions"])
def workflow(harness: str, options: dict[str, Any], ctx: Context) -> list[RecipeFile]:
    paths = options.get("paths", "docs")
    if not isinstance(paths, str):
        raise ValueError("the option paths must be a string")
    words = paths.split()
    for word in words:
        if not SAFE_PATH.fullmatch(word) or ".." in word.split("/"):
            raise ValueError("the option paths holds an unsafe path")
    if not words:
        raise ValueError("the option paths holds no path")
    quoted = " ".join(f"'{word}'" for word in words)
    return [
        RecipeFile(".github/workflows/slopvac.yml", "write", WORKFLOW.format(paths=quoted))
    ]


if __name__ == "__main__":
    plugin.run()
