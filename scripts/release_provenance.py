#!/usr/bin/env python3
"""Release tags and the provenance gate for stable releases.

A candidate is an ``rc/vX.Y.Z-rc.N`` tag cut on demand. A stable ``vX.Y.Z`` tag
may publish only when a passed candidate for the same version tested the tree
being promoted: the same tree, or one that differs only in the changelog, in the
edits of the promotion pull request (``_go_stable``, ``_PROMOTION_EDITS``) and in
the files release-please versions, where each changed line swaps the
candidate's version for ``X.Y.Z``. A candidate has passed when its tag's push run of
publish-pypi.yml succeeded at the tag's commit, which published it, and a run of
release-candidate-smoke.yml on main for that tag passed its evidence job at that
commit (SMOKE_WORKFLOW).

Subcommands:
  parse-tag TAG
      print the Cargo and PyPI versions for a candidate or stable tag, whether
      it is stable, and ``active=true`` when publish-pypi.yml handles it (a
      candidate, or a stable tag of major 3 or later)
  manifest-tag [--manifest PATH]
      print ``tag=`` and the tag that release-please gives the root package's version
      in the manifest: ``rc/vX.Y.Z-rc.N`` for a candidate, ``vX.Y.Z`` for a stable
      version; exit 1 when the manifest has neither
  check-stable TAG --repo OWNER/NAME --sha SHA
      exit 0 when TAG points at SHA (the commit the workflow runs on) and a
      passed candidate tested that tree, up to the version swap described above;
      exit 1 for anything else, an API or git error included
  verify-tag TAG SHA
      exit 0 when TAG on the remote still resolves to SHA; run it right before
      publishing, so a tag moved after the check cannot be released
  check-dist DIR --version VERSION [--project NAME] [--sdist] [--wheels N]
                 [--wheel-targets-from WORKFLOW]
      exit 0 when DIR holds exactly the files an upload of NAME VERSION may
      carry: no extras, each file named for NAME and VERSION, and the project
      name and version inside each file's own metadata equal to them. Run it in
      an upload job, after the download and before the upload
  route-plugin TAG [--root DIR]
      for a first-party plugin tag ``plugin-<name>-vX.Y.Z``, check that
      ``plugins/<name>/slopvac-plugin.toml`` under DIR has the id ``<name>`` and
      the version ``X.Y.Z``, and print ``name=``, ``version=``, ``kind=``,
      ``environment=`` (the signing environment of the kind) and ``slopvac_api=``
      lines for ``$GITHUB_OUTPUT``; exit 1 for anything else
"""

from __future__ import annotations

import argparse
import decimal
import email.parser
import json
import re
import stat
import struct
import subprocess
import sys
import tarfile
import tomllib
import zipfile
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

# The repo's one escaper for text in the job log ships next to this script. Tests load this
# file by path, so add its directory, as scripts/action_v3.py does.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from workflow_escape import escape_workflow_data

# SemVer forbids leading zeros in every numeric field, and \d would also accept
# non-ASCII digits, so each field is spelled out.
_NUM = r"(?:0|[1-9][0-9]*)"
_BASE = rf"{_NUM}\.{_NUM}\.{_NUM}"
_RC_TAG = re.compile(rf"rc/v(?P<base>{_BASE})-rc\.(?P<n>[1-9][0-9]*)")
_STABLE_TAG = re.compile(rf"v(?P<base>{_BASE})")
# Tags of the slopvac-plugin SDK, published by publish-plugin-sdk.yml.
_SDK_TAG = re.compile(rf"slopvac-plugin-v{_BASE}")
# Tags of the TypeScript plugin SDK, published to npm by publish-ts-sdk.yml.
_TS_SDK_TAG = re.compile(rf"slopvac-plugin-ts-v{_BASE}")
# A first-party plugin tag, as release-please makes it from the component
# plugin-<name> (scripts/sync_release_please_crates.py). The name rule is the one
# that script and scripts/release_ruleset.py use; a plugin id must also start with
# a letter and must not be `core` (plugins.md, section 9).
_PLUGIN_TAG = re.compile(
    rf"plugin-(?P<name>[a-z0-9]+(?:-[a-z0-9]+)*)-v(?P<version>{_BASE})"
)
PLUGINS_DIR = "plugins"
PLUGIN_MANIFEST = "slopvac-plugin.toml"
# The signing environment of each plugin kind. A code plugin runs on the user's
# machine, so its environment may require more approvals than a data plugin's.
PLUGIN_ENVIRONMENTS = {"data": "plugins-signing", "code": "plugins-signing-code"}
_STABLE_VERSION = re.compile(rf"(?P<major>{_NUM})\.{_NUM}\.{_NUM}")
_PRE_VERSION = re.compile(rf"(?P<major>{_NUM})\.{_NUM}\.{_NUM}(?:a|b|rc)[0-9]+")
CANDIDATE_WORKFLOW = "publish-pypi.yml"
# Releases from this major version on need a passed candidate. 2.x candidates are
# untagged branch builds, so they cannot satisfy a candidate-tag gate.
GATED_FROM_MAJOR = 3
PER_PAGE = 100
MAX_PAGES = 10

Runner = Callable[[Sequence[str]], str]


@dataclass(frozen=True)
class Candidate:
    cargo_version: str
    pypi_version: str


@dataclass(frozen=True)
class ReleaseTag:
    cargo_version: str
    pypi_version: str
    stable: bool
    active: bool


def tag_kind(tag: str) -> str | None:
    """Return ``"rc"`` for an ``rc/vX.Y.Z-rc.N`` tag, ``"stable"`` for a ``vX.Y.Z``
    tag, and None for any other text. The whole string must match.
    """
    if _RC_TAG.fullmatch(tag):
        return "rc"
    if _STABLE_TAG.fullmatch(tag):
        return "stable"
    return None


def parse_candidate_tag(tag: str) -> Candidate:
    match = _RC_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a candidate tag (expected rc/vX.Y.Z-rc.N): {tag}")
    base, n = match["base"], match["n"]
    return Candidate(cargo_version=f"{base}-rc.{n}", pypi_version=f"{base}rc{n}")


def parse_release_tag(tag: str) -> ReleaseTag:
    """Parse a candidate or a stable tag of the single 3.x PyPI publisher.

    ``active`` is false for a stable tag below major 3: those releases do not
    publish binary wheels, so publish-pypi.yml does nothing for them.
    """
    stable = _STABLE_TAG.fullmatch(tag)
    if stable is None:
        candidate = parse_candidate_tag(tag)
        return ReleaseTag(
            candidate.cargo_version, candidate.pypi_version, stable=False, active=True
        )
    base = stable["base"]
    return ReleaseTag(base, base, stable=True, active=requires_gate(base))


