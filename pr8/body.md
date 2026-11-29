Bead: slopvac-8l4.21.6.10
Flag: none -- the change adds a lint scope, a test and documentation text, and moves no behavior or interface.

This pull request carries the fix for `slopvac-i3q2`: the `frontmatter-spans` row of `docs/engineering.md` now matches the code.

## Summary

The `user-text-literal` rule now covers `crates/*/src/**`, so a new crate needs no edit to the rule. The rule now covers every crate, apart from the files that the ignore list names.

- **Rule:** `files` is `crates/*/src/**`, and every earlier ignore stays. The scan found 85 findings in files that the old list did not cover. Each of them is now either exempt or ignored under a bead.
- **Test:** `tests/test_user_text_literal_files.py` copies the real rule into a scratch tree and runs `ast-grep scan`. `ast-grep test` cannot check the `files` and `ignores` globs, because it runs on snippets. Boundary cases plant a literal in each ignored file and in a sibling file of the same crate, so widening an exact-file ignore to a directory fails a test. Near-name controls cover the two crate-wide ignores: `slopvac-messages` next to `slopvac-messages-derive`, and `frontmatter-spans-extra` next to `frontmatter-spans`. CI runs the test next to the checker tests for the JSON rule, and `.github/ci-paths.yml` selects that job when the test changes.
- The rule test file `ast-grep/tests/user-text-literal-test.yml` has invalid cases for evidence-shaped literals, among them the shape of the `Evidence` in `slopvac-styles`, so a later exemption by field name fails a test.
- **Docs:** `docs/engineering.md` names each exemption instead of counting them, and the `frontmatter-spans` row says what the code does. These six replacements are contract's text, applied byte for byte from its ruling by a script that checks each old text occurs once.

### Ignores

The rule has no exemption for the evidence of a context tag. This pull request takes the simple path and ignores the two context files that build that evidence as whole files. These points apply:

- Exact scoping needs the evidence value of a `Tag { ... }` struct expression inside `crates/slopvac-context/**`. The ast-grep rule language has no path matcher, because `files` and `ignores` apply to a whole rule. A rule that exempts by field name also exempts other types with an `evidence` field, such as the `Evidence` struct in `slopvac-styles`.
- `declared.rs` and `builtin/sentence.rs` are temporary exact-file ignores under `slopvac-8l4.21.37`, and the bead scopes the exemption to the evidence value. Each comment in the rule says the file builds the evidence of context tags and names the gap.
- Residual risk: two files, one owner bead (`slopvac-8l4.21.37`, P2), and no automated check until that bead lands. Until then, nothing stops new user text from entering either file.
- An earlier round of this branch had a test guard on the two files, and a later commit removes it. A syntactic match cannot prove that a literal becomes tag evidence. Review found two planted cases that passed the guard at the pinned lines and with full ranges. At `builtin/sentence.rs:86`, the guard read a return from a nested async block as a return from the tag closure. At `declared.rs:88`, it accepted a local, unrelated struct named `Tag` whose text the code printed.
- The boundary cases keep a sibling control for each of the two files: a literal in a new module next to the file is flagged.
- A literal in an `evidence:` initializer shaped like the one in `slopvac-styles/src/detect.rs` is flagged, in an `ast-grep test` case and in a test at a `crates/slopvac-styles/src` path. This case is a structural control: `Suggestion::describe` reads only the `file` and `line` of that `Evidence`, not its `text`.
- The reviewer hint at `declared.rs:97` is a plain string literal in a `match` arm. The rule matches message calls (`format!`, `write!`, `println!`, `CliError` and the clap text methods), so it skips that literal with or without a file ignore. The hint is user-facing, and `slopvac-8l4.21.37` moves it onto the catalog.

Permanent ignores, each with a reason comment in the rule:

| Ignore | Reason |
|---|---|
| `crates/frontmatter-spans/**` | The `frontmatter-spans` exemption. |
| `crates/slopvac-messages-derive/**` | Text that only contributors see: compile errors of the derive macro. |
| `crates/slopvac/src/messages.rs` | Text that only contributors see: the lock audit that `check_lock` returns to the registry tests. |
| `crates/slopvac-schemas/src/main.rs` | Text that only contributors see: the output of the schema generator. |
| `crates/slopvac-context/src/reference.rs` | Generated reference prose, and the code that writes it. |

