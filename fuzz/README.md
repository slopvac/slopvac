# Fuzzing

This directory holds the cargo-fuzz targets of the release-validation campaign, their seeds
and their budgets. Part 3 of
[docs/design/0003-release-validation.md](../docs/design/0003-release-validation.md) is the
spec. The crate is outside the root workspace and needs a nightly toolchain. CI pins the
nightly in `NIGHTLY` of `.github/workflows/rust-fuzz.yml`.

| Path | What it holds |
| --- | --- |
| `fuzz_targets/<target>.rs` | One libFuzzer target for each `[[bin]]` entry of `Cargo.toml`. |
| `src/` | The `slopvac_fuzz` library: setup that more than one target shares. Its unit tests run with `cargo test --manifest-path fuzz/Cargo.toml --lib`. |
| `fixtures/` | Signed test files that a target embeds: the empty revocation list of `plugin_index`, signed by the test key. |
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

## Inputs of the language-server targets

Both targets serve `slopvac_lsp::Server` over `lsp_server::Connection::memory` with the shipped
core rules, through `slopvac_fuzz::lsp::run_case`. They assert no panic, the exit status, one
response for each request, the exact error of an unknown method or bad parameters, and
diagnostics that follow the open and closed documents. The oracle checks each reply by the
phase of the session: before `initialize`, during the handshake, once initialized and after
`shutdown`. A worker panic is a crash in every session, and a `shutdown` that no `exit`
follows must end in `lsp-protocol-error` and no other error. The module doc of `src/lsp.rs`
lists the properties.

`lsp_wire` reads the bytes that `slopvac lsp` reads on standard input: `Content-Length`
frames of JSON-RPC. `slopvac_lsp::frame::read_message` decodes them while a counting global
allocator (`LargestAlloc` in `src/lsp_wire.rs`, wrapping `std::alloc::System`) records the
largest single allocation of each read. The target asserts that it is at most the 64 MiB
document cap plus 64 KiB of slack, whatever way the reader allocates. The allocator needs one
`unsafe impl`, a departure that `docs/engineering.md` lists. The reader refuses a claim over
`MAX_FRAME_BYTES` as `FrameError::TooLarge` before any allocation of its size, and the test
`a_claim_over_the_cap_does_not_allocate_its_size` asserts that. `src/lsp.rs` pins the cap as a
literal and checks it against `slopvac_fs::MAX_DOCUMENT_BYTES` and
`slopvac_lsp::frame::MAX_FRAME_BYTES` on the first input. The target then serves the decoded messages, with a
handshake in front when the first is not `initialize`. A seed names a document
`file:///fuzz-root/<name>`. The case swaps the root for its own temporary directory.

`lsp_session` reads a flag byte and then operations, as `src/lsp_script.rs` documents: open,
change, close and save a document, code action, hover, config reload, any method with any
JSON parameters, `shutdown` and `exit`. The flag byte picks the position encodings that the
client offers, whether it can register watchers, and whether the handshake is missing or
broken. Each document operand picks one of eight names, so a later message always meets the
document an earlier one opened. That encoding builds the seeds in `seeds/lsp_session/`. A seed name that starts with `j09-` follows a session of
`docs/journeys/J09-lsp/`; `generated-` names are small hand-built sessions.

The server reaches only the case directory. The harness builds the server from the core
rules and explicit settings and sets no environment variable, because the server path reads
none of `HOME`, the XDG variables or the cache variables (`harness` in `src/lsp.rs` cites
each read). Each case directory lies in a private temporary directory under `$TMPDIR` (set
`TMPDIR` to a path of letters, digits and `/._-`). Every `uri` and `path` value must name the case directory, or one of the eight document names,
or `slopvac.toml` in it. The harness skips an input with any other value before the server reads it.
No document name ends in `.rst`, the one kind that starts an external converter. The harness
lints with `EngineLinter`, so it never loads a config or a plugin.

