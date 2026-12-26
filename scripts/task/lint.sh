#!/usr/bin/env bash
# `task lint`: the repository prose gate. It is a file, not a heredoc in Taskfile.yml, because a
# heredoc would replace standard input, and `task lint -- --stdin` must reach the binary with it.
set -uo pipefail
export SLOPVAC_NO_UPDATE_CHECK=1 SLOPVAC_OFFLINE=1
if (( $# > 0 )); then
    exec cargo run --locked -q -p slopvac --target-dir target/prose -- lint "$@"
fi
status=0
cargo run --locked -q -p slopvac --target-dir target/prose -- lint \
    README.md CONTRIBUTING.md SECURITY.md THREAT_MODEL.md AGENTS.md SUPPORT.md docs || status=$?
comments=0
cargo run --locked -q -p slopvac --target-dir target/prose -- lint --mode code-comments \
    crates/slopvac/templates/slopvac.toml || comments=$?
exit $(( status > comments ? status : comments ))
