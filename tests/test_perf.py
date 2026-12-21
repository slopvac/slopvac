from __future__ import annotations

import pytest

from scripts.perf.perf import regression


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
