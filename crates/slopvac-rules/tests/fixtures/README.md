# Test fixtures

| Path | What it is |
| --- | --- |
| `pattern-parity.json` | A frozen corpus and the spans the shipped matcher (PCRE2) finds in each text for every lexical core rule. Spans are code points. It is the 3.0 regression record. Written by `record_parity.py`. The `nightly_full_corpus` cases in `tests/it/core_rules.rs` snapshot the same spans in bytes over all of its texts, one snapshot per rule category and case; nextest excludes that binary from pull request runs, so it runs nightly. |
| `record_parity.py` | Builds the corpus texts and writes `pattern-parity.json`. The spans come from the `record-parity` example of this crate (`examples/record_parity.rs`). `--check` fails when the stored spans are stale. |
| `token-cover.json` | The texts of the pull request span snapshots in `tests/it/token_spans.rs`. Written by `derive_token_cover.py` from `pattern-parity.json` and the core category files. |
| `derive_token_cover.py` | Selects the texts that cover every rule and matched-form pair of the corpus, adds every text with U+0130 or U+0131, and adds a probe for each declared token that no corpus text matches. |
| `divergences.md` | Where the shipped matcher differs from the 2.x Python reference that recorded the corpus until 3.0, and why. |

## Change a rule

The core category files in `crates/slopvac-plugin-loader/core/categories/` are generated, not source. `scripts/contract/convert_rules_v2_to_v3.py` writes them from the frozen 2.x YAML in `tests/fixtures/rules-2x/` and the 3.x changes in `scripts/contract/v3_rule_overrides.json` and in the converter's own tables. `tests/contract/test_rule_conversion.py` fails when a category file differs from the converter's output. A rule change runs these steps, from the repository root:

1. Edit the override, or the converter table, that holds the rule field. Never edit the 2.x YAML or a category file by hand.
2. Write the category files:

   ```sh
   mise exec -- uv run --locked --extra dev python scripts/contract/convert_rules_v2_to_v3.py crates/slopvac-plugin-loader/core/categories
   ```

3. Record the corpus and derive the cover again:

   ```sh
   python3 scripts/generated.py --write --only parity-corpus --only token-cover
   ```

4. Run the span snapshot tests of `tests/it/token_spans.rs` and `nightly_full_corpus` in `tests/it/core_rules.rs`. A changed snapshot fails its test and leaves a pending `.snap.new` file beside the accepted one. Review each change, then accept or reject it:

   ```sh
   INSTA_UPDATE=new cargo nextest run -p slopvac-rules --ignore-default-filter --no-fail-fast -E 'test(/^token_spans::|^core_rules::nightly_full_corpus::/)'
   cargo insta review
   ```

5. Commit the category files, `pattern-parity.json`, `token-cover.json` and the snapshots with the rule change.

## Record the corpus

`scripts/generated.py` runs the recorder with `--refresh`. It keeps every stored corpus text in its order and appends each text of a full rebuild that is not stored yet: new rule examples, new repository prose and new probes. Run it directly to choose the mode:

```sh
mise exec -- uv run --locked --extra dev python crates/slopvac-rules/tests/fixtures/record_parity.py --refresh
```

A lock on the corpus directory serializes recorder runs, not editors. An edit or a `git restore` of the corpus that lands just before the recorder replaces the file is lost, so leave the file alone during a run. `git status` and `git diff` show what the file holds afterwards.

A plain run, without `--refresh`, rebuilds the corpus from the rule examples in the category files, the repository prose and the probes, and drops stored texts that no source produces any more. It renumbers the texts, so every span snapshot changes; use it only on purpose.

The README and design-doc paragraphs in the corpus are frozen copies by design. They are test inputs, so `--check` never reads the docs, and editing a doc does not fail it. Both modes collect new prose: an edited paragraph comes in as a new text. Only a plain run also drops the old copy and every other stored text that no source produces any more.

`--check` writes nothing. It records the spans of the stored texts again and exits 1 when they differ from the stored spans, which is what a rule or matcher change causes. The `generated` check of CI runs it through `scripts/generated.py`, so a change that moves a span fails until you record the corpus again and commit it.

## Span snapshots

`tests/it/token_spans.rs` lists, for each text, every span each lexical core rule finds: the rule id, the byte range and the matched text. The pull request tier runs over `token-cover.json` in four shards of about equal size. A dropped token, a dropped rule or a moved span changes a snapshot. Review the change with `cargo insta review`.

When a rule gains a token, rerun `derive_token_cover.py` so the new token gets a probe, then accept the new snapshots.
