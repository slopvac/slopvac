<!-- rule: core:docs-discipline.superseded-document-reference -->

<!-- fires: example 1, bad -->
The old README described a different flag.

<!-- silent: example 1, good -->
The README lists each flag.

<!-- fires: example 2, bad -->
The superseded 2.x docs said to pin the version.

<!-- silent: example 2, good -->
Pin the version in the config file.

<!-- fires: example 3, bad -->
The previous docs covered Linux only.

<!-- silent: example 3, good -->
The installer runs on Windows and Linux.

<!-- fires: example 4, bad -->
The outdated manual listed a different port.

<!-- silent: example 4, good -->
The cache stores one file per path.

<!-- silent: an archived document the reader can open -->
Download the archived manual from the Support tab to look up your device’s pinout.

<!-- fires: example 5, bad -->
An earlier version of this page listed the flags.

<!-- silent: example 5, good -->
The reference lists the flags.

<!-- fires: the old README, owner probe -->
<!-- matches: The old README -->
The old README described a different flag.

<!-- silent: an instruction to read a document the reader can open -->
Read the previous documentation for the old flags.

<!-- silent: a download of a previous manual (review finding) -->
Download the previous manual from the Support tab to look up your device’s pinout.

<!-- silent: a download of an old versioned manual -->
Download the old v2 manual from the Support tab.

<!-- silent: a participle after the noun is not a reporting verb -->
Open the old manual listed under Support.

<!-- silent: an earlier version the reader can open -->
Open an earlier version of this page from the History tab.

<!-- silent: a present-tense reference, a known miss -->
The outdated manual lists a different port.

<!-- silent: docs of a supported version (review finding) -->
If you maintain a v2 deployment, use the v2 docs for the supported flags.

<!-- silent: a versioned document with nothing that says it was superseded -->
The v2 docs list the same flags.

<!-- fires: an age word before a versioned document -->
<!-- matches: The old v2 docs -->
The old v2 docs listed the same flags.

<!-- fires: a versioned document the text calls superseded -->
<!-- matches: The v2 docs -->
The v2 docs are superseded.

<!-- silent: the previous page of a tutorial series -->
If the server from the previous page still runs, stop it.

<!-- silent: the original documentation of an upstream project -->
See the original documentation of the upstream library.

<!-- silent: a version of a tool, not of the page -->
An earlier version of the tool is still on the mirror.

<!-- silent: an old file that is not a document -->
The old config file stays in place.

<!-- silent: inside a versioned callout -->
# Flags

:::info[Changed in v2.0]

The old README described a different flag.

:::

<!-- fires: outside a versioned callout -->
<!-- matches: The old README -->
# Flags

:::info[Changed in v2.0]

Pass the flag by name.

:::

The old README described a different flag.

<!-- silent: under a version heading -->
# 2.0

The old README described a different flag.

<!-- silent: under an upgrade heading -->
# Upgrading from 1.x

The old README described a different flag.

<!-- fires: a v-prefixed version in the sentence is not a change note -->
<!-- matches: The superseded v2 docs -->
The superseded v2 docs said to pin the version.
