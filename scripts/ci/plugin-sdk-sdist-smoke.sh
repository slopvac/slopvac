#!/usr/bin/env bash
# Build a wheel from the one slopvac-plugin sdist in DIR and smoke-test it with
# scripts/ci/plugin-sdk-smoke.sh. The wheel builds from the tarball alone, so a crate or a
# [patch.crates-io] path that the sdist does not carry fails the build.
#
#   scripts/ci/plugin-sdk-sdist-smoke.sh DIR [SOURCE]    # DIR holds exactly one slopvac_plugin sdist
#
# SOURCE is the checkout the sdist was built from, as in plugin-sdk-smoke.sh.
#
# wheels.yml (`SDK sdist`, for releases) and test.yml (`sdk-sdist`, for pull requests) run it
# after `maturin sdist`.
set -euo pipefail

dir="${1:?usage: plugin-sdk-sdist-smoke.sh DIR [SOURCE]}"
shopt -s nullglob
sdists=("$dir"/slopvac_plugin-*.tar.gz)
if [ "${#sdists[@]}" -ne 1 ]; then
  echo "expected one slopvac_plugin sdist in $dir, found ${#sdists[@]}" >&2
  exit 2
fi

# The sdist declares its licence and carries the committed licence files at its root.
tooling="$(cd "$(dirname "$0")/.." && pwd)"
source="$(cd "${2:-$tooling/..}" && pwd)"
python3 - "${sdists[0]}" "$tooling" "$source" <<'PY'
import sys
import tarfile
from pathlib import Path

sys.path.insert(0, sys.argv[2])
import release_provenance

path = Path(sys.argv[1])
with tarfile.open(path, "r:gz") as sdist:
    problems = release_provenance.sdk_sdist_problems(
        sdist, path.name, path.name.removesuffix(".tar.gz"), Path(sys.argv[3])
    )
if problems:
    sys.exit("\n".join(problems))
PY
wheelhouse="$(mktemp -d)"
trap 'rm -rf "$wheelhouse"' EXIT
uv build --wheel --out-dir "$wheelhouse" "${sdists[0]}"
bash "$tooling/ci/plugin-sdk-smoke.sh" "$wheelhouse" "$source"
