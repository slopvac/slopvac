"""The slopvac-plugin SDK builds from its sdist, and the wheel carries the schemas.

pip builds a wheel from the sdist when no wheel fits, so a broken sdist breaks
installs. These tests build the package the way PyPI users get it.
"""

from __future__ import annotations

import shutil
import subprocess
import tarfile
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "packages" / "slopvac-plugin"
SCHEMAS = ("plugin-protocol.schema.json", "common.schema.json")

pytestmark = pytest.mark.skipif(shutil.which("uv") is None, reason="needs uv")


@pytest.fixture(scope="module")
def dist(tmp_path_factory: pytest.TempPathFactory) -> Path:
    out = tmp_path_factory.mktemp("dist")
    # Without --sdist or --wheel, uv builds the sdist and then the wheel from it.
    done = subprocess.run(
        ["uv", "build", "--quiet", "--out-dir", str(out), str(PACKAGE)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    return out


def test_the_wheel_builds_from_the_sdist(dist: Path) -> None:
    assert sorted(p.name for p in dist.iterdir() if p.suffix in {".whl", ".gz"}) == [
        f"slopvac_plugin-{_version()}-py3-none-any.whl",
        f"slopvac_plugin-{_version()}.tar.gz",
    ]


def test_the_wheel_carries_the_repository_schemas(dist: Path) -> None:
    (wheel,) = dist.glob("*.whl")
    with zipfile.ZipFile(wheel) as archive:
        for name in SCHEMAS:
            shipped = archive.read(f"slopvac_plugin/schemas/{name}")
            assert shipped == (ROOT / "schemas" / "v3" / name).read_bytes(), name


def test_the_sdist_carries_the_schemas_but_no_repository_paths(dist: Path) -> None:
    (sdist,) = dist.glob("*.tar.gz")
    with tarfile.open(sdist) as archive:
        names = archive.getnames()
    prefix = f"slopvac_plugin-{_version()}/"
    for name in SCHEMAS:
        assert f"{prefix}schemas/{name}" in names
    assert not [n for n in names if ".." in n]


def _version() -> str:
    import tomllib

    project = tomllib.loads((PACKAGE / "pyproject.toml").read_text(encoding="utf-8"))
    return project["project"]["version"]
