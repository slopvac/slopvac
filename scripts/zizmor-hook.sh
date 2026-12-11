#!/usr/bin/env bash
# Run zizmor from scripts/zizmor-requirements.txt, which pins the version and the sha256 of
# every wheel, and wheels only, so a failed hash match cannot fall back to a source build. The install goes into a virtual environment keyed by that file's digest, and
# `uv pip install --require-hashes` refuses any download that does not match.
# Usage: zizmor-hook.sh <zizmor args...>
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
req="$root/scripts/zizmor-requirements.txt"

if ! command -v uv >/dev/null 2>&1; then
  printf 'slopvac: uv is not installed. Run `mise install` (versions are pinned in mise.toml).\n' >&2
  exit 1
fi

key="$(shasum -a 256 "$req" | cut -c1-16)"
venv="${XDG_CACHE_HOME:-$HOME/.cache}/slopvac/zizmor-$key"
if [[ ! -x "$venv/bin/zizmor" ]]; then
  rm -rf "$venv"
  uv venv --clear --quiet "$venv"
  uv pip install --quiet --only-binary :all: --python "$venv/bin/python" --require-hashes -r "$req" \
    || { rm -rf "$venv"; exit 1; }
fi
exec "$venv/bin/zizmor" "$@"