The `lsp_wire` seeds carry CRLF line ends, so `.gitattributes` marks them `-text` and allows
`cr-at-eol`.

### Pipe check of the installed binary

Each round pipes the minimised `lsp_wire` corpus into the binary of the wheel under test,
which is the reader that ships:

```sh
cargo +nightly fuzz cmin lsp_wire
python3 scripts/ci/lsp_pipe_check.py --binary "$(command -v slopvac)" \
  --corpus fuzz/corpus/lsp_wire --timeout 10 --json lsp-pipe-failures.jsonl
```

For each regular file the script runs `slopvac lsp` with the file on standard input, in a
fresh case directory that is its working directory and holds its `HOME` and XDG paths, with
`SLOPVAC_OFFLINE=1`. The bytes of the input reach the binary unchanged, and the binary
canonicalises document paths and discovers host configuration, so a corpus input could make
it read host files. The sandbox contains that.

`--sandbox` takes `bwrap` (the default) or `none`. With `bwrap`, each input runs as:

```sh
bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --tmpfs "$REAL_HOME" \
  --ro-bind "$BINARY" "$BINARY" --bind "$CASE" "$CASE" \
  --unshare-net --unshare-pid --die-with-parent --chdir "$CASE" -- "$BINARY" lsp
```

The script confirms that the binary can start **once per run**, not per case. An exit status
cannot show that. When `execvp` fails in the sandboxed child, `bwrap` reports it as exit 1
(`die_with_error` in `bubblewrap.c`, then `exit(1)`), which the contract accepts. glibc's
`execvp` also runs a file without a valid header through `/bin/sh`, so an empty file "passes"
with exit 0.

Every case runs the same binary in the same sandbox. Before any input, the script therefore runs
`"$BINARY" --version` under the identical command (the same mounts, environment and
case-directory layout, in a scratch case). It requires exit 0 and a line that starts with the
word `slopvac` and a space. Otherwise it exits 2 with `the binary did not start in the sandbox`,
the exit status and the first bytes of standard error, and runs no input. With `--sandbox none`
the same probe runs without `bwrap`, and a spawn error (a missing execute bit, for example)
exits 2 the same way.

The host is read-only, `/tmp` and the real home directory are empty, and only the case
directory is writable. The binary is bound back because it may live under the hidden home
directory. The result is the sandbox of the campaign
(`docs/design/0003-release-validation.md`, the `cli_args` paragraph). The script builds one
sandbox in that probe. If `bwrap` is missing or cannot create a user namespace, the script exits 2 and
names the cause, and it never falls back to an unsandboxed run. `--sandbox none` runs the
binary as it is, prints a warning on standard error and exists for the stub tests on macOS.

A run result is a signal or an exit code. A signal is a negative status, or `128 + n` under
`bwrap`; it always fails the input, and it takes priority over a `panicked at` line in standard
error. `--ok-exit-codes` refuses any value of 126 or more (a usage error, exit 2), because
those statuses belong to launch failures and signals, so no override can accept a segfault.

An input fails on a signal, on an exit status outside `--ok-exit-codes` (0, 1 and 2 by default,
as `docs/contract/policies.md` states for the `lsp` command), on a run past the timeout, or on
`panicked at` in standard error. On a timeout the script kills that process and its process
group, drains the pipes for at most five seconds and then closes them itself. A descendant that
left the group therefore cannot stall it. The exit status is 1 when any input failed, 2 when the
script could not run, and 0 otherwise. The `lsp_wire` job of `rust-fuzz.yml` runs
`cargo fuzz cmin` after the fuzz step and uploads the minimised corpus as the artifact
`fuzz-corpus-lsp_wire-attempt-<run attempt>`, kept for 90 days. Download it for the round's
pipe check. No workflow step runs the check itself.

## Inputs of the config, pack, lock, index, trust and plugin targets

