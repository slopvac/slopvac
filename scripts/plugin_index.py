#!/usr/bin/env python3
"""Build, check and publish the first-party plugin index for plugin-release.yml.

    plugin_index.py fetch --out DIR --name NAME --version X.Y.Z --digest DIGEST
                          --run-number N --not-before TIME [--first-publication]
    plugin_index.py build --snapshot DIR --out DIR
    plugin_index.py check-current --snapshot DIR --layout DIR
    plugin_index.py check-pushed --layout DIR --signature SIG --manifest FILE [--digest DIGEST]
    plugin_index.py oras [--output FILE] -- ARGS...

The index is the document of docs/contract/plugin-index.md, section 1, published as the
signed artifact of section 5.1 at ``oci://ghcr.io/slopvac/plugin-index``.

``fetch`` reads the registry into a snapshot directory: the published index under
``latest`` and the manifest that the registry serves for every version that the new index
lists. It verifies the published index with ``keys/slopvac-plugins.pub`` before it uses
it, and records the highest ``1.0.<n>`` tag of the index. A clear "manifest not found" for
``latest`` means that no index is published, and only ``--first-publication`` may go on
from there. The tags are listed on that path too, and only the registry's "name unknown"
for the repository means that it holds none. Every reply is read under the cap of main's
reader for it, and the tag listing under a time limit as well.

``build`` reads ``plugins/*/slopvac-plugin.toml`` and the snapshot, and nothing else, so
the sign job can repeat it and compare the bytes. It writes the canonical document
(``plugin-index.json``) and the unsigned statement (``statement.json``), and prints
``version=1.0.<n>``.

The entries come from two sources. This run's plugin is listed at its own version, and
the run stops when the published index already lists a higher one. Every other plugin is
listed at the higher of the version in this commit and the version in the published
index. The registry must serve each listed version under its tag, and for this run's
plugin that tag must name the digest that the push job reported.

``check-current`` runs inside the index-push concurrency group, before any write:
``latest`` must still name the index that ``fetch`` read, and each listed tag must still
name the manifest in the snapshot. It prints ``tagged=true`` when the version tag already
holds this index, ``tagged=false`` when there is none, and refuses any other index there.

``check-pushed`` reads the manifest that the registry serves and exits 1 unless it holds
exactly the document, the statement and the signature, under the index artifact type and
annotations. It prints ``digest=``.

``oras`` runs oras for the workflow and relays everything it prints through
``escape_workflow_data``, except a stdout that ``--output`` writes to a file.
"""

from __future__ import annotations

import argparse
import base64
import contextlib
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import tomllib
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import IO, Protocol, TextIO

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_signing import SigningError, _run, minisign_binary, require_key
from revocation_list import _manifest_absent
from workflow_escape import escape_workflow_data

ROOT = Path(__file__).resolve().parents[1]
PUBKEY = ROOT / "keys" / "slopvac-plugins.pub"
PLUGINS_DIR = "plugins"
PLUGIN_MANIFEST = "slopvac-plugin.toml"

INDEX_REPOSITORY = "ghcr.io/slopvac/plugin-index"
PLUGINS_REPOSITORY = "ghcr.io/slopvac/plugins"
LATEST = "latest"
NAMESPACE = "slopvac"
INDEX_ID = "plugin-index"
SCHEMA_VERSION = 3

ARTIFACT_TYPE_INDEX = "application/vnd.slopvac.plugin-index.v1"
MEDIA_PLUGIN_INDEX = "application/vnd.slopvac.plugin-index.v1+json"
MEDIA_STATEMENT = "application/vnd.slopvac.signature.statement.v1+json"
MEDIA_MINISIG = "application/vnd.slopvac.signature.minisig.v1"
MEDIA_EMPTY = "application/vnd.oci.empty.v1+json"
EMPTY_CONFIG = b"{}"
ANNOTATION_ID = "dev.slopvac.id"
ANNOTATION_VERSION = "dev.slopvac.version"

# The caps of plugin-index.md, sections 1 and 4.
MAX_ID = 64
MAX_DESCRIPTION = 1024
MAX_API = 4294967295
MAX_PART = 999999999
MAX_ENTRIES = 100000
MAX_INDEX_BYTES = 32 * 1024 * 1024

# The caps of main's reader for what the registry serves, so that a reply is refused before
# it is buffered: MAX_MANIFEST_BYTES (crates/slopvac-plugins/src/oci/types.rs),
# MAX_INDEX_BYTES (index/model.rs), MAX_STATEMENT_BYTES and MAX_MINISIG_BYTES (sign.rs),
# and MAX_TAGS (oci/client.rs).
MAX_MANIFEST_BYTES = 4 * 1024 * 1024
MAX_STATEMENT_BYTES = 64 * 1024
MAX_MINISIG_BYTES = 4 * 1024
MAX_TAGS = 10_000
# A tag has at most 128 characters, and ``oras repo tags`` prints one a line.
MAX_TAG_LINE = 129
MAX_STDERR_BYTES = 64 * 1024
# The longest line the oras helper relays as one log line.
MAX_LOG_LINE = 64 * 1024
CHUNK = 64 * 1024
# oras follows the registry's pages with no page limit, so the tag listing has a time
# limit: empty pages never reach a byte cap.
TAGS_TIMEOUT_SECONDS = 120.0
# oras 1.3.6 prints a registry error as this prefix, the error code in lowercase with
# spaces, and its message. GHCR answers this for a repository that does not exist.
NAME_UNKNOWN = "Error response from registry: name unknown: repository name not known to registry"
TAGS_UNLISTED = (
    "could not list the tags of {repository}, and an incomplete listing could miss a version tag"
)
TAGS_LATE = (
    "the listing of the tags of {repository} did not finish within the time limit, and an "
    "incomplete listing could miss a version tag"
)

