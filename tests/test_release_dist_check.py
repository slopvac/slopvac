"""check-dist binds an upload to the project and version inside each file."""

from __future__ import annotations

import importlib.util
import io
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance_dist", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
prov = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = prov
SPEC.loader.exec_module(prov)

TARGETS = ["macosx_11_0_arm64", "manylinux_2_17_x86_64"]


def metadata(name: str, version: str) -> bytes:
    return f"Metadata-Version: 2.4\nName: {name}\nVersion: {version}\n\nbody\n".encode()


#: The notices that the release checkout commits, which every binary wheel must ship as is.
NOTICES = (ROOT / "crates/slopvac/THIRD-PARTY-NOTICES").read_bytes()


def write_wheel(
    directory: Path,
    version: str,
    tag: str,
    name="slopvac",
    inner=None,
    notices: bytes | None = NOTICES,
):
    inner = inner or version
    path = directory / f"slopvac-{version}-py3-none-{tag}.whl"
    with zipfile.ZipFile(path, "w") as wheel:
        wheel.writestr(f"{name}-{inner}.dist-info/METADATA", metadata(name, inner))
        if notices is not None:
            wheel.writestr(f"{name}-{inner}.dist-info/licenses/THIRD-PARTY-NOTICES", notices)
    return path


def write_sdist(directory: Path, version: str, name="slopvac", inner=None):
    inner = inner or version
    path = directory / f"slopvac-{version}.tar.gz"
    data = metadata(name, inner)
    info = tarfile.TarInfo(f"slopvac-{version}/PKG-INFO")
    info.size = len(data)
    with tarfile.open(path, "w:gz") as sdist:
        sdist.addfile(info, io.BytesIO(data))
    return path


@pytest.fixture
def dist(tmp_path) -> Path:
    directory = tmp_path / "dist"
    directory.mkdir()
    return directory


def refused(directory: Path, version: str, **kwargs) -> str:
    with pytest.raises(ValueError) as caught:
        prov.check_dist(directory, version, **kwargs)
    return str(caught.value)


def test_the_exact_python_set_passes(dist):
    write_sdist(dist, "2.19.0")
    write_wheel(dist, "2.19.0", "any")
    prov.check_dist(dist, "2.19.0", sdist=True, wheels=1)


def test_the_exact_wheel_set_passes(dist):
    for tag in TARGETS:
        write_wheel(dist, "3.0.0rc2", tag)
    prov.check_dist(dist, "3.0.0rc2", wheels=2)


def test_legitimate_2x_files_plus_an_extra_3x_sdist_are_refused(dist):
    write_sdist(dist, "2.19.0")
    write_wheel(dist, "2.19.0", "any")
    write_sdist(dist, "3.0.0")
    message = refused(dist, "2.19.0", sdist=True, wheels=1)
    assert "slopvac-3.0.0.tar.gz: unexpected file" in message


def test_a_3x_sdist_named_like_the_2x_one_is_refused_by_its_metadata(dist):
    write_sdist(dist, "2.19.0", inner="3.0.0")
    write_wheel(dist, "2.19.0", "any")
    assert "version is '3.0.0', not '2.19.0'" in refused(
        dist, "2.19.0", sdist=True, wheels=1
    )


def test_a_wheel_of_another_project_is_refused(dist):
    write_wheel(dist, "3.0.0", "any", name="other-project")
    assert "project is 'other-project', not 'slopvac'" in refused(
        dist, "3.0.0", wheels=1
    )


def test_a_wheel_whose_metadata_names_another_version_is_refused(dist):
    write_wheel(dist, "3.0.0", "any", inner="3.0.1")
    assert "version is '3.0.1', not '3.0.0'" in refused(dist, "3.0.0", wheels=1)


@pytest.mark.parametrize(
    ("notices", "problem"),
    [
        (None, "no dist-info/licenses/THIRD-PARTY-NOTICES"),
        (b"MIT only.\n", "THIRD-PARTY-NOTICES differs from crates/slopvac/THIRD-PARTY-NOTICES"),
        (
            b"The tagger model is licensed CC BY-SA 4.0.\n",
            "THIRD-PARTY-NOTICES differs from crates/slopvac/THIRD-PARTY-NOTICES",
        ),
        (NOTICES[:-1], "THIRD-PARTY-NOTICES differs from crates/slopvac/THIRD-PARTY-NOTICES"),
    ],
    ids=["absent", "no-model-licence", "model-licence-only", "truncated"],
)
def test_a_binary_wheel_without_its_third_party_notices_is_refused(dist, notices, problem):
    write_wheel(dist, "3.0.0", TARGETS[1], notices=notices)
    assert problem in refused(dist, "3.0.0", wheels=1)


