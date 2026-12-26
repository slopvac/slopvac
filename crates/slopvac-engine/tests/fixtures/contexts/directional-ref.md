<!-- rule: core:prose-craft.directional-ref -->

<!-- silent: fp, a table cell that points at the paragraph after the table, which has no heading to name (fuzz/README.md:198); slopvac-8l4.24.91 -->
| Target | Input |
| --- | --- |
| `plugin_frame` | One parser byte, then the parser's input. See below. |

The first byte picks the parser, and the rest of the input goes to it.

<!-- fires: tp, "see below" in a paragraph -->
<!-- matches: See below -->
See below.

<!-- fires: tp, "the table below" in a paragraph -->
<!-- matches: the table below -->
Set the token as the table below shows.

<!-- fires: tp, "listed below" in a paragraph -->
<!-- matches: listed below -->
The options listed below are required.

<!-- fires: tp, a spatial reference in a table cell is a UI instruction -->
<!-- matches: on the right -->
| Step | Action |
| --- | --- |
| Save | Use the button on the right. |

<!-- fires: tp, a left-hand panel in a table cell -->
<!-- matches: in the left panel -->
| Setting | Where |
| --- | --- |
| Theme | Open it in the left panel. |

<!-- silent: fp, a table cell that points at the text before the table -->
The `mode` key picks how the gate scores a file.

| Field | Meaning |
| --- | --- |
| `mode` | The mode described above. |

<!-- fires: tp, a spatial reference in another sentence of a cell that points below -->
<!-- matches: on the right -->
| Step | Action |
| --- | --- |
| Save | The fields are listed below. Use the button on the right. |

<!-- fires: tp, a spatial reference in the same cell sentence as a pointer above keeps both findings -->
<!-- matches: See above | to the right -->
| Step | Action |
| --- | --- |
| Save | See above or look to the right. |

<!-- fires: tp, a scroll direction in the same cell sentence as a pointer below keeps both findings (PR review r2) -->
<!-- matches: See below | scroll left -->
| Step | Action |
| --- | --- |
| Save | See below or scroll left. |

<!-- fires: tp, a modified side phrase in the same cell sentence as a pointer below keeps the pointer finding (PR review r3) -->
<!-- matches: See below -->
| Step | Action |
| --- | --- |
| Save | See below or scroll to the far right. |

<!-- fires: tp, a side phrase with "far" and no article keeps the pointer finding -->
<!-- matches: See above -->
| Step | Action |
| --- | --- |
| Save | See above, in the column at far left. |

<!-- fires: tp, a superlative side word keeps the pointer finding -->
<!-- matches: See below -->
| Step | Action |
| --- | --- |
| Save | See below, in the rightmost column. |

<!-- silent: fp, a table cell that points below and uses right as a noun, not a side -->
| Notice | Detail |
| --- | --- |
| Denial | See below for your right to appeal. |

You can appeal within 30 days of the decision.
