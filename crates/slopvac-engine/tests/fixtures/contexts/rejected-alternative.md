<!-- rule: core:prose-scope.rejected-alternative -->

<!-- silent: fp, a version variable names a version, not a road not taken (dogfood slopvac-8l4.24.102) -->
Then lock the earlier version J08_OLD_VERSION.

<!-- silent: fp, a version number names a version -->
Install the old version 2.4 first.

<!-- silent: fp, a version id names a version -->
Pin the previous version v1.8.0 in the lockfile.

<!-- fires: tp, inline code after the version is masked, so it may name a function, not a version -->
<!-- matches: The earlier version -->
The earlier version `refresh()` replaced was slower.

<!-- fires: tp, inline code after the version is masked, so it cannot be read as a version id -->
<!-- matches: the previous version -->
Pin the previous version `v1.8.0` in the lockfile.

<!-- silent: fp, a shell variable names a version -->
Set the old version $OLD_VERSION in the manifest.

<!-- fires: tp, the earlier version with no version id is decision history -->
<!-- matches: The earlier version -->
The earlier version crashed on empty input.

<!-- fires: tp, the old version of a component is decision history -->
<!-- matches: The old version -->
The old version of the parser read YAML.

<!-- fires: tp, the original design is decision history -->
<!-- matches: The original design -->
The original design used a queue.
