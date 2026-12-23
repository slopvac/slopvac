"""Shared isolation for the docs tests."""

from __future__ import annotations

import pytest


@pytest.fixture(autouse=True)
def _no_ambient_host_test_report(monkeypatch: pytest.MonkeyPatch) -> None:
    """docs-site.yml exports ``SLOPVAC_HOST_TESTS_JUNIT`` before pytest runs. A build that a
    test makes without a report must not read that passing report and open the recipe gates;
    a test that needs the variable sets it itself."""
    monkeypatch.delenv("SLOPVAC_HOST_TESTS_JUNIT", raising=False)
