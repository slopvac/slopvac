# Command-line output

## JSON paths

`lint --format json` and `plugins list --format json` write a file path as a JSON string. The decoded string is the path as the command holds it. For `plugins list` that is the expanded path of a file that the loader found, not the glob of the manifest (plugins.md, section 8.1).

The wire form differs from the decoded one. A JSON writer escapes U+0000 to U+001F, so a control character in a path appears as an escape in the document, and a reader that decodes it gets the character back. Neither command neutralizes control characters or bidirectional text in the decoded path.

The convention for neutralizing them is pending under bead `.21.42`, an owner decision. It applies to both commands. Until then, a program that reads these paths treats them as untrusted text.
