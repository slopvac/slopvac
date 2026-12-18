from __future__ import annotations

import re
from pathlib import Path

README = Path(__file__).resolve().parents[1] / "evals" / "README.md"

INTERVAL_METRICS = [
    "pooled recall",
    "seeded recall",
    "adjudicated recall",
    "control false-positive rate",
    "labelled precision",
]
PLAIN_RATIOS = ["human_per_100_words", "llm_per_100_words"]


def _sentence(text: str, marker: str) -> str:
    return next(s for s in re.split(r"(?<=\.)\s+", text) if marker in s)


def test_readme_does_not_claim_intervals_for_plain_ratios() -> None:
    """The two per-100-words rates are plain ratios; every other rate has intervals."""
    text = README.read_text(encoding="utf-8")
    assert "Each rate carries a Wilson interval" not in text
    plain = _sentence(text, "plain ratios")
    assert plain == (
        "`human_per_100_words` and `llm_per_100_words` are plain ratios with no interval."
    )
    interval = _sentence(text, "carry a Wilson interval")
    assert "Wilson interval" in interval
    assert "bootstrap interval" in interval
    assert (
        "The bootstrap interval is present when `--resamples` is above 0 and null otherwise."
        in text
    )
    for name in INTERVAL_METRICS:
        assert name in interval.lower(), name
    for name in PLAIN_RATIOS:
        assert name not in interval, name
