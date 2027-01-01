#!/usr/bin/env bash
# Check the internal links of a built docs site with lychee, offline.
#
# Inputs come from the environment, never from workflow expressions:
#   LINK_ROOT  the lychee --root-dir that absolute links resolve against
#   LINK_SITE  the directory holding index.html, the v3/ pages and, when built, api/
#   LINK_OUT   the report path; on failure the script also prints it, and appends it to
#              the job summary when GITHUB_STEP_SUMMARY is set
#
# Fragments are checked too (`--include-fragments=anchor-only`), against the ids the
# built pages hold, so a link to a heading that Astro slugged differently fails.
#
# A directory link with a fragment (`/v3/guides/quick-start/#step-1`) needs
# `--index-files index.html`: lychee drops the slash, and without the option it treats the
# directory as the target and cannot find the fragment. The option also makes a directory
# link valid only when the directory holds an index.html.
#
# The page list comes from find and reaches lychee as an array, so no shell ever expands
# a glob that lychee's own glob handling would treat differently. The script fails when
# enumeration fails or finds no page below v3/, so the check cannot pass on nothing.
#
# The api/ pages (rustdoc and pdoc) get a second pass without fragments: rustdoc's
# source-line anchors (`#12-34`) and the redirect pages of its re-exports are resolved by
# JavaScript, so lychee would report every one of them.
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
status=0

# check REPORT PAGE... [-- lychee option...]: run lychee and print the report on failure.
check() {
  local report="$1" result=0
  shift
  lychee --config .lychee.toml --offline --no-progress --index-files index.html \
    --root-dir "$LINK_ROOT" --output "$report" "$@" || result=$?
  if [[ "$result" != 0 ]]; then
    # The report holds the broken URLs; lychee does not print them itself at this verbosity.
    echo "::error::broken links in the built site (report: $report)" >&2
    cat -- "$report" >&2 || true
    if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
      cat -- "$report" >> "$GITHUB_STEP_SUMMARY" || true
    fi
    status=$result
  fi
}

check "$LINK_OUT" --include-fragments=anchor-only "$LINK_SITE/index.html" "${pages[@]}"

if [[ -d "$LINK_SITE/api" ]]; then
  find "$LINK_SITE/api" -type f -name '*.html' -print0 > "$list"
  api_pages=()
  while IFS= read -r -d '' page; do
    api_pages+=("$page")
  done < "$list"
  if [[ "${#api_pages[@]}" != 0 ]]; then
    check "${LINK_OUT%.md}-api.md" "${api_pages[@]}"
  fi
fi
exit "$status"