DOCUMENT = "plugin-index.json"
STATEMENT = "statement.json"
SIGNATURE = "statement.json.minisig"
MANIFEST = "manifest.json"
INPUTS = "inputs.json"
PUBLISHED = "published"
SERVED = "plugins"

_ID = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")
_PART = r"(?:0|[1-9][0-9]{0,8})"
_PRE_ID = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
_SEMVER = re.compile(rf"({_PART})\.({_PART})\.({_PART})(?:-({_PRE_ID}(?:\.{_PRE_ID})*))?")
_INDEX_VERSION = re.compile(rf"1\.0\.({_PART})")
_DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
_TIME = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z")


class IndexError_(ValueError):
    """The index cannot be built or published as it is; the job must stop."""


def _sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def _descriptor(media_type: str, data: bytes) -> dict[str, object]:
    return {"mediaType": media_type, "digest": _sha256(data), "size": len(data)}


def version_key(version: str) -> tuple:
    """Semantic version precedence: a release sorts above each of its prereleases."""
    match = _SEMVER.fullmatch(version)
    if match is None:
        raise IndexError_(f"{version!r} is not a semantic version of the index")
    core = tuple(int(part) for part in match.group(1, 2, 3))
    if match[4] is None:
        return (*core, 1, ())
    pre = tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in match[4].split("."))
    return (*core, 0, pre)


@dataclass(frozen=True)
class PublisherKey:
    key_id: str
    fingerprint: str


def publisher_key(pubkey: Path) -> PublisherKey:
    """The key id and fingerprint of a minisign public key file.

    The fingerprint is SHA-256 over the 42 decoded key bytes, and the key id is bytes 2 to
    10 reversed, as minisign prints it (``PublicKey::fingerprint`` and ``key_id`` in
    slopvac-plugins).
    """
    require_key(pubkey)
    lines = pubkey.read_text(encoding="utf-8").splitlines()
    try:
        raw = base64.b64decode(lines[1], validate=True)
    except (IndexError, ValueError) as err:
        raise IndexError_(f"{pubkey.name} is not a minisign public key") from err
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise IndexError_(f"{pubkey.name} is not a minisign public key")
    return PublisherKey(raw[2:10][::-1].hex().upper(), hashlib.sha256(raw).hexdigest())


@dataclass(frozen=True)
class Entry:
    """One entry of the index document, in the field order of the canonical writer."""

    id: str
    name: str
    description: str
    version: str
    kind: str
    slopvac_api: int
    source: str
    key: PublisherKey

    def document(self) -> dict[str, object]:
        return {
            "id": self.id,
            "namespace": NAMESPACE,
            "name": self.name,
            "description": self.description,
            "version": self.version,
            "kind": self.kind,
            "slopvac_api": self.slopvac_api,
            "source": self.source,
            "publisher_key": {"key_id": self.key.key_id, "fingerprint": self.key.fingerprint},
        }


def source_of(plugin_id: str) -> str:
    return f"oci://{PLUGINS_REPOSITORY}/{plugin_id}"


def _check_entry(entry: Entry, key: PublisherKey, where: str) -> Entry:
    """Refuse an entry that this producer would not write itself."""
    if not _ID.fullmatch(entry.id) or len(entry.id) > MAX_ID or entry.id == "core":
        raise IndexError_(f"{where}: {entry.id!r} is not a first-party plugin id")
    if entry.name != entry.id:
        raise IndexError_(f"{where}: the name must be the id {entry.id!r}")
    if not isinstance(entry.description, str) or not entry.description.strip():
        raise IndexError_(f"{where}: the description is missing or empty")
    if len(entry.description) > MAX_DESCRIPTION:
        raise IndexError_(f"{where}: the description is over {MAX_DESCRIPTION} characters")
    version_key(entry.version)
    if entry.kind not in ("data", "code"):
        raise IndexError_(f"{where}: kind {entry.kind!r} is not data or code")
    api = entry.slopvac_api
    if isinstance(api, bool) or not isinstance(api, int) or not 1 <= api <= MAX_API:
        raise IndexError_(f"{where}: slopvac_api {api!r} is not a whole number from 1")
    if entry.source != source_of(entry.id):
        raise IndexError_(f"{where}: the source is not {source_of(entry.id)}")
    if entry.key != key:
        raise IndexError_(f"{where}: the publisher key is not the plugins key")
    return entry


