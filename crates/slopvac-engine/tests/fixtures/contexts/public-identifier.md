<!-- rule: core:cat.gated -->
<!-- synthetic: {"match": {"kind": "pattern", "pattern": "\\b(?:ECMA|RFC|CVE|PLAT)\\b|\\bnow\\b", "match_all_caps": true}, "contexts": {"skip": ["public-identifier"]}} -->

<!-- fires: the tag lands on the identifier after multibyte text and emphasis, and the next word keeps its finding -->
<!-- matches: now -->
Ünïcode **bold** prose follows ECMA-262 now.

<!-- fires: the tag lands on an identifier in link text -->
<!-- matches: now -->
See [the spec, ECMA-262](https://example.com/ecma) now.

<!-- fires: a tracker key carries no tag -->
<!-- matches: PLAT -->
The cache key changed because of PLAT-1042.

<!-- silent: identifiers in a heading -->
## RFC 9110 and CVE-2024-3094

<!-- fires: the tag covers the identifier only, not its sentence -->
<!-- matches: ECMA -->
RFC 9110 defines it, and ECMA publishes the other one.
