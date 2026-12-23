#!/usr/bin/env bash
# Stage validation plugins (examples/validation-plugins) as packs that `slopvac plugins add`
# installs offline from a directory. Usage:
#
#   stage.sh [--out DIR] [--skip-build] ID...
#   stage.sh [--out DIR] [--skip-build] --all | --lang data|rust|ts
#
# Each pack is copied to DIR/<id> (default $VP_STAGED, else target/validation-plugins), replacing an earlier
# copy. A code pack also gets its executable at bin/probe:
# - a Rust pack (rust/rs-*): `cargo build --locked -p slopvac-plugin --example vp_rs_<name>`
#   in the profile $VP_PROFILE (default dev), then the example is copied;
# - a TypeScript pack (ts/ts-*): the SDK addon is built, then `bun build --compile plugin.ts`
#   writes bin/probe. It needs node, npm and bun. Before it copies anything, a missing one stops
#   the staging with a note and exit 0 outside CI, so the TypeScript tests skip, and a failure
#   in CI. A pack appears in DIR only when it is complete.
# A data pack is copied as it is. With --skip-build the Rust examples are not rebuilt; they
# must already be in the profile directory. It prints the path of each staged pack.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
vp="$root/examples/validation-plugins"
out=${VP_STAGED:-$root/target/validation-plugins}
profile=${VP_PROFILE:-dev}
skip_build=false
ids=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --out) out=$2; shift 2 ;;
    --skip-build) skip_build=true; shift ;;
    --all) for d in "$vp"/{data,rust,ts}/*/slopvac-plugin.toml; do ids+=("$(basename "$(dirname "$d")")"); done; shift ;;
    --lang) for d in "$vp/$2"/*/slopvac-plugin.toml; do ids+=("$(basename "$(dirname "$d")")"); done; shift 2 ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) ids+=("$1"); shift ;;
  esac
done
[ "${#ids[@]}" -gt 0 ] || { echo "usage: $0 [--out DIR] [--skip-build] ID... | --all | --lang LANG" >&2; exit 2; }

# The source directory of a pack id.
source_of() {
  local id=$1 lang
  case "$id" in
    rs-*) lang=rust ;;
    ts-*) lang=ts ;;
    data-*) lang=data ;;
    *) echo "no validation plugin $id" >&2; exit 2 ;;
  esac
  [ -f "$vp/$lang/$id/slopvac-plugin.toml" ] || { echo "no validation plugin $id" >&2; exit 2; }
  echo "$vp/$lang/$id"
}

# Build every Rust example the selection needs in one cargo run.
examples=()
for id in "${ids[@]}"; do
  case "$id" in rs-*) examples+=(--example "vp_${id//-/_}") ;; esac
done
if [ "${#examples[@]}" -gt 0 ] && [ "$skip_build" = false ]; then
  cargo build --locked -q -p slopvac-plugin --profile "$profile" "${examples[@]}"
fi
target=${CARGO_TARGET_DIR:-$root/target}
case "$profile" in dev) profile_dir=debug ;; *) profile_dir=$profile ;; esac

# Preflight: a TypeScript pack needs its tools before anything is copied.
for id in "${ids[@]}"; do
  case "$id" in
    ts-*)
      for tool in "${BUN:-bun}" node npm; do
        if ! command -v "$tool" >/dev/null 2>&1; then
          if [ -n "${CI:-}" ]; then
            echo "stage.sh: CI must stage the TypeScript packs: no $tool on PATH" >&2
            exit 1
          fi
          echo "stage.sh: no $tool on PATH; the TypeScript packs are not staged" >&2
          exit 0
        fi
      done
      break
      ;;
  esac
done

ts_ready=false
mkdir -p "$out"
work=$(mktemp -d "$out/.stage.XXXXXX")
trap 'rm -rf "$work"' EXIT
for id in "${ids[@]}"; do
  src=$(source_of "$id")
  dest="$out/$id"
  build="$work/$id"
  cp -R "$src" "$build"
  case "$id" in
    rs-*)
      rm -rf "$build/src"
      mkdir -p "$build/bin"
      cp "$target/$profile_dir/examples/vp_${id//-/_}" "$build/bin/probe"
      ;;
    ts-*)
      if [ "$ts_ready" = false ]; then
        sdk="$root/packages/slopvac-plugin-ts"
        (cd "$sdk" && { [ -d node_modules ] || npm ci --ignore-scripts --no-audit --no-fund --silent; } \
          && node scripts/build-addon.mjs) >&2
        ts_ready=true
      fi
      rm -f "$build/plugin.ts"
      mkdir -p "$build/bin"
      "${BUN:-bun}" build --compile "$src/plugin.ts" --outfile "$build/bin/probe" >/dev/null
      ;;
  esac
  rm -rf "$dest"
  mv "$build" "$dest"
  echo "$dest"
done
