"""The release candidate smoke test: scripts/release/candidate_smoke.py and its workflow."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import date
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "release-candidate-smoke.yml"


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


smoke = _load("candidate_smoke", ROOT / "scripts" / "release" / "candidate_smoke.py")
gate = _load("release_gate", ROOT / "scripts" / "release_gate.py")
signing = sys.modules["release_signing"]

TAG = "rc/v3.0.0-rc.14"
VERSION = "3.0.0-rc.14"
# The assets of the published rc/v3.0.0-rc.14 prerelease, without the signatures.
RC14_PAYLOADS = {
    "slopvac-3.0.0rc14-py3-none-macosx_11_0_arm64.whl",
    "slopvac-3.0.0rc14-py3-none-manylinux2014_aarch64.manylinux_2_17_aarch64.whl",
    "slopvac-3.0.0rc14-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl",
    "slopvac-3.0.0rc14-py3-none-musllinux_1_2_x86_64.whl",
    *(f"slopvac-{t}.tar.gz{s}" for t in smoke.TARGETS for s in ("", ".sha256")),
}


def test_the_targets_are_the_gates_signed_artifact_triples():
    assert set(smoke.TARGETS) == set(gate.TARGET_TRIPLES)


def test_the_expected_assets_are_those_a_candidate_publishes():
    assert set(smoke.expected_assets(smoke.parse_candidate_tag(TAG))) == RC14_PAYLOADS


def test_plan_prints_both_versions(capsys):
    assert smoke.main(["plan", TAG]) == 0
    assert capsys.readouterr().out.splitlines() == [
        f"version={VERSION}",
        "pypi-version=3.0.0rc14",
    ]


@pytest.mark.parametrize("tag", ["v3.0.0", "v3.0.0-rc.14", "rc/v3.0.0-rc.0", "rc/v3.0.0-rc.1;id"])
def test_plan_refuses_anything_but_a_candidate_tag(tag):
    assert smoke.main(["plan", tag]) == 1


def test_names_prints_the_targets_archive_and_wheel(capsys):
    assert smoke.main(["names", "x86_64-unknown-linux-musl", "--tag", TAG]) == 0
    assert capsys.readouterr().out.splitlines() == [
        "archive=slopvac-x86_64-unknown-linux-musl.tar.gz",
        "wheel=slopvac-3.0.0rc14-py3-none-musllinux_1_2_x86_64.whl",
    ]


def test_names_refuses_an_unknown_target():
    assert smoke.main(["names", "x86_64-pc-windows-msvc", "--tag", TAG]) == 1


RELEASE = {
    "tag_name": TAG,
    "draft": False,
    "prerelease": True,
    "html_url": f"https://github.com/o/r/releases/tag/{TAG}",
}


def test_a_published_prerelease_gives_its_url():
    assert smoke.check_release(RELEASE, TAG) == RELEASE["html_url"]


@pytest.mark.parametrize(
    "change",
    [
        {"tag_name": "rc/v3.0.0-rc.13"},
        {"draft": True},
        {"prerelease": False},
        {"prerelease": "true"},
        {"html_url": "http://github.com/o/r"},
        {"html_url": None},
    ],
)
def test_any_other_release_is_refused(change):
    with pytest.raises(smoke.SmokeError):
        smoke.check_release({**RELEASE, **change}, TAG)


def test_check_release_reads_the_reply_file(tmp_path, capsys):
    reply = tmp_path / "release.json"
    reply.write_text(json.dumps(RELEASE), encoding="utf-8")
    assert smoke.main(["check-release", str(reply), "--tag", TAG]) == 0
    assert capsys.readouterr().out == f"url={RELEASE['html_url']}\n"


# --- signatures, with the real minisign and a throwaway key ------------------------


def _usable_minisign() -> str | None:
    found = shutil.which("minisign")
    if found is None:
        return None
    probe = subprocess.run(
        [found, "-v"], check=False, capture_output=True, stdin=subprocess.DEVNULL, timeout=10
    )
    return found if probe.returncode == 0 else None


@pytest.fixture(scope="module")
def signed_template(tmp_path_factory):
    """A directory with every candidate payload, signed by a throwaway key; its pubkey."""
    minisign = _usable_minisign()
    if minisign is None:
        if os.environ.get("CI"):
            pytest.fail("minisign is not installed")
        pytest.skip("minisign is not installed (mise install provides it)")
    tmp_path = tmp_path_factory.mktemp("signed")
    pub, sec = tmp_path / "gen.pub", tmp_path / "gen.key"
    subprocess.run(
        [minisign, "-G", "-W", "-f", "-p", str(pub), "-s", str(sec)],
        check=True, capture_output=True, stdin=subprocess.DEVNULL,
    )
    assets = tmp_path / "assets"
    assets.mkdir()
    for name in RC14_PAYLOADS - {n for n in RC14_PAYLOADS if n.endswith(".sha256")}:
        (assets / name).write_bytes(name.encode())
    for target in smoke.TARGETS:
        archive = assets / smoke.archive_name(target)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        (assets / f"{archive.name}.sha256").write_text(f"{digest}  {archive.name}\n")
    env = {"MINISIGN_SECRET_KEY": sec.read_text(), "RUNNER_TEMP": str(tmp_path)}
    with pytest.MonkeyPatch.context() as patch:
        patch.setenv("MINISIGN", minisign)
        signing.sign(assets, pub, env, VERSION)
    return assets, pub, minisign


@pytest.fixture
def signed(signed_template, tmp_path, monkeypatch):
    """A copy of the signed directory that a test may change; its pubkey."""
    template, pub, minisign = signed_template
    monkeypatch.setenv("MINISIGN", minisign)
    assets = tmp_path / "assets"
    shutil.copytree(template, assets)
    return assets, pub


def test_verify_returns_the_sha256_of_every_verified_payload(signed):
    assets, pub = signed
    digests = smoke.verify(assets, TAG, pub)
    assert set(digests) == RC14_PAYLOADS
    for name, digest in digests.items():
        assert digest == hashlib.sha256((assets / name).read_bytes()).hexdigest()


def test_verify_refuses_a_changed_payload(signed):
    assets, pub = signed
    (assets / smoke.archive_name("aarch64-apple-darwin")).write_bytes(b"changed")
    with pytest.raises(smoke.SmokeError, match="aarch64-apple-darwin"):
        smoke.verify(assets, TAG, pub)


def test_verify_refuses_a_missing_payload(signed):
    assets, pub = signed
    wheel = smoke.wheel_name("x86_64-unknown-linux-musl", smoke.parse_candidate_tag(TAG))
    (assets / wheel).unlink()
    with pytest.raises(smoke.SmokeError, match="no slopvac-3.0.0rc14"):
        smoke.verify(assets, TAG, pub)


def test_verify_refuses_a_signature_of_another_version(signed):
    assets, pub = signed
    with pytest.raises(smoke.SmokeError, match="trusted comment"):
        smoke.verify(assets, "rc/v3.0.0-rc.15", pub)


def test_verify_refuses_a_key_that_did_not_sign(signed, tmp_path):
    assets, _ = signed
    other = tmp_path / "other.pub"
    subprocess.run(
        [os.environ["MINISIGN"], "-G", "-W", "-f", "-p", str(other), "-s", str(tmp_path / "o.key")],
        check=True, capture_output=True, stdin=subprocess.DEVNULL,
    )
    with pytest.raises(smoke.SmokeError):
        smoke.verify(assets, TAG, other)


# --- check-sums ---------------------------------------------------------------------


def test_check_sums_requires_the_verified_bytes(tmp_path):
    file = tmp_path / "slopvac-x86_64-unknown-linux-gnu.tar.gz"
    file.write_bytes(b"verified")
    manifest = {file.name: hashlib.sha256(b"verified").hexdigest()}
    assert smoke.main(["check-sums", json.dumps(manifest), str(file)]) == 0
    file.write_bytes(b"swapped")
    assert smoke.main(["check-sums", json.dumps(manifest), str(file)]) == 1
    assert smoke.main(["check-sums", json.dumps({}), str(file)]) == 1
    assert smoke.main(["check-sums", "[]", str(file)]) == 1


# --- check-binary, with a stand-in binary -------------------------------------------


def lint_report(version: str = VERSION, code: int = 1, **summary) -> dict:
    """The parts of a v3 lint report of note.md that check-binary reads, as slopvac writes
    them for a lint that exited `code`."""
    return {
        "schema_version": 3,
        "slopvac_version": version,
        "summary": {"documents": 1, "findings": 2, "passed": code == 0, **summary},
        "documents": [{"path": "note.md", "findings": [{"rule": "a"}, {"rule": "b"}]}],
        "notices": [],
    }


def fake_binary(tmp_path: Path, *, version: str = VERSION, report: object = None, code: int = 1):
    """A `slopvac` that prints `version` and, for `lint`, `report` as JSON with `code`."""
    if report is None:
        report = lint_report(version, code)
    body = report if isinstance(report, str) else json.dumps(report)
    data = tmp_path / "report.json"
    data.write_text(body, encoding="utf-8")
    binary = tmp_path / "slopvac"
    binary.write_text(
        "#!/bin/sh\n"
        f'if [ "$1" = --version ]; then echo "slopvac {version}"; exit 0; fi\n'
        '[ "$1 $2 $3 $4" = "lint note.md --format json" ] || exit 9\n'
        "[ -f note.md ] || exit 8\n"
        f"cat '{data}'\nexit {code}\n",
        encoding="utf-8",
    )
    binary.chmod(0o755)
    return binary


@pytest.mark.parametrize("code", [0, 1])
def test_a_working_binary_passes(tmp_path, code):
    assert smoke.main(["check-binary", str(fake_binary(tmp_path, code=code)), "--tag", TAG]) == 0


def _without(key: str) -> dict:
    report = lint_report()
    del report[key]
    return report


def _document(**fields) -> dict:
    report = lint_report()
    report["documents"] = [{**report["documents"][0], **fields}]
    return report


@pytest.mark.parametrize(
    "kwargs",
    [
        {"version": "3.0.0-rc.13"},
        {"code": 2},
        {"report": "not json"},
        {"report": ["a list"]},
        {"report": lint_report("3.0.0-rc.13")},
        {"report": lint_report(findings=0)},
        {"report": lint_report(documents=0)},
        {"report": _without("summary")},
        {"report": lint_report(documents=True)},
        {"report": lint_report(findings=True)},
        {"report": {**lint_report(), "schema_version": True}},
        {"report": {**lint_report(), "schema_version": 2}},
        {"report": _without("documents")},
        {"report": _without("notices")},
        {"report": {**lint_report(), "documents": []}},
        {"report": _document(findings=[])},
        {"report": _document(path="other.md")},
        {"report": lint_report(passed=True)},
        {"report": lint_report(code=1), "code": 0},
        {"report": lint_report(passed=None)},
    ],
    ids=[
        "wrong-version", "lint-exit-2", "not-json", "not-an-object", "report-version",
        "no-finding", "no-document", "no-summary", "bool-documents", "bool-findings",
        "bool-schema-version", "schema-version-2", "no-documents", "no-notices",
        "empty-documents", "no-document-finding", "another-document",
        "passed-on-exit-1", "failed-on-exit-0", "passed-missing",
    ],
)
def test_a_broken_binary_fails(tmp_path, kwargs):
    assert smoke.main(["check-binary", str(fake_binary(tmp_path, **kwargs)), "--tag", TAG]) == 1



# --- evidence -----------------------------------------------------------------------

RUN_URL = "https://github.com/o/r/actions/runs/123"
COMMIT = "0123456789abcdef0123456789abcdef01234567"


def _records(tmp_path: Path) -> Path:
    text = smoke.evidence(TAG, COMMIT, RUN_URL, RELEASE["html_url"], date(2026, 12, 29))
    path = tmp_path / "release-evidence.toml"
    path.write_text(text, encoding="utf-8")
    return path


def _promoting(candidate: str, tag_commit: str = COMMIT):
    """The gate's candidate check for `--candidate candidate`, which peels to `tag_commit`
    and is checked out."""

    def git(argv):
        return subprocess.CompletedProcess(argv, 0, tag_commit + "\n", "")

    return lambda sha, recorded_tag: gate.check_candidate(git, candidate, sha, recorded_tag)


def test_the_evidence_passes_every_signed_artifact_item_of_the_gate(tmp_path):
    results = {r.id: r for r in gate.check_evidence(_records(tmp_path), _promoting(TAG))}
    signed_items = {f"evidence:signed-artifacts-{t}" for t in gate.TARGET_TRIPLES}
    assert {i for i, r in results.items() if r.status == gate.PASS} == signed_items
    assert "evidence-file" not in results
    assert RUN_URL in results[f"evidence:signed-artifacts-{smoke.TARGETS[0]}"].evidence


def test_the_evidence_of_one_candidate_fails_the_promotion_of_another(tmp_path):
    check = _promoting("rc/v3.0.0-rc.15", "fedcba9876543210fedcba9876543210fedcba98")
    results = {r.id: r for r in gate.check_evidence(_records(tmp_path), check)}
    for target in gate.TARGET_TRIPLES:
        assert results[f"evidence:signed-artifacts-{target}"].status == gate.FAIL


def test_the_evidence_names_the_tag_and_its_commit(tmp_path):
    records = gate.load_toml(_records(tmp_path))["item"]
    assert {(r["candidate_tag"], r["candidate"]) for r in records} == {(TAG, COMMIT)}


@pytest.mark.parametrize(
    ("tag", "commit", "run_url"),
    [
        ("v3.0.0", COMMIT, RUN_URL),
        (TAG, COMMIT, "http://github.com/o/r/actions/runs/1"),
        (TAG, COMMIT, "runs/1"),
        (TAG, COMMIT[:7], RUN_URL),
        (TAG, COMMIT.upper(), RUN_URL),
        (TAG, "", RUN_URL),
    ],
)
def test_the_evidence_refuses_a_bad_tag_commit_or_url(tag, commit, run_url):
    with pytest.raises((smoke.SmokeError, ValueError)):
        smoke.evidence(tag, commit, run_url, RELEASE["html_url"], date(2026, 12, 29))


# --- the workflow -------------------------------------------------------------------


@pytest.fixture(scope="module")
def workflow():
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def test_it_runs_only_on_dispatch_with_a_tag(workflow):
    triggers = workflow[True]  # YAML 1.1 reads the `on` key as True.
    assert set(triggers) == {"workflow_dispatch"}
    assert set(triggers["workflow_dispatch"]["inputs"]) == {"tag"}


def test_its_token_only_reads_and_it_uses_no_secret(workflow):
    assert workflow["permissions"] == {"contents": "read"}
    assert all("permissions" not in job for job in workflow["jobs"].values())
    assert all("environment" not in job for job in workflow["jobs"].values())
    text = WORKFLOW.read_text(encoding="utf-8")
    assert "secrets." not in text
    assert re.findall(r"\$\{\{\s*github\.token\s*\}\}", text)


def test_it_installs_on_every_target(workflow):
    legs = workflow["jobs"]["install"]["strategy"]["matrix"]["include"]
    assert sorted(leg["target"] for leg in legs) == sorted(smoke.TARGETS)


def test_the_evidence_waits_for_every_install(workflow):
    job = workflow["jobs"]["evidence"]
    assert set(job["needs"]) == {"verify", "install"}
    assert "if" not in job


def test_the_tag_reaches_the_shell_only_through_the_environment(workflow):
    for job in workflow["jobs"].values():
        for step in job["steps"]:
            assert "inputs." not in step.get("run", ""), step.get("name")


@pytest.mark.parametrize(
    ("ref", "code"),
    [("refs/heads/main", 0), ("refs/heads/feature", 1), ("refs/tags/rc/v3.0.0-rc.14", 1)],
)
def test_the_verify_job_first_requires_a_dispatch_on_main(workflow, ref, code):
    first = workflow["jobs"]["verify"]["steps"][0]
    done = subprocess.run(
        ["bash", "-c", first["run"]], env={**os.environ, "GITHUB_REF": ref},
        capture_output=True, text=True, check=False,
    )
    assert done.returncode == code, done.stdout + done.stderr
    jobs = workflow["jobs"]
    assert jobs["install"]["needs"] == "verify"
    assert "verify" in jobs["evidence"]["needs"]


# --- the evidence template ----------------------------------------------------------

EXAMPLE = ROOT / "scripts" / "release-evidence.toml.example"


def test_the_template_lists_every_approval_and_passes_none():
    results = {r.id: r for r in gate.check_evidence(EXAMPLE)}
    assert set(results) == {f"evidence:{key}" for key in gate.MANDATORY_EVIDENCE}
    assert {r.status for r in results.values()} == {gate.FAIL}


def test_a_binary_named_by_a_relative_path_runs(tmp_path, monkeypatch):
    # The workflow passes the path that `find` printed, relative to the checkout.
    fake_binary(tmp_path)
    monkeypatch.chdir(tmp_path)
    assert smoke.main(["check-binary", "./slopvac", "--tag", TAG]) == 0
