# Fuzzing

This directory holds the cargo-fuzz targets of the release-validation campaign, their seeds
and their budgets. Part 3 of
[docs/design/0003-release-validation.md](../docs/design/0003-release-validation.md) is the
spec. The crate is outside the root workspace and needs a nightly toolchain. CI pins the
nightly in `NIGHTLY` of `.github/workflows/rust-fuzz.yml`.

| Path | What it holds |
| --- | --- |
| `fuzz_targets/<target>.rs` | One libFuzzer target for each `[[bin]]` entry of `Cargo.toml`. |
| `src/` | The `slopvac_fuzz` library: setup that more than one target shares. |
| `seeds/<target>/` | Committed seed and regression inputs. `seeds/NOTICE` names the third-party files. |
| `budgets.toml` | Seconds for each target and profile. The workflow matrix comes from it. |
| `corpus/`, `artifacts/` | The working corpus and the crash, timeout and OOM inputs. Git ignores both. |

The crate-local fuzz directories `crates/frontmatter-spans/fuzz` and
`crates/slopvac-comments/fuzz` join the same matrix through `budgets.toml`. Their seeds also
live in `seeds/<target>/`, under the target id of `budgets.toml`.

## Run a target

```sh
cargo +nightly fuzz run lint_document -- -runs=1000
cargo +nightly fuzz run --fuzz-dir crates/slopvac-comments/fuzz extract -- -runs=1000
```

To run the workers as CI does, pass the command to the runner:

```sh
python3 scripts/ci/fuzz_workers.py --workers 4 --seconds 60 --grace 600 \
  --artifacts fuzz/artifacts/lint_document --logs fuzz/artifacts/lint_document/logs \
  -- cargo +nightly fuzz run lint_document fuzz/corpus/lint_document -- -timeout=10
```

To start from the seeds, copy them into the corpus first, as the workflow does:

```sh
mkdir -p fuzz/corpus/lint_document
cp fuzz/seeds/lint_document/* fuzz/corpus/lint_document/
```

Do not pass `fuzz/seeds/<target>` as the corpus directory, because libFuzzer writes new inputs
into the first corpus directory.

## Inputs of the engine targets

`lint_document` and `fix_document` read a form byte and then the document, through
`slopvac_fuzz::document::Case`. The byte, modulo the number of forms, picks how the engine
reads the text:

| Byte | Form |
| --- | --- |
| 0 | Markdown |
| 1 | MDX |
| 2 | HTML |
| 3 | Plain text, which the CLI reads as Markdown |
| 4 + n | The comments of the language at index n of `Language::all()`: 4 is Python, 5 JavaScript, 8 Rust, 9 Go |

A seed is that byte followed by the file. For example:

```sh
{ printf '\x04'; cat tests/golden/v3/inputs/formats/sample.py; } \
  > fuzz/seeds/lint_document/golden-formats-sample-py
```

The seed names end in `-md`, `-py` and so on, not in a file extension, so that file-type tools
do not read a seed as source.

## Inputs of the extract, terms, migrate and claims targets

The selector bytes come first. A seed is the bytes, then the file as it is, so the seed
names say where the file came from. The unit tests of `slopvac_fuzz` show that a seed of each
kind passes the first check of its target.

| Target | Input |
| --- | --- |
| `extract_reply` | The text form of a reply (`slopvac_fuzz::reply`): a header line `extractor kind number [budget]`, then one tab-separated `S` line for each segment and one `U` line for each skipped entry. `extractor` is `builtin`, and any other word is `plugin`. Nothing is dropped: a malformed header word or record becomes a field value that the reply carries, so `validate` sees it. The target compares `validate` with an oracle that holds the limits of `docs/contract/plugin-protocol.md` as literals, including the budget name and limit and the outcome variant. |
| `office_extract` | Byte 0 picks a format of `BinaryFormat::ALL` (modulo its length), byte 1 modulo 3 the mode. Mode 0: the rest is a container. Mode 1: the rest is `name NUL data NUL name NUL data`, which the target packs into a stored ZIP with correct checksums. The packer is `slopvac_fuzz::zipwrite`, which writes names that are not UTF-8 through the byte-name API of the `zip` crate, and raw records only for duplicate names and lying headers (`fuzz/src/zipwrite.rs`). The target sets no deadline: the unit tests move a clock past the 30-second deadline, and the libFuzzer timeout covers hangs. Mode 2: the rest is one XML part for `parse_xml`. |
| `diagram_extract` | Byte 0 modulo 8 picks the format (Mermaid, PlantUML, Excalidraw, draw.io, draw.io SVG, then the three PNG forms). The high nibble of byte 1 is the base offset divided by 16. A low two bits value other than 0 recomputes every PNG chunk checksum. The rest is the file. |
| `terms_import` | Byte 0 modulo 16: 0 loads a file in a per-input temporary directory, which the target removes when the input ends (byte 1 divided by 8, modulo 3, fills it to the 1 MiB cap, one byte over it, or not at all), 1 to 7 call `Blocklist::parse` (byte 1 modulo 5 picks toml, json, yml, yaml or an unknown suffix), 8 to 15 call `import::parse` (byte 1 modulo 3 picks Vale, cspell or codespell, and byte 1 divided by 3 the path). The rest is the text. |
| `migrate_inputs` | Byte 0 modulo 4: `migrate_config`, the same with `preserve_behavior`, `rewrite_directives`, or `rewrite_directives` with an empty rename table. The rest is the text. |
| `claims_compare` | The original text, a NUL byte, the revised text. With no NUL byte the two texts are equal. |

