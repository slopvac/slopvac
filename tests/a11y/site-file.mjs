// The file of a built site that answers a URL path, for check-site.mjs.
import { realpathSync, statSync } from "node:fs";
import path from "node:path";

// `name` is a decoded URL path; one that ends in / names its index.html. The result is the
// canonical path of a regular file below the canonical `root`, else null: neither a `..`
// segment nor a link may read a file outside the artifact.
export function siteFile(root, name) {
  try {
    const base = realpathSync(root);
    const file = realpathSync(path.join(base, name.endsWith("/") ? `${name}index.html` : name));
    return file.startsWith(base + path.sep) && statSync(file).isFile() ? file : null;
  } catch {
    return null;
  }
}