Temporary, each removed by its bead:

| Ignore | Bead |
|---|---|
| `slopvac-context/src/declared.rs`, `builtin/sentence.rs`, `genre.rs`, `cli.rs`, `schema.rs` | `slopvac-8l4.21.37` |
| `slopvac-rules/src/ext.rs`, `model.rs`, and `slopvac-pcre2/src/ffi.rs` | `slopvac-8l4.21.38` |
| `slopvac-packs/src/manifest.rs`, `error.rs`, `messages.rs` | `slopvac-8l4.9.75` |

### Contract's edits to `docs/engineering.md`

Contract's replacements (a) to (f) come from its ruling on this bead. Each old text occurred once before, and each new text occurs once after.

- (a) The registry bullet says "These exemptions apply" and no longer counts them.
- (b) Generated reference pages: the code that writes them is exempt too, such as `slopvac-context/src/reference.rs`.
- (c) Text that only contributors see, and the context tag `evidence`, with its condition.
- (d) The next bullet says "Apart from the exemptions above".
- (e) The review checklist points at the exemptions listed under Logging and output.
- (f) The `frontmatter-spans` row: a workspace crate that is also published to crates.io, with the move to the crates.io dependency as a target after `slopvac-8l4.13.29.1`.

## Checks

The branch for review is `8l4.21/8l4.21.6.10-ast-grep-widen-v4`, head `71b6d1122a`. It carries the history of `8l4.21/8l4.21.6.10-ast-grep-widen-v3` with reworded commit messages. Every commit has the same tree as its counterpart there, so `git diff a301a2a4ac 71b6d1122a` is empty. The checks below ran on pace (x86_64) at the `-v3` head `a301a2a4ac`, in a clean worktree with a fresh target. `git status --porcelain` was empty before and after.

| `-v3` commit | `-v4` commit | Tree | Parents |
|---|---|---|---|
| `2c9b873292` | `2c9b873292` | `a023399015` | 1 |
| `9ccb7566a3` | `9ccb7566a3` | `5ce50b5ad4` | 1 |
| `5c1d9195d8` | `5c1d9195d8` | `3764f0be5b` | 1 |
| `4f12cacc08` | `4f12cacc08` | `6766e243f8` | 1 |
| `13ca6314c3` | `13ca6314c3` | `d1ec3e993d` | 2 |
| `a89db4e25e` | `73b55dff23` | `4cf3ac1485` | 1 |
| `4fc5274161` | `0bf5f9162e` | `1393e1226a` | 1 |
| `e601ceb82c` | `b6705b3482` | `0b32fc5c27` | 1 |
| `36eede2161` | `6871b59d98` | `09330fa45a` | 1 |
| `abc81c1732` | `a9626d902b` | `b337e4c8c9` | 1 |
| `b2bc82d6e9` | `acee736d29` | `41e8808aa4` | 2 |
| `90343a7b09` | `1f41ad902a` | `e7a1d6e8a7` | 1 |
| `bde59755a8` | `b09444ba08` | `a8c7df2a84` | 1 |
| `cf9fa1f75c` | `cc3be24ae9` | `df09f602fe` | 2 |
| `1402ec8c05` | `32c0a2ff6a` | `37acd04d6d` | 1 |
| `c662ba6bb4` | `e0450d837b` | `6eaf0301b4` | 1 |
| `a301a2a4ac` | `71b6d1122a` | `65832c0fcb` | 1 |

Some reds and one break ran at earlier commits with the same trees:

| `-v4` commit | Where the check ran |
|---|---|
| `2c9b873292` | `050fe7689b` |
| `9ccb7566a3` | `b4f4a14e18` |
| `acee736d29` | `f318629f8a` |

The chain log is `pr8-chain10-a301a2a4`.

