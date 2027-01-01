"""``tests/a11y/site-file.mjs`` decides which file of the built site the axe step serves.

The step answers the browser from disk, so a request must never read outside the artifact.
Needs Node only; ``SLOPVAC_REQUIRE_NODE=1`` turns a missing Node into a failure, CI sets it.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

RESOLVER = Path(__file__).resolve().parents[1] / "a11y" / "site-file.mjs"
SCRIPT = (
    "const [url, root, ...names] = process.argv.slice(1);"
    "const { siteFile } = await import(url);"
    "console.log(JSON.stringify(names.map((name) => siteFile(root, name))));"
)


def test_only_a_regular_file_inside_the_site_root_is_served(tmp_path: Path) -> None:
    node = shutil.which("node")
    if node is None:
        if os.environ.get("SLOPVAC_REQUIRE_NODE"):
            pytest.fail("node is not on PATH and SLOPVAC_REQUIRE_NODE is set")
        pytest.skip("node is not on PATH (CI sets SLOPVAC_REQUIRE_NODE)")
    real = tmp_path / "real"
    (real / "a" / "index.html").mkdir(parents=True)
    (real / "index.html").write_text("home")
    (real / "b").mkdir()
    (real / "b" / "index.html").write_text("b")
    (tmp_path / "secret").write_text("secret")
    # A sibling whose name starts with the root's name is still outside it.
    (tmp_path / "real-sibling").write_text("secret")
    (real / "link-in").symlink_to(real / "index.html")
    (real / "link-out").symlink_to(tmp_path / "secret")
    (real / "dir-out").symlink_to(tmp_path)
    # The root itself may be a link: it is the canonical root that counts.
    root = tmp_path / "site"
    root.symlink_to(real)
    served = {
        "/": real / "index.html",
        "/b/": real / "b" / "index.html",
        "/link-in": real / "index.html",
    }
    refused = [
        "/missing",
        "/b",
        "/a/",
        "/index.html/x",
        "/../secret",
        "/b/../../secret",
        "/../real-sibling",
        "/link-out",
        "/dir-out/secret",
    ]
    done = subprocess.run(
        [
            node,
            "--input-type=module",
            "-e",
            SCRIPT,
            RESOLVER.as_uri(),
            str(root),
            *served,
            *refused,
        ],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    names = [*served, *refused]
    got = dict(zip(names, json.loads(done.stdout), strict=True))
    want = {name: str(path.resolve()) for name, path in served.items()}
    assert got == want | dict.fromkeys(names[len(served) :])
