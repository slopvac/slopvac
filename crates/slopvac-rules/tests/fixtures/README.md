# Test fixtures

| Path | What it is |
| --- | --- |
| `pattern-parity.json` | A frozen corpus and the spans Python's `regex` module found in it for every lexical rule, recorded by the 2.x generator. The `full_corpus` test in `tests/it/core_rules.rs` snapshots the 3.0 spans over all of its texts; nextest excludes that test from pull request runs, so it runs nightly. |
| `token-cover.json` | The texts of the pull request span snapshots in `tests/it/token_spans.rs`. Written once by `derive_token_cover.py` from `pattern-parity.json` and the core category files. |
| `derive_token_cover.py` | Selects the texts that cover every rule and matched-form pair of the corpus, adds every text with U+0130 or U+0131, and adds a probe for each declared token that no corpus text matches. |
| `divergences.md` | Where PCRE2 and Python differ, and why. |

The 2.x generator that wrote `pattern-parity.json` is gone. To record the spans again, check out the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` (see [`tests/golden/v3/README.md`](../../../../tests/golden/v3/README.md)). Its texts are test inputs, so editing a doc does not make the file stale.

`scripts/generated.py` reruns `derive_token_cover.py` and fails when the committed `token-cover.json` differs from the result.

## Span snapshots

`tests/it/token_spans.rs` lists, for each text, every span each lexical core rule finds: the rule id, the byte range and the matched text. The pull request tier runs over `token-cover.json` in four shards of about equal size. A dropped token, a dropped rule or a moved span changes a snapshot. Review the change with `cargo insta review`.

When a rule gains a token, rerun `derive_token_cover.py` so the new token gets a probe, then accept the new snapshots.