def read_tree(root: Path, key: PublisherKey) -> dict[str, Entry]:
    """The entry of each ``plugins/<name>/slopvac-plugin.toml`` in the checkout."""
    plugins = root / PLUGINS_DIR
    if plugins.is_symlink() or not plugins.is_dir():
        raise IndexError_(f"{PLUGINS_DIR}/ is not a directory")
    found: dict[str, Entry] = {}
    for directory in sorted(plugins.iterdir()):
        rel = f"{PLUGINS_DIR}/{directory.name}/{PLUGIN_MANIFEST}"
        if not directory.is_dir() or directory.is_symlink():
            continue
        manifest_path = directory / PLUGIN_MANIFEST
        # A link could make the index describe files outside the plugin's own directory.
        if manifest_path.is_symlink() or not manifest_path.is_file():
            raise IndexError_(f"{rel} is missing")
        try:
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
            raise IndexError_(f"{rel} does not parse: {err}") from err
        plugin_id = manifest.get("id")
        if plugin_id != directory.name:
            raise IndexError_(
                f"{rel}: id {plugin_id!r} does not match the directory {directory.name!r}"
            )
        entry = Entry(
            id=directory.name,
            name=directory.name,
            description=manifest.get("description"),  # type: ignore[arg-type]
            version=str(manifest.get("version")),
            kind=manifest.get("kind"),  # type: ignore[arg-type]
            slopvac_api=manifest.get("slopvac_api"),  # type: ignore[arg-type]
            source=source_of(directory.name),
            key=key,
        )
        found[entry.id] = _check_entry(entry, key, rel)
    return found


