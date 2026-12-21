# Test fixtures

| Path | What it is |
| --- | --- |
| `pattern-parity.json` | A frozen corpus and the spans Python's `regex` module finds in it for every lexical rule. Written by `generate.py`. The `full_corpus` test in `tests/core_rules.rs` snapshots the 3.0 spans over all of its texts; nextest excludes that binary from pull request runs, so it runs nightly. |
| `token-cover.json` | The texts of the pull request span snapshots in `tests/token_spans.rs`. Written once by `derive_token_cover.py` from `pattern-parity.json` and the core category files. |
| `derive_token_cover.py` | Selects the texts that cover every rule and matched-form pair of the corpus, adds every text with U+0130 or U+0131, and adds a probe for each declared token that no corpus text matches. |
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

## Span snapshots

`tests/token_spans.rs` lists, for each text, every span each lexical core rule finds: the rule id, the byte range and the matched text. The pull request tier runs over `token-cover.json` in four shards of about equal size. A dropped token, a dropped rule or a moved span changes a snapshot. Review the change with `cargo insta review`.

When a rule gains a token, rerun `derive_token_cover.py` so the new token gets a probe, then accept the new snapshots.