def manifest_tag(manifest: Path) -> str:
    """The tag of the root package's version in a release-please manifest.

    The merge queue's release build (release-build.yml) runs before the tag exists, on the
    commit that release-please then tags: ``rc/vX.Y.Z-rc.N`` for a candidate (component
    ``rc``, tag separator ``/``), ``vX.Y.Z`` for a stable version.
    """
    versions = json.loads(manifest.read_text(encoding="utf-8"))
    version = versions.get(".") if isinstance(versions, dict) else None
    if not isinstance(version, str) or not version:
        raise ValueError(f"{manifest} has no version for the root package")
    tag = f"v{version}" if _STABLE_VERSION.fullmatch(version) else f"rc/v{version}"
    parse_release_tag(tag)
    return tag


def requires_gate(version: str) -> bool:
    """True for a stable X.Y.Z version of major 3 or later.

    A prerelease (``3.0.0rc1``) is a candidate itself and is never gated.
    """
    match = _STABLE_VERSION.fullmatch(version)
    if match is not None:
        return int(match["major"]) >= GATED_FROM_MAJOR
    if _PRE_VERSION.fullmatch(version):
        return False
    raise ValueError(f"not a version: {version}")


@dataclass(frozen=True)
class PluginRoute:
    name: str
    version: str
    kind: str
    environment: str
    slopvac_api: int


def route_plugin(tag: str, root: Path) -> PluginRoute:
    """Check a plugin tag against the manifest of its directory under ``root``."""
    match = _PLUGIN_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a plugin tag (expected plugin-<name>-vX.Y.Z): {tag}")
    name, version = match["name"], match["version"]
    if not name[0].isalpha() or name == "core":
        raise ValueError(f"{tag}: {name!r} is not a first-party plugin id")
    directory = root / PLUGINS_DIR / name
    rel = f"{PLUGINS_DIR}/{name}/{PLUGIN_MANIFEST}"
    # A link could point the release at files outside the plugin's own directory.
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError(f"{tag}: {PLUGINS_DIR}/{name}/ is not a directory")
    manifest_path = directory / PLUGIN_MANIFEST
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError(f"{tag}: {rel} is missing")
    try:
        manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        raise ValueError(f"{rel} does not parse: {err}") from err
    if manifest.get("id") != name:
        raise ValueError(
            f"{rel}: id {manifest.get('id')!r} does not match the tag name {name!r}"
        )
    if manifest.get("version") != version:
        raise ValueError(
            f"tag {tag} names {version}, but {rel} has {manifest.get('version')!r}"
        )
    kind = manifest.get("kind")
    if not isinstance(kind, str) or kind not in PLUGIN_ENVIRONMENTS:
        raise ValueError(f"{rel}: kind {kind!r} is not data or code")
    api = manifest.get("slopvac_api")
    # bool is an int in Python; TOML `true` is not an API version.
    if isinstance(api, bool) or not isinstance(api, int) or api < 1:
        raise ValueError(f"{rel}: slopvac_api {api!r} is not a positive integer")
    return PluginRoute(name, version, kind, PLUGIN_ENVIRONMENTS[kind], api)


PROJECT = "slopvac"
MAX_METADATA_BYTES = 1 << 20
#: The notices file every release wheel and archive ships, byte for byte the one that
#: scripts/third_party_notices.py generates and the release checkout commits.
NOTICES_FILE = "THIRD-PARTY-NOTICES"
COMMITTED_NOTICES = "crates/slopvac/THIRD-PARTY-NOTICES"
#: The plugin SDK's project on PyPI, as its wheel's file name spells it, and its sources. Its
#: wheels and sdist ship the licence files of its pyproject.toml, byte for byte.
SDK_PROJECT = "slopvac_plugin"
SDK_DIRECTORY = "packages/slopvac-plugin"
SDK_PYPROJECT = f"{SDK_DIRECTORY}/pyproject.toml"
#: The checkout that check-dist compares the licensing of distributions with by default: the
#: one this script belongs to. A dry run of an older tag passes the tag's checkout instead.
THIS_CHECKOUT = Path(__file__).resolve().parents[1]
MAX_NOTICES_BYTES = 16 << 20
MAX_LIBRARY_BYTES = 64 << 20
#: The GCC version that the SDK notices pin for the libgcc_s of the musllinux wheels, and
#: the one that GCC records in the ``.comment`` section of each object it builds.
_PINNED_LIBGCC = re.compile(r"^Bundled library libgcc_s: GCC (\S+), ", re.MULTILINE)
_GCC_COMMENT = re.compile(rb"GCC: \([^)]*\) ([^\s\0]+)")
_DIST_INFO_METADATA = re.compile(r"[^/]+\.dist-info/METADATA")
_WHEEL_TAGS = r"[A-Za-z0-9_.]+-[A-Za-z0-9_.]+-[A-Za-z0-9_.]+"


