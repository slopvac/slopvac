set shell := ["bash", "-cu"]
set positional-arguments

# Dispatch stable publishing for an existing version tag; approve it in GitHub.
# 3.x and later publish the binary wheels from publish-pypi.yml, which checks for a
# passed candidate first. Earlier versions publish from publish-lint.yml.
release VERSION:
    #!/usr/bin/env bash
    set -euo pipefail
    version={{quote(VERSION)}}
    if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
        echo "expected stable version X.Y.Z, got $version" >&2
        exit 2
    fi
    major="${BASH_REMATCH[1]}"
    tag="v$version"
    if ! git ls-remote --exit-code --refs origin "refs/tags/$tag" >/dev/null; then
        echo "tag $tag does not exist on origin" >&2
        exit 1
    fi
    if (( major >= 3 )); then
        run_url="$(gh workflow run publish-pypi.yml --ref "$tag" -f tag="$tag" -f dry-run=false)"
        note="Run checks for a passed candidate, then waits for the pypi environment approval."
    else
        run_url="$(gh workflow run publish-lint.yml --ref "$tag" -f dry-run=false -f target=pypi)"
        note="Run waits for the pypi environment approval."
    fi
    printf '%s\n%s\n' "$run_url" "$note"

# Rewrite the generated parts of release-please-config.json: Cargo.lock extra-files for every
# workspace crate and one package per first-party plugin under plugins/.
sync-release-please:
    python3 scripts/sync_release_please_crates.py

# Run the repository prose gate with the 3.x binary built from this checkout, on FILES or,
# without FILES, on the set the `prose` job in lint.yml gates. Exit 2 is incomplete, not clean.
lint *FILES:
    #!/usr/bin/env bash
    set -uo pipefail
    export SLOPVAC_NO_UPDATE_CHECK=1 SLOPVAC_OFFLINE=1
    if (( $# > 0 )); then
        exec cargo run --locked -q -p slopvac -- lint "$@"
    fi
    status=0
    cargo run --locked -q -p slopvac -- lint \
        README.md packages/slopvac-lint/README.md docs packages/slopvac-lint/docs || status=$?
    comments=0
    cargo run --locked -q -p slopvac -- lint --mode code-comments \
        crates/slopvac/templates/slopvac.toml || comments=$?
    exit $(( status > comments ? status : comments ))

# Regenerate schemas/v3 from the Rust types.
schemas:
    cargo run -p slopvac-schemas -- write

# Record evals/baselines/rust.json for the offline accuracy gate. Run it from a clean checkout:
# the baseline names the commit it came from. Commit the new file by itself.
accuracy-baseline:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
        echo "the working tree has changes; record the baseline from a clean checkout" >&2
        exit 2
    fi
    ACCURACY_RECORD=1 ACCURACY_COMMIT="$(git rev-parse HEAD)" \
        cargo nextest run -p slopvac-engine --test accuracy --no-tests=fail \
        -E 'test(=accuracy::no_rule_regressed_against_the_baseline)'

# Regenerate every committed generated file and fail on a git difference (CI runs the same).
# Pass --write to only regenerate, --only NAME for one generator, --changed for the pre-push set.
generated *ARGS:
    python3 scripts/generated.py {{ARGS}}

# Run cargo-mutants over the workspace, or over PACKAGE (a crate name). Slow; needs cargo-mutants.
mutants PACKAGE="":
    cargo mutants --locked {{ if PACKAGE == "" { "" } else { "--package " + quote(PACKAGE) } }}

# Run the engine lint benchmarks (crates/slopvac-engine/benches/lint.rs). CodSpeed runs them in CI; extra ARGS go to divan.
bench *ARGS:
    cargo bench --locked -p slopvac-engine --bench lint -- "$@"

# Fuzz TARGET (see fuzz/fuzz_targets) for SECONDS on nightly. Needs cargo-fuzz.
fuzz TARGET SECONDS="60":
    cargo +nightly fuzz run {{quote(TARGET)}} -- -max_total_time={{quote(SECONDS)}} -rss_limit_mb=4096

# Wait for a normal system load before measuring.
perf-wait-idle:
    uv run --group profile python scripts/perf/perf.py wait-idle

# Benchmark all scenarios or the selected SCENARIO; retain Hyperfine exports.
perf-bench $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py bench --idle-checked

# Profile Python import time; PERF_OPEN=1 opens Tuna interactively.
perf-import $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py import --idle-checked

# Capture a pyinstrument text and HTML profile.
perf-cpu $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py cpu --idle-checked

# Capture Scalene JSON and its CLI rendering.
perf-scalene $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py scalene --idle-checked

# Capture a VizTracer JSON timeline.
perf-timeline $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py timeline --idle-checked

# Capture Memray stats and an HTML flamegraph.
perf-mem $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py mem --idle-checked

# Record py-spy speedscope output with sudo (may prompt for a password).
perf-spy $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py spy --idle-checked

# Time each line of FUNCS (space-separated module:qualname) without decorators.
perf-lines $FUNCS $SCENARIO="": perf-wait-idle
    PERF_LINE_FUNCS="${FUNCS#FUNCS=}" PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py lines --idle-checked

# Run the benchmark and all profilers in sequence after one idle gate.
perf $SCENARIO="": perf-wait-idle
    PERF_SCENARIO="${SCENARIO#SCENARIO=}" uv run --group profile python scripts/perf/perf.py all --idle-checked

# Compare BASE and HEAD in one interleaved run; report unless PERF_FAIL=1.
# Pass `BASE=<ref>` and `SCENARIO=<name>` in either order; a bare first value is BASE.
perf-check $BASE="" $SCENARIO="": perf-wait-idle
    #!/usr/bin/env bash
    set -euo pipefail
    base="" scenario=""
    for value in "$BASE" "$SCENARIO"; do
        case "$value" in
            BASE=*) base="${value#BASE=}" ;;
            SCENARIO=*) scenario="${value#SCENARIO=}" ;;
            "") ;;
            *) if [ -z "$base" ]; then base="$value"; else scenario="$value"; fi ;;
        esac
    done
    PERF_BASE="$base" PERF_SCENARIO="$scenario" uv run --group profile python scripts/perf/perf.py check --idle-checked

