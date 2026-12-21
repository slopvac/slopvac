#!/usr/bin/env bash
# nextest setup script (.config/nextest.toml, `build-examples`). Two test files build an
# example from inside the run (slopvac-engine diagram_eval_example, slopvac-terms
# reference) with `cargo build ... --example <name>`. Building here, once per run and only
# when a selected test needs it, makes that in-test build fresh, so no test pays for the
# compile. The commands match the ones the tests run, so cargo reuses the artifacts.
set -euo pipefail
cargo build --locked -p slopvac-engine --example diagram_eval
cargo build --locked -p slopvac-terms --example slopvac_terms_reference
