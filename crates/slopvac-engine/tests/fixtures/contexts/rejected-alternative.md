<!-- rule: core:prose-scope.rejected-alternative -->

<!-- Known false positives, kept firing on purpose. "the earlier version" and its kin before
a version id name a version, which prose-craft.versions asks for, not a road not taken
(dogfood slopvac-8l4.24.102). The rule matches as on 2.x and reports the phrase whatever
follows it. Each case below fires today and is a recall/FP follow-up. When the rule learns
to skip a complete version id, each case turns silent and this file must change with it. -->

<!-- fires: known-fp, a version variable names a version (dogfood slopvac-8l4.24.102) -->
<!-- matches: the earlier version -->
Then lock the earlier version J08_OLD_VERSION.

<!-- fires: known-fp, a version number names a version -->
<!-- matches: the old version -->
Install the old version 2.4 first.

<!-- fires: known-fp, a version id names a version -->
<!-- matches: the previous version -->
Pin the previous version v1.8.0 in the lockfile.

<!-- fires: known-fp, a shell variable names a version -->
<!-- matches: the old version -->
Set the old version $OLD_VERSION in the manifest.

<!-- fires: tp, a word that starts with a digit is no version id -->
<!-- matches: The earlier version -->
The earlier version 2FA replaced was slower.

<!-- fires: tp, inline code after the version is masked, so it may name a function, not a version -->
<!-- matches: The earlier version -->
The earlier version `refresh()` replaced was slower.

<!-- fires: known-fp, a version id in inline code names a version; masking hides it from the rule -->
<!-- matches: the previous version -->
Pin the previous version `v1.8.0` in the lockfile.

<!-- fires: tp, the earlier version with no version id is decision history -->
<!-- matches: The earlier version -->
The earlier version crashed on empty input.

<!-- fires: tp, the old version of a component is decision history -->
<!-- matches: The old version -->
The old version of the parser read YAML.

<!-- fires: tp, the original design is decision history -->
<!-- matches: The original design -->
The original design used a queue.
