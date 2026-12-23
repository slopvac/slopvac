"""A setup recipe that adds a GitHub Actions workflow running `slopvac lint`.

For the harness `github-actions` it plans `.github/workflows/slopvac.yml`, a workflow that lints
the project's Markdown on each pull request. The option `paths`, a string, replaces the default
`docs` as the paths to lint. A workflow file sits on the `--allow-path` rows of the setup deny
list, so `--apply` writes it only with `--allow-path .github/workflows/slopvac.yml`.
"""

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
      - run: slopvac lint {paths}
"""


@plugin.recipe("workflow", harnesses=["github-actions"])
def workflow(harness: str, options: dict[str, Any], ctx: Context) -> list[RecipeFile]:
    paths = options.get("paths", "docs")
    if not isinstance(paths, str):
        raise ValueError("the option paths must be a string")
    return [
        RecipeFile(".github/workflows/slopvac.yml", "write", WORKFLOW.format(paths=paths))
    ]


if __name__ == "__main__":
    plugin.run()
