"""The maturin wheel build asks Cargo for no feature of the binding.

The binding's `stub-gen` feature turns on pyo3's `experimental-inspect` and pulls in the stub
generator, so it must stay out of the wheel (crates/slopvac-plugin-py/tests/stub_isolation.rs
checks the Cargo side).
"""

import tomllib
from pathlib import Path

PYPROJECT = Path(__file__).parents[1] / "pyproject.toml"
FEATURE_KEYS = {"features", "all-features", "no-default-features"}


def _strings(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for item in value.values():
            yield from _strings(item)
    elif isinstance(value, list):
        for item in value:
            yield from _strings(item)


def _keys(value):
    if isinstance(value, dict):
        for key, item in value.items():
            yield key
            yield from _keys(item)
    elif isinstance(value, list):
        for item in value:
            yield from _keys(item)


def test_the_maturin_settings_enable_no_feature():
    maturin = tomllib.loads(PYPROJECT.read_text(encoding="utf-8"))["tool"]["maturin"]
    assert maturin["manifest-path"] == "../../crates/slopvac-plugin-py/Cargo.toml"
    assert FEATURE_KEYS.isdisjoint(_keys(maturin)), maturin
    # Cargo arguments passed through another key, such as `args`, would name it too.
    assert not any("stub-gen" in s for s in _strings(maturin)), maturin
