"""The SDK smoke scripts judge a build by the checkout it was built from, not by their own.

wheels.yml runs scripts/ci/plugin-sdk-smoke.sh and scripts/ci/plugin-sdk-sdist-smoke.sh of the
run's commit on the checkout of the built commit, which may be an older tag without either script.
Each test here runs the scripts of this checkout on a build checkout that has no scripts/ and
licence data, examples and expected statuses of its own, with a wheel or an sdist that matches it.
The wheel's `slopvac-plugin-conformance` prints the report that each example directory holds, so
no native module is built.
"""

from __future__ import annotations

import base64
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
WHEEL_SMOKE = ROOT / "scripts/ci/plugin-sdk-smoke.sh"
SDIST_SMOKE = ROOT / "scripts/ci/plugin-sdk-sdist-smoke.sh"

LICENCE_EXPRESSION = "0BSD"
LICENCE_FILES = {"LICENSE": b"The build checkout's licence.\n", "THIRD-PARTY-NOTICES": b"No bundled library.\n"}
# The statuses each example of the build checkout gives; this checkout expects other cases.
STATUSES = {"fence-tagger": {"B1": "pass", "B2": "skip"}, "binary-extractor": {"B1": "pass"}}

METADATA = "\n".join(
    [
        "Metadata-Version: 2.4",
        "Name: slopvac-plugin",
        "Version: 1.0.0",
        f"License-Expression: {LICENCE_EXPRESSION}",
        *(f"License-File: {name}" for name in LICENCE_FILES),
        "Provides-Extra: conformance",
        "",
        "",
    ]
).encode()

CONFORMANCE = b"""import sys
from pathlib import Path


def main():
    sys.stdout.write(Path("report.json").read_text(encoding="utf-8"))
"""

# A PEP 517 backend in the sdist that hands over the prebuilt wheel next to it.
BACKEND = b"""import shutil
from pathlib import Path

WHEEL = Path(__file__).parent / "prebuilt" / "slopvac_plugin-1.0.0-py3-none-any.whl"


def get_requires_for_build_wheel(config_settings=None):
    return []


def build_wheel(wheel_directory, config_settings=None, metadata_directory=None):
    shutil.copy(WHEEL, wheel_directory)
    return WHEEL.name
"""

SDIST_PYPROJECT = b"""[build-system]
requires = []
build-backend = "backend"
backend-path = ["."]

[project]
name = "slopvac-plugin"
version = "1.0.0"
"""


@pytest.fixture(scope="module", autouse=True)
def _require_uv():
    if shutil.which("uv") is None:
        pytest.fail(
            "uv is required for the SDK smoke script tests; install the pinned tool "
            "with `mise install` (uv 0.14.0, from mise.toml) and rerun"
        )


def build_checkout(root: Path) -> Path:
    """A checkout of an SDK build with its own licensing and examples, and no scripts/."""
    sdk = root / "packages/slopvac-plugin"
    examples = sdk / "examples"
    examples.mkdir(parents=True)
    files = ", ".join(f'"{name}"' for name in LICENCE_FILES)
    (sdk / "pyproject.toml").write_text(
        f'[project]\nname = "slopvac-plugin"\nlicense = "{LICENCE_EXPRESSION}"\nlicense-files = [{files}]\n'
    )
    for name, data in LICENCE_FILES.items():
        (sdk / name).write_bytes(data)
    for example, statuses in STATUSES.items():
        (examples / example).mkdir()
        results = [{"id": case, "status": status} for case, status in statuses.items()]
        (examples / example / "report.json").write_text(json.dumps({"results": results}))
    (examples / "conformance-expected.json").write_text(json.dumps(STATUSES))
    assert not (root / "scripts").exists()
    return root