def _normalise(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def _metadata_problems(text: bytes, what: str, project: str, version: str) -> list[str]:
    fields = email.parser.BytesParser().parsebytes(text, headersonly=True)
    problems = []
    if _normalise(fields.get("Name", "")) != _normalise(project):
        problems.append(f"{what}: project is {fields.get('Name')!r}, not {project!r}")
    if fields.get("Version") != version:
        problems.append(
            f"{what}: version is {fields.get('Version')!r}, not {version!r}"
        )
    return problems


def _read_capped(member) -> bytes:
    if member is None:
        raise ValueError("metadata is not a file")
    with member:
        data = member.read(MAX_METADATA_BYTES + 1)
    if len(data) > MAX_METADATA_BYTES:
        raise ValueError(f"metadata is larger than {MAX_METADATA_BYTES} bytes")
    return data


def read_notices(stream) -> bytes:
    """At most MAX_NOTICES_BYTES of a notices file; a larger one raises ValueError."""
    data = stream.read(MAX_NOTICES_BYTES + 1)
    if len(data) > MAX_NOTICES_BYTES:
        raise ValueError(f"{NOTICES_FILE} is larger than {MAX_NOTICES_BYTES} bytes")
    return data


def notices_problem(text: bytes, what: str, source: Path, file: str) -> str | None:
    """Why ``text`` is not the file ``file`` of the checkout ``source``, or None."""
    with (source / file).open("rb") as stream:
        expected = read_notices(stream)
    if text != expected:
        return f"{what}: {Path(file).name} differs from {file} of the release checkout"
    return None


def _wheel_notices_problems(
    wheel: zipfile.ZipFile, metadata: str, name: str, source: Path, file: str
) -> list[str]:
    """The licence file of a wheel beside its ``metadata``: the file ``file`` of ``source``."""
    member = f"{metadata.removesuffix('METADATA')}licenses/{Path(file).name}"
    shown = f"dist-info/licenses/{Path(file).name}"
    found = [info for info in wheel.infolist() if info.filename == member]
    if not found:
        return [f"{name}: no {shown}"]
    if len(found) > 1:
        return [f"{name}: {len(found)} {shown} members, not one"]
    # A zip member records its Unix mode in the high 16 bits; 0 means none was stored.
    file_type = stat.S_IFMT(found[0].external_attr >> 16)
    if found[0].is_dir() or file_type not in (0, stat.S_IFREG):
        return [f"{name}: {shown} is not a regular file"]
    with wheel.open(found[0]) as stream:
        problem = notices_problem(read_notices(stream), name, source, file)
    return [problem] if problem else []


def _sdk_project(source: Path) -> dict:
    with (source / SDK_PYPROJECT).open("rb") as stream:
        return tomllib.load(stream)["project"]


def sdk_licence_files(source: Path) -> list[str]:
    """The SDK's licence files, as the pyproject.toml of ``source`` names them, under
    SDK_DIRECTORY. A checkout from before the SDK shipped licence files fails closed."""
    files = _sdk_project(source).get("license-files")
    if not files:
        raise ValueError(
            f"{SDK_PYPROJECT} of {source} names no license-files:"
            " the tag predates the SDK licensing checks"
        )
    return files


def sdk_metadata_problems(text: bytes, what: str, source: Path) -> list[str]:
    """The licence fields of SDK metadata: those that the pyproject.toml of ``source`` declares."""
    expression = _sdk_project(source)["license"]
    fields = email.parser.BytesParser().parsebytes(text, headersonly=True)
    problems = []
    if fields.get_all("License-Expression") != [expression]:
        problems.append(f"{what}: License-Expression is not the one of {SDK_PYPROJECT}")
    files = sdk_licence_files(source)
    if sorted(fields.get_all("License-File") or []) != sorted(files):
        problems.append(f"{what}: License-File does not name {', '.join(files)}")
    return problems


def elf_comment(data: bytes) -> bytes:
    """The contents of the ``.comment`` section of an ELF file; empty when it has none."""
    if data[:4] != b"\x7fELF" or data[4:5] not in (b"\x01", b"\x02") or data[5:6] not in (
        b"\x01",
        b"\x02",
    ):
        raise ValueError("not an ELF file")
    wide = data[4] == 2
    order = "<" if data[5] == 1 else ">"
    try:
        (table,) = struct.unpack_from(order + ("Q" if wide else "I"), data, 0x28 if wide else 0x20)
        size, count, names_index = struct.unpack_from(order + "HHH", data, 0x3A if wide else 0x2E)

        def section(index: int) -> tuple[int, bytes]:
            fields = struct.unpack_from(order + ("IIQQQQ" if wide else "IIIIII"), data, table + index * size)
            return fields[0], data[fields[4] : fields[4] + fields[5]]

        _, names = section(names_index)
        for index in range(count):
            name, body = section(index)
            if names[name:].split(b"\0", 1)[0] == b".comment":
                return body
    except struct.error as err:
        raise ValueError(f"truncated ELF file: {err}") from err
    return b""


def _libgcc_problems(wheel: zipfile.ZipFile, member: str, name: str, notices: str) -> list[str]:
    """A bundled libgcc_s must be the build of the GCC version that the notices pin."""
    pinned = _PINNED_LIBGCC.search(notices)
    if pinned is None:
        return [f"{name}: {NOTICES_FILE} pins no GCC version for libgcc_s"]
    with wheel.open(member) as stream:
        data = stream.read(MAX_LIBRARY_BYTES + 1)
    if len(data) > MAX_LIBRARY_BYTES:
        return [f"{name}: {member} is larger than {MAX_LIBRARY_BYTES} bytes"]
    try:
        versions = sorted({m.decode() for m in _GCC_COMMENT.findall(elf_comment(data))})
    except ValueError as err:
        return [f"{name}: {member}: {err}"]
    if versions != [pinned[1]]:
        found = ", ".join(versions) or "no GCC version"
        return [f"{name}: {member} is not the libgcc_s of GCC {pinned[1]}: it names {found}"]
    return []


def sdk_wheel_problems(wheel: zipfile.ZipFile, name: str, source: Path) -> list[str]:
    """The licensing of an SDK wheel: the licence fields and files of the checkout ``source``, a
    notices entry for each library that it bundles, and the pinned GCC of its libgcc_s.

    The wheel repair copies a system library into ``slopvac_plugin.libs/`` as
    ``<library>-<hash>.so.<n>``, so its licence must already be in the notices.
    """
    members = wheel.namelist()
    metadata = [m for m in members if _DIST_INFO_METADATA.fullmatch(m)]
    if len(metadata) != 1:
        return [f"{name}: no single dist-info/METADATA"]
    problems = sdk_metadata_problems(_read_capped(wheel.open(metadata[0])), name, source)
    for file in sdk_licence_files(source):
        problems += _wheel_notices_problems(
            wheel, metadata[0], name, source, f"{SDK_DIRECTORY}/{file}"
        )
    if problems:
        return problems
    notices = f"{metadata[0].removesuffix('METADATA')}licenses/{NOTICES_FILE}"
    with wheel.open(notices) as stream:
        text = read_notices(stream).decode("utf-8")
    for member in members:
        if not member.startswith(f"{SDK_PROJECT}.libs/"):
            continue
        library = member.split("/")[1].split("-")[0]
        if f"Bundled library {library}: " not in text:
            problems.append(f"{name}: {NOTICES_FILE} does not name the bundled library {library}")
        elif library == "libgcc_s":
            problems += _libgcc_problems(wheel, member, name, text)
    return problems


def sdk_sdist_problems(sdist: tarfile.TarFile, name: str, top: str, source: Path) -> list[str]:
    """The licensing of an SDK sdist under ``top``: the licence fields of the checkout
    ``source``, and its licence files at the root, where maturin puts them."""
    problems = sdk_metadata_problems(
        _read_capped(sdist.extractfile(f"{top}/PKG-INFO")), name, source
    )
    for file in sdk_licence_files(source):
        try:
            member = sdist.getmember(f"{top}/{file}")
        except KeyError:
            problems.append(f"{name}: no {file}")
            continue
        stream = sdist.extractfile(member) if member.isreg() else None
        if stream is None:
            problems.append(f"{name}: {file} is not a regular file")
            continue
        with stream:
            problem = notices_problem(
                read_notices(stream), name, source, f"{SDK_DIRECTORY}/{file}"
            )
        if problem:
            problems.append(problem)
    return problems


def _wheel_problems(path: Path, project: str, version: str, source: Path) -> list[str]:
    try:
        with zipfile.ZipFile(path) as wheel:
            found = [n for n in wheel.namelist() if _DIST_INFO_METADATA.fullmatch(n)]
            if len(found) != 1:
                return [
                    f"{path.name}: expected one dist-info/METADATA, found {len(found)}"
                ]
            data = _read_capped(wheel.open(found[0]))
            # A platform wheel of slopvac carries the binary; a `py3-none-any` one does not.
            notices = []
            if project == PROJECT and not path.stem.endswith("-any"):
                notices = _wheel_notices_problems(
                    wheel, found[0], path.name, source, COMMITTED_NOTICES
                )
            elif project == SDK_PROJECT:
                notices = sdk_wheel_problems(wheel, path.name, source)
    except (zipfile.BadZipFile, ValueError, OSError) as err:
        return [f"{path.name}: unreadable wheel: {err}"]
    return _metadata_problems(data, path.name, project, version) + notices


def _sdist_problems(path: Path, project: str, version: str, source: Path) -> list[str]:
    try:
        with tarfile.open(path, "r:gz") as sdist:
            data = _read_capped(sdist.extractfile(f"{project}-{version}/PKG-INFO"))
            licensing = []
            if project == SDK_PROJECT:
                licensing = sdk_sdist_problems(
                    sdist, path.name, f"{project}-{version}", source
                )
    except (tarfile.TarError, KeyError, ValueError, OSError) as err:
        return [f"{path.name}: unreadable sdist: {err}"]
    return _metadata_problems(data, path.name, project, version) + licensing


# One matrix row per line of the `include` list, as JSON: `{"os":...,"target":"T",...}`.
_TARGET_LINE = re.compile(r'^\s+\{[^\n]*?"target":"([^"\s]+)"', re.MULTILINE)


def wheel_targets(workflow: Path) -> list[str]:
    """Return the build targets of a wheels workflow's full matrix, in order.

    The matrix lists one JSON row per line; a pull request builds only some of them, but
    a release builds every row, so every row counts here. The CLI and the plugin SDK jobs
    list the same targets, so each target counts once.
    """
    found = list(dict.fromkeys(_TARGET_LINE.findall(workflow.read_text(encoding="utf-8"))))
    if not found:
        raise ValueError(f"no build targets in {workflow}")
    return found


def _tag_target(platform_tag: str) -> str | None:
    """Map one wheel platform tag to the Rust target that builds it."""
    arch = next(
        (
            rust
            for suffix, rust in (
                ("_x86_64", "x86_64"),
                ("_arm64", "aarch64"),
                ("_aarch64", "aarch64"),
            )
            if platform_tag.endswith(suffix)
        ),
        None,
    )
    if arch is None:
        return None
    if platform_tag.startswith("macosx_"):
        return f"{arch}-apple-darwin"
    if platform_tag.startswith("manylinux"):
        return f"{arch}-unknown-linux-gnu"
    if platform_tag.startswith("musllinux_"):
        return f"{arch}-unknown-linux-musl"
    return None


def _wheel_target(name: str) -> str | None:
    """Return the one target all of a wheel's platform tags name, else None."""
    platform = name.removesuffix(".whl").rsplit("-", 1)[-1]
    targets = {_tag_target(tag) for tag in platform.split(".")}
    return targets.pop() if len(targets) == 1 else None


def _target_problems(wheel_files: list[Path], targets: Sequence[str]) -> list[str]:
    problems: list[str] = []
    seen: dict[str, int] = {}
    for path in wheel_files:
        target = _wheel_target(path.name)
        if target is None or target not in targets:
            problems.append(
                f"{path.name}: unexpected wheel, not built for a listed target"
            )
        else:
            seen[target] = seen.get(target, 0) + 1
    for target in targets:
        if target not in seen:
            problems.append(f"missing wheel for {target}")
        elif seen[target] > 1:
            problems.append(f"two wheels for {target}")
    return problems


def _refuse_inputs(directory: Path, version: str, project: str, source: Path) -> None:
    """Raise ValueError for a check that cannot start: a bad version, a missing directory, or
    an SDK ``source`` from before the SDK shipped licence files."""
    if not (_STABLE_VERSION.fullmatch(version) or _PRE_VERSION.fullmatch(version)):
        raise ValueError(f"not a version: {version}")
    if not directory.is_dir():
        raise ValueError(f"no distribution directory: {directory}")
    if project == SDK_PROJECT:
        sdk_licence_files(source)


def check_dist(
    directory: Path,
    version: str,
    *,
    project: str = PROJECT,
    sdist: bool = False,
    wheels: int | None = None,
    targets: Sequence[str] | None = None,
    source: Path = THIS_CHECKOUT,
) -> None:
    """Fail unless ``directory`` holds exactly the files an upload may carry.

    File names alone prove nothing, since a build backend can write any file next
    to the expected ones. Each file's own metadata must name ``project`` and
    ``version``. Expect one sdist when ``sdist`` is set and none otherwise, and
    ``wheels`` wheels (at least one when ``wheels`` is None). When ``targets`` is
    given, the wheels must be exactly one per listed Rust target, judged by each
    wheel's platform tag, so a right count of wrong wheels fails. The licensing of
    each file must be that of ``source``, the checkout the files were built from.
    """
    _refuse_inputs(directory, version, project, source)
    wheel_name = re.compile(
        rf"{re.escape(project)}-{re.escape(version)}-{_WHEEL_TAGS}\.whl"
    )
    sdist_name = f"{project}-{version}.tar.gz"
    problems: list[str] = []
    wheel_files: list[Path] = []
    sdist_files: list[Path] = []
    for entry in sorted(directory.iterdir()):
        if entry.is_symlink() or not entry.is_file():
            problems.append(f"{entry.name}: not a regular file")
        elif wheel_name.fullmatch(entry.name):
            wheel_files.append(entry)
        elif entry.name == sdist_name:
            sdist_files.append(entry)
        else:
            problems.append(f"{entry.name}: unexpected file for {project} {version}")
    if sdist != bool(sdist_files):
        problems.append(
            f"expected {'one sdist' if sdist else 'no sdist'}, found {len(sdist_files)}"
        )
    if wheels is None and not wheel_files:
        problems.append("no wheels found")
    if wheels is not None and len(wheel_files) != wheels:
        problems.append(f"expected {wheels} wheels, found {len(wheel_files)}")
    if targets is not None:
        problems += _target_problems(wheel_files, targets)
    for path in wheel_files:
        problems += _wheel_problems(path, project, version, source)
    for path in sdist_files:
        problems += _sdist_problems(path, project, version, source)
    if problems:
        raise ValueError("; ".join(problems))


def run_command(argv: Sequence[str]) -> str:
    """Run ``argv`` and return its output.

    The output is decoded as strict UTF-8 with no newline translation, so a
    git blob keeps its CRLF and CR line endings. Output that is not UTF-8
    raises UnicodeDecodeError.
    """
    done = subprocess.run(argv, capture_output=True, check=False)
    if done.returncode != 0:
        stderr = done.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"{' '.join(argv)} failed: {stderr}")
    return done.stdout.decode("utf-8")


