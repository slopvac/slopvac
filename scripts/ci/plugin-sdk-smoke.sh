#!/usr/bin/env bash
# Smoke-test one slopvac-plugin SDK wheel: install it in a clean environment and run the
# conformance suite against each example plugin, copied out of the checkout, so nothing
# but the wheel provides slopvac_plugin, its native module or its schemas.
#
#   scripts/ci/plugin-sdk-smoke.sh DIR [SOURCE]    # DIR holds exactly one slopvac_plugin wheel
#
# SOURCE is the checkout the wheel was built from, and defaults to the one this script is in.
# Its licence files, examples and expected statuses judge the wheel; the script and
# release_provenance.py come from this script's checkout, so an older commit needs neither.
#
# Each example must give exactly the statuses examples/conformance-expected.json lists for it,
# which crates/slopvac-plugin-py/tests/conformance.rs checks too: the cases that apply pass and
# the others skip. A status the file does not list, a missing case or an extra one fails.
set -euo pipefail

dir="${1:?usage: plugin-sdk-smoke.sh DIR [SOURCE]}"
shopt -s nullglob
wheels=("$dir"/slopvac_plugin-*.whl)
if [ "${#wheels[@]}" -ne 1 ]; then
  echo "expected one slopvac_plugin wheel in $dir, found ${#wheels[@]}" >&2
  exit 2
fi
wheel="$(cd "$(dirname "${wheels[0]}")" && pwd)/$(basename "${wheels[0]}")"
tooling="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(cd "${2:-$tooling/..}" && pwd)"

smoke="$(mktemp -d)"
trap 'rm -rf "$smoke"' EXIT
uv venv --quiet "$smoke/venv"
VIRTUAL_ENV="$smoke/venv" uv pip install --quiet "${wheel}[conformance]"
# The wheel declares its licence and carries the committed licence files, whose notices name
# every library that it bundles, and its libgcc_s is the GCC build that they pin.
"$smoke/venv/bin/python" - "$wheel" "$tooling" "$repo" <<'PY'
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, sys.argv[2])
import release_provenance

with zipfile.ZipFile(sys.argv[1]) as wheel:
    problems = release_provenance.sdk_wheel_problems(
        wheel, sys.argv[1], Path(sys.argv[3])
    )
if problems:
    sys.exit("\n".join(problems))
PY
for example in fence-tagger binary-extractor; do
  cp -R "$repo/packages/slopvac-plugin/examples/$example" "$smoke/$example"
  # The suite exits non-zero on a failed case; the report is checked either way, so a run
  # that exits zero with an unexpected skip fails too.
  status=0
  (
    cd "$smoke/$example"
    "$smoke/venv/bin/slopvac-plugin-conformance" --format json \
      --manifest slopvac-plugin.toml --inputs conformance-inputs.json \
      -- "$smoke/venv/bin/python" plugin.py
  ) >"$smoke/$example.json" || status=$?
  "$smoke/venv/bin/python" - "$smoke/$example.json" \
    "$repo/packages/slopvac-plugin/examples/conformance-expected.json" "$example" <<'PY'
import json
import sys

report_path, expected_path, example = sys.argv[1:]
with open(report_path, encoding="utf-8") as f:
    report = json.load(f)
with open(expected_path, encoding="utf-8") as f:
    want = json.load(f)[example]
got = {r["id"]: r["status"] for r in report["results"]}
if got != want:
    diff = {k: (got.get(k), want.get(k)) for k in sorted(got.keys() | want.keys())
            if got.get(k) != want.get(k)}
    sys.exit(f"{example}: statuses differ from the expected matrix (got, want): {diff}")
print(f"{example}: {len(got)} cases as expected")
PY
  if [ "$status" -ne 0 ]; then
    echo "$example: the suite exited $status" >&2
    exit 1
  fi
done
