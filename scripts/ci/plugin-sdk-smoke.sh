#!/usr/bin/env bash
# Smoke-test one slopvac-plugin SDK wheel: install it in a clean environment and run the
# conformance suite against each example plugin, copied out of the checkout, so nothing
# but the wheel provides slopvac_plugin, its native module or its schemas.
#
#   scripts/ci/plugin-sdk-smoke.sh DIR    # DIR holds exactly one slopvac_plugin wheel
#
# Each example must pass every case that applies to it; the suite exits non-zero otherwise.
set -euo pipefail

dir="${1:?usage: plugin-sdk-smoke.sh DIR}"
shopt -s nullglob
wheels=("$dir"/slopvac_plugin-*.whl)
if [ "${#wheels[@]}" -ne 1 ]; then
  echo "expected one slopvac_plugin wheel in $dir, found ${#wheels[@]}" >&2
  exit 2
fi
wheel="$(cd "$(dirname "${wheels[0]}")" && pwd)/$(basename "${wheels[0]}")"
repo="$(cd "$(dirname "$0")/../.." && pwd)"

smoke="$(mktemp -d)"
trap 'rm -rf "$smoke"' EXIT
uv venv --quiet "$smoke/venv"
VIRTUAL_ENV="$smoke/venv" uv pip install --quiet "${wheel}[conformance]"
for example in fence-tagger binary-extractor; do
  cp -R "$repo/packages/slopvac-plugin/examples/$example" "$smoke/$example"
  (
    cd "$smoke/$example"
    "$smoke/venv/bin/slopvac-plugin-conformance" \
      --manifest slopvac-plugin.toml --inputs conformance-inputs.json \
      -- "$smoke/venv/bin/python" plugin.py
  )
done
