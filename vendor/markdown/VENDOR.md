# Vendored markdown 1.0.0

This directory is the crates.io crate `markdown` 1.0.0 (wooorm/markdown-rs, git
`1506572f9b406431402928f3a8b3df0b4ae2d8f5`), unpacked from
`https://static.crates.io/crates/markdown/markdown-1.0.0.crate`, SHA-256
`a5cab8f2cadc416a82d2e783a1946388b31654d391d1c7d92cc1f03e295b1deb`. That digest equals the
checksum that `Cargo.lock` recorded for the crates.io release. The root `Cargo.toml` and
`fuzz/Cargo.toml` select it with `[patch.crates-io]`.

## Why

markdown 1.0.0 panics on small MDX inputs that the fuzz campaign found
(`fuzz/seeds/parse_document/rv-panic-*`). `slopvac-parse` contains those panics, but a
contained panic still fails the file with `lint-failed`. The upstream fixes are open pull
requests with no release, so this copy carries them until a release does.

The workspace sets `publish = false`; the only crate published to crates.io,
`slopvac-plugin`, does not depend on `markdown`. The wheels, release archives, Homebrew and
`cargo install --git` all build this repository, so all of them use this copy.

## Changes from the crate

Each change is its own commit in slopvac, applied to the files of the crate archive.

1. `src/util/character_reference.rs`: markdown-rs#265 by Christian Murphy
   (https://github.com/wooorm/markdown-rs/pull/265, head
   `e26c525bd713a2f90a17c7c15c5fef4c0033352e`), the `src/` part only. A character reference
   with no `;` at the end of an MDX JSX attribute value, such as `<a b="&a">`, read one byte
   past the value and panicked at line 196. The value now keeps the reference as written.

## Update

When a markdown-rs release carries every change above, drop the `[patch.crates-io]` entries
and this directory, bump `markdown`, and remove the matching entries from
`fuzz/src/known_panics.rs`.

## Licence

MIT (`license`), copyright Titus Wormer.
