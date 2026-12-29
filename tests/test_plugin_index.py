"""The plugin index producer, scripts/plugin_index.py (plugin-index.md, sections 1, 2 and 5.1)."""

from __future__ import annotations

import base64
import contextlib
import hashlib
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest
import yaml

from tests.fake_oras import NAME_UNKNOWN as FAKE_NAME_UNKNOWN
from tests.fake_oras import Store as FakeStore
from tests.workflow_expr import evaluate, render

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ROOT / "scripts"
FIXTURE = ROOT / "crates" / "slopvac-plugins" / "tests" / "fixtures" / "plugin-index"
PLUGINS_PUB = ROOT / "keys" / "slopvac-plugins.pub"


def _load(name: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


pi = _load("plugin_index")

NEEDS_MINISIGN = pytest.mark.skipif(shutil.which("minisign") is None, reason="needs minisign")
NOT_BEFORE = "2026-12-05T10:00:00Z"
LATEST = "ghcr.io/slopvac/plugin-index:latest"


def _digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def _plugin(root: Path, name: str, version: str, **fields: object) -> None:
    values = {
        "schema_version": 3,
        "id": name,
        "version": version,
        "kind": "data",
        "slopvac_api": 1,
        "description": f"The {name} plugin.",
        **fields,
    }
    lines = [f"{k} = {json.dumps(v)}" for k, v in values.items() if v is not None]
    directory = root / "plugins" / name
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "slopvac-plugin.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")


def _served(name: str, version: str) -> bytes:
    """A plugin manifest as the registry serves it under its version tag."""
    return json.dumps(
        {
            "schemaVersion": 2,
            "artifactType": "application/vnd.slopvac.plugin.data.v1",
            "config": {"mediaType": "application/vnd.oci.empty.v1+json"},
            "layers": [],
            "annotations": {"dev.slopvac.id": name, "dev.slopvac.version": version},
        }
    ).encode()


class Registry:
    """The registry as a dict of tags and blobs. An unknown tag is a clear "not found"."""

    def __init__(self) -> None:
        self.manifests: dict[str, bytes] = {}
        self.blobs: dict[str, bytes] = {}
        self.fetched: list[str] = []

    def tag(self, name: str, version: str) -> str:
        data = _served(name, version)
        self.manifests[f"ghcr.io/slopvac/plugins/{name}:{version}"] = data
        return _digest(data)

    def manifest(self, reference: str) -> bytes | None:
        return self.manifests.get(reference)

    def blob(self, repository: str, digest: str, size: int | None = None) -> bytes:
        assert repository == "ghcr.io/slopvac/plugin-index"
        self.fetched.append(digest)
        return self.blobs[digest]

    def tags(self, repository: str) -> list[str] | None:
        # Like GHCR, a repository that holds no tag does not exist.
        prefix = f"{repository}:"
        listed = sorted(r.removeprefix(prefix) for r in self.manifests if r.startswith(prefix))
        return listed or None


class Signer:
    """A throwaway minisign key standing in for the plugins key."""

    def __init__(self, directory: Path) -> None:
        directory.mkdir(parents=True, exist_ok=True)
        self.pub = directory / "test.pub"
        self.sec = directory / "test.sec"
        subprocess.run(
            ["minisign", "-G", "-W", "-p", str(self.pub), "-s", str(self.sec)],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=True,
        )
        self.key = pi.publisher_key(self.pub)

    def sign(self, statement: bytes, scratch: Path) -> bytes:
        (scratch / "s.json").write_bytes(statement)
        subprocess.run(
            ["minisign", "-S", "-H", "-W", "-s", str(self.sec), "-m", str(scratch / "s.json")]
            + ["-x", str(scratch / "s.sig")],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=True,
        )
        return (scratch / "s.sig").read_bytes()


def _entry(name: str, version: str, key, **fields: object):
    values = {
        "id": name,
        "name": name,
        "description": f"The {name} plugin.",
        "version": version,
        "kind": "data",
        "slopvac_api": 1,
        "source": f"oci://ghcr.io/slopvac/plugins/{name}",
        "key": key,
        **fields,
    }
    return pi.Entry(**values)


def _publish(
    registry: Registry,
    signer: Signer,
    scratch: Path,
    entries: list,
    version: str,
    not_before: str = "2026-12-01T00:00:00Z",
) -> str:
    """Put a signed index under ``latest``, as an earlier run would have."""
    document = pi.render_document(entries)
    statement = pi.statement_bytes(document, version, not_before, signer.key.key_id)
    minisig = signer.sign(statement, scratch)
    manifest = json.dumps(pi.manifest_for(document, statement, minisig, version)).encode()
    for data in (document, statement, minisig):
        registry.blobs[_digest(data)] = data
    registry.manifests[LATEST] = manifest
    return _digest(manifest)


def _release(registry: Registry, name: str, version: str):
    return pi.Release(name, version, registry.tag(name, version))