def _run_proves(run: dict, candidate: str, sha: str) -> bool:
    """A run proves a candidate only when it is that tag's push run at that commit."""
    return (
        run.get("conclusion") == "success"
        and run.get("status") == "completed"
        and run.get("event") == "push"
        and run.get("head_sha") == sha
        and run.get("head_branch") == candidate
        and run.get("path") == f".github/workflows/{CANDIDATE_WORKFLOW}"
    )


# The workflow that installs a published candidate's signed archives and wheels on every
# distribution target. It is dispatched on main with the tag as input, so its run-name puts
# the tag in the run's title. Its evidence job runs only after every target passed, and its
# name holds the commit that the tag peeled to when the run began: that job of the attempt
# that passed is how a run names the commit it tested. A run fails unless the tag is a
# candidate tag with a published prerelease.
SMOKE_WORKFLOW = "release-candidate-smoke.yml"
SMOKE_TITLE = "Release candidate smoke test {tag}"
SMOKE_EVIDENCE_JOB = "Record the signed-artifact evidence for {commit}"


def _smoke_proves(run: dict, candidate: str) -> bool:
    """Whether ``run`` is a passed dispatch on main of the smoke workflow for that tag."""
    return (
        run.get("conclusion") == "success"
        and run.get("status") == "completed"
        and run.get("event") == "workflow_dispatch"
        and run.get("head_branch") == "main"
        and run.get("path") == f".github/workflows/{SMOKE_WORKFLOW}"
        and run.get("display_title") == SMOKE_TITLE.format(tag=candidate)
    )


