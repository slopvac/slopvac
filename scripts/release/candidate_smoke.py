#!/usr/bin/env python3
"""Check a published release candidate's signed artifacts on each distribution target.

.github/workflows/release-candidate-smoke.yml runs these steps for one ``rc/vX.Y.Z-rc.N``
tag. Its result is the automated source of the release gate's
``signed-artifacts-<triple>`` approvals (scripts/release_gate.py, ``TARGET_TRIPLES``)::

    candidate_smoke.py plan TAG
    candidate_smoke.py check-release RELEASE_JSON --tag TAG
    candidate_smoke.py verify DIR --tag TAG
    candidate_smoke.py names TARGET --tag TAG
    candidate_smoke.py check-sums MANIFEST_JSON FILE [FILE ...]
    candidate_smoke.py check-binary BINARY --tag TAG
    candidate_smoke.py evidence --tag TAG --commit SHA --run-url URL --release-url URL \
        --date YYYY-MM-DD

``verify`` checks every expected asset of the candidate against the committed key
(``keys/slopvac-release.pub``), with the trusted comment that names the file and the
version, and each archive against its signed sha256 file. It prints the sha256 of each
verified file as a JSON object. minisign installs on Linux runners only, so the install
jobs require their downloads to match that object (``check-sums``) instead of checking
the signature again.

``check-binary`` runs ``slopvac --version`` and one ``lint --format json`` of a small
document in a fresh directory, and checks the JSON report.

``evidence`` prints one ``[[item]]`` table per target for ``scripts/release-evidence.toml``.
Each names the candidate as ``candidate_tag`` and its peeled commit as ``candidate``; the
gate's full mode requires both to be the ``--candidate`` it promotes.
Exit 0 on success, 1 on any failed check.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
from collections.abc import Sequence
from datetime import date
from pathlib import Path
from urllib.parse import urlparse

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release_signing
import release_smoke
from release_provenance import Candidate, parse_candidate_tag

# The distribution targets and the platform tag of each target's wheel, as maturin names
# them in wheels.yml. The release gate's TARGET_TRIPLES lists the same targets.
WHEEL_PLATFORMS: dict[str, str] = {
    "aarch64-apple-darwin": "macosx_11_0_arm64",
    "aarch64-unknown-linux-gnu": "manylinux2014_aarch64.manylinux_2_17_aarch64",
    "x86_64-unknown-linux-gnu": "manylinux2014_x86_64.manylinux_2_17_x86_64",
    "x86_64-unknown-linux-musl": "musllinux_1_2_x86_64",
}
TARGETS = tuple(WHEEL_PLATFORMS)

# A document with common prose tells, so a working lint reports at least one finding.
_LINT_FIXTURE = "# Note\n\nThis tool is a game-changer that will revolutionize your workflow.\n"
_LINT_EXITS = (0, 1)
_FULL_SHA = re.compile(r"[0-9a-f]{40}")


class SmokeError(Exception):
    """A check failed; the candidate's artifacts do not count as verified."""


def archive_name(target: str) -> str:
    return f"slopvac-{target}.tar.gz"


def wheel_name(target: str, candidate: Candidate) -> str:
    return f"slopvac-{candidate.pypi_version}-py3-none-{WHEEL_PLATFORMS[target]}.whl"


def _target(target: str) -> str:
    if target not in WHEEL_PLATFORMS:
        raise SmokeError(f"not a distribution target: {target!r}")
    return target


def expected_assets(candidate: Candidate) -> list[str]:
    """Every signed payload of the candidate: per target its archive, sha256 and wheel."""
    names = []
    for target in TARGETS:
        names += [archive_name(target), archive_name(target) + ".sha256"]
        names.append(wheel_name(target, candidate))
    return names


def check_release(release: object, tag: str) -> str:
    """The release's URL, once it is the published prerelease of `tag`."""
    if not isinstance(release, dict):
        raise SmokeError("the release reply is not a JSON object")
    if release.get("tag_name") != tag:
        raise SmokeError(f"the release is for {release.get('tag_name')!r}, not {tag!r}")
    if release.get("draft") is not False or release.get("prerelease") is not True:
        raise SmokeError(f"{tag} is not a published prerelease")
    url = release.get("html_url")
    if not isinstance(url, str) or urlparse(url).scheme != "https":
        raise SmokeError("the release has no https html_url")
    return url


