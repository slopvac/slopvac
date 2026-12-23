"""Stage the assembled guides and landing page outside ``build/`` and ``dist/`` and lint them.

    uv run python scripts/docs/lint_guides.py --binary target/debug/slopvac

The guides and the site's landing page (``landing.py``, as plain Markdown) are linted with the repository's own ``slopvac.toml`` (profile ``normal``),
not the relaxed ``docs/site-lint.toml`` that covers generated rule-data pages. The run
fails on exit 1 or 2, on a staged page count of zero, and when the count differs from
the guide inventory of the build plus the landing page, and when the lint report does not name every staged
page as a document.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import build_site
import scenarios

_TRUST = Path(__file__).resolve().parents[1] / "ci" / "terms_trust.py"


def pinned_trust() -> str:
    """The ``SLOPVAC_TRUST`` hash of the prose gate, from the one file that holds it.

    The root ``slopvac.toml`` lists the ``terms`` plugin, and the isolated home of this run
    records no trust, so the run needs the same hash the prose gate uses.
    """
    done = subprocess.run(
        [sys.executable, str(_TRUST), "--print-validated", str(build_site.ROOT / ".slopvac" / "ci-trust.txt")],
        capture_output=True, text=True, check=False,
    )
    if done.returncode != 0:
        raise SystemExit(done.stderr.strip() or "the terms trust pin is invalid")
    return done.stdout.strip()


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


def stage_landing(text: str, directory: Path) -> Path:
    """Write the assembled landing page as ``landing.md`` under ``directory``."""
    target = directory / "landing.md"
    target.write_text(text, encoding="utf-8")
    return target


def inventory_count(pages: dict[str, str]) -> int:
    return sum(1 for p in pages if p.startswith("guides/") and p.endswith(".md"))


def lint(binary: Path, staged: list[Path], expected: int) -> int:
    """Lint the staged pages and check the report names every one of them.

    A page that the config skips would leave a clean run with incomplete coverage, so the
    structured report must hold one document per staged page and nothing else.
    """
    if not staged or len(staged) != expected:
        print(f"staged {len(staged)} guide pages, inventory has {expected}", file=sys.stderr)
        return 2
    config = build_site.ROOT / "slopvac.toml"
    cwd = Path(os.path.commonpath([p.parent for p in staged]))
    with tempfile.TemporaryDirectory() as home:
        env = scenarios.scenario_env(Path(home), binary) | {"SLOPVAC_TRUST": pinned_trust()}
        done = subprocess.run(
            [str(binary), "--offline", "lint", "--format", "json", "--config", str(config),
             *map(str, staged)],
            env=env, cwd=cwd, capture_output=True, text=True, check=False,
        )
    try:
        report = json.loads(done.stdout)
        linted = sorted((cwd / d["path"]).resolve() for d in report["documents"])
    except (ValueError, KeyError, TypeError):
        print(f"no lint report on standard output; exit {done.returncode}\n{done.stderr}", file=sys.stderr)
        return 2
    for doc in report["documents"] if done.returncode else ():
        for f in doc["findings"]:
            print(f"{doc['path']}:{f['line']}: {f['rule_id']}: {f['message']}", file=sys.stderr)
    if linted != sorted(p.resolve() for p in staged):
        print(f"linted {len(linted)} documents, staged {len(staged)} pages", file=sys.stderr)
        return 2
    return done.returncode


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--binary", type=Path, default=None)
    args = parser.parse_args(argv)
    binary = (args.binary or build_site.slopvac_binary()).resolve()
    site = build_site.load_site()
    pages = build_site.build(site)
    with tempfile.TemporaryDirectory(prefix="docs-guides-") as tmp:
        staged = stage(pages, Path(tmp))
        landing = build_site.landing_page(pages, site)
        staged.append(stage_landing(landing.markdown(), Path(tmp)))
        return lint(binary, staged, inventory_count(pages) + 1)


if __name__ == "__main__":
    raise SystemExit(main())
