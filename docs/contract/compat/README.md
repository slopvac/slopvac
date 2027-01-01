# 2.x compatibility matrix

[`matrix.md`](matrix.md) and [`matrix.json`](matrix.json) list every 2.x command, option, Action input and output, pre-commit hook ID, and hand-listed behaviour. Each row has a disposition, a 3.0 note, and an owning bead.

The generator reads three recorded 2.x sources, which are frozen: `sources/click-2x.json`, the 2.x click tree recorded at the `slopvac-2x-oracle-final` tag, `sources/action-2x.yml`, a frozen copy of the 2.x `action.yml`, and `sources/pre-commit-hooks-2x.yaml`, a frozen copy of the 2.x `.pre-commit-hooks.yaml`. It merges `dispositions.toml`, the hand-written file that gives each row its disposition, note and owner. Behaviour rows exist only in that file, under `behavior:` keys. It also reads the compat test tags of the Rust and pytest tests, which fill the `test` column. Two other files here are hand-written too: `pending.toml`, the pending rows, and `removed-rules.toml`, the 2.x rules that 3.0 removes. `profiles/` holds the recorded legacy styles ([profiles.md](../profiles.md)).

Row IDs use these prefixes: `cmd:`, `opt:<command>:<flag>`, `action:input:`, `action:output:`, `hook:`, and `behavior:`.

Regenerate after changing the dispositions, a compat test tag or `pending.toml`:

```sh
python3 scripts/generated.py --write --only compat-matrix
```

`uv run python scripts/contract/compat_matrix.py --check` exits 1 when the committed files are stale. `tests/contract/test_compat_matrix.py` makes the same comparison. It also fails on rows without a disposition or owner, and on keys with no matching source row.

Dispositions are `preserve`, `migrate`, and `remove`. `migrate` means `slopvac migrate` rewrites
the item (config keys, directive IDs, steering blocks). 3.0 has no compatibility mode: removed
options error, and 2.x configs are rejected with a pointer to `slopvac migrate`.

The `test` column of a preserve row lists the tests that prove it, or reads `pending` when none
does. A Rust test tags a row with `/// Compat: <row id>`. The test sits directly inside `mod
compat { mod preserve { … } }`, which holds no module of its own, in a top-level test file,
`crates/<crate>/tests/<name>.rs`, that uses the standard test harness. A pytest test tags it
with `@pytest.mark.compat("<row id>")`, on a test that pytest collects from the root
`testpaths`. A test that `skip`, `skipif` or `xfail` marks, directly or through its class or
module `pytestmark`, or that calls `pytest.skip()`, does not count, and its tag is an error. A
tag anywhere else is an error, and so is a test in that module that runs on Linux and has no
tag.

The Action rows, the hook row and `behavior:uvx-install` take only the pytest tag, and every
other row takes only the Rust tag. The file `pending.toml` lists the pending rows with their
owner beads, and `tests/contract/test_compat_matrix.py` keeps it equal to the matrix.
