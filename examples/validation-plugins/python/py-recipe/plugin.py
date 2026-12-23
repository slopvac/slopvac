"""Validation plugin `py-recipe`: the recipe sentinel and its refusal on the Python SDK.

The hook `probe` plans `docs/VP.md` with the content `VP-body` for the harness `zed`. For the
harness `vim` it plans `../outside.md`, a path outside the project, which is refused
(`internal-error`) before anything is written.
"""

from typing import Any

from slopvac_plugin import Context, Plugin, RecipeFile

plugin = Plugin("py-recipe", "1.0.0")


@plugin.recipe("probe", harnesses=["zed", "vim"])
def probe(harness: str, options: dict[str, Any], ctx: Context) -> list[RecipeFile]:
    path = "../outside.md" if harness == "vim" else "docs/VP.md"
    return [RecipeFile(path, "write", "VP-body\n")]


if __name__ == "__main__":
    plugin.run()
