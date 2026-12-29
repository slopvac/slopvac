# Divergences from the Python reference

Until 3.0 the spans of `pattern-parity.json` came from the 2.x Python reference
(`slopvac.engine.rule_pattern` on Python's `regex` module), and a test compared the Rust
matcher with them. Since the 2.x package was retired, `record_parity.py` records the spans
with the shipped matcher, so the corpus no longer holds Python's spans. This page keeps the
differences that the last comparison found, for anyone who compares 3.0 output with 2.x.

The last Python record covered 5,654 texts and 146 lexical rules, 825,484 (rule, text) pairs.
The shipped matcher agreed with it on every pair except the case-folding gap in the first
row: 196 pairs in 145 texts and 91 rules. On those texts it agreed with the spans Python
found after swapping U+0130 and U+0131 for two caseless letters.

| Area | Python | Rust | Why |
| --- | --- | --- | --- |
| Case folding of U+0130 (İ) and U+0131 (ı) | The `regex` module folds İ onto `i` and ı onto `I` when it ignores case, so `figurative-sits` finds `sİts` | PCRE2 does not fold them, so those matches are absent | PCRE2 does not treat İ and ı as case variants of `i` and `I`. The corpus covers them with the `dotted-i` and `dotless-i` transforms in `record_parity.py`. Turkish and Azeri text is the realistic source. |
| Unicode version | `regex` 2026.11.9 carries a release after Unicode 17 | The vendored PCRE2 10.50 carries Unicode 17 | A code point added after Unicode 17 is a letter or mark for Python and unassigned for PCRE2. A later PCRE2 closes the gap (slopvac-8l4.3.20). |
| `\w`, `\W`, `\b` and `\B` | UTS #18 word: Alphabetic, marks, Nd, Pc and Join_Control | The same class spelled as PCRE2 properties, rewritten by `slopvac-text` before compiling | PCRE2's own `\w` misses superscripts such as `robust¹`, spacing marks and a joiner inside a word. The rewrite costs match time, so the PCRE2 build policy (slopvac-8l4.3.20) assumes JIT. |
| Offsets | Code points | UTF-8 bytes | The position contract uses bytes. `pattern-parity.json` keeps code points, and the `record-parity` example converts the matcher's byte offsets. |
| `ALLOWED_WORDS` placeholder | The text stays in the pattern until a locale injects words, so it matches nothing real | `(?!)` when no word is given, which never matches | `docs/contract/rules.md` defines the placeholder. The effect is the same unless the text contains `ALLOWED_WORDS`. |
| `\u` and `\U` escapes | Python `regex` reads them; the 2.x data has none since PR #276 | The loader rejects them | The v3 schema rejects both. Rule data uses the literal character or `\x{XXXX}`. |
| Match limits | Unbounded | `slopvac-pcre2` applies the policy from slopvac-8l4.3.20: interpreter match 10M, depth 10M and heap 256 MiB, JIT match 100k and an 8 MiB JIT stack, with a retry on the interpreter when the JIT gives up. A pathological input returns a typed error, so the engine reports the document incomplete | Python's `regex` has no limits, so a catastrophic pattern runs until it finishes. |
| Substitution replacement lookup | `engine.match_substitution` finds the replacement for a matched span | Not ported here | The rules loader compiles the keys and exposes the entries in file order. The engine (slopvac-8l4.3.8) looks up the replacement. |

## 3.x patterns that differ from the 2.x YAML

The frozen 2.x YAML is never edited, so a rule that 3.x matches differently carries its pattern
and citation note in `scripts/contract/v3_rule_overrides.json`. `convert_rules_v2_to_v3.py`
applies the entry and fails when the SHA-256 of the 2.x pattern or note it replaces changes.
The last Python record used the same pattern, so the first table compared like with like. `omitted_that.rs` pins the behaviour.

| Rule | 2.x YAML | 3.x catalogue |
| --- | --- | --- |
| `ste-practices.omitted-conjunction-that` | "mean" fires on any following determiner or subject pronoun, and "these hold" and "these apply" are not clauses | "mean" needs a noun phrase and then a finite verb, and a noun phrase ends before a relative pronoun or a subordinator ("means a PNG format", "shows the cache and exits"); "lack" and "hold" join the base verbs after a plural noun, and "these hold" and "these apply" fire only at a clause end or before a conjunction or preposition ("shows these hold times" stays clean) |
