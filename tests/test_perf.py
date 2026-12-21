from __future__ import annotations

import json
import sys
from pathlib import Path

import pytest

from scripts.perf.perf import (
    ROOT,
    _run_hyperfine,
    filter_scenarios,
    load_scenarios,
    regression,
)


@pytest.mark.parametrize(
    ("base", "head", "ratio", "delta_ms", "expected"),
    [
        (1.0, 1.30, 1.25, 50, True),
        (1.0, 1.30, 1.30, 50, False),
        (1.0, 1.20, 1.10, 200, False),
        (1.0, 1.30, 1.25, 299.999, True),
        (1.0, 1.30, 1.25, 300.001, False),
        (0.0, 0.2, 1.25, 50, True),
        (0.0, 0.0, 1.25, 0, False),
    ],
)
def test_regression_requires_ratio_and_absolute_delta(
    base: float, head: float, ratio: float, delta_ms: float, expected: bool
) -> None:
    assert regression(base, head, ratio, delta_ms) is expected


@pytest.mark.pre30_2x
def test_benchmarks_never_run_in_the_repository(tmp_path: Path, monkeypatch) -> None:
    """`setup` and `init` scenarios write steering files to their cwd."""
    record = tmp_path / "cwd.txt"
    fake = tmp_path / "hyperfine"
    fake.write_text(
        "#!/bin/sh\n"
        f'pwd > "{record}"\n'
        "while [ $# -gt 0 ]; do\n"
        '  if [ "$1" = "--export-json" ]; then printf \'{"results": []}\' > "$2"; fi\n'
        "  shift\n"
        "done\n",
        encoding="utf-8",
    )
    fake.chmod(0o755)
    monkeypatch.setenv("PERF_HYPERFINE", str(fake))
    directory = tmp_path / "results"
    directory.mkdir()
    scenario = filter_scenarios(load_scenarios(), "startup setup claude")

    _run_hyperfine(scenario, directory, runs=1, base_python=sys.executable)

    cwd = Path(record.read_text(encoding="utf-8").strip()).resolve()
    assert cwd != ROOT.resolve() and ROOT.resolve() not in cwd.parents
    assert directory.resolve() in cwd.parents
    assert json.loads((directory / "hyperfine.json").read_text())["results"] == []
