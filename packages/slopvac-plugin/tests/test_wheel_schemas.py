"""The built wheel vendors the protocol schemas byte for byte.

The test builds the wheel the way the SDK release does: ``uv build`` makes the
sdist and then the wheel from that sdist. The release runs only on tags, so this
test is what catches a stale or missing vendored schema before a tag.
"""

import os
import shutil
import subprocess
import zipfile
from pathlib import Path

import pytest

REPO = Path(__file__).parents[3]
PACKAGE = REPO / "packages" / "slopvac-plugin"
SCHEMAS = REPO / "schemas" / "v3"
VENDORED = (
    "plugin-protocol.schema.json",
    "common.schema.json",
    "conformance/plugin-protocol/binary-extractor-inputs.json",
    "conformance/plugin-protocol/binary-unknown-format.json",
)


def find_uv() -> str:
    """The uv executable; CI sets SLOPVAC_REQUIRE_UV so a missing uv fails there."""
    uv = shutil.which("uv")
    if uv is not None:
        return uv
    if os.environ.get("SLOPVAC_REQUIRE_UV"):
        raise AssertionError("uv is absent")
    pytest.skip("uv is absent")
    raise AssertionError("unreachable")


def test_the_wheel_built_from_the_sdist_vendors_the_schemas_byte_for_byte(tmp_path):
    uv = find_uv()
    # Build from a copy, so the build leaves nothing in the checkout.
    source = tmp_path / "src" / "packages" / "slopvac-plugin"
    shutil.copytree(
        PACKAGE,
        source,
        ignore=shutil.ignore_patterns("__pycache__", "dist", "tests"),
    )
    shutil.copytree(SCHEMAS, source.parents[1] / "schemas" / "v3")
    dist = tmp_path / "dist"
    subprocess.run(
        [uv, "build", "--out-dir", str(dist), str(source)],
        check=True,
        timeout=600,
    )
    (wheel,) = dist.glob("*.whl")
    with zipfile.ZipFile(wheel) as archive:
        names = set(archive.namelist())
        for name in VENDORED:
            member = f"slopvac_plugin/schemas/{name}"
            assert member in names, f"{member} is missing from {wheel.name}"
            assert archive.read(member) == (SCHEMAS / name).read_bytes(), name
