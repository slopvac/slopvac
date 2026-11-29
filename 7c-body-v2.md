## Slice 7c: `lint_settings.rs`

This slice moves the user-facing text of `crates/slopvac/src/lint_settings.rs` into the message registry. The rendered bytes do not change.

Files:

- `crates/slopvac/src/lint_settings.rs`: three literals now render from catalogs.
- `crates/slopvac/src/lint_messages.rs`: `config-unknown-category` in `LintOptionError`, and `settings-invalid` in `LintSettingsText`.
- `crates/slopvac/src/cli_messages.rs`: `cli-selection-unknown` in `IoMessage`. It is the text of the `usage` error, and the code stays `usage`.
- `ast-grep/rules/user-text-literal.yml`: the file joins the rule's list.
- `docs/reference/error-codes.lock`, `docs/contract/config.md` and `docs/contract/policies.md`.
- New tests: `crates/slopvac/tests/cli_selection_bytes.rs`, and one unit test in `lint_settings.rs` that builds settings from an empty profile name.

## Lock lines

Contract (8l4.2) cleared all three lines at `fd6aaac3f0`. The diff adds 3 lines and removes none.

```text
cli-selection-unknown text
config-unknown-category error
settings-invalid error
```

The contract sentences are the ones from the same ruling, copied by script: `config.md` names `config-unknown-category`, and the lint-run bullet in `policies.md` names `settings-invalid`.

`settings-invalid` marks a defect in slopvac. No command reaches it on a config that passed its checks. One unit test builds settings from an empty profile name and pins the whole error. `internal()` still has the same four callers and none passes config text.

## Checks

Ran on pace (x86_64) at `2987633d42`, in a clean worktree with a fresh target. This branch has the same tree at each commit. Only one commit message changed.

| Step | Exit |
| --- | --- |
| markdownlint | 0 |
| `cargo fmt --all --check` | 0 |
| clippy, all targets, all features | 0 |
| nextest, workspace | 0 (8921 passed, 12 skipped) |
| doctests | 0 |
| rustdoc | 0 |
| prek | 0 |
| taplo | 0 |
| `ast-grep test` | 0 |
| `ast-grep scan` | 0 |

Byte check: main's binary and this head's binary gave the same bytes in 9 of 9 scenarios. Seven planted breaks each failed an assertion. They changed the selection text, its quoting, the category text, the settings text, the lock, the step name and the settings code.

The selection test writes a minimal `slopvac.toml`, so a config in a parent directory cannot change it. With an invalid config above `TMPDIR`, the four cases failed before that change and pass now.

Prose gate on the two contract files, with the root `slopvac.toml`: 0 errors, and the warning counts equal main's (7 in `config.md`, 62 in `policies.md`).

Flag: none -- no behaviour, option or output changes.

Bead: slopvac-8l4.21.6.10
