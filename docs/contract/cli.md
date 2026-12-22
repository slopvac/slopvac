# Command-line output

## JSON paths

`lint --format json` and `plugins list --format json` write file paths exactly as the command holds them. Neither command escapes control characters or bidirectional text in a path.

The escaping convention for JSON paths is pending under bead `.21.42`, an owner decision. Whatever it settles will apply to `plugins list` too. Until then, a program that reads these paths treats them as untrusted text.