def _smoke_tested(run: dict, sha: str, repo: str, runner: Runner) -> bool:
    """Whether the attempt of ``run`` that the run list reported passed its evidence job at ``sha``.

    Raises ``ValueError`` when the run's attempt or its job list cannot be read in full.
    """
    run_id, attempt = run.get("id"), run.get("run_attempt")
    if type(run_id) is not int or type(attempt) is not int:
        raise ValueError(f"cannot read smoke run {run_id!r}: its run_attempt is {attempt!r}")
    jobs = _read_pages(
        runner,
        f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs",
        "jobs",
        f"the jobs of smoke run {run_id} attempt {attempt}",
    )
    name = SMOKE_EVIDENCE_JOB.format(commit=sha)
    return any(
        job.get("name") == name
        and job.get("status") == "completed"
        and job.get("conclusion") == "success"
        for job in jobs
    )


def _candidate_run_problems(candidate: str, sha: str, repo: str, runner: Runner) -> list[str]:
    """Why ``candidate`` at ``sha`` has not passed; empty when it has.

    It passed when its tag's push run of the candidate workflow succeeded at ``sha``
    (``_run_proves``) and a run of SMOKE_WORKFLOW for that tag (``_smoke_proves``) passed its
    evidence job at ``sha`` (``_smoke_tested``). Raises ``ValueError`` when the smoke runs or
    their jobs cannot be read in full.
    """
    if not any(_run_proves(run, candidate, sha) for run in _candidate_runs(repo, sha, runner)):
        return [f"{candidate}: no successful {CANDIDATE_WORKFLOW} run of that tag at {sha}"]
    smoke = _read_pages(
        runner,
        f"repos/{repo}/actions/workflows/{SMOKE_WORKFLOW}/runs"
        "?event=workflow_dispatch&branch=main&status=completed",
        "workflow_runs",
        f"the runs of {SMOKE_WORKFLOW}",
    )
    if not any(
        _smoke_proves(run, candidate) and _smoke_tested(run, sha, repo, runner) for run in smoke
    ):
        return [f"{candidate}: no successful {SMOKE_WORKFLOW} run on main for that tag at {sha}"]
    return []


def _collect_pages(fetch_page: Callable[[int], list], what: str) -> list:
    """Every item of a paged list: ``fetch_page(n)`` returns page ``n``, a short page ends it.

    Each caller validates its own pages and raises its own errors.
    """
    items: list = []
    for page in range(1, MAX_PAGES + 1):
        batch = fetch_page(page)
        items.extend(batch)
        if len(batch) < PER_PAGE:
            return items
    raise ValueError(f"more than {MAX_PAGES * PER_PAGE} {what}; refusing to guess")


def _candidate_runs(repo: str, sha: str, runner: Runner) -> list[dict]:
    """Every completed push run of the candidate workflow at ``sha``, page by page."""

    def fetch(page: int) -> list:
        data = json.loads(
            runner(
                [
                    "gh",
                    "api",
                    (
                        f"repos/{repo}/actions/workflows/{CANDIDATE_WORKFLOW}/runs"
                        f"?head_sha={sha}&event=push&status=completed"
                        f"&per_page={PER_PAGE}&page={page}"
                    ),
                ]
            )
        )
        return data.get("workflow_runs", [])

    return _collect_pages(fetch, f"candidate runs at {sha}")


