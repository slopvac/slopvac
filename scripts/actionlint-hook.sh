#!/usr/bin/env bash
# Run actionlint with the ShellCheck that mise.toml pins. Without ShellCheck on PATH, actionlint
# skips every `run:` script check and still exits 0, so this wrapper fails when it is missing.
# Usage: actionlint-hook.sh <actionlint args...>
set -euo pipefail

if ! command -v mise >/dev/null 2>&1; then
  printf 'slopvac: mise is not installed. Install it, then run `mise install` (versions are pinned in mise.toml).\n' >&2
  exit 1
fi

bin_of() {
  local dir
  dir="$(mise bin-paths "$1" 2>/dev/null | head -n 1)"
  if [[ -z "$dir" || ! -x "$dir/$1" ]]; then
    printf 'slopvac: %s is not installed. Run `mise install %s` (versions are pinned in mise.toml).\n' "$1" "$1" >&2
    exit 1
  fi
  printf '%s\n' "$dir"
}

actionlint_dir="$(bin_of actionlint)"
shellcheck_dir="$(bin_of shellcheck)"
PATH="$shellcheck_dir:$PATH" exec "$actionlint_dir/actionlint" "$@"