# Validate the v3 contract schemas and conformance corpus offline.
contract:
    uv run --extra dev pytest tests/contract

# Generate the reference docs site source into build/site-src.
docs:
    uv run python scripts/docs/build_site.py

# Local check: build/site-src matches a fresh build, links resolve, schema ids match. Changes nothing.
docs-check:
    uv run python scripts/docs/build_site.py --check

# Build rustdoc for every workspace crate with warnings denied.
doc-rust:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items

# Lint the eval corpus with ENGINE ('python' or a slopvac command) and store OUT.
eval-run ENGINE="python" OUT="evals/.cache/results/latest.json":
    uv run python -m evals run --engine {{quote(ENGINE)}} --out {{quote(OUT)}}

# Recall and precision of the diagram rule pack on the LLM-written diagram set.
eval-diagrams *ARGS:
    uv run python -m evals.diagrams "$@"

# Offline tier: score stored results without starting an engine.
eval-score RESULTS SPLIT="all":
    uv run python -m evals score {{quote(RESULTS)}} --split {{quote(SPLIT)}}

# Paired A/B of two stored results; exits 1 when B regresses beyond noise.
eval-ab A B SPLIT="all":
    uv run python -m evals ab {{quote(A)}} {{quote(B)}} --split {{quote(SPLIT)}} --fail-on-regression

# Run the Python reference on the committed and derived corpus, then compare with the baseline.
eval-ratchet MODE="report":
    #!/usr/bin/env bash
    set -euo pipefail
    cache="${SLOPVAC_EVALS_CACHE:-evals/.cache}"
    out="$(mktemp -d)"
    trap 'rm -rf "$out"' EXIT
    uv run python -m evals.build_derived --materialise --cache "$cache"
    uv run python -m evals run --available --cache "$cache" --out "$out/results.json"
    uv run python -m evals gate "$out/results.json" --baseline evals/baselines/python.json --mode {{quote(MODE)}}

# Rebuild the committed baseline after an intended rule or corpus change.
eval-baseline:
    #!/usr/bin/env bash
    set -euo pipefail
    cache="${SLOPVAC_EVALS_CACHE:-evals/.cache}"
    out="$(mktemp -d)"
    trap 'rm -rf "$out"' EXIT
    uv run python -m evals.build_derived --materialise --cache "$cache"
    uv run python -m evals run --available --cache "$cache" --out "$out/results.json"
    uv run python -m evals baseline "$out/results.json" --out evals/baselines/python.json

# Build the Starlight site into site/dist, then copy rustdoc to dist/api.
docs-site:
    uv run python scripts/docs/build_site.py --starlight site
    cd site && npm ci && npm run build
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
    rm -rf site/dist/api && cp -R target/doc site/dist/api

# Measure Rust line coverage (needs cargo-llvm-cov and the llvm-tools-preview component); writes target/llvm-cov/lcov.info and prints a summary.
coverage:
    mkdir -p target/llvm-cov
    cargo llvm-cov nextest --workspace --locked --no-fail-fast --no-tests=pass --lcov --output-path target/llvm-cov/lcov.info
    cargo llvm-cov report --summary-only
