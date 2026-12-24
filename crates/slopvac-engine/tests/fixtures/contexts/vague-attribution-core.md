<!-- rule: core:ai-tells-structure.vague-attribution-core -->

<!-- fires: tp, studies with show (sc49.6, rule 118) -->
<!-- matches: Studies show -->
Studies show that tests catch regressions.

<!-- silent: fp, the reports were named in the sentences before (docs/contract/config.md:261) -->
A config key, a front-matter entry, an `slopvac-allow` directive, a flag and `explain` report the info notice `config-renamed-rule`. `explain` writes it to stderr. Reports show the new id.

<!-- fires: tp, a two-word subject -->
<!-- matches: Many developers say -->
Many developers say the cache is slow.

<!-- fires: tp, a one-word subject with claim -->
<!-- matches: Critics claim -->
Critics claim the format is too loose.

<!-- silent: fp, a named study shows its result -->
The 2024 Stack Overflow survey shows Rust at the top.

<!-- silent: fp, a test shows the result -->
The benchmark shows a 4% gain on the large tree.

<!-- silent: fp, a count of developers with a verb that is not a report -->
Many developers use the cache.