def render_document(entries: Iterable[Entry]) -> bytes:
    """The canonical index document: sorted entries, fixed key order, two-space indent.

    The same bytes as ``Index::to_json`` in slopvac-plugins for the same entries.
    """
    ordered = sorted(entries, key=lambda e: (NAMESPACE.encode(), e.id.encode()))
    if len(ordered) > MAX_ENTRIES:
        raise IndexError_(f"the index would list more than {MAX_ENTRIES} plugins")
    document = {"schema_version": SCHEMA_VERSION, "plugins": [e.document() for e in ordered]}
    data = (json.dumps(document, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    if len(data) > MAX_INDEX_BYTES:
        raise IndexError_("the index document would be over 32 MiB")
    return data


def canonical_json(value: object) -> bytes:
    """Sorted keys and no insignificant whitespace, as ``sign::canonical_json``."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode(
        "utf-8"
    )


def statement_bytes(document: bytes, version: str, not_before: str, key_id: str) -> bytes:
    """The canonical statement for the index artifact (threat-model.md, section 5.1)."""
    return canonical_json(
        {
            "schema_version": 1,
            "id": INDEX_ID,
            "namespace": NAMESPACE,
            "version": version,
            "artifactType": ARTIFACT_TYPE_INDEX,
            "config": _sha256(EMPTY_CONFIG),
            "layers": [_descriptor(MEDIA_PLUGIN_INDEX, document)],
            "keyId": key_id,
            "notBefore": not_before,
        }
    )


def manifest_for(document: bytes, statement: bytes, minisig: bytes, version: str) -> dict:
    """The manifest that the registry must serve for the signed index."""
    return {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": ARTIFACT_TYPE_INDEX,
        "config": _descriptor(MEDIA_EMPTY, EMPTY_CONFIG),
        "layers": [
            _descriptor(MEDIA_PLUGIN_INDEX, document),
            _descriptor(MEDIA_STATEMENT, statement),
            _descriptor(MEDIA_MINISIG, minisig),
        ],
        "annotations": {ANNOTATION_ID: INDEX_ID, ANNOTATION_VERSION: version},
    }


def _json_object(data: bytes, what: str) -> dict:
    try:
        value = json.loads(data)
    except (ValueError, UnicodeDecodeError) as err:
        raise IndexError_(f"{what} is not JSON") from err
    if not isinstance(value, dict):
        raise IndexError_(f"{what} is not a JSON object")
    return value


def _layers(manifest: Mapping[str, object]) -> list[tuple[object, object, object]]:
    layers = manifest.get("layers")
    if not isinstance(layers, list) or not all(isinstance(layer, dict) for layer in layers):
        raise IndexError_("the index manifest has no layer list")
    return [(layer.get("mediaType"), layer.get("digest"), layer.get("size")) for layer in layers]


def _check_index_manifest(
    manifest: Mapping[str, object], document: bytes, statement: bytes, minisig: bytes
) -> None:
    """Refuse a manifest that is not the index artifact of these three layers."""
    if manifest.get("artifactType") != ARTIFACT_TYPE_INDEX:
        raise IndexError_("the manifest does not have the index artifact type")
    config = manifest.get("config")
    want_config = _descriptor(MEDIA_EMPTY, EMPTY_CONFIG)
    if not isinstance(config, dict) or any(config.get(k) != v for k, v in want_config.items()):
        raise IndexError_("the manifest's config is not the empty config")
    want = [
        (MEDIA_PLUGIN_INDEX, _sha256(document), len(document)),
        (MEDIA_STATEMENT, _sha256(statement), len(statement)),
        (MEDIA_MINISIG, _sha256(minisig), len(minisig)),
    ]
    if _layers(manifest) != want:
        raise IndexError_("the manifest's layers are not the document, statement and signature")


@dataclass(frozen=True)
class Published:
    """The verified index under ``latest``."""

    digest: str
    patch: int
    not_before: str
    entries: dict[str, Entry]


def verify_published(directory: Path, digest: str, pubkey: Path) -> Published:
    """Verify the published index in ``directory`` with the plugins key.

    The manifest must hash to ``digest``, bind exactly the document, statement and
    signature, and carry a canonical statement for the index that ``minisign`` verifies.
    Its entries must be entries that this producer writes.
    """
    manifest_bytes = (directory / MANIFEST).read_bytes()
    if _sha256(manifest_bytes) != digest:
        raise IndexError_("the published manifest does not match its digest")
    manifest = _json_object(manifest_bytes, "the published manifest")
    document = (directory / DOCUMENT).read_bytes()
    statement = (directory / STATEMENT).read_bytes()
    minisig = (directory / SIGNATURE).read_bytes()
    _check_index_manifest(manifest, document, statement, minisig)
    key = publisher_key(pubkey)
    _run(
        [
            minisign_binary(),
            "-V",
            "-q",
            "-p",
            str(pubkey),
            "-m",
            str(directory / STATEMENT),
            "-x",
            str(directory / SIGNATURE),
        ]
    )
    claims = _json_object(statement, "the published statement")
    if canonical_json(claims) != statement:
        raise IndexError_("the published statement is not canonical")
    version = str(claims.get("version"))
    match = _INDEX_VERSION.fullmatch(version)
    expected = statement_bytes(document, version, str(claims.get("notBefore")), key.key_id)
    if match is None or statement != expected or not _TIME.fullmatch(str(claims["notBefore"])):
        raise IndexError_("the published statement is not a statement for this index")
    annotations = manifest.get("annotations")
    if not isinstance(annotations, dict) or (
        annotations.get(ANNOTATION_ID),
        annotations.get(ANNOTATION_VERSION),
    ) != (INDEX_ID, version):
        raise IndexError_("the published manifest's annotations do not name the index")
    return Published(digest, int(match[1]), str(claims["notBefore"]), read_document(document, key))


def read_document(document: bytes, key: PublisherKey) -> dict[str, Entry]:
    """The entries of a canonical index document that this producer wrote."""
    value = _json_object(document, "the published index")
    plugins = value.get("plugins")
    if value.get("schema_version") != SCHEMA_VERSION or not isinstance(plugins, list):
        raise IndexError_("the published index is not an index document")
    entries: dict[str, Entry] = {}
    for position, item in enumerate(plugins):
        where = f"published index entry {position}"
        if not isinstance(item, dict) or item.get("namespace") != NAMESPACE:
            raise IndexError_(f"{where} is not a first-party entry")
        raw_key = item.get("publisher_key")
        if not isinstance(raw_key, dict):
            raise IndexError_(f"{where} has no publisher key")
        entry = Entry(
            id=item.get("id"),  # type: ignore[arg-type]
            name=item.get("name"),  # type: ignore[arg-type]
            description=item.get("description"),  # type: ignore[arg-type]
            version=str(item.get("version")),
            kind=item.get("kind"),  # type: ignore[arg-type]
            slopvac_api=item.get("slopvac_api"),  # type: ignore[arg-type]
            source=item.get("source"),  # type: ignore[arg-type]
            key=PublisherKey(str(raw_key.get("key_id")), str(raw_key.get("fingerprint"))),
        )
        entries[entry.id] = _check_entry(entry, key, where)
    if render_document(entries.values()) != document:
        raise IndexError_("the published index is not in canonical form")
    return entries


@dataclass(frozen=True)
class Release:
    """The plugin that this run released, as the push job reported it."""

    name: str
    version: str
    digest: str


def select(tree: Mapping[str, Entry], published: Published | None, release: Release) -> list[Entry]:
    """The entries of the new index (plugin-index.md, section 2).

    This run's plugin is listed at its released version, and a published higher version
    stops the run. Any other plugin keeps the higher of the two versions, with the fields
    of the source that has it, so an older tag never lowers a plugin that a later
    release listed.
    """
    own = tree.get(release.name)
    if own is None:
        raise IndexError_(f"{PLUGINS_DIR}/{release.name}/{PLUGIN_MANIFEST} is missing")
    if own.version != release.version:
        raise IndexError_(
            f"this run released {release.name} {release.version}, "
            f"but the checkout has {own.version}"
        )
    listed = dict(published.entries) if published else {}
    before = listed.get(release.name)
    if before is not None and version_key(before.version) > version_key(release.version):
        raise IndexError_(
            f"the published index lists {release.name} {before.version}, "
            f"above this release's {release.version}"
        )
    for name, entry in tree.items():
        old = listed.get(name)
        if (
            name == release.name
            or old is None
            or version_key(entry.version) >= version_key(old.version)
        ):
            listed[name] = entry
    return [listed[name] for name in sorted(listed)]


def index_version(
    run_number: int, published: Published | None, highest_tag: int | None = None
) -> str:
    """``1.0.<run number>``, or one above the published patch or the highest version tag.

    Runs for different tags reach the index job in any order, and a reader refuses an
    index whose version is below the one it accepted last. A version tag that a stopped
    run pushed without moving ``latest`` is passed over too, so no run needs to replace it.
    """
    if run_number < 1 or run_number > MAX_PART:
        raise IndexError_(f"run number {run_number} is out of range")
    patch = run_number
    if published is not None:
        patch = max(patch, published.patch + 1)
    if highest_tag is not None:
        patch = max(patch, highest_tag + 1)
    if patch > MAX_PART:
        raise IndexError_("the index version would be out of range")
    return f"1.0.{patch}"


def _served_name(name: str, version: str) -> str:
    return f"{name}@{version}.json"


def check_plugin_manifest(name: str, version: str, data: bytes) -> str:
    """The digest of the manifest the registry serves for ``name:version``.

    It must be a manifest whose annotations name that plugin and version.
    """
    manifest = _json_object(data, f"the manifest of {name} {version}")
    annotations = manifest.get("annotations")
    if not isinstance(annotations, dict) or (
        annotations.get(ANNOTATION_ID),
        annotations.get(ANNOTATION_VERSION),
    ) != (name, version):
        raise IndexError_(f"the registry's {name}:{version} is not that plugin's artifact")
    return _sha256(data)


class Registry(Protocol):
    def manifest(self, reference: str) -> bytes | None:
        """The manifest bytes, or None when the registry says that it has none."""
        ...

    def blob(self, repository: str, digest: str, size: int) -> bytes:
        """The blob bytes, which must be ``size`` bytes long."""
        ...

    def tags(self, repository: str) -> list[str] | None:
        """Every tag of ``repository``, or None when the registry says that it has no such
        repository. A listing that is not complete is refused."""
        ...


def _drain(stream: IO[bytes], kept: list[bytes]) -> None:
    """Read ``stream`` to its end and keep its first MAX_STDERR_BYTES."""
    room = MAX_STDERR_BYTES
    while chunk := os.read(stream.fileno(), CHUNK):
        if room > 0:
            kept.append(chunk[:room])
            room -= len(kept[-1])


def _bounded(
    command: list[str], limit: int, timeout: float | None = None
) -> tuple[int, bytes, str] | None:
    """Run ``command`` and read at most ``limit`` bytes of its stdout.

    The output is read while the command runs, so a reply over ``limit`` is never held in
    full: the command is killed and the result is None. Otherwise the result is the exit
    status, stdout and the start of stderr.

    With ``timeout``, the command runs in a session of its own. Over the limit or at the
    time limit, its whole process group is killed, so no child of it is left to hold the
    pipes open, and at the time limit TimeoutError is raised.
    """
    group = timeout is not None
    late = threading.Event()
    with subprocess.Popen(
        command,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=group,
    ) as process:
        assert process.stdout is not None and process.stderr is not None

        def stop() -> None:
            if group:
                # The group outlives its leader until ``wait`` reaps it.
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
            else:
                process.kill()

        def expire() -> None:
            late.set()
            stop()

        timer = threading.Timer(timeout, expire) if timeout is not None else None
        if timer is not None:
            timer.start()
        try:
            kept: list[bytes] = []
            drain = threading.Thread(target=_drain, args=(process.stderr, kept), daemon=True)
            drain.start()
            chunks: list[bytes] = []
            total = 0
            while chunk := os.read(process.stdout.fileno(), CHUNK):
                total += len(chunk)
                if total > limit:
                    stop()
                    process.wait()
                    drain.join()
                    return None
                chunks.append(chunk)
            status = process.wait()
            drain.join()
        finally:
            if timer is not None:
                timer.cancel()
    if late.is_set():
        raise TimeoutError(f"{command[0]} ran past {timeout} seconds")
    return status, b"".join(chunks), b"".join(kept).decode("utf-8", "replace")


class Oras:
    """The registry through the ``oras`` command line, logged in by the workflow.

    Every reply is read under the cap of main's reader for it.
    """

    def __init__(self) -> None:
        self.binary = os.environ.get("ORAS") or "oras"
        if shutil.which(self.binary) is None:
            raise IndexError_(f"oras binary not found: {self.binary}")

    def manifest(self, reference: str) -> bytes | None:
        result = _bounded([self.binary, "manifest", "fetch", reference], MAX_MANIFEST_BYTES)
        if result is None:
            raise IndexError_(f"the manifest of {reference} is over {MAX_MANIFEST_BYTES} bytes")
        status, stdout, stderr = result
        if status == 0:
            return stdout
        if _manifest_absent(stderr, reference):
            return None
        raise IndexError_(f"could not fetch the manifest of {reference}: {stderr.strip()}")

    def blob(self, repository: str, digest: str, size: int) -> bytes:
        command = [
            self.binary,
            "blob",
            "fetch",
            "--output",
            "-",
            f"{repository}@{digest}",
        ]
        result = _bounded(command, size)
        if result is None:
            raise IndexError_(f"a blob of {repository} is larger than its declared {size} bytes")
        status, stdout, stderr = result
        if status != 0:
            raise IndexError_(f"could not fetch a blob of {repository}: {stderr.strip()}")
        if len(stdout) != size:
            raise IndexError_(f"a blob of {repository} is not its declared {size} bytes")
        if _sha256(stdout) != digest:
            raise IndexError_(f"a blob of {repository} does not match its digest")
        return stdout

    def tags(self, repository: str) -> list[str] | None:
        # oras follows the registry's pages and fails when one of them fails. It has no
        # page limit, so the listing runs under TAGS_TIMEOUT_SECONDS too.
        over = (
            f"the registry lists more than {MAX_TAGS} tags for {repository}, "
            "and an incomplete listing could miss a version tag"
        )
        command = [self.binary, "repo", "tags", repository]
        try:
            result = _bounded(command, MAX_TAGS * MAX_TAG_LINE, TAGS_TIMEOUT_SECONDS)
        except TimeoutError:
            raise IndexError_(TAGS_LATE.format(repository=repository)) from None
        if result is None:
            raise IndexError_(over)
        status, stdout, stderr = result
        if status != 0:
            # Only the whole diagnostic counts: an auth or network error, or a second
            # line, is a listing that did not complete.
            if stderr.rstrip() == NAME_UNKNOWN:
                return None
            print(f"oras: {escape_workflow_data(stderr.strip())}", file=sys.stderr, flush=True)
            raise IndexError_(TAGS_UNLISTED.format(repository=repository))
        tags = stdout.decode("utf-8", "replace").splitlines()
        if len(tags) > MAX_TAGS:
            raise IndexError_(over)
        return tags


def _emit(line: bytes, sink: TextIO) -> None:
    # CRLF is one line ending; a lone CR stays and is escaped as %0D.
    text = line.decode("utf-8", "replace").removesuffix("\r")
    print(escape_workflow_data(text), file=sink, flush=True)


def _relay(stream: IO[bytes], sink: TextIO) -> None:
    """Print ``stream`` line by line through ``escape_workflow_data``."""
    pending = b""
    while chunk := os.read(stream.fileno(), CHUNK):
        *lines, pending = (pending + chunk).split(b"\n")
        for line in lines:
            _emit(line, sink)
        while len(pending) > MAX_LOG_LINE:
            _emit(pending[:MAX_LOG_LINE], sink)
            pending = pending[MAX_LOG_LINE:]
    if pending:
        _emit(pending, sink)


def relay_oras(arguments: list[str], output: Path | None) -> int:
    """Run ``oras`` for the workflow and return its exit status.

    A registry reply can hold newlines and ``::``, which the runner would read as workflow
    commands, so nothing that oras prints reaches the log raw. Its stderr, and its stdout
    unless ``output`` takes it, go to the log line by line through
    ``escape_workflow_data``. ``output`` gets the stdout bytes unchanged. stdin is passed
    on, for ``oras login --password-stdin``.
    """
    command = [Oras().binary, *arguments]
    with open(output, "wb") if output is not None else contextlib.nullcontext() as target:
        stdout = subprocess.PIPE if target is None else target
        with subprocess.Popen(command, stdout=stdout, stderr=subprocess.PIPE) as process:
            assert process.stderr is not None
            errors = threading.Thread(target=_relay, args=(process.stderr, sys.stderr))
            errors.start()
            if process.stdout is not None:
                _relay(process.stdout, sys.stdout)
            status = process.wait()
            errors.join()
    return status


def _write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def _fetch_published(registry: Registry, out: Path, first_publication: bool) -> str | None:
    """Copy the index under ``latest`` into ``out``; return its digest, or None."""
    reference = f"{INDEX_REPOSITORY}:{LATEST}"
    manifest = registry.manifest(reference)
    if manifest is None:
        if first_publication:
            return None
        raise IndexError_(
            f"nothing is published at {reference}. Only the first publication may start "
            "from no index: run the workflow by hand with first_index_publication"
        )
    parsed = _json_object(manifest, "the published manifest")
    layers = _layers(parsed)
    names = {
        MEDIA_PLUGIN_INDEX: DOCUMENT,
        MEDIA_STATEMENT: STATEMENT,
        MEDIA_MINISIG: SIGNATURE,
    }
    caps = {
        MEDIA_PLUGIN_INDEX: MAX_INDEX_BYTES,
        MEDIA_STATEMENT: MAX_STATEMENT_BYTES,
        MEDIA_MINISIG: MAX_MINISIG_BYTES,
    }
    if sorted(str(media) for media, _, _ in layers) != sorted(names):
        raise IndexError_("the published manifest does not hold the three index layers")
    # Every descriptor is checked before anything is fetched or written.
    for media, digest, size in layers:
        name = names[str(media)]
        if not isinstance(digest, str) or not _DIGEST.fullmatch(digest):
            raise IndexError_("the published manifest names a bad digest")
        if isinstance(size, bool) or not isinstance(size, int) or size < 0:
            raise IndexError_(f"the published layer {name} names no valid size")
        if size > caps[str(media)]:
            raise IndexError_(
                f"the published layer {name} declares {size} bytes, "
                f"over the reader's cap of {caps[str(media)]}"
            )
    _write(out / MANIFEST, manifest)
    for media, digest, size in layers:
        assert isinstance(digest, str) and isinstance(size, int)
        _write(out / names[str(media)], registry.blob(INDEX_REPOSITORY, digest, size))
    return _sha256(manifest)


def highest_version_tag(registry: Registry, *, unknown_is_empty: bool) -> int | None:
    """The highest patch among the index's ``1.0.<n>`` tags; other tags do not count.

    A repository that the registry does not know holds no tag, but only when
    ``unknown_is_empty``: on a first publication, with nothing published under ``latest``.
    """
    tags = registry.tags(INDEX_REPOSITORY)
    if tags is None:
        if unknown_is_empty:
            return None
        raise IndexError_(
            f"the registry says that it has no repository {INDEX_REPOSITORY}, "
            f"but it serves {INDEX_REPOSITORY}:{LATEST}"
        )
    patches = [
        int(match[1]) for tag in tags if (match := _INDEX_VERSION.fullmatch(tag)) is not None
    ]
    return max(patches, default=None)


def _check_time(not_before: str) -> str:
    if not _TIME.fullmatch(not_before):
        raise IndexError_(f"{not_before!r} is not a YYYY-MM-DDTHH:MM:SSZ time")
    return not_before


def fetch(
    registry: Registry,
    root: Path,
    out: Path,
    release: Release,
    run_number: int,
    not_before: str,
    *,
    first_publication: bool,
    pubkey: Path = PUBKEY,
) -> None:
    """Read everything ``build`` needs from the registry into the snapshot ``out``."""
    if not _DIGEST.fullmatch(release.digest):
        raise IndexError_(f"the push job reported no digest for {release.name}")
    key = publisher_key(pubkey)
    digest = _fetch_published(registry, out / PUBLISHED, first_publication)
    published = verify_published(out / PUBLISHED, digest, pubkey) if digest else None
    # A first push that stopped before it moved ``latest`` leaves a version tag, so the
    # tags are listed on a first publication too.
    highest_tag = highest_version_tag(
        registry, unknown_is_empty=digest is None and first_publication
    )
    for entry in select(read_tree(root, key), published, release):
        reference = f"{PLUGINS_REPOSITORY}/{entry.id}:{entry.version}"
        served = registry.manifest(reference)
        if served is None:
            raise IndexError_(f"the registry has no {reference}, which the index would list")
        _write(out / SERVED / _served_name(entry.id, entry.version), served)
    inputs = {
        "name": release.name,
        "version": release.version,
        "digest": release.digest,
        "run_number": run_number,
        "not_before": _check_time(not_before),
        "published": digest,
        "highest_tag": highest_tag,
    }
    _write(out / INPUTS, canonical_json(inputs))


@dataclass(frozen=True)
class Built:
    document: bytes
    statement: bytes
    version: str
    entries: list[Entry]


def build(root: Path, snapshot: Path, pubkey: Path = PUBKEY) -> Built:
    """Build the document and statement from the checkout and the snapshot alone."""
    inputs = _json_object((snapshot / INPUTS).read_bytes(), "the snapshot inputs")
    release = Release(str(inputs["name"]), str(inputs["version"]), str(inputs["digest"]))
    run_number = inputs["run_number"]
    if isinstance(run_number, bool) or not isinstance(run_number, int):
        raise IndexError_("the snapshot names no run number")
    not_before = _check_time(str(inputs["not_before"]))
    key = publisher_key(pubkey)
    digest = inputs.get("published")
    published = verify_published(snapshot / PUBLISHED, str(digest), pubkey) if digest else None
    if published is not None and not_before < published.not_before:
        raise IndexError_(
            f"this run started at {not_before}, before the published index's "
            f"{published.not_before}; readers would refuse it as a rollback"
        )
    entries = select(read_tree(root, key), published, release)
    for entry in entries:
        path = snapshot / SERVED / _served_name(entry.id, entry.version)
        if not path.is_file():
            raise IndexError_(f"no digest for {entry.id} {entry.version}: the registry has no tag")
        served = check_plugin_manifest(entry.id, entry.version, path.read_bytes())
        if entry.id == release.name and served != release.digest:
            raise IndexError_(
                f"{PLUGINS_REPOSITORY}/{entry.id}:{entry.version} names {served}, "
                f"but the push job reported {release.digest}"
            )
    document = render_document(entries)
    highest_tag = inputs.get("highest_tag")
    if highest_tag is not None and (
        isinstance(highest_tag, bool) or not isinstance(highest_tag, int)
    ):
        raise IndexError_("the snapshot names no valid highest version tag")
    version = index_version(run_number, published, highest_tag)
    return Built(
        document, statement_bytes(document, version, not_before, key.key_id), version, entries
    )


def check_current(registry: Registry, snapshot: Path, document: bytes) -> None:
    """Refuse when the registry moved since ``fetch`` read it (compare and swap)."""
    inputs = _json_object((snapshot / INPUTS).read_bytes(), "the snapshot inputs")
    manifest = registry.manifest(f"{INDEX_REPOSITORY}:{LATEST}")
    now = None if manifest is None else _sha256(manifest)
    if now != inputs.get("published"):
        raise IndexError_(
            "another run published the index after this run read it. "
            "Re-run all jobs of this run to build the index again"
        )
    listed = _json_object(document, "the built index").get("plugins", [])
    for item in listed:
        name, version = item["id"], item["version"]
        reference = f"{PLUGINS_REPOSITORY}/{name}:{version}"
        served = registry.manifest(reference)
        kept = (snapshot / SERVED / _served_name(name, version)).read_bytes()
        if served is None or _sha256(served) != _sha256(kept):
            raise IndexError_(f"{reference} changed after this run read it")


def version_tagged(registry: Registry, document: bytes, statement: bytes, minisig: bytes) -> bool:
    """Whether the index's version tag already holds this signed index.

    A rerun after the push finds its own index there and needs no second push. A tag that
    names any other index is refused, because moving it would change what a reader got
    under that version.
    """
    version = _statement_version(statement)
    reference = f"{INDEX_REPOSITORY}:{version}"
    served = registry.manifest(reference)
    if served is None:
        return False
    try:
        check_pushed(document, statement, minisig, served, version)
    except IndexError_ as err:
        raise IndexError_(
            f"{reference} already names another index. Re-run all jobs of this run to "
            "build the index again under a new version"
        ) from err
    return True


def check_pushed(
    document: bytes, statement: bytes, minisig: bytes, served: bytes, version: str
) -> str:
    """The digest of the served manifest, which must be the signed index of ``version``."""
    manifest = _json_object(served, "the served manifest")
    _check_index_manifest(manifest, document, statement, minisig)
    annotations = manifest.get("annotations")
    if not isinstance(annotations, dict) or (
        annotations.get(ANNOTATION_ID),
        annotations.get(ANNOTATION_VERSION),
    ) != (INDEX_ID, version):
        raise IndexError_("the served manifest's annotations do not name this index")
    return _sha256(served)


def _statement_version(statement: bytes) -> str:
    return str(_json_object(statement, "the statement").get("version"))


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    get = sub.add_parser("fetch")
    get.add_argument("--out", type=Path, required=True)
    get.add_argument("--name", required=True)
    get.add_argument("--version", required=True)
    get.add_argument("--digest", required=True)
    get.add_argument("--run-number", type=int, required=True)
    get.add_argument("--not-before", required=True)
    get.add_argument("--first-publication", action="store_true")
    make = sub.add_parser("build")
    make.add_argument("--snapshot", type=Path, required=True)
    make.add_argument("--out", type=Path, required=True)
    current = sub.add_parser("check-current")
    current.add_argument("--snapshot", type=Path, required=True)
    current.add_argument("--layout", type=Path, required=True)
    pushed = sub.add_parser("check-pushed")
    pushed.add_argument("--layout", type=Path, required=True)
    pushed.add_argument("--signature", type=Path, required=True)
    pushed.add_argument("--manifest", type=Path, required=True)
    pushed.add_argument("--digest")
    relay = sub.add_parser("oras")
    relay.add_argument("--output", type=Path)
    relay.add_argument("arguments", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    try:
        if args.command == "oras":
            arguments = list(args.arguments)
            if arguments[:1] == ["--"]:
                arguments = arguments[1:]
            return relay_oras(arguments, args.output)
        if args.command == "fetch":
            release = Release(args.name, args.version, args.digest)
            fetch(
                Oras(),
                ROOT,
                args.out,
                release,
                args.run_number,
                args.not_before,
                first_publication=args.first_publication,
            )
        elif args.command == "build":
            built = build(ROOT, args.snapshot)
            _write(args.out / DOCUMENT, built.document)
            _write(args.out / STATEMENT, built.statement)
            print(f"version={built.version}")
        elif args.command == "check-current":
            registry = Oras()
            document = (args.layout / DOCUMENT).read_bytes()
            check_current(registry, args.snapshot, document)
            tagged = version_tagged(
                registry,
                document,
                (args.layout / STATEMENT).read_bytes(),
                (args.layout / SIGNATURE).read_bytes(),
            )
            print(f"tagged={'true' if tagged else 'false'}")
        else:
            statement = (args.layout / STATEMENT).read_bytes()
            digest = check_pushed(
                (args.layout / DOCUMENT).read_bytes(),
                statement,
                args.signature.read_bytes(),
                args.manifest.read_bytes(),
                _statement_version(statement),
            )
            if args.digest is not None and digest != args.digest:
                raise IndexError_(f"the registry serves {digest}, not the pushed {args.digest}")
            print(f"digest={digest}")
    except (IndexError_, SigningError, OSError, KeyError, TypeError) as err:
        # A message can hold text from the registry or a manifest: escape it for the log.
        print(f"error: {escape_workflow_data(str(err))}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
