"""Check the 2.x oracle pin that tests/golden/v3/README.md names.

The committed 2.x expectations were recorded with the `golden.py` and hybrid launcher of
the last tree that held the 2.x package. The recipe names that tree by commit first; the
`slopvac-2x-oracle-final` tag is an alias for it. A commit that is not in this history,
or that lacks the tools, cannot reproduce the data.

Run with no arguments from a clone with full history; exits 1 and names each problem
when the pin does not hold. `tests/test_oracle_pin.py` imports `pin_problems`.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
README = Path("tests") / "golden" / "v3" / "README.md"
TAG = "slopvac-2x-oracle-final"
TOOLS = ("scripts/contract/golden.py", "scripts/contract/golden_reference.py")


def git(repo: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=False
    )


def pinned(text: str) -> tuple[str | None, str | None]:
    """The tag and the 40-character commit that the recipe in `text` names."""
    tag = re.search(r"^- tag: `([^`]+)`", text, re.MULTILINE)
    sha = re.search(r"^- commit: `([0-9a-f]{40})`$", text, re.MULTILINE)
    return (tag and tag.group(1), sha and sha.group(1))


def pin_problems(text: str, repo: Path = ROOT) -> list[str]:
    """What is wrong with the oracle pin that `text` names in `repo`; empty when it holds."""
    tag, sha = pinned(text)
    if tag != TAG:
        return [f"the recipe names tag {tag!r}, not {TAG!r}"]
    if sha is None:
        return ["the recipe names no 40-character oracle commit"]
    if git(repo, "cat-file", "-e", f"{sha}^{{commit}}").returncode != 0:
        return [f"{sha} is not a commit in this repository"]
    problems = []
    if git(repo, "merge-base", "--is-ancestor", sha, "HEAD").returncode != 0:
        problems.append(f"{sha} is not an ancestor of HEAD")
    problems += [
        f"{sha} has no {tool}"
        for tool in TOOLS
        if git(repo, "cat-file", "-e", f"{sha}:{tool}").returncode != 0
    ]
    if git(repo, "rev-parse", "-q", "--verify", f"refs/tags/{TAG}").returncode == 0:
        tagged = git(repo, "rev-parse", "-q", "--verify", f"refs/tags/{TAG}^{{commit}}")
        if tagged.returncode != 0:
            problems.append(f"tag {TAG} does not peel to a commit, so `git worktree add` cannot use it")
        elif tagged.stdout.strip() != sha:
            problems.append(f"tag {TAG} names {tagged.stdout.strip()}, not {sha}")
    return problems


def main() -> int:
    if git(ROOT, "rev-parse", "--is-shallow-repository").stdout.strip() == "true":
        print("oracle pin: a shallow clone cannot prove ancestry; fetch full history", file=sys.stderr)
        return 2
    problems = pin_problems((ROOT / README).read_text(encoding="utf-8"))
    for problem in problems:
        print(f"oracle pin: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
