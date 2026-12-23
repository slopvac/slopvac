| Outcome | Meaning | Wire form | Report and exit |
|---|---|---|---|
| `no-source` | A valid container with no embedded source for the format, such as a PNG without a draw.io chunk. | `outcome` `no-source`, no segments. | The host decides from the name. `.drawio.png`, `.excalidraw.png` and `.drawio.svg` promise a source, so the host adds `binary-no-source` to `unchecked`, and the run exits 2. Every other name, such as an explicitly included plain `.png` or `.svg`, promises none: the host adds an `info` notice `binary-no-source`, and the run exits 0. |
