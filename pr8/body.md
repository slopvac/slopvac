Bead: slopvac-8l4.21.6.10
Flag: none -- the change adds a lint scope, a test and documentation text, and moves no behavior or interface.

This pull request carries the fix for `slopvac-i3q2`: the `frontmatter-spans` row of `docs/engineering.md` now matches the code.

## Summary

The `user-text-literal` rule now covers `crates/*/src/**`, so a new crate needs no edit to the rule. The message-registry migration of the CLI is complete with this change, apart from the files that the ignore list names.

- **Rule:** `files` is `crates/*/src/**`, and every earlier ignore stays. The scan found 85 findings in files that the old list did not cover. Each of them is now either exempt or ignored under a bead.
- **Test:** `tests/test_user_text_literal_files.py` copies the real rule into a scratch tree and runs `ast-grep scan`. `ast-grep test` cannot check the `files` and `ignores` globs, because it runs on snippets. CI runs the test next to the no-hand-json checker tests.
- **Docs:** `docs/engineering.md` names each exemption instead of counting them, and the `frontmatter-spans` row says what the code does today. These six replacements are contract's text, applied byte for byte from its ruling by a script that checks each old text occurs once.

### Ignores

Permanent, each with a reason comment in the rule:

| Ignore | Reason |
|---|---|
| `crates/frontmatter-spans/**` | The `frontmatter-spans` exemption. |
| `crates/slopvac-messages-derive/**` | Text that only contributors see: compile errors of the derive macro. |
| `crates/slopvac/src/messages.rs` | Text that only contributors see: the lock audit that `check_lock` returns to the registry tests. |
| `crates/slopvac-schemas/src/main.rs` | Text that only contributors see: the output of the schema generator. |
| `crates/slopvac-context/src/reference.rs` | Generated reference prose, and the code that writes it. |
| `crates/slopvac-context/src/builtin/sentence.rs`, `crates/slopvac-context/src/declared.rs` | The `evidence` of a context tag. It is exempt while no output shows it. An output that shows it must take its text from the registry and must not show the matched text. |

Temporary, each removed by its bead:

| Ignore | Bead |
|---|---|
| `slopvac-context/src/genre.rs`, `cli.rs`, `schema.rs` | `slopvac-8l4.21.37` |
| `slopvac-rules/src/ext.rs`, `model.rs`, and `slopvac-pcre2/src/ffi.rs` | `slopvac-8l4.21.38` |
| `slopvac-packs/src/manifest.rs`, `error.rs`, `messages.rs` | `slopvac-8l4.9.75` |

### Contract's edits to `docs/engineering.md`

These are contract's replacements (a) to (f), taken from its ruling on this bead. Each old text occurred once before, and each new text occurs once after.

- (a) The registry bullet says "These exemptions apply" and no longer counts them.
- (b) Generated reference pages: the code that writes them is exempt too, such as `slopvac-context/src/reference.rs`.
- (c) Text that only contributors see, and the context tag `evidence`, with its condition.
- (d) The next bullet says "Apart from the exemptions above".
- (e) The review checklist points at the exemptions listed under Logging and output.
- (f) The `frontmatter-spans` row: a workspace crate that is also published to crates.io, with the move to the crates.io dependency as a target after `slopvac-8l4.13.29.1`.

## Checks

Ran on pace (x86_64) at `40ae315a07`, in a clean worktree with a fresh target. `git status --porcelain` was empty before and after.

| Check | Exit code |
|---|---|
| `markdownlint-cli2` | 0 (0 errors) |
| `cargo fmt --all --check` | 0 |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | 0 |
| `cargo nextest run --workspace --no-fail-fast` | 0 (8947 run, 8947 passed, 12 skipped) |
| `cargo test --doc --workspace --locked` | 0 |
| `cargo doc --workspace --no-deps --document-private-items --locked`, with `-D warnings` | 0 |
| `prek run --all-files` | 0 |
| `taplo fmt --check` | 0 |
| `ast-grep test` | 0 (3 of 3 pass) |
| `ast-grep scan` | 0, with no `user-text-literal` finding |
| `ast-grep scan --filter user-text-literal` | 0, with no output |
| Tests: `tests/test_user_text_literal_files.py` and `tests/test_no_hand_json_allow_list.py` | 0 |
| Prose gate: `slopvac lint --config slopvac.toml docs/engineering.md` | 0: 0 errors, 88 warnings (main: 88 warnings) |

The prose gate ran with `--config` on the root `slopvac.toml` (SHA-256 `46b11a1ab167233edd80c4f880f285eceeb23f737821a2b294eb279eec19f219`, equal in both worktrees). `docs/engineering.md` has SHA-256 `95424238c13c2861fdc379d91791b9c0befaedff2f843cd1ba22834ef6844bf4` here and `5ee2186220b25a0cb37d1d999790ec11bb91756a4bd7e3677e7979e317787017` on main. Both runs report 365 findings, 0 errors and 88 warnings, so the edits add no warning. The `frontmatter-spans` row keeps its long-sentence warning, which `slopvac-8l4.13.105` tracks.

### Test red and green

- Red, at the test-only commit `050fe7689b`: the three cases for `slopvac-comments`, `slopvac-fs` and a new crate fail with `AssertionError: assert [] == [...]`. The fourth case passes, and the run exits 1.
- Green, at the head: both pytest files pass, exit 0.

### Planted breaks

Each was applied with `git apply`, reverted with `git apply -R`, and left `git status --porcelain` empty.

| Break | Result |
|---|---|
| Remove the `slopvac-rules/src/ext.rs` ignore, at the head | `ast-grep scan` exits 1 with 3 errors, all in `ext.rs` (lines 34, 93 and 99). |
| Revert `files` to the old per-file list, at `b4f4a14e18` (the `files` list has not changed since) | The three coverage cases fail with `AssertionError`, exit 1. |