RELEASE_PLEASE_CONFIG = "release-please-config.json"
RELEASE_PLEASE_MANIFEST = ".release-please-manifest.json"
# The root package's changelog. The gate never takes this path from the config
# it checks, so a config cannot exempt itself or another file.
CHANGELOG = "CHANGELOG.md"
# The file each release type versions besides the extra files.
_RELEASE_TYPE_FILES = {"simple": ("version.txt",)}
_REGULAR_MODES = frozenset({"100644", "100755"})


def _strict_json(text: str) -> Any:
    """Parse ``text`` as JSON, rejecting ``NaN``, ``Infinity`` and ``-Infinity``."""

    def reject(constant: str) -> object:
        raise ValueError(f"{constant} is not JSON")

    # Decimal keeps ``1e400`` and ``1e401`` apart; float makes both infinity.
    return json.loads(text, parse_constant=reject, parse_float=decimal.Decimal)


def _release_files(text: str) -> frozenset[str]:
    """The files release-please versions for the root package, from its config text.

    Those are the root package's ``extra-files``, the release-please manifest,
    and the release type's own version file.
    """
    try:
        config = _strict_json(text)
        root = config["packages"]["."]
        paths = {RELEASE_PLEASE_MANIFEST}
        release_type = root.get("release-type", config.get("release-type"))
        paths.update(_RELEASE_TYPE_FILES.get(release_type, ()))
        for entry in root.get("extra-files", []):
            path = entry if isinstance(entry, str) else entry["path"]
            if not isinstance(path, str):
                raise TypeError(f"extra file path {path!r}")
            paths.add(path)
    except (ValueError, KeyError, TypeError, AttributeError) as err:
        raise ValueError(f"cannot read {RELEASE_PLEASE_CONFIG}: {err}") from err
    return frozenset(paths)


# A character that continues a version token: a SemVer identifier character,
# or the dot, dash or plus that joins identifiers.
_VERSION_CHARS = "0-9A-Za-z.+_!-"


def _version_swap(base: str, n: str) -> Callable[[str], str]:
    """Replace each spelling of the candidate version ``base`` rc ``n`` with ``base``.

    The spellings are SemVer ``X.Y.Z-rc.N`` and PEP 440 ``X.Y.ZrcN`` or
    ``X.Y.Z-rcN``. Only a whole version token is replaced: a token character
    before it, other than a lone ``v`` prefix, or after it, other than a dot
    that ends the token, means a longer version, which stays as it is.
    """
    spelled = re.compile(
        rf"(?:(?<![{_VERSION_CHARS}])|(?<=(?<![{_VERSION_CHARS}])v))"
        rf"{re.escape(base)}(?:-rc\.|rc|-rc){n}"
        rf"(?![0-9A-Za-z_+-]|\.[{_VERSION_CHARS}])"
    )
    return lambda line: spelled.sub(base, line)


def _swap_problem(old: str, new: str, swap: Callable[[str], str]) -> str | None:
    """Why ``new`` is not ``old`` with the version swapped, or None when it is."""
    old_lines = old.splitlines(keepends=True)
    new_lines = new.splitlines(keepends=True)
    if len(old_lines) != len(new_lines):
        return "lines added or removed"
    for number, (before, after) in enumerate(
        zip(old_lines, new_lines, strict=True), start=1
    ):
        if before != after and swap(before) != after:
            return f"line {number} changes more than the version"
    return None


def _text_blob(blob: str, runner: Runner) -> str | None:
    """The text of ``blob``, line endings kept, or None when it is binary or not UTF-8."""
    try:
        content = runner(["git", "cat-file", "blob", blob])
    except UnicodeDecodeError:
        return None
    return None if "\0" in content else content


README = "README.md"
# The root package keys the promotion pull request removes.
_CANDIDATE_KEYS = ("component", "tag-separator", "include-component-in-tag")


def _pin_swap(base: str) -> Callable[[str], str]:
    """Replace the pre-commit pin ``rev: vA.B.C # x-release-please-version``.

    Only the line that carries the release marker counts, so another hook's
    ``rev:`` line is never a pin. The swap writes ``rev: v`` ``base``.

    Candidates leave the README pin at the last stable release, and the stable
    release moves it to ``base``. A longer version stays as it is.
    """
    pin = re.compile(
        rf"^(\s*(?:-\s+)?rev: v){_BASE}(?![0-9A-Za-z.+_!-])"
        r"(?P<rest>\s+#\s*x-release-please-version\s*)$"
    )
    return lambda line: pin.sub(lambda found: found[1] + base + found["rest"], line)


def _json_differences(old: object, new: object, where: str = "") -> list[str]:
    """The key paths at which the JSON values ``old`` and ``new`` differ.

    Values of different JSON types differ, so ``false`` is not ``0``. A list
    whose length changed differs as a whole.
    """
    if isinstance(old, dict) and isinstance(new, dict):
        found: list[str] = []
        for key in sorted(old.keys() | new.keys()):
            path = f"{where}[{json.dumps(key)}]"
            if key in old and key in new:
                found.extend(_json_differences(old[key], new[key], path))
            else:
                found.append(path)
        return found
    if isinstance(old, list) and isinstance(new, list) and len(old) == len(new):
        return [
            path
            for index, (before, after) in enumerate(zip(old, new, strict=True))
            for path in _json_differences(before, after, f"{where}[{index}]")
        ]
    if type(old) is type(new) and old == new:
        return []
    return [where or "the whole file"]


def _go_stable(root: dict) -> None:
    """Change the candidate's root package ``root`` as step 4 of the promotion does.

    Step 4 of "Promote to stable" in docs/release/candidates.md sets ``prerelease`` to
    false and ``skip-github-release`` to true, and removes ``_CANDIDATE_KEYS``. Step 7
    checks the same change with jq.
    """
    root["prerelease"] = False
    root["skip-github-release"] = True
    for key in _CANDIDATE_KEYS:
        root.pop(key, None)


# The promotion pull request's edits besides the release config, by path: the
# text before and after, as step 4 of "Promote to stable" in
# docs/release/candidates.md writes it. No other change to these files passes.
_PROMOTION_EDITS = {
    "scripts/ci/check_release_guards.py": (
        '\nRELEASE_MODE = "candidate"\n',
        '\nRELEASE_MODE = "stable"\n',
    ),
    "tests/test_release_please_config.py": (
        """
    tag = _tag(ROOT_PACKAGE, "3.0.0-rc.4")
    assert tag == "rc/v3.0.0-rc.4"
    assert provenance.tag_kind(tag) == "rc"
    candidate = provenance.parse_candidate_tag(tag)
    assert (candidate.cargo_version, candidate.pypi_version) == ("3.0.0-rc.4", "3.0.0rc4")
""",
        """
    tag = _tag(ROOT_PACKAGE, "3.0.0")
    assert tag == "v3.0.0"
    assert provenance.tag_kind(tag) == "stable"
""",
    ),
}