def test_a_binary_wheel_with_the_committed_notices_passes(dist):
    write_wheel(dist, "3.0.0", TARGETS[1])
    prov.check_dist(dist, "3.0.0", wheels=1)


def test_a_binary_wheel_with_two_notices_members_is_refused(dist):
    path = write_wheel(dist, "3.0.0", TARGETS[1])
    with pytest.warns(UserWarning, match="Duplicate name"), zipfile.ZipFile(path, "a") as wheel:
        wheel.writestr("slopvac-3.0.0.dist-info/licenses/THIRD-PARTY-NOTICES", b"other\n")
    assert "2 dist-info/licenses/THIRD-PARTY-NOTICES members, not one" in refused(
        dist, "3.0.0", wheels=1
    )


def test_a_binary_wheel_whose_notices_are_a_link_is_refused(dist):
    path = write_wheel(dist, "3.0.0", TARGETS[1], notices=None)
    link = zipfile.ZipInfo("slopvac-3.0.0.dist-info/licenses/THIRD-PARTY-NOTICES")
    link.external_attr = (0o120777) << 16
    with zipfile.ZipFile(path, "a") as wheel:
        wheel.writestr(link, b"../../THIRD-PARTY-NOTICES")
    assert "THIRD-PARTY-NOTICES is not a regular file" in refused(dist, "3.0.0", wheels=1)


#: The notices that the release checkout commits, which every SDK wheel must ship as is.
SDK_NOTICES = (ROOT / "packages/slopvac-plugin/THIRD-PARTY-NOTICES").read_bytes()


def write_sdk_wheel(directory: Path, notices: bytes | None, library: str = "libgcc_s") -> None:
    """An SDK wheel that bundles ``library``, as the musllinux build does with libgcc_s."""
    info = "slopvac_plugin-1.0.0.dist-info"
    path = directory / "slopvac_plugin-1.0.0-cp311-abi3-musllinux_1_2_x86_64.whl"
    with zipfile.ZipFile(path, "w") as wheel:
        wheel.writestr(f"{info}/METADATA", metadata("slopvac-plugin", "1.0.0"))
        wheel.writestr(f"slopvac_plugin.libs/{library}-0a1b2c3d.so.1", b"")
        if notices is not None:
            wheel.writestr(f"{info}/licenses/THIRD-PARTY-NOTICES", notices)


def test_an_sdk_wheel_with_the_committed_notices_passes(dist):
    write_sdk_wheel(dist, SDK_NOTICES)
    prov.check_dist(dist, "1.0.0", project="slopvac_plugin", wheels=1)


@pytest.mark.parametrize(
    ("notices", "library", "problem"),
    [
        (None, "libgcc_s", "no dist-info/licenses/THIRD-PARTY-NOTICES"),
        (
            b"Bundled library libgcc_s: GPL\n",
            "libgcc_s",
            "differs from packages/slopvac-plugin/THIRD-PARTY-NOTICES",
        ),
        (SDK_NOTICES, "libfoo", "THIRD-PARTY-NOTICES does not name the bundled library libfoo"),
    ],
    ids=["absent", "not-the-committed-file", "bundled-library-unnamed"],
)
def test_an_sdk_wheel_without_its_third_party_notices_is_refused(dist, notices, library, problem):
    write_sdk_wheel(dist, notices, library)
    assert problem in refused(dist, "1.0.0", project="slopvac_plugin", wheels=1)


@pytest.mark.parametrize("name", ["Slopvac", "slopvac", "SLOPVAC"])
def test_the_project_name_is_compared_after_pep_503_normalisation(dist, name):
    write_wheel(dist, "3.0.0", "any", name=name)
    prov.check_dist(dist, "3.0.0", wheels=1)


@pytest.mark.parametrize(
    "extra",
    [
        "notes.txt",
        "slopvac-3.0.0.zip",
        "slopvac-3.0.0.tar.gz.asc",
        "slopvac-3.0.1-py3-none-any.whl",
        "other-3.0.0-py3-none-any.whl",
    ],
)
def test_any_other_file_in_the_directory_is_refused(dist, extra):
    write_wheel(dist, "3.0.0", "any")
    (dist / extra).write_bytes(b"x")
    assert f"{extra}: unexpected file" in refused(dist, "3.0.0", wheels=1)


def test_a_subdirectory_is_refused(dist):
    write_wheel(dist, "3.0.0", "any")
    (dist / "nested").mkdir()
    assert "nested: not a regular file" in refused(dist, "3.0.0", wheels=1)


