#!/usr/bin/env bash
# Run zizmor from scripts/zizmor-requirements.txt, which pins the version and the sha256 of
# every wheel. Each run installs into its own temporary virtual environment, so parallel hook
# batches and separate prek runs never share state. uv's download cache keeps the wheel from
# being fetched again. Wheels only, and `--require-hashes`, so a hash mismatch cannot fall back
# to a source build.
# Usage: zizmor-hook.sh <zizmor args...>
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
req="$root/scripts/zizmor-requirements.txt"

if ! command -v uv >/dev/null 2>&1; then
  printf 'slopvac: uv is not installed. Run `mise install` (versions are pinned in mise.toml).\n' >&2
  exit 1
fi

venv="$(mktemp -d)"
trap 'rm -rf "$venv"' EXIT
uv venv --quiet "$venv/env"
uv pip install --quiet --only-binary :all: --python "$venv/env/bin/python" --require-hashes -r "$req"
"$venv/env/bin/zizmor" "$@"
