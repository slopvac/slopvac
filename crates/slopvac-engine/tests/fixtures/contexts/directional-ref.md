<!-- rule: core:prose-craft.directional-ref -->

<!-- silent: fp, a table cell that points at the paragraph after the table, which has no heading to name (fuzz/README.md:198) -->
| Target | Input |
| --- | --- |
| `plugin_frame` | One parser byte, then the parser's input. See below. |

<!-- fires: tp, "see below" in a paragraph -->
<!-- matches: See below -->
See below.

<!-- fires: tp, "the table below" in a paragraph -->
<!-- matches: the table below -->
Set the token as the table below shows.

<!-- fires: tp, "listed below" in a paragraph -->
<!-- matches: listed below -->
The options listed below are required.
