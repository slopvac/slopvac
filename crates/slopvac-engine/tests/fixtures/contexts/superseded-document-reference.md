<!-- rule: core:docs-discipline.superseded-document-reference -->

<!-- fires: example 1, bad -->
The v2 docs are superseded.

<!-- silent: example 1, good -->
Pin the version in the config file.

<!-- silent: a conditional instruction, not an assertion (review finding) -->
If the v2 docs are superseded, select the current version in the Docs menu.

<!-- silent: a condition after the statement -->
The v2 docs are superseded if the banner says so.

<!-- fires: example 2, bad -->
The 1.x README has been superseded.

<!-- silent: example 2, good -->
The README lists each flag.

<!-- fires: example 3, bad -->
The v3 guide is now superseded.

<!-- silent: example 3, good -->
The guide covers Windows and Linux.

<!-- silent: an age word with a reporting verb, owner probe, a known miss -->
The old README described a different flag.

<!-- silent: a manual the reader can open, listed online (review finding) -->
Open the old manual listed online.

<!-- silent: an outdated document, a known miss -->
The outdated manual listed a different port.

<!-- silent: an earlier version of this page, a known miss -->
An earlier version of this page listed the flags.

<!-- silent: an old versioned document, a known miss -->
The old v2 docs listed the same flags.

<!-- silent: an archived document the reader can open -->
Download the archived manual from the Support tab to look up your device’s pinout.

<!-- silent: an instruction to read a document the reader can open -->
Read the previous documentation for the old flags.

<!-- silent: a download of a previous manual (review finding) -->
Download the previous manual from the Support tab to look up your device’s pinout.

<!-- silent: a participle after the noun -->
Open the old manual listed under Support.

<!-- silent: docs of a supported version (review finding) -->
If you maintain a v2 deployment, use the v2 docs for the supported flags.

<!-- silent: a versioned document with nothing that says it was superseded -->
The v2 docs list the same flags.

<!-- silent: an old file that is not a document -->
The old config file stays in place.

<!-- silent: inside a versioned callout -->
# Flags

:::info[Changed in v2.0]

The v2 docs are superseded.

:::

<!-- fires: outside a versioned callout -->
<!-- matches: The v2 docs -->
# Flags

:::info[Changed in v2.0]

Pass the flag by name.

:::

The v2 docs are superseded.

<!-- silent: under a version heading -->
# 2.0

The v2 docs are superseded.

<!-- silent: under an upgrade heading -->
# Upgrading from 1.x

The v1 docs are superseded.

<!-- fires: a v-prefixed version in the sentence is not a change note -->
<!-- matches: The v2 docs -->
The v2 docs are superseded by the v3.1 release.

<!-- silent: dropped shape (#1726, lead-approved precision drop), an old README described a different flag -->
The old README described a different flag.

<!-- silent: dropped shape, the previous docs covered one platform -->
The previous docs covered Linux only.

<!-- silent: dropped shape, an outdated manual -->
The outdated manual listed a different port.

<!-- silent: dropped shape, an old v2 docs sentence -->
The old v2 docs listed the same flags.

<!-- silent: dropped shape, an earlier version of this page -->
An earlier version of this page listed the flags.

<!-- silent: dropped shape, a lead-in before the versioned docs -->
Note that the v2 docs are superseded.

<!-- silent: near-miss, a UI instruction whose sentence has "old manual" and "listed" -->
Open the old manual listed online.

<!-- silent: near-miss, a condition and an instruction that follows -->
If the v2 docs are superseded, select the current version in the Docs menu.
