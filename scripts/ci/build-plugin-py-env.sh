#!/usr/bin/env bash
# The nextest setup script build-plugin-py-env (.config/nextest.toml): the repository's uv
# environment, with the Python SDK as an editable install whose native module maturin builds.
#
# A musl leg of heavy.yml exports CARGO_BUILD_TARGET for the Rust tests. The tests that use this
# environment import the module with the host Python, so maturin builds for the host: the target
# and any per-target linker are dropped here, for this build alone.
set -euo pipefail

unset CARGO_BUILD_TARGET
while IFS= read -r name; do
  case "$name" in
    CARGO_TARGET_*_LINKER) unset "$name" ;;
  esac
done < <(compgen -e)

exec uv sync --locked --extra dev --all-packages --no-install-package slopvac