def _line_swap(
    path: str,
    versioned: frozenset[str],
    swap: Callable[[str], str],
    pin: Callable[[str], str],
) -> Callable[[str], str]:
    """How a line of ``path`` may change: the version swap, the README pin, or both."""
    if path != README:
        return swap
    if path not in versioned:
        return pin
    return lambda line: pin(swap(line))


def _config_problem(old_text: str, new_text: str) -> str | None:
    """Why the stable release config is not the candidate's after ``_go_stable``, or None."""
    try:
        old = _strict_json(old_text)
        new = _strict_json(new_text)
        old_root = old["packages"]["."]
        new_root = new["packages"]["."]
        if not isinstance(old_root, dict) or not isinstance(new_root, dict):
            raise TypeError("the root package is not an object")
    except (ValueError, KeyError, TypeError) as err:
        return f"cannot read: {err}"
    _go_stable(old_root)
    differences = _json_differences(old, new)
    if differences:
        return f"changes {', '.join(differences)} beyond going stable"
    return None


def _content_problem(
    path: str,
    old: str,
    new: str,
    versioned: frozenset[str],
    base: str,
    n: str,
) -> str | None:
    """Why the change of ``path`` from ``old`` to ``new`` is not a promotion's, or None."""
    if path == CHANGELOG:
        return None
    if path == RELEASE_PLEASE_CONFIG:
        return _config_problem(old, new)
    if path in _PROMOTION_EDITS:
        before, after = _PROMOTION_EDITS[path]
        if old.count(before) != 1 or old.replace(before, after) != new:
            return "changes something other than the promotion edit"
        return None
    swap = _version_swap(base, n)
    return _swap_problem(old, new, _line_swap(path, versioned, swap, _pin_swap(base)))


def _promotion_problems(
    candidate_tree: str,
    stable_tree: str,
    base: str,
    n: str,
    runner: Runner,
) -> list[str]:
    """Why the stable tree is not the candidate tree with only its version promoted.

    An empty list means each differing path is the text changelog, the release
    config gone stable, a file in ``_PROMOTION_EDITS`` with exactly that edit,
    or a file release-please versions whose differing lines
    change only ``base`` rc ``n`` to ``base``. In README.md a line may also move
    its ``rev: vA.B.C`` pin to ``base``. An added, removed, renamed, binary or
    mode-changed path is a problem. Raises RuntimeError on a git error and
    ValueError on a bad stable config.
    """
    versioned = _release_files(
        runner(["git", "cat-file", "blob", f"{stable_tree}:{RELEASE_PLEASE_CONFIG}"])
    )
    raw = runner(
        ["git", "diff-tree", "-r", "--no-renames", "-z", candidate_tree, stable_tree]
    )
    fields = raw.split("\0")
    if fields[-1] != "" or len(fields) % 2 != 1:
        raise RuntimeError(f"cannot parse git diff-tree output: {raw[:200]!r}")
    problems: list[str] = []
    for meta, path in zip(fields[0:-1:2], fields[1:-1:2], strict=True):
        parts = meta.lstrip(":").split(" ")
        if not meta.startswith(":") or len(parts) != 5:
            raise RuntimeError(f"cannot parse git diff-tree entry: {meta!r}")
        old_mode, new_mode, old_blob, new_blob, status = parts
        if status != "M":
            problems.append(f"{path}: added, removed or renamed")
        elif old_mode != new_mode or old_mode not in _REGULAR_MODES:
            problems.append(f"{path}: mode changed or not a regular file")
        elif path not in versioned and path not in (
            RELEASE_PLEASE_CONFIG,
            README,
            CHANGELOG,
            *_PROMOTION_EDITS,
        ):
            problems.append(f"{path}: not a version-bearing file")
        else:
            old = _text_blob(old_blob, runner)
            new = _text_blob(new_blob, runner)
            if old is None or new is None:
                problem = "binary"
            else:
                problem = _content_problem(path, old, new, versioned, base, n)
            if problem:
                problems.append(f"{path}: {problem}")
    return problems


def check_stable(
    tag: str, repo: str, event_sha: str, runner: Runner = run_command
) -> str:
    """Return the candidate tag that proves ``tag``, or raise ``ValueError``.

    ``event_sha`` is the commit the release workflow runs on. The tag must still
    point at it, so a tag moved after the event cannot borrow this check.
    """
    match = _STABLE_TAG.fullmatch(tag)
    if match is None:
        raise ValueError(f"not a stable tag (expected vX.Y.Z): {tag}")
    base = match["base"]
    stable_commit = runner(["git", "rev-parse", f"{tag}^{{commit}}"]).strip()
    if stable_commit != event_sha:
        raise ValueError(
            f"{tag} points at {stable_commit}, not the workflow commit {event_sha}"
        )
    stable_tree = runner(["git", "rev-parse", f"{tag}^{{tree}}"]).strip()
    refs = runner(["git", "tag", "--list", f"rc/v{base}-rc.*"]).split()
    candidates = [(t, m) for t in refs if (m := _RC_TAG.fullmatch(t)) is not None]
    if not candidates:
        raise ValueError(f"no candidate tag rc/v{base}-rc.N exists")
    # Newest candidate first, so the message names the closest miss.
    candidates.sort(key=lambda found: int(found[1]["n"]), reverse=True)
    problems: list[str] = []
    for candidate, parsed in candidates:
        if parsed["base"] != base:
            problems.append(f"{candidate}: not a candidate for {base}")
            continue
        tree = runner(["git", "rev-parse", f"{candidate}^{{tree}}"]).strip()
        if tree != stable_tree:
            try:
                diff = _promotion_problems(tree, stable_tree, base, parsed["n"], runner)
            except RuntimeError as err:
                # A git error is no verdict on this candidate, so an older
                # candidate must not pass in its place.
                raise ValueError(
                    f"{candidate}: cannot compare the trees with {tag}: {err}"
                ) from err
            except ValueError as err:
                diff = [f"cannot compare the trees: {err}"]
            if diff:
                problems.append(
                    f"{candidate}: tree differs from {tag} beyond the version: "
                    + ", ".join(diff)
                )
                continue
        sha = runner(["git", "rev-parse", f"{candidate}^{{commit}}"]).strip()
        unproven = _candidate_run_problems(candidate, sha, repo, runner)
        if not unproven:
            return candidate
        problems.extend(unproven)
    raise ValueError(
        "no passed candidate matches the stable tag: " + "; ".join(problems)
    )


