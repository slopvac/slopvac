# Vendored pcre2-sys with PCRE2 10.50

This directory is the crates.io crate `pcre2-sys` 0.2.10 (checksum
`18b9073c1a2549bd409bf4a32c94d903bb1a09bf845bc306ae148897fa0760a4`), with its bundled PCRE2
10.46 sources replaced by PCRE2 10.50 and one slopvac patch to PCRE2. The root `Cargo.toml` and `fuzz/Cargo.toml` select it
with `[patch.crates-io]`.

## Why

PCRE2 10.47 to 10.50 fix memory-safety bugs that an authored terms pattern reaches on 10.46
through compile, JIT compile and match. One is the `pcre2_callout_enumerate` over-read (10.47,
item 16). The others are GHSA-r9hj-j2rw-4q3m (10.49), GHSA-rfj8-xwmg-p66r,
GHSA-46fg-xrp3-pq67 and GHSA-x6q9-rrjj-fq64 (10.50). No `pcre2-sys` release on crates.io
vendors 10.47 or later.

The workspace sets `publish = false`; the only crate published to crates.io, `slopvac-plugin`,
does not link PCRE2. The wheels, release archives, Homebrew and `cargo install --git` all
build this repository, so all of them link PCRE2 10.50. The test
`the_linked_pcre2_is_the_vendored_10_50_or_later` in `slopvac-pcre2` fails a build that loses
the patch.

## Source

`upstream/` holds what `update-pcre2` copies from the release archive
`https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.50/pcre2-10.50.tar.gz`,
SHA-256 `6b82c13aec938cc8187e31d067277160ebd2262524c3ecd2dbf392511d623e4d`, with the patches in
`patches/` applied (see [Patches](#patches)). That digest equals the one GitHub lists for the
release asset. The archive's PGP signature was not checked.

## Changes from the crate

- `update-pcre2`: version 10.50, and the file list of PCRE2 10.50's library (`PCRE2_SOURCES`
  in its `CMakeLists.txt`). Version 10.47 and later add `pcre2_compile_cgroup.c` and
  `pcre2_match_next.c`, and rename the included sources `pcre2_jit_match.c`,
  `pcre2_jit_misc.c` and `pcre2_ucptables.c` to `*_inc.h`. It also copies `LICENCE.md`.
- `Cargo.toml`: the original manifest (`Cargo.toml.orig` of the crate), with version
  `0.2.10+pcre2.10.50` and `deprecated` allowed, as a path dependency's warnings are not capped.
- `update-pcre2` also applies the patches in `patches/` and stops when one does not apply.
- `build.rs` asks Cargo to rebuild when `upstream/` or `build.rs` changes. It printed only
  `rerun-if-env-changed`, so Cargo kept a stale build of an edited source. It also defines
  `SLOPVAC_SCAN_COUNTER` when the `slopvac-scan-counter` feature is on.
- `Cargo.toml` adds the `slopvac-scan-counter` feature. Only the `test-support` feature of
  `slopvac-pcre2` turns it on, so a release build has no counter.
- `src/` and the bindings are unchanged. The 10.50 `pcre2.h` keeps every function and layout
  that slopvac uses; `slopvac-pcre2` binds the callout block itself.

## Patches

- `0001-linear-caseless-start-search.patch` changes the two caseless memchr() searches
  in the start-of-match optimizations of `pcre2_match.c`: the search for the
  first code unit and the search for the required code unit. Each looked for one case over the
  rest of the subject and then for the other. PCRE2 keeps what they found for one
  `pcre2_match()` call only, so when one case was absent from the text every call read to the
  end of the subject. `Regex::find_all` makes a call per match, so a caseless scan of a large
  text cost time quadratic in its length. The patched searches look for both cases a chunk at
  a time, the chunk doubling from 16 bytes, and look for the second case only up to the first
  case's hit. A search then reads about as far as the nearer hit. The matches stay the same.
  The first code unit search still gives the earliest hit of either case. For the required
  code unit any hit of either case is enough, as the unit only has to be present. The JIT searches
  for both cases in one pass and is unchanged.
- The same patch adds the test seam `slopvac_pcre2_take_scan_count()`, compiled only with
  `SLOPVAC_SCAN_COUNTER`. It counts, per thread, the bytes that the start-of-match memchr()
  searches read. The test `start_scan` in `slopvac-pcre2` bounds that count by a multiple of
  the subject length, and checks the matches against `(*NO_START_OPT)`, which turns the
  searches off. The test fails when the patch is lost.

## Update

Run `./update-pcre2` after setting `version` and checking the file list against the new
release, remove its `tmp/` directory, and update the version and digest here. Re-check the
licence excerpts that `about.toml` checksums, and `crates/slopvac-pcre2/licenses/`.

## Licences

The crate is `MIT OR Unlicense` (`COPYING`, `LICENSE-MIT`, `UNLICENSE`). PCRE2 is
BSD-3-Clause WITH PCRE2-exception (`upstream/LICENCE.md`). sljit is BSD-2-Clause
(`upstream/deps/sljit/LICENSE`).
