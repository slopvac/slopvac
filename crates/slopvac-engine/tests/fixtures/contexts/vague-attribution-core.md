<!-- rule: core:ai-tells-structure.vague-attribution-core -->

<!-- fires: tp, studies with show (sc49.6, rule 118) -->
<!-- matches: Studies show -->
Studies show that tests catch regressions.

<!-- fires: tp, a modifier and a bare plural source after a clause comma -->
<!-- matches: recent studies have shown -->
However, recent studies have shown a drop.

<!-- silent: fp, a possessive before the modifier names the authors (PR #1720 review) -->
Our recent studies have shown that cache misses doubled.

<!-- silent: fp, a determiner and a number before the source -->
These two surveys have shown a drop.

<!-- silent: fp, a determiner and an adjective before the source -->
The latest surveys show a drop.

<!-- silent: fp, an adverb and a possessive before the source -->
Even our own experts have claimed it.

<!-- silent: fp, the reports were named in the sentences before (docs/contract/config.md:261) -->
A config key, a front-matter entry, an `slopvac-allow` directive, a flag and `explain` report the info notice `config-renamed-rule`. `explain` writes it to stderr. Reports show the new id.

<!-- fires: tp, a two-word subject -->
<!-- matches: Many developers say -->
Many developers say the cache is slow.

<!-- silent: fp, first-hand experience of the team, not an outside authority (alphagov e1acc6:66) -->
Some people found it hard to find extracted strings, due to them being in multiple, technology-specific locations.

<!-- fires: tp, an unnamed group of scientists (alpaca-eval eab8a8:8) -->
<!-- matches: Some scientists suggest -->
Some scientists suggest that the association between warmth and sleepiness may be an evolutionary adaptation.

<!-- fires: tp, a one-word subject with claim -->
<!-- matches: Critics claim -->
Critics claim the format is too loose.

<!-- silent: fp, a named study shows its result -->
The 2024 Stack Overflow survey shows Rust at the top.

<!-- silent: fp, a test shows the result -->
The benchmark shows a 4% gain on the large tree.

<!-- silent: fp, a count of developers with a verb that is not a report -->
Many developers use the cache.
