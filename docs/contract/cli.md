# Command-line output

## JSON paths

`lint --format json` and `plugins list --format json` write a file path as a JSON string. The decoded string is the path as the command holds it. For `plugins list` that is the expanded path of a file that the loader found, not the glob of the manifest (plugins.md, section 8.1).

The wire form differs from the decoded one. Both commands write through the shared JSON writer. It escapes the C0 controls as JSON requires, with the short forms such as `\n` and `\t` where JSON has one. It spells the C1 controls and the bidirectional characters in a path as lowercase `\uXXXX` escapes (`json_document` in `crates/slopvac-sanitize/src/lib.rs`); [lint-report.md](lint-report.md#read-a-report) lists the code points. A terminal or editor that shows the raw document shows the escape instead of its effect.

A reader that decodes the document gets the exact path back, characters included. A program that shows a decoded path treats it as untrusted text.
