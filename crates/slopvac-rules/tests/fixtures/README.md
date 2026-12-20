# Test fixtures

| Path | What it is |
| --- | --- |
| `pattern-parity.json` | A frozen corpus and the spans Python's `regex` module finds in it for every lexical rule. Written by `generate.py`. |
| `divergences.md` | Where PCRE2 and Python differ, and why. |
| `generate.py` | Writes `pattern-parity.json` and the core category files in `crates/slopvac-plugin-loader/core/categories/`. `--check` fails when they are stale. |

Regenerate from the repository root:

```sh
mise exec -- uv run --extra dev python crates/slopvac-rules/tests/fixtures/generate.py
```

Add `--refresh` to keep every stored corpus text in its order and append each text of a full rebuild that is not stored yet: new rule examples, new repository prose and new probes. A plain run rebuilds the corpus from the rule examples and the repository prose, and drops stored texts that no source produces any more.

The README and design-doc paragraphs in the corpus are frozen copies by design. They are test inputs, so `--check` never reads the docs, and editing a doc does not fail it. Both modes collect new prose: an edited paragraph comes in as a new text. Only a plain run also drops the old copy and every other stored text that no source produces any more; `--refresh` keeps them. `--check` fails when the stored spans differ from what Python finds, which is what a rule or `rule_pattern` change causes.

A pytest test in `tests/contract` runs `--check`, so a rule change that moves a span fails
until you regenerate and commit.
