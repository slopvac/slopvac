"""Decide whether the docs deploy may publish: the release tag the site links must exist.

    python3 scripts/docs/release_tag.py --built <sha>                 # main: check origin
    python3 scripts/docs/release_tag.py --built <sha> --tag vX.Y.Z    # after the release
    python3 scripts/docs/release_tag.py --built <sha> --remote <url>

The site describes the release that the workspace version leads to, and links its files at
the tag ``v<release>`` (build_site.py ``RELEASE_TAG``). A site built before that tag is pushed
would link a missing tag, so the deploy job of docs-deploy.yml publishes only when the tag
exists on the remote. Without it, the live site stays as it is.

``--tag`` is the path of the post-release dispatch (release-after.yml), which publishes the
announced release while main may already have moved on. The checkout must be the commit that
the stable tag ``vX.Y.Z`` names on the remote, and its workspace version must be ``X.Y.Z``; a
candidate tag, a missing tag or any other checkout fails. In both paths ``--built`` is the
commit the site was built from, and it must be the checkout's commit.

Writes ``deploy=true`` or ``deploy=false`` to the file that ``GITHUB_OUTPUT`` names, or to
standard output without it. A missing tag on main also prints a workflow notice. Exit 0 for
either answer, and 1 when the remote cannot be read or a check of the post-release path or of
the built commit fails, so the job fails instead of skipping the deploy. Uses only the standard
library and git.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tomllib
from collections.abc import Sequence
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# `git ls-remote --exit-code` exits 2 when no ref matches.
NO_MATCHING_REF = 2
# The tag of a stable release (scripts/release_provenance.py `_STABLE_TAG`).
_NUM = r"(?:0|[1-9][0-9]*)"
STABLE_TAG = re.compile(rf"v(?P<version>{_NUM}\.{_NUM}\.{_NUM})")


class CheckError(Exception):
    """A check that must fail the job rather than skip the deploy."""


def release_version(version: str) -> str:
    """The release that ``version`` leads to: ``1.2.3`` for ``1.2.3`` and for its candidates."""
    return version.split("-", 1)[0]


def workspace_version(root: Path) -> str:
    cargo = tomllib.loads((root / "Cargo.toml").read_text())
    return cargo["workspace"]["package"]["version"]


def release_tag(root: Path = ROOT) -> str:
    """The tag the site links: ``v`` and the release of the workspace version."""
    return f"v{release_version(workspace_version(root))}"


def git(root: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args], cwd=root, capture_output=True, text=True, check=False
    )


def tag_commit(remote: str, tag: str, cwd: Path = ROOT) -> str | None:
    """The commit ``tag`` names on ``remote``, or None without it. Raises ``CheckError`` when
    git cannot read the remote."""
    ref = f"refs/tags/{tag}"
    done = git(cwd, "ls-remote", "--exit-code", "--tags", remote, ref, f"{ref}^{{}}")
    if done.returncode == NO_MATCHING_REF:
        return None
    if done.returncode != 0:
        raise CheckError(f"git ls-remote {remote} failed ({done.returncode}): {done.stderr.strip()}")
    refs: dict[str, str] = {}
    for line in done.stdout.splitlines():
        sha, _, name = line.partition("\t")
        refs[name] = sha
    # An annotated tag lists the tag object and, peeled, the commit it names.
    return refs.get(f"{ref}^{{}}", refs.get(ref))


def checkout_commit(root: Path) -> str:
    done = git(root, "rev-parse", "HEAD")
    if done.returncode != 0:
        raise CheckError(f"git rev-parse HEAD failed in {root}: {done.stderr.strip()}")
    return done.stdout.strip()


def check_release_checkout(remote: str, tag: str, root: Path) -> None:
    """Require ``root`` to be the commit of the stable ``tag`` on ``remote``, at its version."""
    stable = STABLE_TAG.fullmatch(tag)
    if stable is None:
        raise CheckError(f"{tag} is not a stable release tag (vX.Y.Z): the site publishes none")
    commit = tag_commit(remote, tag, root)
    if commit is None:
        raise CheckError(f"the release tag {tag} is not on {remote}")
    head = checkout_commit(root)
    if head != commit:
        raise CheckError(f"the checkout is {head}, not {commit}, the commit of {tag}")
    version = workspace_version(root)
    if version != stable["version"]:
        raise CheckError(f"the workspace version at {tag} is {version}, not {stable['version']}")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").partition("\n")[0])
    parser.add_argument("--remote", default="origin", help="the remote to read (default: origin)")
    parser.add_argument("--root", type=Path, default=ROOT, help="the checkout (default: this one)")
    parser.add_argument("--built", required=True, help="the commit the site was built from")
    parser.add_argument("--tag", help="the announced stable release tag to publish")
    args = parser.parse_args(argv)
    try:
        head = checkout_commit(args.root)
        if args.built != head:
            raise CheckError(f"the site was built from {args.built!r}, not from the checkout {head}")
        if args.tag:
            check_release_checkout(args.remote, args.tag, args.root)
            tag, deploy = args.tag, True
        else:
            tag = release_tag(args.root)
            deploy = tag_commit(args.remote, tag, args.root) is not None
    except CheckError as err:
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
