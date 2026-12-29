"""scripts/release/candidate_smoke.py; tests/test_release_candidate_smoke_workflow.py
checks its workflow."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import shutil
import subprocess
import sys
from datetime import date
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]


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

# A schema-valid v3 report; lint_report keeps its first document, docs/guide.md with three
# findings, as the report of note.md.
CONFORMANCE_REPORT = ROOT / "schemas/v3/conformance/lint-report/valid/multi-document.json"


def lint_report(version: str = VERSION, code: int = 1, **summary) -> dict:
    """A v3 lint report of note.md alone, as slopvac writes it for a lint that exited
    `code`."""
    report = json.loads(CONFORMANCE_REPORT.read_text(encoding="utf-8"))
    document = {**report["documents"][0], "path": "note.md"}
    report.update(slopvac_version=version, documents=[document])
    report["summary"].update(
        {"documents": 1, "findings": len(document["findings"]), "passed": code == 0, **summary}
    )
    return report


def test_the_report_fixture_is_a_valid_v3_lint_report():
    from jsonschema import Draft202012Validator
    from referencing import Registry, Resource
    from referencing.jsonschema import DRAFT202012

    schemas = ROOT / "schemas" / "v3"
    docs = [json.loads(p.read_text()) for p in sorted(schemas.glob("*.schema.json"))]
    registry = Registry().with_resources(
        [(doc["$id"], Resource.from_contents(doc, DRAFT202012)) for doc in docs]
    )
    schema = json.loads((schemas / "lint-report.schema.json").read_text())
    Draft202012Validator(schema, registry=registry).validate(lint_report())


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


def _whole_numbers_with_a_fraction() -> dict[str, Any]:
    # docs/contract/lint-report.md: a reader takes `3.0` as `3`.
    report = lint_report()
    report["schema_version"] = 3.0
    report["summary"].update(documents=1.0, findings=float(report["summary"]["findings"]))
    return report


@pytest.mark.parametrize(
    ("report", "code"),
    [(lint_report(code=0), 0), (lint_report(code=1), 1), (_whole_numbers_with_a_fraction(), 1)],
    ids=["exit-0", "exit-1", "whole-numbers-with-a-fraction"],
)
def test_a_valid_report_passes(report, code):
    smoke.check_report(report, VERSION, code)


@pytest.mark.parametrize(
    ("report", "code"),
    [
        (["a list"], 1),
        (lint_report("3.0.0-rc.13"), 1),
        (lint_report(findings=0), 1),
        (lint_report(documents=0), 1),
        (_without("summary"), 1),
        (lint_report(documents=True), 1),
        (lint_report(findings=True), 1),
        ({**lint_report(), "schema_version": True}, 1),
        ({**lint_report(), "schema_version": 2}, 1),
        (_without("documents"), 1),
        (_without("notices"), 1),
        ({**lint_report(), "documents": []}, 1),
        (_document(findings=[]), 1),
        (_document(path="other.md"), 1),
        (_document(findings=[None]), 1),
        (lint_report(findings=1), 1),
        (_document(findings=[{"rule": "a"}, {"rule": "b"}, {"rule": "c"}]), 1),
        (lint_report(passed=True), 1),
        (lint_report(code=1), 0),
        (lint_report(passed=None), 1),
    ],
    ids=[
        "not-an-object", "report-version", "no-finding", "no-document", "no-summary",
        "bool-documents", "bool-findings", "bool-schema-version", "schema-version-2",
        "no-documents", "no-notices", "empty-documents", "no-document-finding",
        "another-document", "null-finding", "summary-count-differs", "finding-shape",
        "passed-on-exit-1", "failed-on-exit-0", "passed-missing",
    ],
)
def test_a_broken_report_fails(report, code):
    with pytest.raises(smoke.SmokeError):
        smoke.check_report(report, VERSION, code)


@pytest.mark.parametrize(
    "kwargs",
    [
        {"version": "3.0.0-rc.13"},
        {"code": 2},
        {"report": "not json"},
        {"report": lint_report(findings=0)},
    ],
    ids=["wrong-version", "lint-exit-2", "not-json", "broken-report"],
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
    # The same commit under another tag: only the tag identity differs.
    check = _promoting("rc/v3.0.0-rc.15")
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
