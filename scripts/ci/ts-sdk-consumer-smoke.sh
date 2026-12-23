#!/usr/bin/env bash
# Install @slopvac/plugin as a plugin author would, from packed tarballs, outside the
# checkout, then compile the tagger example against the installed package with
# `bun build --compile` and run the referee on it. Usage:
#   ts-sdk-consumer-smoke.sh
# It packs the checkout's dist/ and its dev addon as the platform package of this machine,
# so it needs `npm ci`, `npm run build` and `node scripts/build-addon.mjs` first, and node,
# npm, bun and uv on PATH. Nothing is published.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
pkg="$root/packages/slopvac-plugin-ts"
work="$(mktemp -d)"
staged=""
trap 'rm -rf "$work"; [ -z "$staged" ] || rm -f "$staged"' EXIT

# The platform package directory of this machine. The single quotes keep the JavaScript
# template literal from the shell.
# shellcheck disable=SC2016
platform="$(node -e '
const musl = process.platform === "linux" && !process.report.getReport().header.glibcVersionRuntime;
const libc = process.platform === "linux" ? (musl ? "-musl" : "-gnu") : "";
process.stdout.write(`${process.platform}-${process.arch}${libc}`);
')"
[ -d "$pkg/npm/$platform" ] || { echo "no platform package for $platform" >&2; exit 2; }
staged="$pkg/npm/$platform/slopvac-plugin.node"
cp "$pkg/slopvac-plugin.node" "$staged"
node "$pkg/scripts/pack.mjs" --outdir "$work/tarballs" >/dev/null
rm "$staged"
staged=""

mkdir "$work/plugin"
cd "$work/plugin"
echo '{"name": "consumer", "version": "1.0.0", "private": true}' > package.json
# The other four platform packages are optional and not on the registry, so npm skips them.
npm install --no-audit --no-fund --silent "$work"/tarballs/*.tgz
sed 's|"../src/index"|"@slopvac/plugin"|' "$pkg/examples/tagger.ts" > plugin.ts
bun build --compile plugin.ts --outfile tagger >/dev/null
# The executable must not need the install it was built from.
mv tagger "$work/tagger"
cd "$work"
rm -rf "$work/plugin"

conformance="$root/crates/slopvac-plugin/tests/conformance"
# The referee runs in the repository's locked uv environment, as in ts-sdk-referee.yml.
PYTHONPATH="$root/packages/slopvac-plugin/src" uv run -q --locked --project "$root" \
  python -m slopvac_plugin.conformance \
  --manifest "$conformance/tagger.declaration.json" \
  --inputs "$conformance/tagger.inputs.json" -- "$work/tagger"