def remote_tag_commit(tag: str, runner: Runner = run_command) -> str:
    """The commit ``tag`` resolves to on the remote, peeled for annotated tags."""
    ref = f"refs/tags/{tag}"
    lines = runner(["git", "ls-remote", "--tags", "origin", ref, f"{ref}^{{}}"])
    found: dict[str, str] = {}
    for line in lines.splitlines():
        sha, _, name = line.partition("\t")
        found[name.strip()] = sha.strip()
    resolved = found.get(f"{ref}^{{}}") or found.get(ref)
    if not resolved:
        raise ValueError(f"{tag} does not exist on the remote")
    return resolved


def verify_tag(tag: str, sha: str, runner: Runner = run_command) -> None:
    """Fail unless the remote tag still points at ``sha``."""
    if not any(p.fullmatch(tag) for p in (_STABLE_TAG, _SDK_TAG, _TS_SDK_TAG, _PLUGIN_TAG)):
        raise ValueError(
            "not a stable tag (expected vX.Y.Z, slopvac-plugin-vX.Y.Z,"
            f" slopvac-plugin-ts-vX.Y.Z or plugin-<name>-vX.Y.Z): {tag}"
        )
    current = remote_tag_commit(tag, runner)
    if current != sha:
        raise ValueError(f"{tag} moved to {current}; the release was built from {sha}")


def _get(runner: Runner, url: str, what: str) -> object:
    """One read-only Actions API call."""
    try:
        return json.loads(runner(["gh", "api", url]))
    except (RuntimeError, json.JSONDecodeError) as err:
        raise ValueError(f"cannot read {what}: {err}") from err


def _read_pages(runner: Runner, url: str, key: str, what: str) -> list[dict]:
    """Every item under ``key`` of a paged Actions API list, checked against its total.

    A failed call, an error body, a list that does not match ``total_count`` and a
    missing or repeated ``id`` all mean the answer cannot be trusted, and the caller must
    not pass.
    """
    total: int | None = None

    def fetch(page: int) -> list:
        nonlocal total
        sep = "&" if "?" in url else "?"
        data = _get(runner, f"{url}{sep}per_page={PER_PAGE}&page={page}", what)
        if not isinstance(data, dict) or {"message", "error", "errors"} & data.keys():
            raise ValueError(f"cannot read {what}: the answer is an error")
        count = data.get("total_count")
        if type(count) is not int or count < 0 or total not in (None, count):
            raise ValueError(f"cannot read {what}: bad total_count")
        total = count
        batch = data.get(key)
        if not isinstance(batch, list) or not all(isinstance(i, dict) for i in batch):
            raise ValueError(f"cannot read {what}: unexpected answer")
        return batch

    items = _collect_pages(fetch, what)
    if len(items) != total:
        raise ValueError(
            f"cannot read {what}: {len(items)} listed but total_count is {total}"
        )
    ids = [item.get("id") for item in items]
    if any(type(i) is not int for i in ids) or len(set(ids)) != len(ids):
        raise ValueError(f"cannot read {what}: an id is missing or repeated")
    return items


def _run_check_dist(args: argparse.Namespace) -> None:
    check_dist(
        args.directory,
        args.version,
        project=args.project,
        sdist=args.sdist,
        wheels=args.wheels,
        targets=(
            wheel_targets(args.wheel_targets_from)
            if args.wheel_targets_from
            else None
        ),
        source=args.source,
    )


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawTextHelpFormatter
    )
    sub = parser.add_subparsers(dest="command", required=True)
    parse = sub.add_parser("parse-tag")
    parse.add_argument("tag")
    manifest = sub.add_parser("manifest-tag")
    manifest.add_argument(
        "--manifest", type=Path, default=Path(".release-please-manifest.json")
    )
    check = sub.add_parser("check-stable")
    check.add_argument("tag")
    check.add_argument("--repo", required=True, help="owner/name")
    check.add_argument("--sha", required=True, help="commit the workflow runs on")
    verify = sub.add_parser("verify-tag")
    verify.add_argument("tag")
    verify.add_argument("sha")
    dist = sub.add_parser("check-dist")
    dist.add_argument("directory", type=Path)
    dist.add_argument("--version", required=True)
    dist.add_argument("--project", default=PROJECT)
    dist.add_argument("--sdist", action="store_true")
    dist.add_argument("--wheels", type=int, default=None)
    dist.add_argument(
        "--wheel-targets-from",
        type=Path,
        default=None,
        help="wheels workflow whose build matrix lists the expected targets",
    )
    dist.add_argument(
        "--source",
        type=Path,
        default=THIS_CHECKOUT,
        help="checkout the distributions were built from (default: this script's)",
    )
    plugin = sub.add_parser("route-plugin")
    plugin.add_argument("tag")
    plugin.add_argument("--root", type=Path, default=Path("."))
    args = parser.parse_args(argv)
    try:
        if args.command == "parse-tag":
            release = parse_release_tag(args.tag)
            print(f"cargo={release.cargo_version}")
            print(f"pypi={release.pypi_version}")
            print(f"stable={'true' if release.stable else 'false'}")
            print(f"active={'true' if release.active else 'false'}")
        elif args.command == "manifest-tag":
            print(f"tag={manifest_tag(args.manifest)}")
        elif args.command == "check-stable":
            print(f"candidate={check_stable(args.tag, args.repo, args.sha)}")
        elif args.command == "verify-tag":
            verify_tag(args.tag, args.sha)
        elif args.command == "check-dist":
            _run_check_dist(args)
        elif args.command == "route-plugin":
            routed = route_plugin(args.tag, args.root)
            print(f"name={routed.name}")
            print(f"version={routed.version}")
            print(f"kind={routed.kind}")
            print(f"environment={routed.environment}")
            print(f"slopvac_api={routed.slopvac_api}")
    except (ValueError, RuntimeError) as err:
        # A message can hold a tag or other input. The escape keeps the runner from reading
        # a workflow command in it.
        print(f"error: {escape_workflow_data(str(err))}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
