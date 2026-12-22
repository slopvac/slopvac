"""Stage the assembled guides outside ``build/`` and ``dist/`` and lint them.

    uv run python scripts/docs/lint_guides.py --binary target/debug/slopvac

The guides are linted with the repository's own ``slopvac.toml`` (profile ``normal``),
not the relaxed ``docs/site-lint.toml`` that covers generated rule-data pages. The run
fails on exit 1 or 2, on a staged page count of zero, and when the count differs from
the guide inventory of the build.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

import build_site
import scenarios


def stage(pages: dict[str, str], directory: Path) -> list[Path]:
    """Write every ``guides/*.md`` page under ``directory`` and return the paths."""
    staged = []
    for path, text in sorted(pages.items()):
        if path.startswith("guides/") and path.endswith(".md"):
            target = directory / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8")
            staged.append(target)
    return staged


def inventory_count(pages: dict[str, str]) -> int:
    return sum(1 for p in pages if p.startswith("guides/") and p.endswith(".md"))


def lint(binary: Path, staged: list[Path], expected: int) -> int:
    if not staged or len(staged) != expected:
        print(f"staged {len(staged)} guide pages, inventory has {expected}", file=sys.stderr)
        return 2
    config = build_site.ROOT / "slopvac.toml"
    with tempfile.TemporaryDirectory() as home:
        env = scenarios.scenario_env(Path(home), binary)
        done = subprocess.run(
            [str(binary), "--offline", "lint", "--config", str(config), *map(str, staged)],
            env=env, cwd=staged[0].parent, check=False,
        )
    return done.returncode


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--binary", type=Path, default=None)
    args = parser.parse_args(argv)
    binary = (args.binary or build_site.slopvac_binary()).resolve()
    pages = build_site.build(build_site.load_site())
    with tempfile.TemporaryDirectory(prefix="docs-guides-") as tmp:
        staged = stage(pages, Path(tmp))
        return lint(binary, staged, inventory_count(pages))


if __name__ == "__main__":
    raise SystemExit(main())
