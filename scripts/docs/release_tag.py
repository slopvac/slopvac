"""Decide whether the docs deploy may publish: the release tag the site links must exist.

    python3 scripts/docs/release_tag.py                  # check origin for v<release>
    python3 scripts/docs/release_tag.py --remote <url>

The site describes the release that the workspace version leads to, and links its files at
the tag ``v<release>`` (build_site.py ``RELEASE_TAG``). A site built before that tag is pushed
would link a missing tag, so the deploy job of docs-deploy.yml publishes only when the tag
exists on the remote. Without it, the live site stays as it is.

Writes ``deploy=true`` or ``deploy=false`` to the file that ``GITHUB_OUTPUT`` names, or to
standard output without it. A missing tag also prints a workflow notice. Exit 0 for either
answer, and 1 when the remote cannot be read, so a network failure fails the job instead of
skipping the deploy. Uses only the standard library and git.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tomllib
from collections.abc import Sequence
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# `git ls-remote --exit-code` exits 2 when no ref matches.
NO_MATCHING_REF = 2


def release_version(version: str) -> str:
    """The release that ``version`` leads to: ``1.2.3`` for ``1.2.3`` and for its candidates."""
    return version.split("-", 1)[0]


def release_tag(root: Path = ROOT) -> str:
    """The tag the site links: ``v`` and the release of the workspace version."""
    cargo = tomllib.loads((root / "Cargo.toml").read_text())
    return f"v{release_version(cargo['workspace']['package']['version'])}"


def tag_exists(remote: str, tag: str, cwd: Path = ROOT) -> bool:
    """Whether ``remote`` has the tag ``tag``. Raises ``RuntimeError`` when git cannot read it."""
    done = subprocess.run(
        ["git", "ls-remote", "--exit-code", "--tags", remote, f"refs/tags/{tag}"],
        cwd=cwd,
        capture_output=True,
        text=True,
        check=False,
    )
    if done.returncode == 0:
        return True
    if done.returncode == NO_MATCHING_REF:
        return False
    raise RuntimeError(f"git ls-remote {remote} failed ({done.returncode}): {done.stderr.strip()}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--remote", default="origin", help="the remote to read (default: origin)")
    parser.add_argument("--root", type=Path, default=ROOT, help="the checkout (default: this one)")
    args = parser.parse_args(argv)
    tag = release_tag(args.root)
    try:
        deploy = tag_exists(args.remote, tag, args.root)
    except RuntimeError as err:
        print(f"::error::{err}", file=sys.stderr)
        return 1
    if not deploy:
        print(
            f"::notice::The release tag {tag} is not on {args.remote}: the site links it, "
            "so this run deploys nothing and the live site stays as it is."
        )
    line = f"deploy={'true' if deploy else 'false'}\n"
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as sink:
            sink.write(line)
    else:
        sys.stdout.write(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
