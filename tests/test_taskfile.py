"""The Taskfile keeps every recipe name the justfile had."""

from __future__ import annotations

from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]

# The recipe names of the retired justfile, as `just --summary` listed them. The `perf` recipes
# went with the 2.x profiling tools, and `eval-baseline` with the 2.x engine: it rewrote the
# recorded 2.x baseline.
FORMER_RECIPES = {
    "accuracy-baseline", "bench", "contract", "coverage", "doc-rust", "docs",
    "docs-check", "docs-site", "eval-ab", "eval-diagrams",
    "eval-ratchet", "eval-run", "eval-score", "fuzz", "generated", "lint",
    "mutants", "release", "schemas", "sync-release-please",
}  # fmt: skip


def test_every_former_recipe_is_a_task():
    tasks = yaml.safe_load((ROOT / "Taskfile.yml").read_text("utf-8"))["tasks"]
    assert FORMER_RECIPES <= set(tasks)
