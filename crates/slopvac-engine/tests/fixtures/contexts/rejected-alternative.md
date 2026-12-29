<!-- rule: core:prose-scope.rejected-alternative -->

<!-- "the earlier version" and its kin before a version number, a version id or a variable name
a version, which prose-craft.versions asks for, not a road not taken (dogfood
slopvac-8l4.24.102). The rule skips "version" before a number, a "v"-prefixed id, a SemVer
id with a prerelease or build part, a "$" variable, an all-caps name or a single capital letter other than the pronoun "I". The id must be the whole
token: a hyphen or a further letter, digit or dotted part after it makes it no version id. A
prerelease part needs a digit, a dot or one of the listed prerelease words (alpha, beta, pre,
preview, dev, nightly, canary), so "2.4-GHz" is no version id and "v2.0.0-alpha" is. A recall
item, a shape it still reports: a version id in inline code, which masking hides from the rule. -->

<!-- silent: tn, a version variable names a version (dogfood slopvac-8l4.24.102) -->
Then lock the earlier version J08_OLD_VERSION.

<!-- silent: tn, a version number names a version -->
Install the old version 2.4 first.

<!-- silent: tn, a version id names a version -->
Pin the previous version v1.8.0 in the lockfile.

<!-- silent: tn, a shell variable names a version -->
Set the old version $OLD_VERSION in the manifest.

<!-- silent: tn, an all-caps name names a version -->
Pin the previous version LTS in the lockfile.

<!-- fires: tp, a frequency is no version id -->
<!-- matches: The earlier version -->
The earlier version 2.4GHz mode replaced was slower.

<!-- fires: tp, a hyphenated token is no version id -->
<!-- matches: The earlier version -->
The earlier version 2.4-GHz mode replaced was slower.

<!-- silent: tn, a single capital letter names a version -->
Install the old version A first.

<!-- fires: tp, the pronoun "I" is no version id -->
<!-- matches: The earlier version -->
The earlier version I wrote crashed on empty input.

<!-- silent: tn, a prerelease id names a version -->
Pin the previous version v2.0.0-rc.1 in the lockfile.

<!-- silent: tn, a capital V version id names a version -->
Pin the previous version V1.8.0 in the lockfile.

<!-- silent: tn, a prerelease id with build metadata names a version -->
Pin the previous version 3.0.0-rc.12+build.5 in the lockfile.

<!-- silent: tn, a listed prerelease word names a version (slopvac-sc49.62) -->
Pin the previous version v2.0.0-alpha in the lockfile.

<!-- silent: tn, a listed prerelease word names a version (slopvac-sc49.62) -->
Install the old version 1.4-beta first.

<!-- fires: tp, an unlisted word after the hyphen is no prerelease (slopvac-sc49.62) -->
<!-- matches: The earlier version -->
The earlier version 2.4-alphabet mode replaced was slower.

<!-- fires: tp, a capitalised word after the hyphen is no listed prerelease (slopvac-sc49.62) -->
<!-- matches: The earlier version -->
The earlier version 2.4-Beta mode replaced was slower.

<!-- fires: tp, a word that starts with a digit is no version id -->
<!-- matches: The earlier version -->
The earlier version 2FA replaced was slower.

<!-- fires: tp, inline code after the version is masked, so it may name a function, not a version -->
<!-- matches: The earlier version -->
The earlier version `refresh()` replaced was slower.

<!-- fires: known-fp, recall item: a version id in inline code names a version; masking hides it from the rule -->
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