def _run(
    tmp_path: Path,
    registry: Registry,
    release,
    *,
    run_number: int = 10,
    pubkey: Path = PLUGINS_PUB,
    first: bool = False,
    not_before: str = NOT_BEFORE,
):
    snapshot = tmp_path / "snapshot"
    pi.fetch(
        registry,
        tmp_path,
        snapshot,
        release,
        run_number,
        not_before,
        first_publication=first,
        pubkey=pubkey,
    )
    return pi.build(tmp_path, snapshot, pubkey=pubkey), snapshot


def _listed(built) -> dict[str, str]:
    return {e["id"]: e["version"] for e in json.loads(built.document)["plugins"]}


# --- The document.


def test_two_plugins_give_the_index_in_the_contract_format(tmp_path: Path) -> None:
    _plugin(tmp_path, "beta", "0.3.1-rc.1", kind="code", slopvac_api=2, description="Bé.")
    _plugin(tmp_path, "alpha", "1.2.0", description='A "quoted" line.')
    registry = Registry()
    registry.tag("beta", "0.3.1-rc.1")
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    # Written by hand from plugin-index.md, section 1, and keys/slopvac-plugins.pub.
    raw = base64.b64decode(PLUGINS_PUB.read_text(encoding="utf-8").splitlines()[1])
    key = (
        '      "publisher_key": {\n'
        '        "key_id": "089DF22CF142CD2B",\n'
        f'        "fingerprint": "{hashlib.sha256(raw).hexdigest()}"\n'
        "      }\n"
    )
    expected = (
        '{\n  "schema_version": 3,\n  "plugins": [\n'
        '    {\n      "id": "alpha",\n      "namespace": "slopvac",\n      "name": "alpha",\n'
        '      "description": "A \\"quoted\\" line.",\n      "version": "1.2.0",\n'
        '      "kind": "data",\n      "slopvac_api": 1,\n'
        '      "source": "oci://ghcr.io/slopvac/plugins/alpha",\n' + key + "    },\n"
        '    {\n      "id": "beta",\n      "namespace": "slopvac",\n      "name": "beta",\n'
        '      "description": "Bé.",\n      "version": "0.3.1-rc.1",\n'
        '      "kind": "code",\n      "slopvac_api": 2,\n'
        '      "source": "oci://ghcr.io/slopvac/plugins/beta",\n' + key + "    }\n"
        "  ]\n}\n"
    )
    assert built.document.decode("utf-8") == expected


