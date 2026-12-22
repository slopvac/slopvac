#!/usr/bin/env bash
# nextest setup script (.config/nextest.toml, `build-*-example`). Usage:
#   build-examples.sh <package> <example>
# A test file builds an example from inside the run (slopvac-engine diagram_eval_example,
# slopvac-terms reference) with `cargo build ... --example <name>`. Building here, once per
# run and only when a selected test needs it, makes that in-test build fresh, so no test
# pays for the compile. The command matches the one the tests run, so cargo reuses the
# artifacts.
set -euo pipefail
[ "$#" -eq 2 ] || { echo "usage: $0 <package> <example>" >&2; exit 2; }
cargo build --locked -p "$1" --example "$2"
