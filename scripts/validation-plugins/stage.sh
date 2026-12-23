#!/usr/bin/env bash
# Stage validation plugins (examples/validation-plugins) as packs that `slopvac plugins add`
# installs offline from a directory. Usage:
#
#   stage.sh [--out DIR] [--skip-build] ID...
#   stage.sh [--out DIR] [--skip-build] --all | --lang data|rust|ts|python
#
# Each pack is copied to DIR/<id> (default $VP_STAGED, else target/validation-plugins), replacing an earlier
# copy. A code pack also gets its executable at bin/probe:
# - a Rust pack (rust/rs-*): `cargo build --locked -p slopvac-plugin --example vp_rs_<name>`
#   in the profile $VP_PROFILE (default dev), then the example is copied;
# - a TypeScript pack (ts/ts-*): the SDK addon is built, then `bun build --compile plugin.ts`
#   writes bin/probe. It needs node, npm and bun. Outside CI a missing one skips only the
#   TypeScript selections, with a notice per pack, and the other packs are still staged
#   (the TypeScript tests then skip). In CI it is a failure. A pack appears in DIR only
#   when it is complete, and any other failure exits non-zero.
# - a Python pack (python/py-*) is staged twice, both on one SDK wheel that
#   `uv build --wheel packages/slopvac-plugin` builds into DIR/.python/wheels:
#   - DIR/managed/<id> is the pack as it ships, for the managed Python runtime: the manifest as
#     written, the wheel under wheels/ and a pylock.toml that pins it by its sha256;
#   - DIR/<id> runs natively: the manifest's `runtime` and `python` lines are dropped, its
#     `command` becomes bin/probe, and bin/probe runs plugin.py with `python -I -B` in the
#     virtual environment DIR/.python/venv, which holds the same wheel.
#   It needs uv; outside CI a missing uv skips only the Python selections, like a missing
#   TypeScript tool, and in CI it fails.
# A data pack is copied as it is. With --skip-build the Rust examples are not rebuilt; they
# must already be in the profile directory, and the Python packs reuse the SDK wheel and the
# environment of an earlier run. It prints the path of each staged pack.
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
    --all) for d in "$vp"/{data,rust,ts,python}/*/slopvac-plugin.toml; do ids+=("$(basename "$(dirname "$d")")"); done; shift ;;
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
    py-*) lang=python ;;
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

# Preflight: a TypeScript pack needs its tools before anything is copied. Outside CI a
# missing tool skips only the TypeScript selections; the other packs are still staged.
ts_missing=
for id in "${ids[@]}"; do
  case "$id" in ts-*) wants_ts=true; break ;; esac
done
if [ "${wants_ts:-false}" = true ]; then
  for tool in "${BUN:-bun}" node npm; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      if [ -n "${CI:-}" ]; then
        echo "stage.sh: CI must stage the TypeScript packs: no $tool on PATH" >&2
        exit 1
      fi
      ts_missing=$tool
      break
    fi
  done
fi
if [ -n "$ts_missing" ]; then
  kept=()
  for id in "${ids[@]}"; do
    case "$id" in
      ts-*) echo "stage.sh: no $ts_missing on PATH; skipping the TypeScript pack $id" >&2 ;;
      *) kept+=("$id") ;;
    esac
  done
  ids=("${kept[@]+"${kept[@]}"}")
fi

# The same for a Python pack, which needs uv.
if ! command -v "${UV:-uv}" >/dev/null 2>&1; then
  kept=()
  for id in "${ids[@]}"; do
    case "$id" in
      py-*)
        if [ -n "${CI:-}" ]; then
          echo "stage.sh: CI must stage the Python packs: no uv on PATH" >&2
          exit 1
        fi
        echo "stage.sh: no uv on PATH; skipping the Python pack $id" >&2
        ;;
      *) kept+=("$id") ;;
    esac
  done
  ids=("${kept[@]+"${kept[@]}"}")
fi

ts_ready=false
py_ready=false
py_dir="$out/.python"

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# Build the SDK wheel and the environment the native launchers run in, once per staging.
python_ready() {
  local wheels="$py_dir/wheels" venv="$py_dir/venv"
  if [ "$skip_build" = false ] || ! compgen -G "$wheels/slopvac_plugin-*.whl" >/dev/null; then
    rm -rf "$py_dir"
    mkdir -p "$wheels"
    # maturin builds the wheel for the host Python, as scripts/ci/build-plugin-py-env.sh does.
    (unset CARGO_BUILD_TARGET; "${UV:-uv}" build -q --wheel --out-dir "$wheels" "$root/packages/slopvac-plugin") >&2
    "${UV:-uv}" venv -q --python ">=3.11" "$venv" >&2
    "${UV:-uv}" pip install -q --python "$venv/bin/python" --offline --no-index "$wheels"/slopvac_plugin-*.whl >&2
  fi
  wheel=$(cd "$wheels" && ls slopvac_plugin-*.whl)
  [ "$(printf '%s\n' "$wheel" | wc -l)" -eq 1 ] || { echo "stage.sh: more than one SDK wheel in $wheels" >&2; exit 1; }
  wheel_version=${wheel#slopvac_plugin-}
  wheel_version=${wheel_version%%-*}
  py_ready=true
}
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
    py-*)
      [ "$py_ready" = true ] || python_ready
      # The managed copy is assembled in the temporary build tree and published only when
      # complete, so an interrupted stage leaves no manifest-only copy.
      managed="$work/managed/$id"
      mkdir -p "$work/managed"
      cp -R "$src" "$managed"
      mkdir -p "$managed/wheels"
      cp "$py_dir/wheels/$wheel" "$managed/wheels/$wheel"
      cat > "$managed/pylock.toml" <<LOCK
lock-version = "1.0"
created-by = "scripts/validation-plugins/stage.sh"

[[packages]]
name = "slopvac-plugin"
version = "$wheel_version"
wheels = [{ path = "wheels/$wheel", hashes = { sha256 = "$(sha256 "$managed/wheels/$wheel")" } }]
LOCK
      grep -v -e '^runtime = "python"$' -e '^python = ' "$src/slopvac-plugin.toml" \
        | sed 's|^command = "plugin.py"$|command = "bin/probe"|' > "$build/slopvac-plugin.toml"
      grep -q '^command = "bin/probe"$' "$build/slopvac-plugin.toml" \
        || { echo "stage.sh: $id: no command = \"plugin.py\" to replace" >&2; exit 1; }
      mkdir -p "$build/bin"
      # shellcheck disable=SC2016 # the launcher expands $0 and $@ when it runs
      printf '#!/bin/sh\nexec %s -I -B "$(dirname "$0")/../plugin.py" "$@"\n' "'$py_dir/venv/bin/python'" > "$build/bin/probe"
      chmod +x "$build/bin/probe"
      for need in plugin.py pylock.toml "wheels/$wheel"; do
        [ -f "$managed/$need" ] || { echo "stage.sh: $id: the managed copy has no $need" >&2; exit 1; }
      done
      grep -q "path = \"wheels/$wheel\"" "$managed/pylock.toml" \
        || { echo "stage.sh: $id: pylock.toml does not name wheels/$wheel" >&2; exit 1; }
      mkdir -p "$out/managed"
      rm -rf "$out/managed/$id"
      mv "$managed" "$out/managed/$id"
      echo "$out/managed/$id"
      ;;
  esac
  rm -rf "$dest"
  mv "$build" "$dest"
  echo "$dest"
done
