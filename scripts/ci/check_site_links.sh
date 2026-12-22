#!/usr/bin/env bash
# Check the internal links of a built docs site with lychee, offline.
#
# Inputs come from the environment, never from workflow expressions:
#   LINK_ROOT  the lychee --root-dir that absolute links resolve against
#   LINK_SITE  the directory holding index.html and the v3/ pages
#   LINK_OUT   the report path
#
# The page list comes from find and reaches lychee as an array, so no shell ever expands
# a glob that lychee's own glob handling would treat differently. The script fails when
# enumeration fails or finds no page below v3/, so the check cannot pass on nothing.
set -euo pipefail

: "${LINK_ROOT:?LINK_ROOT is required}"
: "${LINK_SITE:?LINK_SITE is required}"
: "${LINK_OUT:?LINK_OUT is required}"

list="$(mktemp)"
trap 'rm -f "$list"' EXIT

find "$LINK_SITE/v3" -type f -name '*.html' -print0 > "$list"
pages=()
while IFS= read -r -d '' page; do
  pages+=("$page")
done < "$list"
if [[ "${#pages[@]}" == 0 ]]; then
  echo "::error::no built page found below the site's v3/ directory" >&2
  exit 1
fi

mkdir -p "$(dirname "$LINK_OUT")"
lychee --config .lychee.toml --offline --no-progress \
  --root-dir "$LINK_ROOT" --output "$LINK_OUT" \
  "$LINK_SITE/index.html" "${pages[@]}"
