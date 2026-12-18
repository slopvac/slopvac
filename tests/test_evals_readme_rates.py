from __future__ import annotations

from pathlib import Path

README = Path(__file__).resolve().parents[1] / "evals" / "README.md"


def test_readme_does_not_claim_intervals_for_plain_ratios() -> None:
    """`human_per_100_words` and `llm_per_100_words` are plain ratios in the scorecard."""
    text = README.read_text(encoding="utf-8")
    assert "Each rate carries a Wilson interval" not in text
    assert "`human_per_100_words` and `llm_per_100_words` are plain ratios" in text