def test_the_same_input_gives_the_same_bytes(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    _plugin(tmp_path, "beta", "2.0.0")
    registry = Registry()
    registry.tag("beta", "2.0.0")
    first, snapshot = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    again = pi.build(tmp_path, snapshot)
    assert (again.document, again.statement) == (first.document, first.statement)


def test_the_statement_binds_the_document_and_the_start_time(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    statement = json.loads(built.statement)
    assert statement == {
        "schema_version": 1,
        "id": "plugin-index",
        "namespace": "slopvac",
        "version": "1.0.10",
        "artifactType": "application/vnd.slopvac.plugin-index.v1",
        "config": _digest(b"{}"),
        "layers": [
            {
                "digest": _digest(built.document),
                "size": len(built.document),
                "mediaType": "application/vnd.slopvac.plugin-index.v1+json",
            }
        ],
        "keyId": "089DF22CF142CD2B",
        "notBefore": NOT_BEFORE,
    }
    assert built.statement == json.dumps(statement, sort_keys=True, separators=(",", ":")).encode()


def test_the_golden_fixture_is_what_the_producer_writes() -> None:
    # crates/slopvac-plugins/tests/it/index_publish.rs reads these files back through the
    # Rust reader and verifier.
    built = pi.build(FIXTURE / "tree", FIXTURE / "snapshot")
    assert built.document == (FIXTURE / "plugin-index.json").read_bytes()
    assert built.statement == (FIXTURE / "statement.json").read_bytes()
    manifest = pi.manifest_for(
        built.document, built.statement, b"placeholder signature\n", built.version
    )
    assert json.loads((FIXTURE / "manifest.json").read_bytes()) == manifest


# --- Refusals.


def test_a_manifest_whose_id_is_not_its_directory_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    _plugin(tmp_path, "beta", "1.0.0", id="gamma")
    registry = Registry()
    with pytest.raises(pi.IndexError_, match="id 'gamma' does not match the directory 'beta'"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)


@pytest.mark.parametrize(
    ("fields", "message"),
    [
        pytest.param({"description": None}, "description is missing", id="no-description"),
        pytest.param({"kind": "theme"}, "is not data or code", id="kind"),
        pytest.param({"slopvac_api": True}, "is not a whole number", id="api-bool"),
        pytest.param({"version": "1.2"}, "is not a semantic version", id="version"),
    ],
)
def test_a_manifest_the_index_cannot_list_is_refused(
    tmp_path: Path, fields: dict, message: str
) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    fields = dict(fields)
    _plugin(tmp_path, "beta", fields.pop("version", "1.0.0"), **fields)
    registry = Registry()
    with pytest.raises(pi.IndexError_, match=message):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)


def test_a_listed_version_without_a_registry_tag_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    _plugin(tmp_path, "beta", "2.0.0")
    registry = Registry()
    with pytest.raises(pi.IndexError_, match="has no ghcr.io/slopvac/plugins/beta:2.0.0"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)


def test_a_snapshot_without_a_listed_digest_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    _plugin(tmp_path, "beta", "2.0.0")
    registry = Registry()
    registry.tag("beta", "2.0.0")
    _, snapshot = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    (snapshot / "plugins" / "beta@2.0.0.json").unlink()
    with pytest.raises(pi.IndexError_, match="no digest for beta 2.0.0"):
        pi.build(tmp_path, snapshot)


def test_a_push_digest_the_tag_does_not_name_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    registry.tag("alpha", "1.2.0")
    release = pi.Release("alpha", "1.2.0", "sha256:" + "0" * 64)
    with pytest.raises(pi.IndexError_, match="but the push job reported"):
        _run(tmp_path, registry, release, first=True)


def test_a_missing_push_digest_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    registry.tag("alpha", "1.2.0")
    with pytest.raises(pi.IndexError_, match="reported no digest for alpha"):
        _run(tmp_path, registry, pi.Release("alpha", "1.2.0", ""), first=True)


def test_a_release_the_checkout_does_not_hold_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    with pytest.raises(pi.IndexError_, match="but the checkout has 1.2.0"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.3.0"), first=True)


def test_a_served_manifest_of_another_plugin_is_refused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    _plugin(tmp_path, "beta", "2.0.0")
    registry = Registry()
    registry.manifests["ghcr.io/slopvac/plugins/beta:2.0.0"] = _served("alpha", "1.2.0")
    with pytest.raises(pi.IndexError_, match="beta:2.0.0 is not that plugin's artifact"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)


# --- The first publication.


def test_no_published_index_is_refused_without_the_opt_in(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    with pytest.raises(
        pi.IndexError_, match="run the workflow by hand with first_index_publication"
    ):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"))


def test_the_first_publication_starts_from_an_empty_index(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, snapshot = _run(
        tmp_path, registry, _release(registry, "alpha", "1.2.0"), run_number=4, first=True
    )
    assert _listed(built) == {"alpha": "1.2.0"}
    assert built.version == "1.0.4"
    assert json.loads((snapshot / "inputs.json").read_bytes())["published"] is None


# --- Order: runs for different tags reach the index job in any order.


@pytest.fixture
def signer(tmp_path: Path) -> Signer:
    if shutil.which("minisign") is None:
        pytest.skip("needs minisign")
    return Signer(tmp_path / "keys")


@NEEDS_MINISIGN
def test_an_older_run_keeps_a_newer_release_of_another_plugin(
    tmp_path: Path, signer: Signer
) -> None:
    # Run 10 released alpha 1.1.0 from a commit that still has beta 1.0.0. Run 11, for
    # beta 2.0.0, published first.
    _plugin(tmp_path, "alpha", "1.1.0")
    _plugin(tmp_path, "beta", "1.0.0")
    registry = Registry()
    registry.tag("alpha", "1.0.0")
    registry.tag("beta", "2.0.0")
    newer_beta = _entry("beta", "2.0.0", signer.key, description="Beta, newer.", kind="code")
    _publish(
        registry, signer, tmp_path, [_entry("alpha", "1.0.0", signer.key), newer_beta], "1.0.11"
    )
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert _listed(built) == {"alpha": "1.1.0", "beta": "2.0.0"}
    beta = json.loads(built.document)["plugins"][1]
    assert (beta["description"], beta["kind"]) == ("Beta, newer.", "code")
    # Run 10 publishes above run 11's index, so readers do not see a rollback.
    assert built.version == "1.0.12"


@NEEDS_MINISIGN
def test_a_newer_commit_version_of_another_plugin_wins(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    _plugin(tmp_path, "beta", "3.0.0")
    registry = Registry()
    registry.tag("beta", "3.0.0")
    _publish(registry, signer, tmp_path, [_entry("beta", "2.0.0", signer.key)], "1.0.3")
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert _listed(built) == {"alpha": "1.1.0", "beta": "3.0.0"}
    assert built.version == "1.0.10"


@NEEDS_MINISIGN
def test_a_plugin_only_the_published_index_lists_stays_listed(
    tmp_path: Path, signer: Signer
) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    registry.tag("gamma", "0.1.0")
    _publish(registry, signer, tmp_path, [_entry("gamma", "0.1.0", signer.key)], "1.0.3")
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert _listed(built) == {"alpha": "1.1.0", "gamma": "0.1.0"}


@NEEDS_MINISIGN
def test_a_release_below_the_published_version_is_refused(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    registry.tag("alpha", "1.2.0")
    _publish(registry, signer, tmp_path, [_entry("alpha", "1.2.0", signer.key)], "1.0.11")
    with pytest.raises(pi.IndexError_, match="lists alpha 1.2.0, above this release's 1.1.0"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


@NEEDS_MINISIGN
def test_a_prerelease_sorts_below_its_release(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.2.0-rc.1")
    registry = Registry()
    registry.tag("alpha", "1.2.0")
    _publish(registry, signer, tmp_path, [_entry("alpha", "1.2.0", signer.key)], "1.0.11")
    with pytest.raises(pi.IndexError_, match="above this release's 1.2.0-rc.1"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.2.0-rc.1"), pubkey=signer.pub)


@NEEDS_MINISIGN
def test_a_start_time_before_the_published_index_is_refused(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.3", not_before="2026-12-06T00:00:00Z")
    with pytest.raises(pi.IndexError_, match="readers would refuse it as a rollback"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


@NEEDS_MINISIGN
def test_a_published_index_another_key_signed_is_refused(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    other = Signer(tmp_path / "other")
    _publish(registry, other, tmp_path, [], "1.0.3")
    with pytest.raises(pi.SigningError):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


@NEEDS_MINISIGN
def test_a_published_entry_with_another_source_is_refused(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    moved = _entry("beta", "1.0.0", signer.key, source="oci://ghcr.io/evil/beta")
    _publish(registry, signer, tmp_path, [moved], "1.0.3")
    with pytest.raises(
        pi.IndexError_, match="the source is not oci://ghcr.io/slopvac/plugins/beta"
    ):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


# --- Compare and swap in the push job.


@NEEDS_MINISIGN
def test_a_stale_read_is_refused_at_push(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    built, snapshot = _run(
        tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub
    )
    pi.check_current(registry, snapshot, built.document)
    # Another run publishes between this run's read and its push.
    _publish(registry, signer, tmp_path, [_entry("beta", "1.0.0", signer.key)], "1.0.12")
    with pytest.raises(pi.IndexError_, match="Re-run all jobs of this run"):
        pi.check_current(registry, snapshot, built.document)


def test_a_first_publication_is_refused_at_push_once_an_index_exists(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, snapshot = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    registry.manifests[LATEST] = b"{}"
    with pytest.raises(pi.IndexError_, match="another run published the index"):
        pi.check_current(registry, snapshot, built.document)


def test_a_listed_tag_that_moved_is_refused_at_push(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, snapshot = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    registry.manifests["ghcr.io/slopvac/plugins/alpha:1.2.0"] = _served("alpha", "1.2.0") + b" "
    with pytest.raises(pi.IndexError_, match="alpha:1.2.0 changed after this run read it"):
        pi.check_current(registry, snapshot, built.document)


# --- What the registry serves after the push.


def _pushed(tmp_path: Path):
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    minisig = b"untrusted comment: test\nRUQ=\n"
    manifest = pi.manifest_for(built.document, built.statement, minisig, built.version)
    # oras adds its own annotations; they are not signed and do not matter.
    manifest["annotations"]["org.opencontainers.image.created"] = "2026-12-05T10:00:01Z"
    return built, minisig, manifest


def test_check_pushed_accepts_the_signed_index(tmp_path: Path) -> None:
    built, minisig, manifest = _pushed(tmp_path)
    served = json.dumps(manifest).encode()
    digest = pi.check_pushed(built.document, built.statement, minisig, served, built.version)
    assert digest == _digest(served)


@pytest.mark.parametrize(
    "change",
    [
        pytest.param(lambda m: m["layers"].pop(), id="no-signature"),
        pytest.param(lambda m: m["layers"].reverse(), id="layer-order"),
        pytest.param(lambda m: m.update(artifactType="application/x"), id="artifact-type"),
        pytest.param(lambda m: m["annotations"].pop("dev.slopvac.version"), id="annotation"),
        pytest.param(lambda m: m["config"].update(size=3), id="config"),
    ],
)
def test_check_pushed_refuses_another_manifest(tmp_path: Path, change) -> None:
    built, minisig, manifest = _pushed(tmp_path)
    change(manifest)
    with pytest.raises(pi.IndexError_):
        pi.check_pushed(
            built.document, built.statement, minisig, json.dumps(manifest).encode(), built.version
        )


def test_the_cli_escapes_registry_text_in_its_error(tmp_path: Path, monkeypatch, capsys) -> None:
    def refuse(*_args, **_kwargs):
        raise pi.IndexError_("bad\n::error::forged")

    monkeypatch.setattr(pi, "build", refuse)
    assert pi.main(["build", "--snapshot", str(tmp_path), "--out", str(tmp_path)]) == 1
    assert capsys.readouterr().err == "error: bad%0A%3A%3Aerror%3A%3Aforged\n"


# --- The registry's replies are capped and escaped (plugin-index.md, sections 2 and 4).

FAKE_ORAS = ROOT / "tests" / "fake_oras.py"
# The caps of main's reader: MAX_INDEX_BYTES in index/model.rs, and MAX_STATEMENT_BYTES and
# MAX_MINISIG_BYTES in sign.rs.
LAYER_CAPS = [
    ("application/vnd.slopvac.plugin-index.v1+json", 32 * 1024 * 1024),
    ("application/vnd.slopvac.signature.statement.v1+json", 64 * 1024),
    ("application/vnd.slopvac.signature.minisig.v1", 4 * 1024),
]


def _fake_oras(tmp_path: Path, monkeypatch, **env: str) -> Path:
    wrapper = tmp_path / "bin" / "oras"
    wrapper.parent.mkdir()
    wrapper.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{FAKE_ORAS}" "$@"\n', encoding="utf-8")
    wrapper.chmod(0o755)
    monkeypatch.setenv("ORAS", str(wrapper))
    monkeypatch.setenv("FAKE_REGISTRY", str(tmp_path / "registry"))
    for key, value in env.items():
        monkeypatch.setenv(key, value)
    return tmp_path / "registry"


def _resize_latest(registry: Registry, media: str, size: object) -> None:
    manifest = json.loads(registry.manifests[LATEST])
    for layer in manifest["layers"]:
        if layer["mediaType"] == media:
            layer["size"] = size
    registry.manifests[LATEST] = json.dumps(manifest).encode()


@NEEDS_MINISIGN
@pytest.mark.parametrize(("media", "cap"), LAYER_CAPS)
def test_a_published_layer_over_the_reader_cap_is_refused_before_any_fetch(
    tmp_path: Path, signer: Signer, media: str, cap: int
) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    _resize_latest(registry, media, cap + 1)
    with pytest.raises(pi.IndexError_, match=f"declares {cap + 1} bytes, over the reader's cap"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert registry.fetched == []


@NEEDS_MINISIGN
@pytest.mark.parametrize("size", [None, True, "12", -1])
def test_a_published_layer_without_a_size_is_refused_before_any_fetch(
    tmp_path: Path, signer: Signer, size: object
) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    _resize_latest(registry, LAYER_CAPS[1][0], size)
    with pytest.raises(pi.IndexError_, match="names no valid size"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert registry.fetched == []


def test_a_blob_longer_than_its_descriptor_is_refused_while_streaming(
    tmp_path: Path, monkeypatch
) -> None:
    # The fake writes without end: only a check while reading can stop it.
    _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_ENDLESS="1")
    with pytest.raises(pi.IndexError_, match="is larger than its declared 10 bytes"):
        pi.Oras().blob("ghcr.io/slopvac/plugin-index", "sha256:" + "0" * 64, 10)


def test_a_manifest_over_the_reader_cap_is_refused_while_streaming(
    tmp_path: Path, monkeypatch
) -> None:
    _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_ENDLESS="1")
    with pytest.raises(pi.IndexError_, match=f"the manifest of {LATEST} is over 4194304 bytes"):
        pi.Oras().manifest(LATEST)


def test_the_oras_helper_escapes_what_oras_prints_and_keeps_its_exit_status(
    tmp_path: Path, monkeypatch, capsys
) -> None:
    _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_STDERR="denied\n::error::forged\r\n%0A\n")
    assert pi.main(["oras", "--", "tag", "ghcr.io/slopvac/plugin-index@sha256:0", "latest"]) == 3
    assert capsys.readouterr().err == "denied\n%3A%3Aerror%3A%3Aforged\n%250A\n"


def test_the_oras_helper_escapes_its_output_unless_it_goes_to_a_file(
    tmp_path: Path, monkeypatch, capsys
) -> None:
    store = _fake_oras(tmp_path, monkeypatch)
    manifest = b'{"note": "x\\n"}\n::error::forged\n'
    FakeStore(store).put("ghcr.io/slopvac/plugin-index:1.0.12", manifest)
    fetch = ["manifest", "fetch", "ghcr.io/slopvac/plugin-index:1.0.12"]
    assert pi.main(["oras", "--", *fetch]) == 0
    assert capsys.readouterr().out == '{"note": "x\\\\n"}\n%3A%3Aerror%3A%3Aforged\n'
    out = tmp_path / "served.json"
    assert pi.main(["oras", "--output", str(out), "--", *fetch]) == 0
    assert out.read_bytes() == manifest
    assert capsys.readouterr() == ("", "")


# --- The version passes every version tag, and no run replaces one (plugin-index.md, 5.1).

INDEX = "ghcr.io/slopvac/plugin-index"


@NEEDS_MINISIGN
def test_an_orphan_version_tag_moves_the_version_past_it(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    # A run pushed 1.0.12 and stopped before it moved latest.
    registry.manifests[f"{INDEX}:1.0.12"] = b'{"orphan": true}'
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert built.version == "1.0.13"


@NEEDS_MINISIGN
def test_tags_that_are_not_index_versions_are_ignored(tmp_path: Path, signer: Signer) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    ignored = [
        "1.0.40-rc.1",
        "v1.0.50",
        "1.0.060",
        "2.0.70",
        "1.1.80",
        "1.0.1000000000",
    ]
    for tag in [*ignored, "sha256-" + "a" * 64, "1.0.5"]:
        registry.manifests[f"{INDEX}:{tag}"] = b"{}"
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)
    assert built.version == "1.0.12"


@NEEDS_MINISIGN
def test_a_tag_listing_that_fails_is_refused(tmp_path: Path, signer: Signer) -> None:
    class Unlisted(Registry):
        def tags(self, repository: str) -> list[str]:
            raise pi.IndexError_(f"could not list the tags of {repository}")

    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Unlisted()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    with pytest.raises(pi.IndexError_, match="could not list the tags"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


def test_a_first_publication_passes_an_orphan_version_tag(tmp_path: Path) -> None:
    # The first push wrote 1.0.12 and stopped before latest existed; the rerun is run 12.
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    registry.manifests[f"{INDEX}:1.0.12"] = b'{"orphan": true}'
    built, snapshot = _run(
        tmp_path, registry, _release(registry, "alpha", "1.2.0"), run_number=12, first=True
    )
    assert built.version == "1.0.13"
    assert json.loads((snapshot / "inputs.json").read_bytes())["highest_tag"] == 12


def test_an_unknown_repository_under_a_published_index_is_refused(
    tmp_path: Path, signer: Signer
) -> None:
    class Unknown(Registry):
        def tags(self, repository: str) -> list[str] | None:
            return None

    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Unknown()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    with pytest.raises(pi.IndexError_, match="says that it has no repository"):
        _run(tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub)


def _fake_release(store: FakeStore, name: str, version: str):
    data = _served(name, version)
    return pi.Release(name, version, store.put(f"ghcr.io/slopvac/plugins/{name}:{version}", data))


UNAUTHORIZED = "Error response from registry: unauthorized: authentication required\n"


@pytest.mark.parametrize(
    "stderr",
    [
        UNAUTHORIZED,
        f"{UNAUTHORIZED}{FAKE_NAME_UNKNOWN}\n",
        f"{FAKE_NAME_UNKNOWN}\n{UNAUTHORIZED}",
        f"{FAKE_NAME_UNKNOWN}; denied: requested access to the resource is denied\n",
        "Error response from registry: name unknown: repository ghcr.io/x not known\n",
    ],
)
def test_a_first_listing_that_is_not_a_clear_name_unknown_is_refused(
    tmp_path: Path, monkeypatch, stderr: str
) -> None:
    # GHCR can answer with an auth error for a repository that exists: the opt-in is not
    # enough, only the registry's own "name unknown" makes the repository empty.
    store = FakeStore(_fake_oras(tmp_path, monkeypatch, FAKE_ORAS_TAGS_STDERR=stderr))
    _plugin(tmp_path, "alpha", "1.2.0")
    release = _fake_release(store, "alpha", "1.2.0")
    with pytest.raises(pi.IndexError_) as refused:
        _run(tmp_path, pi.Oras(), release, run_number=12, first=True)
    assert str(refused.value) == pi.TAGS_UNLISTED.format(repository=INDEX)


def test_oras_reports_a_repository_the_registry_does_not_know(tmp_path: Path, monkeypatch) -> None:
    _fake_oras(tmp_path, monkeypatch)
    assert pi.Oras().tags(INDEX) is None


@NEEDS_MINISIGN
def test_a_rerun_of_the_first_publication_publishes_past_its_orphan_tag(
    tmp_path: Path, signer: Signer, monkeypatch
) -> None:
    store = _fake_oras(tmp_path, monkeypatch)
    fake = FakeStore(store)
    orphan = fake.put(f"{INDEX}:1.0.12", b'{"orphan": true}')
    _plugin(tmp_path, "alpha", "1.2.0")
    release = _fake_release(fake, "alpha", "1.2.0")
    built, snapshot = _run(tmp_path, pi.Oras(), release, run_number=12, first=True)
    assert built.version == "1.0.13"
    assert _index_push(_stage(tmp_path / "run", snapshot, built, signer), "1.0.13") is None
    tags = json.loads((store / "tags.json").read_text())
    assert tags[f"{INDEX}:1.0.12"] == orphan
    assert tags[LATEST] == tags[f"{INDEX}:1.0.13"]


def test_oras_lists_the_tags_of_one_repository(tmp_path: Path, monkeypatch) -> None:
    store = FakeStore(_fake_oras(tmp_path, monkeypatch))
    for reference in (
        f"{INDEX}:latest",
        f"{INDEX}:1.0.12",
        "ghcr.io/slopvac/plugins/a:1.0.99",
    ):
        store.put(reference, b"{}")
    assert sorted(pi.Oras().tags(INDEX)) == ["1.0.12", "latest"]


def test_a_tag_listing_over_the_bound_is_refused(tmp_path: Path, monkeypatch) -> None:
    store = FakeStore(_fake_oras(tmp_path, monkeypatch))
    monkeypatch.setattr(pi, "MAX_TAGS", 2)
    for patch in range(3):
        store.put(f"{INDEX}:1.0.{patch}", b"{}")
    with pytest.raises(pi.IndexError_, match="more than 2 tags"):
        pi.Oras().tags(INDEX)


def test_an_endless_tag_listing_is_refused_while_streaming(tmp_path: Path, monkeypatch) -> None:
    _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_ENDLESS="1")
    with pytest.raises(pi.IndexError_, match="more than 10000 tags"):
        pi.Oras().tags(INDEX)


def test_a_tag_listing_oras_fails_is_refused(tmp_path: Path, monkeypatch, capsys) -> None:
    _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_STDERR="Error: page 2: 500\n::error::x\n")
    with pytest.raises(pi.IndexError_) as refused:
        pi.Oras().tags(INDEX)
    assert str(refused.value) == pi.TAGS_UNLISTED.format(repository=INDEX)
    # What oras said reaches the log escaped, apart from the fixed refusal.
    assert "Error: page 2: 500%0A%3A%3Aerror%3A%3Ax" in capsys.readouterr().err


def _gone(pid: int) -> bool:
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        time.sleep(0.02)
    return False


def test_a_tag_listing_that_follows_pages_forever_is_stopped_at_the_time_limit(
    tmp_path: Path, monkeypatch
) -> None:
    # oras follows Link headers with no page limit: empty pages never reach a byte cap.
    store = _fake_oras(tmp_path, monkeypatch, FAKE_ORAS_TAGS_FOREVER="1")
    # Long enough for the fake to start its child under load, far below the 120 s.
    monkeypatch.setattr(pi, "TAGS_TIMEOUT_SECONDS", 2.0, raising=False)
    outcome: list[BaseException | object] = []

    def listing() -> None:
        try:
            outcome.append(pi.Oras().tags(INDEX))
        except BaseException as err:
            outcome.append(err)

    worker = threading.Thread(target=listing, daemon=True)
    worker.start()
    worker.join(15)
    pids = [int(p) for p in (store / "pids").read_text().split()]
    try:
        assert not worker.is_alive(), "the listing ran past the time limit"
        assert isinstance(outcome[0], pi.IndexError_)
        assert str(outcome[0]) == pi.TAGS_LATE.format(repository=INDEX)
        assert all(_gone(pid) for pid in pids), "oras or its child outlived the refusal"
    finally:
        for pid in pids:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)


def _index_files(built, minisig: bytes = b"untrusted comment: test\nRUQ=\n"):
    return built.document, built.statement, minisig


def test_a_version_tag_that_names_another_index_is_refused_at_push(
    tmp_path: Path,
) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    registry.manifests[f"{INDEX}:{built.version}"] = b'{"another": "index"}'
    with pytest.raises(pi.IndexError_, match=r"plugin-index:1\.0\.10 already names another index"):
        pi.version_tagged(registry, *_index_files(built))


def test_a_version_tag_that_holds_this_index_is_reused(tmp_path: Path) -> None:
    _plugin(tmp_path, "alpha", "1.2.0")
    registry = Registry()
    built, _ = _run(tmp_path, registry, _release(registry, "alpha", "1.2.0"), first=True)
    document, statement, minisig = _index_files(built)
    assert pi.version_tagged(registry, document, statement, minisig) is False
    manifest = pi.manifest_for(document, statement, minisig, built.version)
    manifest["annotations"]["org.opencontainers.image.created"] = "2026-12-05T10:00:01Z"
    registry.manifests[f"{INDEX}:{built.version}"] = json.dumps(manifest).encode()
    assert pi.version_tagged(registry, document, statement, minisig) is True


# --- The registry steps of index-push, run with bash against the fake oras.

WORKFLOW = ROOT / ".github" / "workflows" / "plugin-release.yml"
PUSH_STEPS = (
    "Require the registry that the build read",
    "Push the index under its version",
    "Check what the registry serves",
    "Move latest to the pushed index",
)


def _stage(temp: Path, snapshot: Path, built, signer: Signer) -> Path:
    """The files index-push downloads: the snapshot, the layout and the signature."""
    shutil.copytree(snapshot, temp / "index" / "snapshot")
    layout = temp / "index" / "layout"
    layout.mkdir(parents=True)
    (layout / pi.DOCUMENT).write_bytes(built.document)
    (layout / pi.STATEMENT).write_bytes(built.statement)
    scratch = temp / "scratch"
    scratch.mkdir()
    (layout / pi.SIGNATURE).write_bytes(signer.sign(built.statement, scratch))
    return temp


def _index_push(temp: Path, version: str) -> str | None:
    """Run the registry steps of index-push in order; the name of the step that failed."""
    job = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]["index-push"]
    assert set(PUSH_STEPS) <= {s.get("name") for s in job["steps"]}
    context: dict[str, object] = {
        "needs.index-build.outputs.version": version,
        "runner.temp": str(temp),
    }
    job_env = {k: render(str(v), context) for k, v in job["env"].items()}
    for step in job["steps"]:
        if step.get("name") not in PUSH_STEPS:
            continue
        if "if" in step and not evaluate(str(step["if"]), context):
            continue
        output = temp / "output"
        output.write_text("", encoding="utf-8")
        env = {
            "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
            "ORAS": os.environ["ORAS"],
            "FAKE_REGISTRY": os.environ["FAKE_REGISTRY"],
            "GITHUB_WORKSPACE": str(ROOT),
            "GITHUB_OUTPUT": str(output),
            "RUNNER_TEMP": str(temp),
            **job_env,
            **{k: render(str(v), context) for k, v in step.get("env", {}).items()},
        }
        cwd = render(str(step.get("working-directory", ROOT)), context)
        done = subprocess.run(
            ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", step["run"]],
            cwd=cwd,
            env=env,
            capture_output=True,
            check=False,
        )
        if done.returncode != 0:
            return str(step["name"])
        for line in output.read_text(encoding="utf-8").splitlines():
            key, value = line.split("=", 1)
            context[f"steps.{step.get('id')}.outputs.{key}"] = value
    return None


def _registry_state(store: Path) -> tuple[str, str]:
    log = store / "writes.log"
    return (store / "tags.json").read_text(), log.read_text() if log.is_file() else ""


def _mirror(registry: Registry, store: Path) -> None:
    fake = FakeStore(store)
    for reference, manifest in registry.manifests.items():
        fake.put(reference, manifest)


@NEEDS_MINISIGN
def test_a_stale_run_on_the_same_patch_leaves_both_tags(
    tmp_path: Path, signer: Signer, monkeypatch
) -> None:
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    runs = []
    for name, start in (("a", "2026-12-05T10:00:00Z"), ("b", "2026-12-05T10:00:05Z")):
        root = tmp_path / name
        _plugin(root, "alpha", "1.1.0")
        runs.append(
            _run(
                root,
                registry,
                _release(registry, "alpha", "1.1.0"),
                pubkey=signer.pub,
                not_before=start,
            )
        )
    # Both runs read patch 11, so both build 1.0.12.
    assert [built.version for built, _ in runs] == ["1.0.12", "1.0.12"]
    store = _fake_oras(tmp_path, monkeypatch)
    _mirror(registry, store)
    (winner, winner_snapshot), (stale, stale_snapshot) = runs
    assert (
        _index_push(_stage(tmp_path / "run-a", winner_snapshot, winner, signer), "1.0.12") is None
    )
    tags = json.loads((store / "tags.json").read_text())
    assert tags[f"{INDEX}:latest"] == tags[f"{INDEX}:1.0.12"]
    served = json.loads(FakeStore(store).get(f"{INDEX}:1.0.12") or b"{}")
    assert served["annotations"]["org.opencontainers.image.description"] == (
        "The slopvac plugin index. Install a plugin with: slopvac plugins add <name>"
    )
    assert served["annotations"]["org.opencontainers.image.source"] == (
        "https://github.com/slopvac/slopvac"
    )
    before = _registry_state(store)
    temp = _stage(tmp_path / "run-b", stale_snapshot, stale, signer)
    assert _index_push(temp, "1.0.12") == "Require the registry that the build read"
    assert _registry_state(store) == before


@NEEDS_MINISIGN
def test_a_rerun_after_the_push_reuses_the_version_tag(
    tmp_path: Path, signer: Signer, monkeypatch
) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    built, snapshot = _run(
        tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub
    )
    store = _fake_oras(tmp_path, monkeypatch)
    _mirror(registry, store)
    temp = _stage(tmp_path / "run", snapshot, built, signer)
    assert _index_push(temp, built.version) is None
    # The move of latest failed: latest names the old index again, and the job reruns.
    FakeStore(store).put(LATEST, registry.manifests[LATEST])
    pushes = _registry_state(store)[1].count("push ")
    assert _index_push(temp, built.version) is None
    assert _registry_state(store)[1].count("push ") == pushes
    tags = json.loads((store / "tags.json").read_text())
    assert tags[LATEST] == tags[f"{INDEX}:{built.version}"]


@NEEDS_MINISIGN
def test_a_run_after_an_orphan_tag_publishes_past_it(
    tmp_path: Path, signer: Signer, monkeypatch
) -> None:
    _plugin(tmp_path, "alpha", "1.1.0")
    registry = Registry()
    _publish(registry, signer, tmp_path, [], "1.0.11")
    registry.manifests[f"{INDEX}:1.0.12"] = b'{"orphan": true}'
    built, snapshot = _run(
        tmp_path, registry, _release(registry, "alpha", "1.1.0"), pubkey=signer.pub
    )
    assert built.version == "1.0.13"
    store = _fake_oras(tmp_path, monkeypatch)
    _mirror(registry, store)
    orphan = json.loads((store / "tags.json").read_text())[f"{INDEX}:1.0.12"]
    assert _index_push(_stage(tmp_path / "run", snapshot, built, signer), "1.0.13") is None
    tags = json.loads((store / "tags.json").read_text())
    assert tags[f"{INDEX}:1.0.12"] == orphan
    assert tags[LATEST] == tags[f"{INDEX}:1.0.13"]
