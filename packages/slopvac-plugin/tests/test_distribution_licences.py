"""The built SDK wheel carries its licence and the third-party notices.

The tests read the installed distribution, which maturin built from pyproject.toml.
"""

from importlib.metadata import distribution
from pathlib import Path

import pytest


@pytest.mark.parametrize(
    ("name", "content"),
    [("LICENSE", "Apache License"), ("THIRD-PARTY-NOTICES", "\npyo3 ")],
)
def test_the_wheel_carries_its_licence_files(name, content):
    (member,) = [
        path
        for path in distribution("slopvac-plugin").files or []
        if path.parts[-2:] == ("licenses", name)
    ]
    assert content in Path(member.locate()).read_text("utf-8")
