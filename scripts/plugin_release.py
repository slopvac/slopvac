#!/usr/bin/env python3
"""Helpers for plugin-release.yml, the first-party plugin release workflow.

    plugin_release.py newest-release RELEASES_JSON
    plugin_release.py api-ceiling MANIFEST VERSION_JSON
    plugin_release.py sign-statement STATEMENT --out SIG --name NAME --version X.Y.Z
    plugin_release.py check-pushed --layout DIR --signature SIG --publish-output FILE
                                   --manifest FILE --destination OCI_REF --version X.Y.Z
    plugin_release.py lock-digest LOCKFILE NAME

``newest-release`` reads ``gh api --paginate --slurp repos/OWNER/REPO/releases`` (every page) and
prints ``tag=`` with the highest published stable ``v3.Y.Z`` release, or ``tag=`` with no
value when there is none.

``api-ceiling`` exits 1 when the manifest's ``slopvac_api`` is above every value that the
``slopvac --version --json`` document lists, so a plugin never ships for an API that the
binary users install does not implement.

``sign-statement`` signs the statement with ``minisign -S -H`` and the key in
``MINISIGN_PLUGINS_SECRET_KEY`` (an unencrypted key, so signing never prompts), then checks
the signature against ``keys/slopvac-plugins.pub``. The key goes to a mode 600 file under
``RUNNER_TEMP`` that is removed afterwards.

``check-pushed`` reads the digest that ``slopvac plugins publish`` reported and the
manifest that the registry serves under the version tag. It exits 1 unless the manifest
hashes to that digest and holds exactly the built layout's config and layers, then the
statement and the signature. It prints ``digest=``.

``lock-digest`` prints the digest that ``.slopvac/plugins.lock`` pins for NAME.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import tomllib
from collections.abc import Mapping, Sequence
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release_signing import (
    SigningError,
    _run,
    minisign_binary,
    require_key,
    secret_key_file,
)

PUBKEY = Path(__file__).resolve().parents[1] / "keys" / "slopvac-plugins.pub"
KEY_VARIABLE = "MINISIGN_PLUGINS_SECRET_KEY"
RELEASE_MAJOR = 3
MEDIA_STATEMENT = "application/vnd.slopvac.signature.statement.v1+json"
MEDIA_MINISIG = "application/vnd.slopvac.signature.minisig.v1"
_NUM = r"(?:0|[1-9][0-9]*)"
_RELEASE_TAG = re.compile(rf"v(?P<major>{_NUM})\.(?P<minor>{_NUM})\.(?P<patch>{_NUM})")
_VERSION = re.compile(rf"{_NUM}\.{_NUM}\.{_NUM}")
_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
_DIGEST = r"sha256:[0-9a-f]{64}"


def _flatten_pages(releases: list) -> list[dict]:
    """Release objects from a flat list or from the pages ``gh api --slurp`` returns."""
    flat: list[dict] = []
    for entry in releases:
        for release in entry if isinstance(entry, list) else [entry]:
            if not isinstance(release, dict):
                raise TypeError("a release entry is not an object")
            flat.append(release)
    return flat


def newest_release(releases: object) -> str | None:
    """The highest published stable release tag of major ``RELEASE_MAJOR``."""
    if not isinstance(releases, list):
        raise TypeError("the release list is not a JSON array")
    best: tuple[int, int] | None = None
    tag: str | None = None
    for release in _flatten_pages(releases):
        if release.get("draft") is not False or release.get("prerelease") is not False:
            continue
        match = _RELEASE_TAG.fullmatch(str(release.get("tag_name", "")))
        if match is None or int(match["major"]) != RELEASE_MAJOR:
            continue
        key = (int(match["minor"]), int(match["patch"]))
        if best is None or key > best:
            best, tag = key, match[0]
    return tag


def api_ceiling(manifest: Mapping[str, object], version_doc: Mapping[str, object]) -> int:
    """The highest API the binary implements; raise when the manifest needs more."""
    api = manifest.get("slopvac_api")
    if isinstance(api, bool) or not isinstance(api, int):
        raise TypeError(f"the manifest's slopvac_api {api!r} is not an integer")
    supported = version_doc.get("slopvac_api")
    if (
        not isinstance(supported, list)
        or not supported
        or any(isinstance(v, bool) or not isinstance(v, int) for v in supported)
    ):
        raise ValueError(f"--version --json lists no slopvac_api values: {supported!r}")
    ceiling = max(supported)
    if api > ceiling:
        raise ValueError(
            f"the plugin needs slopvac_api {api}, but the binary implements at most {ceiling}"
        )
    return ceiling


def trusted_comment(name: str, version: str) -> str:
    if not _NAME.fullmatch(name) or not _VERSION.fullmatch(version):
        raise SigningError(f"not a plugin name and version: {name!r} {version!r}")
    return f"slopvac-plugin id:{name} version:{version}"


def sign_statement(
    statement: Path,
    out: Path,
    name: str,
    version: str,
    environ: Mapping[str, str],
    pubkey: Path = PUBKEY,
) -> None:
    secret = environ.get(KEY_VARIABLE, "")
    if not secret.strip():
        # An environment that is missing, or that holds no key, reaches here: fail closed.
        raise SigningError(f"{KEY_VARIABLE} is not set in this job's environment")
    require_key(pubkey)
    comment = trusted_comment(name, version)
    binary = minisign_binary()
    with secret_key_file(secret, environ.get("RUNNER_TEMP")) as key_file:
        argv = [binary, "-S", "-H", "-s", str(key_file), "-m", str(statement)]
        # -W reads the key as unencrypted; an encrypted key then fails instead of prompting.
        _run([*argv, "-x", str(out), "-t", comment, "-W"])
    _run([binary, "-V", "-q", "-p", str(pubkey), "-m", str(statement), "-x", str(out)])


def _sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def _descriptor(entry: object) -> tuple[object, object, object]:
    if not isinstance(entry, dict):
        raise TypeError("a descriptor is not an object")
    return entry.get("mediaType"), entry.get("digest"), entry.get("size")


def _layout_manifest(layout: Path) -> dict:
    index = json.loads((layout / "index.json").read_text(encoding="utf-8"))
    manifests = index.get("manifests") if isinstance(index, dict) else None
    if not isinstance(manifests, list) or len(manifests) != 1:
        raise ValueError("the layout's index.json does not name exactly one manifest")
    digest = manifests[0].get("digest", "")
    if not re.fullmatch(_DIGEST, str(digest)):
        raise ValueError(f"the layout names a bad manifest digest: {digest!r}")
    data = (layout / "blobs" / "sha256" / digest.removeprefix("sha256:")).read_bytes()
    if _sha256(data) != digest:
        raise ValueError("the layout's manifest blob does not match its digest")
    return json.loads(data)


def reported_digest(output: str, destination: str, version: str) -> str:
    """The ``digest`` that the document of ``plugins publish --format json`` reports."""
    try:
        document = json.loads(output)
    except json.JSONDecodeError as error:
        raise ValueError(f"plugins publish did not print a JSON document: {error}") from error
    result = document.get("result") if isinstance(document, dict) else None
    if not isinstance(result, dict):
        raise ValueError("the plugins publish document has no result object")
    if result.get("destination") != destination or result.get("version") != version:
        raise ValueError(
            f"the plugins publish document names {result.get('destination')!r} at "
            f"{result.get('version')!r}, not {destination} at {version}"
        )
    digest = result.get("digest")
    if not isinstance(digest, str) or not re.fullmatch(_DIGEST, digest):
        raise ValueError(f"the plugins publish document has a missing or malformed digest: {digest!r}")
    return digest


def check_pushed(
    layout: Path,
    signature: Path,
    publish_output: str,
    served: bytes,
    destination: str,
    version: str,
) -> str:
    digest = reported_digest(publish_output, destination, version)
    if _sha256(served) != digest:
        raise ValueError(
            f"the tag {version} names {_sha256(served)}, but plugins publish reported {digest}"
        )
    built = _layout_manifest(layout)
    pushed = json.loads(served)
    if not isinstance(pushed, dict):
        raise TypeError("the served manifest is not an object")
    for field in ("artifactType", "annotations"):
        if pushed.get(field) != built.get(field):
            raise ValueError(f"the served manifest has another {field} than the build")
    if _descriptor(pushed.get("config")) != _descriptor(built.get("config")):
        raise ValueError("the served manifest has another config than the build")
    statement = (layout / "statement.json").read_bytes()
    minisig = signature.read_bytes()
    want = [_descriptor(layer) for layer in built.get("layers", [])] + [
        (MEDIA_STATEMENT, _sha256(statement), len(statement)),
        (MEDIA_MINISIG, _sha256(minisig), len(minisig)),
    ]
    got = [_descriptor(layer) for layer in pushed.get("layers", [])]
    if got != want:
        raise ValueError(
            "the served layers are not the build's layers, the statement and the signature"
        )
    return digest


def lock_digest(lock: Mapping[str, object], name: str) -> str:
    plugins = lock.get("plugins")
    if not isinstance(plugins, list):
        raise TypeError("the lockfile has no plugins list")
    entries = [p for p in plugins if isinstance(p, dict) and p.get("id") == name]
    if len(entries) != 1:
        raise ValueError(f"the lockfile has {len(entries)} entries for {name}, not one")
    return str(entries[0].get("digest"))


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("newest-release").add_argument("releases", type=Path)
    api = sub.add_parser("api-ceiling")
    api.add_argument("manifest", type=Path)
    api.add_argument("version_json", type=Path)
    sign = sub.add_parser("sign-statement")
    sign.add_argument("statement", type=Path)
    sign.add_argument("--out", type=Path, required=True)
    sign.add_argument("--name", required=True)
    sign.add_argument("--version", required=True)
    pushed = sub.add_parser("check-pushed")
    pushed.add_argument("--layout", type=Path, required=True)
    pushed.add_argument("--signature", type=Path, required=True)
    pushed.add_argument("--publish-output", type=Path, required=True)
    pushed.add_argument("--manifest", type=Path, required=True)
    pushed.add_argument("--destination", required=True)
    pushed.add_argument("--version", required=True)
    lock = sub.add_parser("lock-digest")
    lock.add_argument("lockfile", type=Path)
    lock.add_argument("name")
    args = parser.parse_args(argv)
    try:
        if args.command == "newest-release":
            releases = json.loads(args.releases.read_text(encoding="utf-8"))
            print(f"tag={newest_release(releases) or ''}")
        elif args.command == "api-ceiling":
            manifest = tomllib.loads(args.manifest.read_text(encoding="utf-8"))
            doc = json.loads(args.version_json.read_text(encoding="utf-8"))
            print(f"ceiling={api_ceiling(manifest, doc)}")
        elif args.command == "sign-statement":
            sign_statement(args.statement, args.out, args.name, args.version, os.environ)
        elif args.command == "check-pushed":
            digest = check_pushed(
                args.layout,
                args.signature,
                args.publish_output.read_text(encoding="utf-8"),
                args.manifest.read_bytes(),
                args.destination,
                args.version,
            )
            print(f"digest={digest}")
        else:
            text = args.lockfile.read_text(encoding="utf-8")
            print(f"digest={lock_digest(tomllib.loads(text), args.name)}")
    except (ValueError, TypeError, OSError, SigningError, tomllib.TOMLDecodeError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