The office seeds named `crates-slopvac-office-tests-fixture-*` come from the builders of
`crates/slopvac-office/tests/fixture`. Seeds named `generated-*` come from the cap tests of
`slopvac_fuzz` or from a one-line generator named in the commit.

## Pins and unit tests

Each target checks, once per process on its first input, that the shipped constants it relies
on equal the literals of the contract (`slopvac_fuzz::pins`), so a changed shipped value fails
every run. The boundaries that a campaign cannot reach by chance are unit tests of the crate
(a 256 MiB input, a million segments, a clock past its deadline). The workflow runs them once
in its plan job, before any fuzz job: `cargo test --locked --manifest-path fuzz/Cargo.toml --lib` on the pinned toolchain.

## Add a target

1. Add `fuzz_targets/<target>.rs` and its `[[bin]]` entry to `Cargo.toml`, with
   `test = false`, `doc = false` and `bench = false`. Use `libfuzzer-sys` and derive
   `Arbitrary` for a structured input. Put setup that another target can reuse in `src/`.
   Return early on an input over its cap in `docs/contract/policies.md` section 1.9.
2. Add `seeds/<target>/` with a small set of files: dozens, not thousands, each under 16 KiB.
   Take them from `tests/golden/v3/inputs/`, `evals/corpus/` or the crate fixtures. Copy an
   `evals/corpus/` file only under a licence that `evals/NOTICE` lists, and add the file to
   `seeds/NOTICE`.
3. Add `[targets.<target>]` to `budgets.toml` with `dir`, the `nightly`, `round` and `final`
   seconds of the spec's budget table, and `timeout = 40` when the target extracts under the
   30-second deadline. Add `bin` when the binary name differs from the target id.
4. Update `tests/test_rust_fuzz_workflow.py` when the target is new to the campaign list.
   Run `uv run --locked --extra dev python -m pytest -q tests/test_rust_fuzz_workflow.py`.
5. Build the target and run a smoke run of 1,000 inputs. Then run `cargo clean` for the fuzz
   directory.

## Budgets and the matrix

`scripts/ci/fuzz_matrix.py` reads `budgets.toml` in the plan job of `rust-fuzz.yml` and emits
one matrix entry for each target with its seconds and timeout. The workflow inputs are:

- `profile`: `nightly` (the schedule), `round` or `final`.
- `workers`: the number of worker processes for each target under `nightly`, from 1 to 4.
  The default is 1.
- `seconds`: one value for every target under `nightly`, from 60 to 17,400.

A `round` or `final` run always takes the seconds of `budgets.toml` and 4 workers, and the
plan job refuses a `seconds` or `workers` input for it. A numeric input must be ASCII digits.
The 17,400-second cap is the 360-minute job limit, less 3,600 seconds for the setup and the
build and 600 seconds of grace.

`scripts/ci/fuzz_workers.py` runs the workers. Each is a separate libFuzzer process on the
shared corpus, with its own artifact prefix `artifacts/<target>/w<N>/` and its own log
`artifacts/<target>/logs/w<N>.log`. The job fails when a worker exits non-zero, when a
`crash-`, `timeout-`, `oom-` or `leak-` file exists under any prefix, or when a worker still
runs 600 seconds past its `-max_total_time`. The runner kills such a worker and names its log.
libFuzzer's `-fork` mode is not used, because its parent can exit 0 after a worker failed at
shutdown.

Every worker gets `-rss_limit_mb=2048 -malloc_limit_mb=2048` and the target's `-timeout`.
The upload step runs even after a failure and uploads every prefix and log. Each artifact
name carries the run attempt, so a rerun never replaces an earlier upload. Artifacts stay
for 90 days.

`budgets.toml` lists every campaign target, including those whose binary does not exist yet.
The plan job leaves such a target out of the matrix and names it in the job summary. The
`campaign` job then fails a `round` or `final` run, so a run with a missing target never
concludes with every job at `success`. A nightly run only notes the missing targets.

## Triage

| Kind | Reproduce | Minimise |
| --- | --- | --- |
| Crash | `cargo +nightly fuzz run <target> <artifact>` | `cargo +nightly fuzz tmin <target> <artifact>` |
| Hang | The same run with the same `-timeout` | `cargo +nightly fuzz tmin` with the same `-timeout` |
| OOM | The same run with `-rss_limit_mb=2048 -malloc_limit_mb=2048` | `cargo +nightly fuzz tmin` with the same limits |
| Wrong output | The target, which asserts the property | `cargo +nightly fuzz tmin` |

Download the artifact of the failing job from the workflow run, and reproduce it with the
command from the table. Deduplicate crashes by the top five frames in slopvac crates and by
the panic message with its numbers removed. Deduplicate hangs and OOMs by the stack that
libFuzzer prints. Rate each finding as P1 or P2 by the rules in the spec's "Triage" section.

Each fix lands with two additions:

1. A regression test in the crate that owns the bug. The test runs the minimised input
   through the public entry point that the target calls.
2. The minimised input as a file in `seeds/<target>/`, named after the bug, such as
   `regression-<bead-id>`.