def verify(directory: Path, tag: str, pubkey: Path = release_signing.PUBKEY) -> dict[str, str]:
    """Verify every expected asset in `directory`; return the sha256 of each one."""
    candidate = parse_candidate_tag(tag)
    digests = {}
    for name in expected_assets(candidate):
        path = directory / name
        if not path.is_file():
            raise SmokeError(f"the release has no {name}")
        comment = release_signing.trusted_comment(name, candidate.cargo_version)
        try:
            release_signing.verify_trusted(path, pubkey, comment)
        except release_signing.SigningError as err:
            raise SmokeError(str(err)) from err
        digests[name] = release_smoke.sha256_of(path)
    for target in TARGETS:
        archive = directory / archive_name(target)
        release_smoke.verify_sha256(archive, archive.with_name(archive.name + ".sha256"))
    return digests


def check_sums(manifest: dict[str, str], files: Sequence[Path]) -> None:
    """Require each file to hold exactly the bytes `verify` checked."""
    for path in files:
        expected = manifest.get(path.name)
        if not isinstance(expected, str):
            raise SmokeError(f"{path.name} was not verified")
        actual = release_smoke.sha256_of(path)
        if actual != expected:
            raise SmokeError(f"{path.name}: sha256 {actual}, verified {expected}")


def _run(argv: Sequence[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        list(argv), capture_output=True, text=True, check=False, cwd=cwd,
        stdin=subprocess.DEVNULL, timeout=120,
    )


def _is_count(value: object) -> bool:
    # bool subclasses int, and `True == 1`, so a boolean is never a count.
    return isinstance(value, int) and not isinstance(value, bool)


def _has_a_finding_on_the_note(document: object) -> bool:
    if not isinstance(document, dict) or document.get("path") != "note.md":
        return False
    findings = document.get("findings")
    return isinstance(findings, list) and bool(findings)


def check_report(report: object, version: str, exit_code: int) -> None:
    """Require the fields of schemas/v3/lint-report.schema.json that the smoke test relies
    on: a v3 report from `version` with one document, `note.md`, that has a finding, and a
    `summary.passed` that is true exactly when lint exited 0 (docs/contract/lint-report.md).
    """
    if not isinstance(report, dict) or report.get("slopvac_version") != version:
        raise SmokeError(f"the lint report is not from slopvac {version}")
    summary, documents = report.get("summary"), report.get("documents")
    if (
        report.get("schema_version") != 3
        or not _is_count(report.get("schema_version"))
        or not isinstance(summary, dict)
        or not isinstance(documents, list)
        or not isinstance(report.get("notices"), list)
    ):
        raise SmokeError("the lint report is not a v3 lint report")
    findings = summary.get("findings")
    if summary.get("documents") != 1 or not _is_count(summary.get("documents")):
        raise SmokeError(f"the lint report does not count one document: {summary}")
    if not isinstance(findings, int) or isinstance(findings, bool) or findings < 1:
        raise SmokeError(f"the lint report counts no finding: {summary}")
    document = documents[0] if len(documents) == 1 else None
    if not _has_a_finding_on_the_note(document):
        raise SmokeError("the lint report has no finding on note.md")
    passed = summary.get("passed")
    if not isinstance(passed, bool) or passed != (exit_code == 0):
        raise SmokeError(f"summary.passed is {passed!r}, but lint exited {exit_code}")


def check_binary(binary: Path, tag: str) -> None:
    """`--version` names the candidate, and a lint writes a report with one finding."""
    version = parse_candidate_tag(tag).cargo_version
    # An absolute path, so neither PATH nor the temporary working directory picks the binary.
    binary = binary.resolve()
    if not binary.is_file():
        raise SmokeError(f"no binary at {binary}")
    with tempfile.TemporaryDirectory(prefix="candidate-smoke-") as tmp:
        work = Path(tmp)
        done = _run([str(binary), "--version"], work)
        if done.returncode != 0:
            raise SmokeError(f"--version exit {done.returncode}: {done.stderr.strip()}")
        release_smoke.expect_version(f"v{version}", done.stdout)
        (work / "note.md").write_text(_LINT_FIXTURE, encoding="utf-8")
        done = _run([str(binary), "lint", "note.md", "--format", "json"], work)
    if done.returncode not in _LINT_EXITS:
        raise SmokeError(f"lint exit {done.returncode}: {done.stderr.strip()}")
    try:
        report = json.loads(done.stdout)
    except json.JSONDecodeError as err:
        raise SmokeError(f"lint printed no JSON report ({err.msg})") from err
    check_report(report, version, done.returncode)


def evidence(tag: str, commit: str, run_url: str, release_url: str, day: date) -> str:
    """The `signed-artifacts-<triple>` records of a passed run, as TOML.

    `commit` is the full SHA that `tag` peels to.
    """
    parse_candidate_tag(tag)
    if _FULL_SHA.fullmatch(commit) is None:
        raise SmokeError(f"not a full lowercase 40-hex commit SHA: {commit!r}")
    for url in (run_url, release_url):
        if urlparse(url).scheme != "https" or not urlparse(url).netloc:
            raise SmokeError(f"not an https URL: {url!r}")
    lines = [
        f"# Signed-artifact evidence for {tag}, from {run_url}.",
        "# Copy these tables into scripts/release-evidence.toml.",
    ]
    for target in TARGETS:
        lines += [
            "",
            "[[item]]",
            f'id = "signed-artifacts-{target}"',
            'status = "pass"',
            f"evidence = [{json.dumps(run_url)}, {json.dumps(release_url)}]",
            f"approver = {json.dumps(f'release-candidate-smoke.yml on {tag}')}",
            f"date = {day.isoformat()}",
            f"candidate_tag = {json.dumps(tag)}",
            f'candidate = "{commit}"',
        ]
    return "\n".join(lines) + "\n"


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("plan").add_argument("tag")
    release = sub.add_parser("check-release")
    release.add_argument("release_json", type=Path)
    release.add_argument("--tag", required=True)
    check = sub.add_parser("verify")
    check.add_argument("directory", type=Path)
    check.add_argument("--tag", required=True)
    names = sub.add_parser("names")
    names.add_argument("target")
    names.add_argument("--tag", required=True)
    sums = sub.add_parser("check-sums")
    sums.add_argument("manifest")
    sums.add_argument("files", type=Path, nargs="+")
    binary = sub.add_parser("check-binary")
    binary.add_argument("binary", type=Path)
    binary.add_argument("--tag", required=True)
    record = sub.add_parser("evidence")
    record.add_argument("--tag", required=True)
    record.add_argument("--commit", required=True)
    record.add_argument("--run-url", required=True)
    record.add_argument("--release-url", required=True)
    record.add_argument("--date", type=date.fromisoformat, required=True)
    return parser


def _dispatch(args: argparse.Namespace) -> None:
    if args.command == "plan":
        candidate = parse_candidate_tag(args.tag)
        print(f"version={candidate.cargo_version}")
        print(f"pypi-version={candidate.pypi_version}")
    elif args.command == "check-release":
        reply = json.loads(args.release_json.read_text(encoding="utf-8"))
        print(f"url={check_release(reply, args.tag)}")
    elif args.command == "verify":
        print(f"manifest={json.dumps(verify(args.directory, args.tag), sort_keys=True)}")
    elif args.command == "names":
        target = _target(args.target)
        print(f"archive={archive_name(target)}")
        print(f"wheel={wheel_name(target, parse_candidate_tag(args.tag))}")
    elif args.command == "check-sums":
        manifest = json.loads(args.manifest)
        if not isinstance(manifest, dict):
            raise SmokeError("the manifest is not a JSON object")
        check_sums(manifest, args.files)
    elif args.command == "check-binary":
        check_binary(args.binary, args.tag)
    else:
        print(
            evidence(args.tag, args.commit, args.run_url, args.release_url, args.date), end=""
        )


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        _dispatch(args)
    except (
        SmokeError,
        release_signing.SigningError,
        ValueError,
        OSError,
        subprocess.SubprocessError,
    ) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