These six targets sit on the untrusted-input boundaries of the plugin and config loaders. Each
asserts that no input panics, and each asserts the cap that the spec names for its boundary.
Seeds are plain files, named after their source. `conformance-` is for
`schemas/v3/conformance/`, `crates-` and `fixtures-` for crate tests and fixtures, and `perf-`
for `scripts/perf/fixtures/`. `generated-` is for a file that a script wrote to sit on a cap.

`pack_load`, `plugin_index` and `config_extends` take more than one file in one input, through
`slopvac_fuzz::bundle::Bundle`. A record is a file name, the byte `0x1F` and the content, and the
byte `0x1E` ends it. A seed is built with `printf` and `cat`:

```sh
{ printf 'slopvac.toml\037'; cat a.toml; printf '\036a.toml\037'; cat b.toml; } > seed
```

| Target | Entry points | Input |
| --- | --- | --- |
| `config_extends` | `slopvac_config::load` | One fill byte, then a bundle. The first file is the project's `slopvac.toml` whatever its name, and the other files sit beside it. The fill byte modulo 16 picks the padding. 0 pads the project config to exactly 1 MiB, and 1 to one byte over. 2 pads the first nine other files that the loader reaches to one byte over. 3 pads the project config and the first eight other reached files to exactly 1 MiB, and 4 to 15 leave the files as written. Nine is `slopvac_fuzz::extends::pad_limit()`: the extends budget (8 MiB) in files of 1 MiB, plus one. The reached files are the ones the loader enters through `extends`, depth first and in order, each once. The walk pads a file when it enters it and reads that file's `extends` entries from the padded bytes. A padding that changes a parse (a bare trailing CR) therefore changes the edges the walk follows exactly as it changes the loader's. A file that nothing extends is never padded, so the padding cannot hide a refusal. The walk runs only for fills 2 and 3. It stops when the nine slots are spent, goes no deeper than the loader's extends depth (`budget::EXTENDS_DEPTH`), and skips a pack reference, a missing file and a file already entered. Fills 0 and 1 read no file but the project config. The limit keeps an input near 9 MiB; padding all 179 files of a large bundle moved about 180 MiB per input and ran past `-timeout=10`. The oracle and the escape guard read the final bytes. The padding is a TOML comment. |
| `pack_load` | `LoadedPack::load` over a `MemorySource`, once for each of `Source::Pack`, `Source::Plugin` and `Source::Core`, and `Manifest::parse` | A bundle of the pack files. `slopvac-plugin.toml` is the manifest. |
| `lockfile` | `Lockfile::parse` | One fill byte, then the lock text. The byte modulo 16 picks: 0 fills with spaces to exactly 1 MiB, 1 to one byte over, and 2 to 15 leave the text as it is. The 1 MiB is a literal of `slopvac_fuzz::contract` (`docs/contract/policies.md:224`), not the constant of the parser. A text over it must give exactly the `larger than 1048576 bytes` error. A text at or under it must not, and a text that parses without the fill parses to the same lock with it. |
| `plugin_index` | `Index::parse` and `index::verify_index` | A bundle. `document` is the index and takes the fill of a first byte as in `lockfile`, with a 32 MiB cap. `manifest` is an OCI manifest as JSON, and `statement` and `minisig` are the signed statement and its signature. `verify_index` runs with the first test key of `crates/slopvac-plugins/tests/it/signed_fixture/mod.rs` and with the compiled key, under no floor, a low floor and a high floor. It also runs with a signed empty revocation list (`fixtures/`), without which it stops before the signature. |
| `trust_store` | `trust::parse_store` | One fill byte, as in `lockfile` with an 8 MiB cap, then the `trust.json` bytes. |
| `plugin_frame` | `frame::read_frame`, `strict::parse`, `host::check_envelope` and `hooks::parse_*` | One parser byte, then the parser's input. See below. |

`config_extends` writes the files into a private directory below `$TMPDIR`, loads the first
file, and removes the files. The directory must be case-sensitive: the target probes it at
startup, before the first input (in the `init` hook, so that libFuzzer sees a plain exit 2 and
writes no `crash-*` artifact), and exits with a message otherwise.

