#!/usr/bin/env bash
# Render the Python plugin SDK's API reference with pdoc into OUT, for the docs site
# (`site/dist/api/python/`, beside the rustdoc output at `/api/`).
#
#   scripts/docs/python_api.sh OUT
#
# pdoc imports the package, so the environment installs the SDK with its native module
# (`--all-packages`, which needs the Rust toolchain) and the locked `docs` group. The
# reference comes from the docstrings of the package, the dataclasses generated from
# schemas/v3 and the type stubs, so it never drifts from the code.
set -euo pipefail

out="${1:?usage: python_api.sh OUT}"
rm -rf "$out"
uv sync --locked --inexact --all-packages --group docs --no-install-package slopvac
# `Plugin` loads the native module lazily, so the package imports without it; touching it
# first puts it in the module namespace, where pdoc looks for the members of `__all__`.
uv run --no-sync python - "$out" <<'PY'
import sys

import slopvac_plugin
from pdoc.__main__ import cli

assert slopvac_plugin.Plugin
out = sys.argv[1]
sys.argv = ["pdoc", "--no-show-source", "--output-directory", out, "slopvac_plugin"]
cli()
PY
