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