@pytest.mark.parametrize(
    ("sdist", "wheels", "present", "message"),
    [
        (True, 1, "wheel", "expected one sdist, found 0"),
        (False, 1, "both", "expected no sdist, found 1"),
        (False, 2, "wheel", "expected 2 wheels, found 1"),
        (False, None, "none", "no wheels found"),
    ],
)
def test_a_wrong_number_of_files_is_refused(dist, sdist, wheels, present, message):
    if present in ("wheel", "both"):
        write_wheel(dist, "3.0.0", "any")
    if present == "both":
        write_sdist(dist, "3.0.0")
    assert message in refused(dist, "3.0.0", sdist=sdist, wheels=wheels)


def test_a_wheel_that_is_not_a_zip_is_refused(dist):
    (dist / "slopvac-3.0.0-py3-none-any.whl").write_bytes(b"not a zip")
    assert "unreadable wheel" in refused(dist, "3.0.0", wheels=1)


def test_a_wheel_with_two_metadata_files_is_refused(dist):
    path = write_wheel(dist, "3.0.0", "any")
    with zipfile.ZipFile(path, "a") as wheel:
        wheel.writestr("evil-9.dist-info/METADATA", metadata("slopvac", "3.0.0"))
    assert "expected one dist-info/METADATA, found 2" in refused(
        dist, "3.0.0", wheels=1
    )


def test_a_missing_directory_is_refused(tmp_path):
    assert "no distribution directory" in refused(tmp_path / "gone", "3.0.0")


def test_the_command_line_exits_zero_for_the_exact_set_and_one_for_a_stray(dist):
    write_wheel(dist, "3.0.0", "any")
    argv = [sys.executable, str(SCRIPT), "check-dist", str(dist), "--version", "3.0.0"]
    ok = subprocess.run(argv, capture_output=True, text=True, check=False)
    assert ok.returncode == 0, ok.stderr
    (dist / "stray.txt").write_text("x")
    bad = subprocess.run(argv, capture_output=True, text=True, check=False)
    assert bad.returncode == 1
    assert "stray.txt: unexpected file" in bad.stderr


# --- the wheel set is the build matrix, not a count ---------------------------

MATRIX = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
]
# Platform tags worked out from the PEP 600, 656 and macOS naming rules.
MATRIX_TAGS = [
    "macosx_11_0_arm64",
    "manylinux_2_17_x86_64.manylinux2014_x86_64",
    "manylinux_2_17_aarch64.manylinux2014_aarch64",
    "musllinux_1_2_x86_64",
]


def test_the_exact_target_set_passes(dist):
    for tag in MATRIX_TAGS:
        write_wheel(dist, "3.0.0", tag)
    prov.check_dist(dist, "3.0.0", targets=MATRIX)


def test_four_wheels_with_an_intel_macos_wheel_in_place_of_musl_are_refused(dist):
    # Same count as the matrix: only a target-set check refuses this.
    for tag in [*MATRIX_TAGS[:-1], "macosx_10_12_x86_64"]:
        write_wheel(dist, "3.0.0", tag)
    message = refused(dist, "3.0.0", targets=MATRIX)
    assert "unexpected wheel" in message
    assert "macosx_10_12_x86_64" in message
    assert "missing wheel for x86_64-unknown-linux-musl" in message


def test_a_missing_target_is_refused(dist):
    for tag in MATRIX_TAGS[:-1]:
        write_wheel(dist, "3.0.0", tag)
    assert "missing wheel for x86_64-unknown-linux-musl" in refused(
        dist, "3.0.0", targets=MATRIX
    )


def test_a_duplicate_target_is_refused(dist):
    for tag in [*MATRIX_TAGS[:-1], "manylinux_2_28_x86_64"]:
        write_wheel(dist, "3.0.0", tag)
    message = refused(dist, "3.0.0", targets=MATRIX)
    assert "two wheels for x86_64-unknown-linux-gnu" in message
    assert "missing wheel for x86_64-unknown-linux-musl" in message


def test_the_targets_come_from_the_wheels_workflow():
    found = prov.wheel_targets(ROOT / ".github" / "workflows" / "wheels.yml")
    assert found == MATRIX


def test_the_command_line_takes_the_targets_from_the_workflow(dist):
    for tag in MATRIX_TAGS:
        write_wheel(dist, "3.0.0", tag)
    argv = [
        sys.executable, str(SCRIPT), "check-dist", str(dist),
        "--version", "3.0.0",
        "--wheel-targets-from", str(ROOT / ".github" / "workflows" / "wheels.yml"),
    ]  # fmt: skip
    ok = subprocess.run(argv, capture_output=True, text=True, check=False)
    assert ok.returncode == 0, ok.stderr
    (dist / next(dist.glob("*musllinux*"))).unlink()
    bad = subprocess.run(argv, capture_output=True, text=True, check=False)
    assert bad.returncode == 1
    assert "missing wheel for x86_64-unknown-linux-musl" in bad.stderr