def write_wheel(directory: Path) -> Path:
    """A pure-Python slopvac_plugin wheel with the build checkout's licensing."""
    info = "slopvac_plugin-1.0.0.dist-info"
    members = {
        "fake_conformance.py": CONFORMANCE,
        f"{info}/METADATA": METADATA,
        f"{info}/WHEEL": b"Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
        f"{info}/entry_points.txt": b"[console_scripts]\nslopvac-plugin-conformance = fake_conformance:main\n",
        **{f"{info}/licenses/{name}": data for name, data in LICENCE_FILES.items()},
    }
    record = []
    for name, data in members.items():
        digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
        record.append(f"{name},sha256={digest},{len(data)}")
    record.append(f"{info}/RECORD,,")
    members[f"{info}/RECORD"] = ("\n".join(record) + "\n").encode()
    directory.mkdir(parents=True)
    path = directory / "slopvac_plugin-1.0.0-py3-none-any.whl"
    with zipfile.ZipFile(path, "w") as wheel:
        for name, data in members.items():
            wheel.writestr(name, data)
    return path


def write_sdist(directory: Path, prebuilt: Path) -> Path:
    """An slopvac_plugin sdist with the build checkout's licensing at its root; building its
    wheel hands over ``prebuilt``."""
    top = "slopvac_plugin-1.0.0"
    members = {
        "PKG-INFO": METADATA,
        "pyproject.toml": SDIST_PYPROJECT,
        "backend.py": BACKEND,
        f"prebuilt/{prebuilt.name}": prebuilt.read_bytes(),
        **LICENCE_FILES,
    }
    directory.mkdir(parents=True)
    path = directory / f"{top}.tar.gz"
    with tarfile.open(path, "w:gz") as sdist:
        for name, data in members.items():
            info = tarfile.TarInfo(f"{top}/{name}")
            info.size = len(data)
            sdist.addfile(info, io.BytesIO(data))
    return path


# The variables that choose the interpreter of `uv venv` and `uv build`. UV_PYTHON and
# UV_SYSTEM_PYTHON also win over the VIRTUAL_ENV that the smoke script sets for its
# `uv pip install`, which would then install into the test's own environment.
INSTALL_TARGETS = {"VIRTUAL_ENV", "UV_PYTHON", "UV_SYSTEM_PYTHON"}


def smoke(script: Path, directory: Path, tmp_path: Path, *source: Path) -> subprocess.CompletedProcess:
    """Run ``script`` by its path in this checkout, offline. No variable that names an
    interpreter or an environment reaches it, so each install goes into the script's own venv."""
    env = {key: value for key, value in os.environ.items() if key not in INSTALL_TARGETS} | {
        "UV_OFFLINE": "1",
        "UV_PYTHON_DOWNLOADS": "never",
        "UV_CACHE_DIR": str(tmp_path / "uv-cache"),
        "UV_NO_CONFIG": "1",
        "TMPDIR": str(tmp_path),
    }
    return subprocess.run(
        ["bash", str(script), str(directory), *map(str, source)],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
        check=False,
    )


def test_the_wheel_smoke_judges_a_wheel_by_its_build_checkout(tmp_path):
    build = build_checkout(tmp_path / "build")
    wheelhouse = tmp_path / "wheelhouse"
    write_wheel(wheelhouse)

    done = smoke(WHEEL_SMOKE, wheelhouse, tmp_path, build)
    assert done.returncode == 0, done.stderr
    assert "fence-tagger: 2 cases as expected" in done.stdout
    assert "binary-extractor: 1 cases as expected" in done.stdout

    # Judged by this checkout, the same wheel fails: the two checkouts differ.
    done = smoke(WHEEL_SMOKE, wheelhouse, tmp_path)
    assert done.returncode != 0
    assert "License-Expression is not the one of packages/slopvac-plugin/pyproject.toml" in done.stderr


def test_the_sdist_smoke_judges_an_sdist_and_its_wheel_by_their_build_checkout(tmp_path):
    build = build_checkout(tmp_path / "build")
    sdists = tmp_path / "sdist"
    write_sdist(sdists, write_wheel(tmp_path / "prebuilt"))

    done = smoke(SDIST_SMOKE, sdists, tmp_path, build)
    assert done.returncode == 0, done.stderr
    assert "fence-tagger: 2 cases as expected" in done.stdout
    assert "binary-extractor: 1 cases as expected" in done.stdout

    done = smoke(SDIST_SMOKE, sdists, tmp_path)
    assert done.returncode != 0
    assert "License-Expression is not the one of packages/slopvac-plugin/pyproject.toml" in done.stderr
