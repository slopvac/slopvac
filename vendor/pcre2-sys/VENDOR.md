# Vendored pcre2-sys with PCRE2 10.50

This directory is the crates.io crate `pcre2-sys` 0.2.10 (checksum
`18b9073c1a2549bd409bf4a32c94d903bb1a09bf845bc306ae148897fa0760a4`), with its bundled PCRE2
10.46 sources replaced by PCRE2 10.50. The root `Cargo.toml` and `fuzz/Cargo.toml` select it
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
SHA-256 `6b82c13aec938cc8187e31d067277160ebd2262524c3ecd2dbf392511d623e4d`. That digest equals
the one GitHub lists for the release asset. The archive's PGP signature was not checked.

## Changes from the crate

- `update-pcre2`: version 10.50, and the file list of PCRE2 10.50's library (`PCRE2_SOURCES`
  in its `CMakeLists.txt`). Version 10.47 and later add `pcre2_compile_cgroup.c` and
  `pcre2_match_next.c`, and rename the included sources `pcre2_jit_match.c`,
  `pcre2_jit_misc.c` and `pcre2_ucptables.c` to `*_inc.h`. It also copies `LICENCE.md`.
- `Cargo.toml`: the original manifest (`Cargo.toml.orig` of the crate), with version
  `0.2.10+pcre2.10.50` and `deprecated` allowed, as a path dependency's warnings are not capped.
- `build.rs`, `src/` and the bindings are unchanged. The 10.50 `pcre2.h` keeps every function
  and layout that slopvac uses; `slopvac-pcre2` binds the callout block itself.

## Update

Run `./update-pcre2` after setting `version` and checking the file list against the new
release, remove its `tmp/` directory, and update the version and digest here. Re-check the
licence excerpts that `about.toml` checksums, and `crates/slopvac-pcre2/licenses/`.

## Licences

The crate is `MIT OR Unlicense` (`COPYING`, `LICENSE-MIT`, `UNLICENSE`). PCRE2 is
BSD-3-Clause WITH PCRE2-exception (`upstream/LICENCE.md`). sljit is BSD-2-Clause
(`upstream/deps/sljit/LICENSE`).
