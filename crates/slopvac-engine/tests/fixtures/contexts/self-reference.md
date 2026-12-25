<!-- rule: core:prose-craft.self-reference -->

<!-- silent: fp, "this section" scopes a rule to the codes of the section (docs/contract/lint-report.md:234) -->
A notice whose code this section does not list may still carry data.

<!-- silent: fp, "this section" inside a parenthesis (docs/contract/policies.md:154) -->
The rule reads one field (the record bullet in this section).

<!-- silent: fp, "this section" after a noun phrase (docs/contract/policies.md:517) -->
The tables in this section give the meaning of the codes that the contract names.

<!-- fires: tp, a sentence that opens with "This section" restates the heading -->
<!-- matches: This section -->
This section explains the loader.

<!-- fires: tp, a later sentence that opens with "This chapter" -->
<!-- matches: This chapter -->
The loader is small. This chapter covers installation.

<!-- fires: tp, an opener with "In this section" -->
<!-- matches: In this section -->
In this section we cover retries.

<!-- fires: tp, a sentence that opens with "The following section" -->
<!-- matches: The following section -->
The following section lists the flags.

<!-- The r1 table: each sentence pins one boundary of the class. -->

<!-- fires: tp, an opener after a decorative emoji -->
<!-- matches: This section -->
😀 This section explains the loader.

<!-- fires: tp, a bold opener -->
<!-- matches: This section -->
**This section** explains the loader.

<!-- fires: tp, an opener with in the sections that follow -->
<!-- matches: In the sections that follow -->
In the sections that follow, we cover retries.

<!-- fires: tp, an opener in a block quote -->
<!-- matches: This section -->
> This section explains the loader.

<!-- fires: tp, an opener in a numbered list item -->
<!-- matches: This section -->
1. This section lists the flags.

<!-- fires: tp, a later sentence that opens with in the chapters that follow -->
<!-- matches: In the chapters that follow -->
The loader is small. In the chapters that follow, we cover it.

<!-- fires: tp, an opener after a quotation mark -->
<!-- matches: This section -->
"This section explains retries."

<!-- silent: in the sections that follow after a noun phrase -->
The limits in the sections that follow are binding.

<!-- silent: the following section after a verb phrase -->
Read the notes in the following section first.

<!-- silent: this chapter after a preposition -->
Rules from this chapter apply to plugins.

<!-- silent: in this section between commas -->
The fields, in this section, are optional.

<!-- silent: in the sections that follow after a subject -->
Each flag in the sections that follow is optional.

<!-- silent: this module inside a verb phrase -->
See the rules in this module for details.

<!-- silent: this section in a relative clause -->
The data that this section holds is frozen.

<!-- fires: tp, an opener after a word in a script that sets no space between sentences -->
<!-- matches: This section -->
日本語 This section explains the loader.

<!-- fires: tp, the following section after a CJK word -->
<!-- matches: The following section -->
日本語 The following section lists the flags.

<!-- silent: this section after a Cyrillic word in the same sentence -->
Это слово this section не трогает.
