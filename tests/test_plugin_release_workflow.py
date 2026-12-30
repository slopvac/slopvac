"""plugin-release.yml, the first-party plugin release workflow: job permissions, the signing
key's scope, the shell steps, and the helper scripts."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "plugin-release.yml"
SCRIPTS = ROOT / "scripts"


def _load(name: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


prov = _load("release_provenance")
helper = _load("plugin_release")

SIGN_JOBS = {"sign-data": "plugins-signing", "sign-code": "plugins-signing-code"}
PUBLISH_JOBS = ("ruleset", *SIGN_JOBS, "push", "index-build", "index-sign", "index-push")
VERIFY = 'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


@pytest.fixture(scope="module")
def jobs(workflow: dict) -> dict:
    return workflow["jobs"]


def _step(job: dict, name: str) -> dict:
    return next(s for s in job["steps"] if s.get("name") == name)


def _text(node: object) -> str:
    return json.dumps(node)


def test_each_job_holds_only_its_own_permissions(workflow: dict, jobs: dict) -> None:
    assert workflow["permissions"] == {}
    for job_id, job in jobs.items():
        want = {"contents": "read"}
        if job_id in ("push", "index-push"):
            want = {"contents": "read", "packages": "write"}
        if job_id == "index-build":
            want = {"contents": "read", "packages": "read"}
        assert job["permissions"] == want, job_id


def test_only_the_sign_step_reads_the_plugins_key(jobs: dict) -> None:
    for job_id, job in jobs.items():
        readers = [s.get("name") for s in job["steps"] if "MINISIGN" in _text(s)]
        if job_id in (*SIGN_JOBS, "index-sign"):
            name = "Sign the index statement" if job_id == "index-sign" else "Sign the statement"
            assert readers == [name], job_id
            step = _step(job, name)
            assert step["env"] == {
                "MINISIGN_PLUGINS_SECRET_KEY": "${{ secrets.MINISIGN_PLUGINS_SECRET_KEY }}"
            }
            assert "MINISIGN" not in _text({k: v for k, v in job.items() if k != "steps"})
        else:
            assert readers == [], job_id


def _names(job: dict) -> list[str | None]:
    return [s.get("name") for s in job["steps"]]


def _assert_in_order(job: dict, order: list[str]) -> None:
    names = _names(job)
    assert [names.index(n) for n in order] == sorted(names.index(n) for n in order)


@pytest.mark.parametrize("job_id", SIGN_JOBS)
def test_signing_compares_a_rebuilt_statement_before_it_signs(jobs: dict, job_id: str) -> None:
    job = jobs[job_id]
    _assert_in_order(
        job,
        [
            "Rebuild the plugin layout",
            "Download the built layout",
            "Require the same statement as the build",
            "Sign the statement",
        ],
    )
    compare = _step(job, "Require the same statement as the build")["run"]
    assert compare.startswith("cmp -- ") and "statement.json" in compare


def test_the_index_sign_job_rebuilds_and_compares_before_it_signs(jobs: dict) -> None:
    job = jobs["index-sign"]
    _assert_in_order(
        job,
        [
            "Download the built index",
            "Rebuild the index",
            "Require the same index as the build",
            "Sign the index statement",
        ],
    )
    compare = _step(job, "Require the same index as the build")["run"]
    assert compare.count("cmp -- ") == 2
    assert "plugin-index.json" in compare and "statement.json" in compare


def test_the_tag_must_still_point_at_the_commit_right_before_publish(jobs: dict) -> None:
    push = jobs["push"]
    names = _names(push)
    verify = _step(push, "Require the tag to still point at the built commit")
    assert verify["env"] == {
        "TAG": "${{ inputs.tag || github.ref_name }}",
        "SHA": "${{ github.sha }}",
    }
    assert verify["run"] == VERIFY
    assert names.index(verify["name"]) == names.index("Publish") - 1


def test_every_job_checks_out_the_run_commit(jobs: dict) -> None:
    # A dispatch starts on the tag, so the run's commit is the tag's commit. No job checks
    # out a ref that the dispatch input or a job chose.
    for job_id, job in jobs.items():
        (checkout,) = [
            s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/checkout@")
        ]
        assert checkout["with"]["ref"] == "${{ github.sha }}", job_id


def test_a_dry_run_neither_signs_nor_pushes(jobs: dict) -> None:
    for job_id in PUBLISH_JOBS:
        assert "needs.route.outputs.publish == 'true'" in jobs[job_id]["if"], job_id


# --- The route and mode steps, run with bash against a fixture checkout.


def _checkout(tmp_path: Path) -> Path:
    (tmp_path / "scripts").mkdir()
    for script in ("release_provenance.py", "workflow_escape.py"):
        shutil.copy(SCRIPTS / script, tmp_path / "scripts")
    return tmp_path


def _plugin(root: Path, name: str, plugin_id: str, version: str, kind: str = "data") -> None:
    directory = root / "plugins" / name
    directory.mkdir(parents=True)
    (directory / "slopvac-plugin.toml").write_text(
        f'schema_version = 3\nid = "{plugin_id}"\nversion = "{version}"\n'
        f'slopvac_api = 1\nkind = "{kind}"\n',
        encoding="utf-8",
    )


def _run_step(root: Path, script: str, env: dict[str, str]) -> subprocess.CompletedProcess:
    output = root / "out"
    output.write_text("", encoding="utf-8")
    return subprocess.run(
        ["bash", "-c", script],
        cwd=root,
        env={
            **env,
            "GITHUB_OUTPUT": str(output),
            # The runner's python3 is newer; use the interpreter running the tests.
            "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
        },
        capture_output=True,
        text=True,
        check=False,
    )


def _route(tmp_path: Path, jobs: dict, tag: str) -> subprocess.CompletedProcess:
    script = _step(jobs["route"], "Resolve the plugin")["run"]
    return _run_step(tmp_path, script, {"TAG": tag})


def test_a_tag_that_names_the_manifest_routes_to_the_data_environment(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    _plugin(root, "terms", "terms", "1.2.0")
    done = _route(root, jobs, "plugin-terms-v1.2.0")
    assert done.returncode == 0, done.stderr
    assert (root / "out").read_text(encoding="utf-8") == (
        "name=terms\nversion=1.2.0\nkind=data\nenvironment=plugins-signing\nslopvac_api=1\n"
    )


def test_a_code_plugin_routes_to_the_code_environment(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    _plugin(root, "fmt", "fmt", "0.3.1", kind="code")
    done = _route(root, jobs, "plugin-fmt-v0.3.1")
    assert done.returncode == 0, done.stderr
    assert "environment=plugins-signing-code\n" in (root / "out").read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("name", "plugin_id", "version", "tag", "message"),
    [
        ("terms", "terms", "1.2.0", "plugin-terms-v1.3.0", "names 1.3.0, but plugins/terms/slopvac-plugin.toml has '1.2.0'"),
        ("terms", "terms", "1.2.0", "plugin-rules-v1.2.0", "plugins/rules/ is not a directory"),
        ("terms", "words", "1.2.0", "plugin-terms-v1.2.0", "id 'words' does not match the tag name 'terms'"),
        ("terms", "terms", "1.2.0", "plugin-terms-v1.2", "not a plugin tag"),
        ("terms", "terms", "1.2.0", "slopvac-plugin-v1.2.0", "not a plugin tag"),
    ],
)
def test_route_refuses_a_tag_the_checkout_does_not_match(
    tmp_path: Path, jobs: dict, name: str, plugin_id: str, version: str, tag: str, message: str
) -> None:
    root = _checkout(tmp_path)
    _plugin(root, name, plugin_id, version)
    done = _route(root, jobs, tag)
    assert done.returncode == 1
    assert message in done.stderr
    assert (root / "out").read_text(encoding="utf-8") == ""


# A tag input that tries to write a workflow command into the log.
FORGED = "plugin-a-v1.0.0\n::error::forged\n::add-mask::x"


def _log_commands(text: str) -> list[str]:
    return [line for line in text.splitlines() if line.lstrip().startswith(("::", "##["))]


def test_route_escapes_a_rejected_tag_in_its_message(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    done = _route(root, jobs, FORGED)
    assert done.returncode == 1
    assert _log_commands(done.stderr) == []
    assert "plugin-a-v1.0.0%0A%3A%3Aerror%3A%3Aforged" in done.stderr
    assert (root / "out").read_text(encoding="utf-8") == ""


def test_release_provenance_escapes_every_error_it_prints(capsys) -> None:
    assert prov.main(["route-tag", FORGED]) == 1
    err = capsys.readouterr().err
    assert _log_commands(err) == []
    assert err.count("\n") == 1 and "%0A%3A%3Aerror%3A%3Aforged" in err

@pytest.mark.parametrize(
    ("env", "publish"),
    [
        ({"EVENT": "push", "DRY_RUN": "", "INPUT_TAG": "", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "true"),
        ({"EVENT": "workflow_dispatch", "DRY_RUN": "true", "INPUT_TAG": "plugin-a-v1.0.0", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "false"),
        ({"EVENT": "workflow_dispatch", "DRY_RUN": "false", "INPUT_TAG": "plugin-a-v1.0.0", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "true"),
    ],
)
def test_the_mode_step_publishes_only_on_the_tag(tmp_path: Path, jobs: dict, env: dict, publish: str) -> None:
    done = _run_step(tmp_path, _step(jobs["route"], "Decide whether this run may publish")["run"], env)
    assert done.returncode == 0, done.stderr
    assert (tmp_path / "out").read_text(encoding="utf-8") == f"publish={publish}\n"


REFUSAL = (
    "start this workflow on the tag that the tag input names:\n"
    "gh workflow run plugin-release.yml --ref <tag> -f tag=<tag>\n"
)


@pytest.mark.parametrize("dry_run", ["true", "false"])
@pytest.mark.parametrize(
    ("ref_type", "ref_name", "tag"),
    [
        ("branch", "main", "plugin-a-v1.0.0"),
        # A branch named like the tag: the run's commit is the branch's, not the tag's.
        ("branch", "plugin-a-v1.0.0", "plugin-a-v1.0.0"),
        ("tag", "plugin-a-v1.0.0", "plugin-b-v1.0.0"),
        ("branch", FORGED, FORGED),
        ("tag", "plugin-a-v1.0.0", FORGED),
    ],
)
def test_a_dispatch_off_the_tag_is_refused_with_a_fixed_message(
    tmp_path: Path, jobs: dict, dry_run: str, ref_type: str, ref_name: str, tag: str
) -> None:
    env = {"EVENT": "workflow_dispatch", "DRY_RUN": dry_run, "INPUT_TAG": tag, "REF_TYPE": ref_type, "REF_NAME": ref_name}
    done = _run_step(tmp_path, _step(jobs["route"], "Decide whether this run may publish")["run"], env)
    assert done.returncode == 1
    # The message is fixed text, so the input cannot write a workflow command to the log.
    assert done.stderr == REFUSAL
    assert (tmp_path / "out").read_text(encoding="utf-8") == ""


# --- scripts/plugin_release.py


def _release(tag: str, draft: bool = False, pre: bool = False) -> dict:
    return {"tag_name": tag, "draft": draft, "prerelease": pre}


def test_newest_release_takes_the_highest_published_v3() -> None:
    releases = [
        _release("v3.1.0"),
        _release("v3.10.0"),
        _release("v3.11.0", draft=True),
        _release("v3.12.0", pre=True),
        _release("v4.0.0"),
        _release("v2.9.0"),
        _release("rc/v3.13.0-rc.1"),
        _release("slopvac-plugin-v9.0.0"),
    ]
    assert helper.newest_release(releases) == "v3.10.0"


def test_newest_release_reads_every_page() -> None:
    first_page = [_release(f"v2.{n}.0") for n in range(100)]
    second_page = [_release("v3.4.0"), _release("v3.2.0")]
    assert helper.newest_release([first_page, second_page]) == "v3.4.0"
    # The old lookup read only the first page and found no v3 release.
    assert helper.newest_release([first_page]) is None


def test_newest_release_is_none_before_the_first_v3() -> None:
    assert helper.newest_release([_release("v2.9.0"), _release("rc/v3.0.0-rc.1", pre=True)]) is None
    assert helper.newest_release([]) is None
    with pytest.raises(TypeError):
        helper.newest_release({"tag_name": "v3.0.0"})


def test_newest_release_prints_an_empty_tag_when_there_is_none(tmp_path: Path, capsys) -> None:
    releases = tmp_path / "releases.json"
    releases.write_text("[]", encoding="utf-8")
    assert helper.main(["newest-release", str(releases)]) == 0
    assert capsys.readouterr().out == "tag=\n"


@pytest.mark.parametrize(("api", "supported"), [(1, [1]), (1, [1, 2]), (2, [2])])
def test_api_ceiling_accepts_an_api_the_binary_implements(api: int, supported: list) -> None:
    assert helper.api_ceiling({"slopvac_api": api}, {"slopvac_api": supported}) == max(supported)


def test_api_ceiling_refuses_a_manifest_api_that_is_no_integer() -> None:
    with pytest.raises(TypeError, match="is not an integer"):
        helper.api_ceiling({"slopvac_api": "1"}, {"slopvac_api": [1]})


@pytest.mark.parametrize(
    ("manifest", "doc", "message"),
    [
        ({"slopvac_api": 2}, {"slopvac_api": [1]}, "needs slopvac_api 2, but the binary implements at most 1"),
        ({"slopvac_api": 1}, {"slopvac_api": []}, "lists no slopvac_api values"),
        ({"slopvac_api": 1}, {}, "lists no slopvac_api values"),
        ({"slopvac_api": 1}, {"slopvac_api": [True]}, "lists no slopvac_api values"),
    ],
)
def test_api_ceiling_refuses_a_plugin_above_the_binary(manifest: dict, doc: dict, message: str) -> None:
    with pytest.raises(ValueError, match=re.escape(message)):
        helper.api_ceiling(manifest, doc)


DEST = "oci://ghcr.io/slopvac/plugins/terms"


def _digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def _layout(tmp_path: Path) -> tuple[Path, Path, bytes]:
    """A layout as plugins build writes it, its signature and the manifest publish would push."""
    layout = tmp_path / "layout"
    blobs = layout / "blobs" / "sha256"
    blobs.mkdir(parents=True)
    config = b"{}"
    layer = b"layer bytes"
    built = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.slopvac.plugin.data.v1",
        "config": {"mediaType": "application/vnd.oci.empty.v1+json", "digest": _digest(config), "size": 2},
        "layers": [
            {"mediaType": "application/vnd.slopvac.plugin.layer.v1.tar+gzip", "digest": _digest(layer), "size": len(layer)}
        ],
        "annotations": {"dev.slopvac.id": "terms", "dev.slopvac.version": "1.2.0"},
    }
    manifest = json.dumps(built).encode()
    (blobs / _digest(manifest).removeprefix("sha256:")).write_bytes(manifest)
    (layout / "index.json").write_text(
        json.dumps({"schemaVersion": 2, "manifests": [{"digest": _digest(manifest), "size": len(manifest)}]}),
        encoding="utf-8",
    )
    statement = b'{"id":"terms"}'
    (layout / "statement.json").write_bytes(statement)
    signature = tmp_path / "statement.json.minisig"
    signature.write_bytes(b"untrusted comment: x\nsig\n")
    pushed = dict(built)
    pushed["layers"] = [
        *built["layers"],
        {"mediaType": helper.MEDIA_STATEMENT, "digest": _digest(statement), "size": len(statement)},
        {"mediaType": helper.MEDIA_MINISIG, "digest": _digest(signature.read_bytes()), "size": len(signature.read_bytes())},
    ]
    return layout, signature, json.dumps(pushed, separators=(",", ":")).encode()


def _doc(digest: object = ..., *, dest: str = DEST, version: str = "1.2.0", outcome: str = "published") -> str:
    result: dict[str, object] = {"id": "terms", "version": version, "destination": dest, "outcome": outcome}
    if digest is not ...:
        result["digest"] = digest
    return json.dumps({"schema_version": 3, "command": "publish", "result": result, "notices": []})


@pytest.mark.parametrize("outcome", ["published", "unchanged"])
def test_check_pushed_reads_the_digest_of_the_json_document(tmp_path: Path, outcome: str) -> None:
    layout, signature, served = _layout(tmp_path)
    output = _doc(_digest(served), outcome=outcome)
    assert helper.check_pushed(layout, signature, output, served, DEST, "1.2.0") == _digest(served)


def test_check_pushed_refuses_message_text_alone(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    output = f"published {DEST}:1.2.0 as {_digest(served)}\n"
    with pytest.raises(ValueError, match="did not print a JSON document"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_a_tag_that_names_another_digest(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    with pytest.raises(ValueError, match="but plugins publish reported"):
        helper.check_pushed(layout, signature, _doc(f"sha256:{'0' * 64}"), served, DEST, "1.2.0")


@pytest.mark.parametrize(
    ("output", "message"),
    [
        ("", "did not print a JSON document"),
        ("[]", "no result object"),
        (json.dumps({"command": "publish", "error": {"code": "x"}}), "no result object"),
        (_doc(), "missing or malformed digest"),
        (_doc(None), "missing or malformed digest"),
        (_doc(7), "missing or malformed digest"),
        (_doc("sha256:abc"), "missing or malformed digest"),
        (_doc(f"sha256:{'0' * 64}", version="1.2.1"), "not oci://"),
        (_doc(f"sha256:{'0' * 64}", dest="oci://ghcr.io/slopvac/plugins/other"), "not oci://"),
    ],
)
def test_check_pushed_refuses_a_document_without_a_usable_digest(tmp_path: Path, output: str, message: str) -> None:
    layout, signature, served = _layout(tmp_path)
    with pytest.raises(ValueError, match=message):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_other_layers(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    signature.write_bytes(b"another signature\n")
    output = _doc(_digest(served))
    with pytest.raises(ValueError, match="not the build's layers"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_another_artifact_type(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    changed = json.loads(served)
    changed["artifactType"] = "application/vnd.slopvac.plugin.code.v1"
    served = json.dumps(changed).encode()
    output = _doc(_digest(served))
    with pytest.raises(ValueError, match="another artifactType"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_lock_digest_reads_the_one_entry_for_the_plugin() -> None:
    lock = {"schema_version": 1, "plugins": [{"id": "terms", "digest": "sha256:abc"}, {"id": "x", "digest": "d"}]}
    assert helper.lock_digest(lock, "terms") == "sha256:abc"
    with pytest.raises(ValueError, match="0 entries for fmt"):
        helper.lock_digest(lock, "fmt")
    with pytest.raises(TypeError, match="no plugins list"):
        helper.lock_digest({}, "terms")


def test_signing_refuses_an_environment_without_the_key(tmp_path: Path) -> None:
    statement = tmp_path / "statement.json"
    statement.write_text("{}", encoding="utf-8")
    with pytest.raises(helper.SigningError, match="MINISIGN_PLUGINS_SECRET_KEY is not set"):
        helper.sign_statement(statement, tmp_path / "sig", "terms", "1.2.0", {"MINISIGN_PLUGINS_SECRET_KEY": " \n"})
    assert not (tmp_path / "sig").exists()


NEEDS_MINISIGN = pytest.mark.skipif(shutil.which("minisign") is None, reason="needs minisign")


@NEEDS_MINISIGN
def test_signing_makes_a_prehashed_signature_the_public_key_verifies(tmp_path: Path, monkeypatch) -> None:
    monkeypatch.delenv("MINISIGN", raising=False)
    pub, sec = tmp_path / "test.pub", tmp_path / "test.key"
    subprocess.run(
        ["minisign", "-G", "-W", "-p", str(pub), "-s", str(sec)],
        stdin=subprocess.DEVNULL, capture_output=True, check=True,
    )
    statement = tmp_path / "statement.json"
    statement.write_text('{"id":"terms"}', encoding="utf-8")
    out = tmp_path / "statement.json.minisig"
    env = {"MINISIGN_PLUGINS_SECRET_KEY": sec.read_text(encoding="utf-8"), "RUNNER_TEMP": str(tmp_path)}
    helper.sign_statement(statement, out, "terms", "1.2.0", env, pubkey=pub)
    lines = out.read_text(encoding="utf-8").splitlines()
    # ED is the prehashed algorithm; a legacy (Ed) signature is refused by sync.
    assert base64.b64decode(lines[1])[:2] == b"ED"
    assert lines[2] == "trusted comment: slopvac-plugin id:terms version:1.2.0"
    # The key file is gone; only the keypair and the outputs stay.
    assert sorted(p.name for p in tmp_path.iterdir()) == sorted(
        ["test.pub", "test.key", "statement.json", "statement.json.minisig"]
    )
    statement.write_text('{"id":"other"}', encoding="utf-8")
    failed = subprocess.run(
        ["minisign", "-V", "-q", "-p", str(pub), "-m", str(statement), "-x", str(out)],
        capture_output=True, check=False,
    )
    assert failed.returncode != 0
