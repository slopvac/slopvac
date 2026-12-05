#!/usr/bin/env python3
"""A stand-in for ``oras`` in the plugin index tests, over a registry kept in a directory.

``FAKE_REGISTRY`` names the directory. ``tags.json`` maps ``repository:tag`` to a manifest
digest, ``manifests/`` holds each manifest under its hex digest, and ``writes.log`` gets one
line for each push and tag. A reference that names nothing gets oras 1.3.6's "not found"
line. ``FAKE_ORAS_STDERR`` makes any command print that text to stderr and exit 3.
``FAKE_ORAS_ENDLESS`` makes any command write to stdout without end. ``repo tags`` lists
the tags of one repository, and prints oras 1.3.6's "name unknown" line for a repository
that holds no tag. ``FAKE_ORAS_TAGS_STDERR`` makes ``repo tags`` alone print that text and
exit 1. ``FAKE_ORAS_TAGS_FOREVER`` makes ``repo tags`` follow empty pages without end: it
starts a child that holds stdout and stderr open, writes both process ids to the file
``pids`` in the registry directory and never exits.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path

EMPTY = b"{}"
NAME_UNKNOWN = "Error response from registry: name unknown: repository name not known to registry"


def _digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


class Store:
    def __init__(self, root: Path) -> None:
        self.root = root
        (root / "manifests").mkdir(parents=True, exist_ok=True)
        tags = root / "tags.json"
        self.tags: dict[str, str] = json.loads(tags.read_text()) if tags.is_file() else {}

    def put(self, reference: str, manifest: bytes) -> str:
        digest = _digest(manifest)
        (self.root / "manifests" / digest.removeprefix("sha256:")).write_bytes(manifest)
        self.tags[reference] = digest
        (self.root / "tags.json").write_text(json.dumps(self.tags, sort_keys=True))
        return digest

    def get(self, reference: str) -> bytes | None:
        if "@" in reference:
            digest = reference.split("@", 1)[1]
        else:
            digest = self.tags.get(reference, "")
        path = self.root / "manifests" / digest.removeprefix("sha256:")
        return path.read_bytes() if digest and path.is_file() else None

    def log(self, line: str) -> None:
        with (self.root / "writes.log").open("a") as out:
            out.write(line + "\n")


def _push(store: Store, args: list[str]) -> int:
    reference, rest = args[0], args[1:]
    annotations: dict[str, str] = {}
    artifact_type = ""
    layers = []
    while rest:
        flag = rest.pop(0)
        if flag == "--artifact-type":
            artifact_type = rest.pop(0)
        elif flag == "--annotation":
            key, value = rest.pop(0).split("=", 1)
            annotations[key] = value
        else:
            path, media = flag.rsplit(":", 1)
            data = Path(path).read_bytes()
            layers.append(
                {
                    "mediaType": media,
                    "digest": _digest(data),
                    "size": len(data),
                    "annotations": {"org.opencontainers.image.title": path},
                }
            )
    # oras stamps each push with its own time, so two pushes of the same files differ.
    log = store.root / "writes.log"
    writes = len(log.read_text().splitlines()) if log.is_file() else 0
    annotations["org.opencontainers.image.created"] = f"write-{writes}"
    manifest = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": artifact_type,
        "config": {
            "mediaType": "application/vnd.oci.empty.v1+json",
            "digest": _digest(EMPTY),
            "size": 2,
        },
        "layers": layers,
        "annotations": annotations,
    }
    digest = store.put(reference, json.dumps(manifest).encode())
    store.log(f"push {reference} {digest}")
    print(f"Pushed [registry] {reference}\nDigest: {digest}")
    return 0


def _tags(store: Store, repository: str) -> int:
    if os.environ.get("FAKE_ORAS_TAGS_STDERR"):
        sys.stderr.write(os.environ["FAKE_ORAS_TAGS_STDERR"])
        return 1
    if os.environ.get("FAKE_ORAS_TAGS_FOREVER"):
        child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(600)"])
        (store.root / "pids").write_text(f"{os.getpid()} {child.pid}\n")
        while True:
            time.sleep(0.05)
    # oras follows the registry's pages itself and prints one tag a line.
    prefix = f"{repository}:"
    tags = [r.removeprefix(prefix) for r in sorted(store.tags) if r.startswith(prefix)]
    if not tags:
        # GHCR's reply for a repository that does not exist, as oras 1.3.6 prints it.
        print(NAME_UNKNOWN, file=sys.stderr)
        return 1
    for tag in tags:
        print(tag)
    return 0


def main(args: list[str]) -> int:
    if os.environ.get("FAKE_ORAS_STDERR"):
        sys.stderr.write(os.environ["FAKE_ORAS_STDERR"])
        return 3
    if os.environ.get("FAKE_ORAS_ENDLESS"):
        chunk = b"x" * 65536
        while True:
            sys.stdout.buffer.write(chunk)
    store = Store(Path(os.environ["FAKE_REGISTRY"]))
    if args[0] == "login":
        sys.stdin.read()
        print("Login Succeeded")
        return 0
    if args[0] == "push":
        return _push(store, args[1:])
    if args[0] == "tag":
        source = store.get(args[1])
        if source is None:
            return 1
        repository = args[1].split("@", 1)[0]
        for tag in args[2:]:
            store.put(f"{repository}:{tag}", source)
            store.log(f"tag {repository}:{tag} {_digest(source)}")
        return 0
    if args[:2] == ["repo", "tags"]:
        return _tags(store, args[2])
    if args[:2] == ["manifest", "fetch"]:
        manifest = store.get(args[2])
        if manifest is None:
            image = args[2]
            print(
                "Error response from registry: failed to fetch the content of "
                f'"{image}": {image}: not found',
                file=sys.stderr,
            )
            return 1
        sys.stdout.buffer.write(manifest)
        return 0
    print(f"fake oras: no {args[0]}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
