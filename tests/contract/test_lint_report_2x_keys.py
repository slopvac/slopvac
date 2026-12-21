"""Every 2.x lint JSON key has a stated v3 fate in docs/contract/lint-report.md.

The 2.x report is the pydantic models in ``slopvac.report`` and ``slopvac.model``.
The spec lists each key as ``Model.field`` in code ticks, so a key added to or
removed from 2.x without a row here fails.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest

SPEC = Path(__file__).resolve().parents[2] / "docs" / "contract" / "lint-report.md"


def _models() -> tuple[type, ...]:
    # The 2.x package is imported here, not at the top: the recurring run does not install it.
    from slopvac.model import (
        AiRegisterSummary,
        CategoryScore,
        DocumentScore,
        Finding,
    )
    from slopvac.report import CategorySummary, LintReport, RunSummary

    return (
        LintReport,
        RunSummary,
        CategorySummary,
        DocumentScore,
        CategoryScore,
        Finding,
        AiRegisterSummary,
    )


FATES = {"preserve", "rename", "remove"}


def _spec_rows() -> dict[str, str]:
    rows: dict[str, str] = {}
    for line in SPEC.read_text(encoding="utf-8").splitlines():
        match = re.match(r"\|\s*`(\w+\.\w+)`\s*\|\s*(\w+)\s*\|", line)
        if match:
            rows[match.group(1)] = match.group(2)
    return rows


@pytest.mark.pre30_2x
def test_spec_lists_exactly_the_2x_keys() -> None:
    expected = {f"{m.__name__}.{name}" for m in _models() for name in m.model_fields}
    assert set(_spec_rows()) == expected


def test_every_row_names_a_known_fate() -> None:
    assert set(_spec_rows().values()) <= FATES
