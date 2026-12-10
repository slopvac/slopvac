"""Write `evals/NOTICE`, the attribution for every committed upstream document.

python -m evals.notice
"""

from __future__ import annotations

import re
from collections import defaultdict
from typing import Any

from . import corpuslib as lib

HEADER = """\
Third-party text in evals/corpus
================================

The files under evals/corpus are excerpts of public documents, kept as test
data for the Slopvac eval corpus. Each is released by its authors under the
licence named below. The only changes are line-ending normalisation and, where
the manifest lists a `lines` range, cutting the file to that range. The
manifest (manifest.json) gives the exact upstream URL, pinned commit and
SHA-256 for every file.

The cached documents that evals.fetch downloads are not redistributed here.

The files licensed CC-BY-SA-4.0 are all in evals/corpus/vendor-docs. Each
stays under that licence, and so does any adaptation of it. The ShareAlike
term covers those files only, not the rest of this repository.

A licence such as "CC-BY-4.0 AND MIT" means the prose is under the first
licence and the code samples in it under the second, as the upstream
repository states. The licence texts and notices that the listed licences
require follow the list of repositories.

The GoogleCloudPlatform/community tutorials have authors from Google and from
its user community; each tutorial names its author.

"""


# Licence texts that a redistribution must carry. Each applies with the copyright
# line of every repository listed under that licence above.
NOTICE_TEXTS = {
    "MIT": """\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.""",
    "ISC": """\
Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY
AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR
OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.""",
    "BSD-3-Clause": """\
Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.""",
    "Apache-2.0": """\
Licensed under the Apache License, Version 2.0. The full text is the LICENSE
file at the root of this repository, and
https://www.apache.org/licenses/LICENSE-2.0.""",
    "CC-BY-4.0": "https://creativecommons.org/licenses/by/4.0/legalcode",
    "CC-BY-SA-4.0": "https://creativecommons.org/licenses/by-sa/4.0/legalcode",
}


def licence_ids(licence: str) -> list[str]:
    """Every SPDX id in an expression such as `CC-BY-4.0 AND MIT`."""
    return [t for t in re.split(r" (?:AND|OR) ", licence) if t]


def appendix(licences: set[str]) -> str:
    ids = sorted({i for lic in licences for i in licence_ids(lic)} & set(NOTICE_TEXTS))
    parts = []
    for ident in ids:
        title = f"{ident} terms"
        parts.append(f"{title}\n{'-' * len(title)}\n\n{NOTICE_TEXTS[ident]}\n")
    return "\n".join(parts)


def render(manifest: dict[str, Any]) -> str:
    by_repo: dict[str, list[dict[str, Any]]] = defaultdict(list)
    for doc in manifest["documents"]:
        if doc["committed"]:
            by_repo[doc["source"]["repo"]].append(doc)
    blocks = []
    for repo in sorted(by_repo):
        docs = by_repo[repo]
        info = manifest["repos"].get(repo, {})
        licences = sorted({d["license"] for d in docs})
        commits = sorted(
            {
                d["source"].get("commit", "")[:12]
                for d in docs
                if d["source"].get("commit")
            }
        )
        lines = [
            f"{repo}",
            f"  Source:    https://github.com/{repo}",
            f"  Licence:   {', '.join(licences)}",
            f"  Copyright: {info.get('copyright') or 'The ' + repo + ' authors'}",
            f"  Files:     {len(docs)} ({', '.join(sorted({d['genre'] for d in docs}))})",
        ]
        if commits:
            lines.append(f"  Commits:   {', '.join(commits)}")
        blocks.append("\n".join(lines))
    used = {d["license"] for docs in by_repo.values() for d in docs}
    return HEADER + "\n\n".join(blocks) + "\n\n\n" + appendix(used)


def main() -> int:
    manifest = lib.load_manifest()
    (lib.EVALS_DIR / "NOTICE").write_text(render(manifest), encoding="utf-8")
    print("NOTICE written")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
