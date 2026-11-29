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

The rule has no exemption for the evidence of a context tag. This pull request takes the fallback path and does not scope the exemption exactly. These points apply:

- Exact scoping needs the evidence value of a `Tag { ... }` struct expression inside `crates/slopvac-context/**`. The ast-grep rule language has no path matcher, because `files` and `ignores` apply to a whole rule. A rule that exempts by field name also exempts other types with an `evidence` field, such as the `Evidence` struct in `slopvac-styles`.
- `declared.rs` and `builtin/sentence.rs` are temporary exact-file ignores under `slopvac-8l4.21.37`, and the bead scopes the exemption to the evidence value. Each comment says the file holds no other user text at this head.
- A coverage test scans a copy of the two files with the ignores removed. Its guard accepts a finding only when the file and the full byte range, start and end, equal a match of the evidence shape. The shape matches a `format!` in three places:
  - the value of the `evidence` field of a `Tag { ... }` struct expression, alone or before `.into()`;
  - `Ok(Some(format!(...)))`, returned by the closure in the fourth argument of `sentence_tags`;
  - the body of the closure in `Ok(x.map(|m| format!(...)))`, returned by that same closure.

  The closure returns the `Ok(...)` as the last expression of its body, or through a `return` whose nearest closure or function is that closure.
- A test pins the shape to the 5 evidence sites: `declared.rs:88` and `builtin/sentence.rs` lines 86, 94, 235 and 240. Another test asserts that the rule's findings in the two files have the same ranges as the shape's matches.
- Planted cases assert the exact stray findings, by file and text. They cover a print, a `format!` outside the evidence and a `format!` in a call in the evidence value. They also cover a help call that starts at the evidence `format!` and a `format!` in another argument of `sentence_tags`. The last three put a `format!` in the closure that is printed, one that is bound, and one returned from an inner closure.
- Limit: ast-grep reads the arguments of a macro as a token tree. So a `format!` inside another macro is part of the outer finding, and the guard judges that outer finding.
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

The branch for review is `8l4.21/8l4.21.6.10-ast-grep-widen-v3`, head `c662ba6bb4`. It carries the history of `8l4.21/8l4.21.6.10-ast-grep-widen-v2` with reworded commit messages, and every commit has the same tree as its counterpart there. `git diff 0e31fb05c9 c662ba6bb4` is empty. The checks below ran on pace (x86_64) at the `-v2` head `0e31fb05c9`, in a clean worktree with a fresh target. `git status --porcelain` was empty before and after. Some reds and one break ran at earlier commits with the same trees:

| `-v3` commit | `-v2` commit | Where the check ran |
|---|---|---|
| `2c9b873292` | `2c9b873292` | `050fe7689b` |
| `9ccb7566a3` | `ac5336baf8` | `b4f4a14e18` |
| `b2bc82d6e9` | `f318629f8a` | `f318629f8a` |
| `c662ba6bb4` | `0e31fb05c9` | `0e31fb05c9` |

The chain log is `pr8-chain9-0e31fb05`.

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
| Tests: `tests/test_user_text_literal_files.py`, `tests/test_no_hand_json_allow_list.py` and `tests/test_ci_routing.py`, with `-o addopts= -q -rsx` | 0 (486 passed) |
| Root `pytest`, with `-o addopts= -q -rsx` | 0 (8385 passed, 254 skipped, 2 xfailed) |
| Prose gate: `slopvac lint --config slopvac.toml docs/engineering.md` | 0: 0 errors, 93 warnings (main `9c66526a19`: 93 warnings) |

Of the root `pytest` skips, 238 come from `tests/contract/test_rule_conversion.py`, because the Python bindings for PCRE2 are not installed on pace.

The head contains main `9c66526a19`, so a merge against main needs no new tree. A `git merge-tree` of the head against the head `3f9f234c2e` of the open branch `feat/report-unattended-rc`, which also edits `docs/engineering.md`, gives no conflict. The open branch `plugins/9.88-safe-errors` conflicts with main itself in `docs/engineering.md` and `cause.rs`, so a merge-tree against it says nothing about this change.

The prose gate ran with `--config` on the root `slopvac.toml` (SHA-256 `46b11a1ab167233edd80c4f880f285eceeb23f737821a2b294eb279eec19f219`, equal in both worktrees). `docs/engineering.md` has SHA-256 `9aec01d3008c743b3a87ce507ebd8c203248e476d28c5a96f225624a06810861` here and `1375ca780d816889d0c427db7e0818c8f9aca0e75178bea38115d19fedda011d` on main. Both runs report 387 findings, 0 errors and 93 warnings, so the edits add no warning. The `frontmatter-spans` row keeps its long-sentence warning, which `slopvac-8l4.13.105` tracks.

### Test red and green

- Red, at the first test-only commit `2c9b873292`: the three cases for `slopvac-comments`, `slopvac-fs` and a new crate fail with `AssertionError: assert [] == [...]`. The fourth case passes, and the run exits 1.
- Red for the evidence files and the `slopvac-styles` shape, at `f318629f8a` with the earlier rule (log `pr8-red3-f318629f`): 6 pytest cases fail. Two exact-file cases fail with `AssertionError` because `declared.rs` and `sentence.rs` are not ignored yet. The `slopvac-styles` case fails with `assert [] == [...]`, because the `evidence:` exemption hides the literal. Three evidence-files cases fail on the `assert` in `without_ignores`, since the two ignore entries do not exist yet. `ast-grep test` reports 3 `Missing` cases.
- The near-name and report-fields controls pass against the earlier rule, as controls should. They get their red from the planted widening in the breaks table.
- Red for the exact evidence guard, at `0e31fb05c9` with the earlier guard put back by `pr8/red4-old-guard.patch` (log `pr8-red6-0e31fb05`). The patch restores the shape that accepts any `format!` under an `evidence:` initializer or a `sentence_tags` call and compares start offsets only. The 6 new planted cases fail with `AssertionError`, and 23 cases pass. The 6 are: a `format!` in a call in the evidence value, the help call that starts at the evidence `format!`, a `format!` in another `sentence_tags` argument, and the printed, bound and inner-closure cases.
- Green, in the same log after `git apply -R`: 29 passed, exit 0. In the chain log, the three pytest files pass with 486 tests, exit 0.

### Planted breaks

Each was applied with `git apply`, reverted with `git apply -R`, and left `git status --porcelain` empty. All ran at `0e31fb05c9` except the `files` break. The log is `pr8-brk9-0e31fb05`.

| Break | Result |
|---|---|
| Remove the `slopvac-rules/src/ext.rs` ignore | `ast-grep scan` exits 1 with 3 errors, all in `ext.rs` (lines 34, 93 and 99). |
| Revert `files` to the old per-file list, at the tree of `ac5336baf8` (the `files` list has not changed since). An earlier round ran it. | The three coverage cases fail with `AssertionError`, exit 1. |
| Widen `slopvac/src/messages.rs` to `slopvac/src/**` | Two cases fail with `AssertionError`: `permanent-exact-file` and `exact-file-in-a-directory`. |
| Widen `slopvac-messages-derive/**` to `slopvac-messages*/**` | The case `messages-derive-and-messages` fails with `AssertionError`, exit 1. |
| Remove the two evidence ignores | `ast-grep scan` exits 1 with exactly 5 errors: `declared.rs:88` and `builtin/sentence.rs` lines 86, 94, 235 and 240. |
| Loosen the evidence shape back to `inside ... stopBy: end`, with full ranges kept (`pr8/break-f.patch`) | The 6 new planted cases fail with `AssertionError`, exit 1. The help-call case still reports the help call, because the guard compares full ranges. |