| Check | Exit code |
|---|---|
| `markdownlint-cli2` | 0 (0 errors) |
| `cargo fmt --all --check` | 0 |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | 0 |
| `cargo nextest run --workspace --no-fail-fast` | 0 (9038 run, 9038 passed, 12 skipped) |
| `cargo test --doc --workspace --locked` | 0 |
| `cargo doc --workspace --no-deps --document-private-items --locked`, with `-D warnings` | 0 |
| `prek run --all-files` | 0 |
| `taplo fmt --check` | 0 |
| `ast-grep test` | 0 (3 of 3 pass, 69 `user-text-literal` cases) |
| `ast-grep scan` | 0, with no `user-text-literal` finding |
| `ast-grep scan --filter user-text-literal` | 0, with no output |
| Tests: `tests/test_user_text_literal_files.py`, `tests/test_no_hand_json_allow_list.py` and `tests/test_ci_routing.py`, with `-o addopts= -q -rsx` | 0 (476 passed) |
| Root `pytest`, with `-o addopts= -q -rsx` | 0 (8375 passed, 254 skipped, 2 xfailed) |
| Prose gate: `slopvac lint --config slopvac.toml docs/engineering.md` | 0: 0 errors, 93 warnings (main `9c66526a19`: 93 warnings) |

Of the root `pytest` skips, 238 come from `tests/contract/test_rule_conversion.py`, because the Python bindings for PCRE2 are not installed on pace.

The head contains main `9c66526a19`, so a merge against main needs no new tree. A `git merge-tree --write-tree` of the head against main gives tree `65832c0fcb`, the tree of the head, with no conflict. Against `1ace042465`, the head of the open branch `cli/8l4.9.100-prb-synced-k2`, it gives tree `bb5948fd17` with no conflict. In `git archive` copies of both merged trees, `ast-grep scan` exits 0 and `ast-grep test` exits 0 (3 of 3 pass, 69 `user-text-literal` cases), with ast-grep 0.51.3 on macOS. A merge-tree against the head `3f9f234c2e` of the open branch `feat/report-unattended-rc`, which also edits `docs/engineering.md`, gives no conflict.

The prose gate ran with `--config` on the root `slopvac.toml` (SHA-256 `46b11a1ab167233edd80c4f880f285eceeb23f737821a2b294eb279eec19f219`, equal in both worktrees). `docs/engineering.md` has SHA-256 `9aec01d3008c743b3a87ce507ebd8c203248e476d28c5a96f225624a06810861` here and `1375ca780d816889d0c427db7e0818c8f9aca0e75178bea38115d19fedda011d` on main. Both runs report 387 findings, 0 errors and 93 warnings, so the edits add no warning. The `frontmatter-spans` row keeps its long-sentence warning, which `slopvac-8l4.13.105` tracks.

### Test red and green

- Red, at the first test-only commit `2c9b873292`: the three cases for `slopvac-comments`, `slopvac-fs` and a new crate fail with `AssertionError: assert [] == [...]`. The fourth case passes, and the run exits 1.
- Red for the evidence files and the `slopvac-styles` shape, at `f318629f8a` with the earlier rule (log `pr8-red3-f318629f`). Two exact-file cases fail with `AssertionError` because `declared.rs` and `sentence.rs` are not ignored yet. The `slopvac-styles` case fails with `assert [] == [...]`, because the `evidence:` exemption hides the literal. `ast-grep test` reports 3 `Missing` cases. That run also had three guard cases, which this branch no longer has.
- The near-name and report-fields controls pass against the earlier rule, as controls should. They get their red from the planted widening in the breaks table.
- The removal of the guard needs no red. In the chain log, the three pytest files pass with 476 tests, exit 0.

### Planted breaks

Each was applied with `git apply`, reverted with `git apply -R`, and left `git status --porcelain` empty. All ran at `a301a2a4ac` except the `files` break. The log is `pr8-brk10-a301a2a4`.

| Break | Result |
|---|---|
| Remove the `slopvac-rules/src/ext.rs` ignore | `ast-grep scan` exits 1 with 3 errors, all in `ext.rs` (lines 34, 93 and 99). |
| Revert `files` to the old per-file list, at the tree of `9ccb7566a3` (the `files` list has not changed since). An earlier round ran it. | The three coverage cases fail with `AssertionError`, exit 1. |
| Widen `slopvac/src/messages.rs` to `slopvac/src/**` | Two cases fail with `AssertionError`: `permanent-exact-file` and `exact-file-in-a-directory`. 2 failed, 17 passed, exit 1. |
| Widen `slopvac-messages-derive/**` to `slopvac-messages*/**` | The case `messages-derive-and-messages` fails with `AssertionError`. 1 failed, 18 passed, exit 1. |
| Remove the two evidence ignores (`pr8/break-d4.patch`) | `ast-grep scan` exits 1 with exactly 5 errors: `declared.rs:88` and `builtin/sentence.rs` lines 86, 94, 235 and 240. |
