"""Check that GitHub's latest release of a repository is a stable app release, ``vX.Y.Z``.

GitHub marks one release as the repository's latest, and ``releases/latest`` returns it.
The install docs and older ``slopvac self update`` builds read that release, so a plugin or SDK
release that GitHub marks as latest breaks them (slopvac-8l4.13.177). The release gate runs this
check as its ``latest-release`` item, and the nightly runs it as a job::

    python3 scripts/release/latest_release.py OWNER/NAME

It reads ``gh api repos/OWNER/NAME/releases/latest``. Exit 0 when that release is a published
``vX.Y.Z`` whose `draft` and `prerelease` flags are both boolean false, 1 when it is anything
else, and 2 when the reply cannot be read, which includes a flag that is missing or not a boolean.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from collections.abc import Callable, Sequence

_NUM = r"(?:0|[1-9][0-9]*)"
STABLE_APP_TAG = re.compile(rf"v{_NUM}\.{_NUM}\.{_NUM}")

Runner = Callable[[Sequence[str]], subprocess.CompletedProcess[str]]


def problem(release: object) -> str | None:
    """Why ``release`` may not be the latest release, or None when it may.

    Raises TypeError or ValueError when ``release`` is not a release object.
    """
    if not isinstance(release, dict):
        raise TypeError("the latest release is not a JSON object")
    tag = release.get("tag_name")
    if not isinstance(tag, str):
        raise ValueError("the latest release has no string `tag_name`")
    for flag in ("draft", "prerelease"):
        if not isinstance(release.get(flag), bool):
            raise ValueError(f"the latest release has no boolean `{flag}`")
    fix = (
        "Mark the newest vX.Y.Z release as latest (`gh release edit vX.Y.Z --latest`), and "
        "publish every plugin and SDK release with `--latest=false`."
    )
    if STABLE_APP_TAG.fullmatch(tag) is None:
        return f"GitHub's latest release is {tag}, not a stable app release vX.Y.Z. {fix}"
    if release.get("draft") is True or release.get("prerelease") is True:
        return f"GitHub's latest release {tag} is a draft or a prerelease. {fix}"
    return None


def run_process(argv: Sequence[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, capture_output=True, text=True, check=False)


def fetch(repo: str, runner: Runner = run_process) -> object:
    """The ``releases/latest`` reply of ``repo``; RuntimeError or ValueError when unreadable."""
    path = f"repos/{repo}/releases/latest"
    done = runner(["gh", "api", path])
    if done.returncode != 0:
        raise RuntimeError(f"gh api {path}: {done.stderr.strip() or 'failed'}")
    try:
        return json.loads(done.stdout)
    except json.JSONDecodeError as err:
        raise ValueError(f"gh api {path}: output is not JSON ({err.msg})") from err


def main(argv: Sequence[str] | None = None, runner: Runner = run_process) -> int:
    args = sys.argv[1:] if argv is None else list(argv)
    if len(args) != 1:
        print("usage: latest_release.py OWNER/NAME", file=sys.stderr)
        return 2
    try:
        bad = problem(fetch(args[0], runner))
    except FileNotFoundError as err:
        print(f"error: {err.filename} is not installed", file=sys.stderr)
        return 2
    except (RuntimeError, TypeError, ValueError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    if bad:
        print(f"error: {bad}", file=sys.stderr)
        return 1
    print("GitHub's latest release is a stable app release")
    return 0


if __name__ == "__main__":
    sys.exit(main())