`fuzz/check_case_folding.sh` runs the built target on a case-insensitive scratch volume and
checks exactly that, because the oracle matches names exactly and a folding volume (the macOS
default) makes the loader open `a.toml` for an entry `A.toml`. Set `TMPDIR` to a case-sensitive
scratch directory; Linux tmpfs or ext4 is the supported one. APFS also folds Unicode
normalization, which this check does not detect, so the target writes ASCII file names only.

The config contract lets an `extends` entry name a path above the project
(`docs/contract/config.md`, section 2.1 and line 139), so `load` may follow it. The harness
never reads a host file, and it asserts no refusal.

Before it writes anything, it skips an input in which any file has an `extends` entry that is
absolute or starts with `~`. It also skips an entry that leaves the project directory once `.`
and `..` are resolved lexically against the directory of the file that names it. A pack
reference (`<plugin>:<name>`) stays. The check runs on the final bytes of every file, after the
fill and after the first file is renamed to `slopvac.toml`. The fill can turn a file that does
not parse into one that does: a file that ends in a bare CR parses once a newline follows it.
`slopvac-config` expands no `~` or variable (`crates/slopvac-config/src/load.rs:942` to `:946`).
The check is `slopvac_fuzz::extends`.

For the files that hold nothing but `schema_version` and `extends`, the target counts the
graph as the loader does (`slopvac_fuzz::budget`, with the limits of
`docs/contract/policies.md:211` and `:230` to `:233` as literals) and asserts the refusal. A
cycle is refused and never followed. Each limit counts as follows:

- 32 levels below the project config.
- 256 extended files, each application of a file counted, the project config left out.
- 8 MiB read: the project config and each reachable file once.
- 64 MiB applied: each extended file once for each application.

A graph that crosses one of these four gives `config-budget-exceeded`. A graph that crosses
none, with a file over 1 MiB, gives `config-too-large`, and a graph that crosses none loads. The
unit tests of `budget.rs` build each of the four graphs on its own and run the real loader. The first refusal of the loader's depth-first walk decides a graph that has an invalid file and a cycle. An invalid child met before the back-edge hides the cycle, and the target then asserts only a refusal. A file is invalid when it does not parse or when `slopvac_config::validate_config` reports a diagnostic, the check that the loader runs on a whole file before it walks the file's `extends` (`load.rs:508-524`). The target asserts that the load is refused for such a file. It asserts nothing about a valid file that holds more than `schema_version` and `extends`. The applied-bytes cap has its own pair: 63 applications of one 1 MiB file, with the small files that extend it padded to exactly 64 MiB, load, and one byte more is `config-budget-exceeded`.

On its first input each of `config_extends`, `lockfile`, `plugin_frame` and `trust_store` checks that the limits of the shipped crates equal the literals that the target pins. The pinned literals are the config limits, the 1 MiB lockfile, the 16 MiB frame and the 8 MiB trust store, so a changed default fails every campaign run.

The `plugin_index` seeds `crates-plugins-signed-fixture-primary-*` are signed with the first
test key. The stages of `verify_index` after the signature run on them: the rollback floor, the
version form, the document against its layer, and the document. A fuzzed body cannot pass the
signature, because the statement binds the manifest, and the manifest binds the document by
digest, and a fuzzer cannot sign. A mutation of a signed part therefore stops at the signature
or at the digest of the document layer. The campaign covers the stages after the signature
through the seeds as they are and through the three floors, and it covers `Index::parse` on
fuzzed documents directly. It does not cover `verify_index` on a fuzzed document that matches a
signed layer. The gap is a departure from the spec's goal of full stage coverage, and the seeds
keep the stages alive in the corpus. The seeds `crates-plugins-signed-fixture-secondary-*` are
signed by the second key, to reach the refusal of a key that the index does not trust.

