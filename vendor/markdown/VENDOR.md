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

The archive's `Cargo.lock` is left out: Cargo ignores the lockfile of a dependency, and the
supply-chain scan would report advisories for versions that no build resolves.

1. `src/util/character_reference.rs`: markdown-rs#265 by Christian Murphy
   (<https://github.com/wooorm/markdown-rs/pull/265>, head
   `e26c525bd713a2f90a17c7c15c5fef4c0033352e`), the `src/` part only. A character reference
   with no `;` at the end of an MDX JSX attribute value, such as `<a b="&a">`, read one byte
   past the value and panicked at line 196. The value now keeps the reference as written.
2. `src/construct/heading_setext.rs`: markdown-rs#287 by Hakan Serce
   (<https://github.com/wooorm/markdown-rs/pull/287>, head
   `132758fbc70030592054b2e57d19ed05765d6b49`), the `src/` part only. A setext underline
   that follows no paragraph moves into the paragraph after it. When that paragraph had an
   underline of its own, the heading started at an event the move had removed, so the
   events did not nest. `to_mdast` then panicked at lines 193 ("Cannot push to
   non-parent"), 1817 and 1819 (`mismatched (non-jsx)`) and at the `debug_assert_eq!` of
   line 160.
3. `src/to_mdast.rs` and `src/tokenizer.rs`: markdown-rs#219 by Yuzhong Zhang
   (<https://github.com/wooorm/markdown-rs/pull/219>, head
   `a1129c332d8a45d76104973f6aedd9aaaa72b87f`), the `src/` part only; both files equal the
   head's. An MDX JSX tag left open in setext heading text, such as `<>\t -\n --` or
   `Hi <>\n======`, is still the tail when the underline sequence exits, and
   `on_exit_heading_setext_underline_sequence` hit `unreachable!("expected heading on
   stack")` at line 1277. It now walks up the stack to the heading and sets its depth. The
   exit of the heading then reports the unclosed tag as an MDX error. The `tokenizer.rs`
   part only turns a `debug_assert!` into `debug_assert_eq!`. It replaces slopvac's own
   fix, which skipped the depth when the tail was not the heading.
4. `src/construct/partial_whitespace.rs`: markdown-rs#207 by Christian Murphy
   (<https://github.com/wooorm/markdown-rs/pull/207>, fix commit
   `d2efc4814ce8b5ca2c5571a7f7a506f85075a58d`), the `src/` part only. The whitespace resolver for text trimmed a
   space or tab before a line ending in a link title, a reference label or a destination,
   such as `[x](/x "> \n")`. The subtokenizer then panicked at `subtokenize.rs:149`
   ("expected link"). That whitespace is now kept, as
   CommonMark reads it. It also covers the inputs of markdown-rs#209 and #211.
   The change also reaches inputs that did not panic: a definition title or label with a space
   or tab before a line ending, such as `[a]: b "c \nd"`, now keeps it (the title was
   `"c\nd"`, and is now `"c \nd"`). slopvac reads neither field.

## Update

When a markdown-rs release carries every change above, drop the `[patch.crates-io]` entries
and this directory, bump `markdown`, and remove the matching entries from
`fuzz/src/known_panics.rs`.

## Licence

MIT (`license`), copyright Titus Wormer.