The parser byte of `plugin_frame`, modulo 14, picks the entry point:

| Byte | Entry point and input |
| --- | --- |
| 0, 12, 13 | `read_frame` over the rest, until the stream ends or a frame is refused. Each body that it returns reads back from its own frame. |
| 1 | A header with a `Content-Length` of 16 MiB, plus the byte divided by 14, modulo 3. The 16 MiB is a literal of `slopvac_fuzz::contract` (`docs/contract/plugin-protocol.md:45`). The cap itself ends in `stream ended inside a body`. Each size over it gives the framing error `body of N bytes exceeds the limit of 16777216`, and a reader that counts what it hands out must show that no body byte was read. |
| 2 | `strict::parse` over the rest. |
| 3 | `check_envelope` on the strict value of the rest. The `fuzzing` feature of `slopvac-plugins` exports it, because it is crate-private. |
| 4 to 11 | `parse_error_object`, `parse_tags`, `parse_segments`, `parse_score`, `parse_edits`, `parse_rendered`, `parse_completions` and `parse_recipe` on the strict value of the rest. `slopvac_fuzz::frame::side_inputs` derives the text, the findings and the sent ids from that value. The byte divided by 14, modulo 3, picks the sent ids of `parse_completions`. 0 sends the `item` ids of the entries exactly (the field that `parse_completions` matches), which lets a valid reply reach the payload decoders. 1 sends them without the last id, and 2 with one more, `unsent-<n>` for the smallest `n` that no entry has. The last two must be refused. `parse_edits` also has its result checked: each edit lies inside its finding and the text, and no two overlap. |

## Inputs of the extract, terms, migrate and claims targets

The selector bytes come first. A seed is the bytes, then the file as it is, so the seed
names say where the file came from. The unit tests of `slopvac_fuzz` show that a seed of each
kind passes the first check of its target.

| Target | Input |
| --- | --- |
| `extract_reply` | The text form of a reply (`slopvac_fuzz::reply`): a header line `extractor kind number [budget]`, then one tab-separated `S` line for each segment and one `U` line for each skipped entry. `extractor` is `builtin`, and any other word is `plugin`. Nothing is dropped: a malformed header word or record becomes a field value that the reply carries, so `validate` sees it. The target compares `validate` with an oracle that holds the limits of `docs/contract/plugin-protocol.md` as literals, including the budget name and limit and the outcome variant. |
| `office_extract` | Byte 0 picks a format of `BinaryFormat::ALL` (modulo its length), byte 1 modulo 3 the mode. Mode 0: the rest is a container. Mode 1: the rest is `name NUL data NUL name NUL data`, which the target packs into a stored ZIP with correct checksums. The packer is `slopvac_fuzz::zipwrite`, which writes names that are not UTF-8 through the byte-name API of the `zip` crate, and raw records only for duplicate names and lying headers (`fuzz/src/zipwrite.rs`). The target sets no deadline: the unit tests move a clock past the 30-second deadline, and the libFuzzer timeout covers hangs. Mode 2: the rest is one XML part for `parse_xml`. |
| `diagram_extract` | Byte 0 modulo 8 picks the format (Mermaid, PlantUML, Excalidraw, draw.io, draw.io SVG, then the three PNG forms). The high nibble of byte 1 is the base offset divided by 16. A low two bits value other than 0 recomputes every PNG chunk checksum. The rest is the file. |
| `terms_import` | Byte 0 modulo 16: 0 loads a file in a per-input temporary directory, which the target removes when the input ends (byte 1 divided by 8, modulo 3, fills it to the 1 MiB cap, one byte over it, or not at all), 1 to 7 call `Blocklist::parse` (byte 1 modulo 5 picks `toml`, `json`, `yml`, `yaml` or an unknown suffix), 8 to 15 call `import::parse` (byte 1 modulo 3 picks Vale, cspell or codespell, and byte 1 divided by 3 the path). The rest is the text. |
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
