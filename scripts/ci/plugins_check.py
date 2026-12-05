#!/usr/bin/env python3
"""Check the first-party plugins under plugins/<name>/ that a change touches.

The `plugins` job in .github/workflows/test.yml runs these subcommands in order. Each one
reads its inputs from the environment, so no event text reaches a shell script:

  select    Decide which plugin directories to check. A pull request diffs against
            PR_BASE_SHA and a merge-queue entry against QUEUE_BASE_SHA. A scheduled or
            dispatched run checks every plugin. A directory counts when it holds a
            slopvac-plugin.toml at HEAD, so a deleted plugin is not checked. Writes
            `changed`, `dirs` (a JSON list) and `base` to GITHUB_OUTPUT.
  metadata  For each plugin in DIRS: the manifest version is SemVer, and the top version
            heading of its CHANGELOG.md, when it has one, equals that version. When the
            manifest raises slopvac_api above the base manifest's, the PR title must mark a
            breaking change (`type!:` or `type(scope)!:`), unless the manifest major is
            above the base's, as in a release-please release PR. A new plugin passes. The
            title is PR_TITLE on a pull request. In the merge queue, the PR number comes
            from QUEUE_REF and the title from the GitHub API.
  release   Find the newest stable v3 release of REPO, download its archive for this
            runner, check the published sha256 and the minisign signature with its
            trusted comment, and extract the binary into --dest. With no v3 release it
            prints a notice and writes `found=false`. Any API, download or verification
            error fails.
  run       Run `plugins validate` and `plugins test` on each plugin in DIRS with the
            binary in --slopvac. Any exit but 0 fails, including 2 (incomplete).

Every failure exits 1 with `::error::` lines.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import subprocess
import sys
import tarfile
import tomllib
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path

# The release helpers live one directory up; reuse their checks instead of copying them.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import release_signing
import release_smoke
from sync_release_please_crates import (
    PLUGIN_MANIFEST,
    PLUGIN_NAME,
    PLUGINS_DIR,
    SEMVER,
)

# The squash commit takes the PR title, and release-please bumps the major on a `!` title.
BREAKING_TITLE = re.compile(r"[a-z]+(?:\([^()\s]*\))?!: \S")
# gh-readonly-queue/<base>/pr-<number>-<head sha>, with or without refs/heads/.
QUEUE_REF = re.compile(r"(?:refs/heads/)?gh-readonly-queue/[^/]+/pr-([1-9][0-9]*)-[0-9a-f]{40}")
# A Markdown heading whose first word is a version, as release-please writes it:
# `## 1.2.0`, `## [1.2.0](https://...) (2026-01-01)` or `## v1.2.0`.
VERSION_HEADING = re.compile(
    r"^#{1,6}[ \t]+\[?v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)\]?(?=[ \t(]|$)",
    re.MULTILINE,
)
# Stable release tags of major 3. Candidates are left out, as `slopvac self update` does.
V3_TAG = re.compile(r"v3\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")
SHA = re.compile(r"[0-9a-f]{40}")


class CheckError(Exception):
    """A check failed or could not run; the job must fail."""


@dataclass(frozen=True)
class Manifest:
    version: str
    slopvac_api: int


# --- process boundaries; tests replace these ----------------------------------


def git(root: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", *args], cwd=root, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        raise CheckError(f"git {' '.join(args)} failed: {done.stderr.strip()}")
    return done.stdout


def gh(*args: str) -> str:
    done = subprocess.run(
        ["gh", *args], stdin=subprocess.DEVNULL, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        raise CheckError(f"gh {' '.join(args[:2])} failed: {done.stderr.strip()}")
    return done.stdout


def execute(argv: Sequence[str]) -> int:
    return subprocess.run(list(argv), stdin=subprocess.DEVNULL, check=False).returncode


# --- select ---------------------------------------------------------------------


def plugin_dirs(root: Path) -> list[str]:
    """Every plugins/<name>/ directory that holds a manifest, sorted."""
    base = root / PLUGINS_DIR
    if not base.is_dir():
        return []
    return sorted(
        p.name for p in base.iterdir() if p.is_dir() and (p / PLUGIN_MANIFEST).is_file()
    )


def changed_plugins(root: Path, base: str) -> list[str]:
    """The plugin directories that differ from `base` and still hold a manifest."""
    names = git(root, "diff", "--name-only", "--no-renames", base, "HEAD", "--", PLUGINS_DIR)
    touched = {
        parts[1] for parts in (n.split("/") for n in names.splitlines()) if len(parts) > 2
    }
    present = set(plugin_dirs(root))
    return sorted(touched & present)


def base_of(env: dict[str, str]) -> str | None:
    """The commit to diff against, or None when every plugin is checked."""
    event = env.get("EVENT_NAME", "")
    if event in ("schedule", "workflow_dispatch"):
        return None
    key = {"pull_request": "PR_BASE_SHA", "merge_group": "QUEUE_BASE_SHA"}.get(event)
    if key is None:
        raise CheckError(f"the plugins check does not run on {event or 'an unknown'} events")
    sha = env.get(key, "")
    if not SHA.fullmatch(sha):
        raise CheckError(f"{key} is not a commit SHA: {sha!r}")
    return sha


def select(root: Path, env: dict[str, str]) -> dict[str, str]:
    base = base_of(env)
    dirs = plugin_dirs(root) if base is None else changed_plugins(root, base)
    for name in dirs:
        if not PLUGIN_NAME.fullmatch(name):
            raise CheckError(f"plugins/{name}/ does not fit the plugin name rule")
    if dirs:
        print(f"Plugins to check: {', '.join(dirs)}")
    else:
        print("No plugin under plugins/ changed; nothing to check.")
    return {"changed": "true" if dirs else "false", "dirs": json.dumps(dirs), "base": base or ""}


# --- metadata -------------------------------------------------------------------


def parse_manifest(text: str, where: str) -> Manifest:
    try:
        data = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise CheckError(f"{where} is not valid TOML: {error}") from error
    version = data.get("version")
    api = data.get("slopvac_api")
    if not isinstance(version, str):
        raise CheckError(f"{where} has no string `version`")
    if not isinstance(api, int) or isinstance(api, bool):
        raise CheckError(f"{where} has no integer `slopvac_api`")
    return Manifest(version, api)


def base_manifest(root: Path, base: str, name: str) -> Manifest | None:
    """The plugin's manifest at `base`, or None for a plugin that `base` lacks."""
    path = f"{PLUGINS_DIR}/{name}/{PLUGIN_MANIFEST}"
    listed = git(root, "ls-tree", "--name-only", base, "--", path)
    if not listed.strip():
        return None
    return parse_manifest(git(root, "show", f"{base}:{path}"), f"{path} at {base[:12]}")


def top_changelog_version(text: str) -> str | None:
    match = VERSION_HEADING.search(text)
    return match.group(1) if match else None


def major(version: str) -> int:
    return int(version.split(".", 1)[0])


def version_problems(name: str, head: Manifest, changelog: str | None) -> list[str]:
    where = f"plugins/{name}"
    if not SEMVER.fullmatch(head.version):
        return [f"{where}/{PLUGIN_MANIFEST}: version {head.version!r} is not SemVer"]
    if changelog is None:
        return []
    top = top_changelog_version(changelog)
    if top is not None and top != head.version:
        return [
            (
                f"{where}/CHANGELOG.md: the top version heading is {top}, "
                f"but the manifest version is {head.version}"
            )
        ]
    return []


def api_problem(
    name: str, head: Manifest, base: Manifest | None, title: Callable[[], str]
) -> str | None:
    if base is None or head.slopvac_api <= base.slopvac_api:
        return None
    if SEMVER.fullmatch(base.version) and major(head.version) > major(base.version):
        return None
    if BREAKING_TITLE.match(title()):
        return None
    return (
        f"plugins/{name}: slopvac_api goes from {base.slopvac_api} to {head.slopvac_api}, "
        "so the PR title must mark a breaking change, as in `feat(<name>)!: ...`, "
        "for release-please to bump the major version"
    )


def queue_pr_number(ref: str) -> int:
    match = QUEUE_REF.fullmatch(ref)
    if match is None:
        raise CheckError(f"not a merge-queue ref: {ref!r}")
    return int(match.group(1))


def pr_title(env: dict[str, str]) -> str:
    if env.get("EVENT_NAME") == "pull_request":
        return env.get("PR_TITLE", "")
    number = queue_pr_number(env.get("QUEUE_REF", ""))
    # The pulls endpoint needs `pull-requests: read`, which the workflow grants.
    return gh("api", f"repos/{env['REPO']}/pulls/{number}", "--jq", ".title").strip()


def metadata(root: Path, env: dict[str, str]) -> list[str]:
    dirs = json.loads(env.get("DIRS", "[]"))
    base = env.get("BASE_SHA") or None
    cached: list[str] = []

    def title() -> str:
        if not cached:
            cached.append(pr_title(env))
        return cached[0]

    problems: list[str] = []
    for name in dirs:
        directory = root / PLUGINS_DIR / name
        head = parse_manifest(
            (directory / PLUGIN_MANIFEST).read_text(encoding="utf-8"),
            f"plugins/{name}/{PLUGIN_MANIFEST}",
        )
        log = directory / "CHANGELOG.md"
        changelog = log.read_text(encoding="utf-8") if log.is_file() else None
        problems += version_problems(name, head, changelog)
        if base is not None:
            problem = api_problem(name, head, base_manifest(root, base, name), title)
            if problem:
                problems.append(problem)
        print(f"plugins/{name}: version {head.version}, slopvac_api {head.slopvac_api}")
    return problems


# --- release --------------------------------------------------------------------


def latest_v3_tag(repo: str) -> str | None:
    """The newest published stable v3 release tag, by version, or None."""
    listed = gh(
        "api",
        "--paginate",
        f"repos/{repo}/releases",
        "--jq",
        ".[] | select(.draft | not) | select(.prerelease | not) | .tag_name",
    )
    tags = [t for t in listed.split() if V3_TAG.fullmatch(t)]
    if not tags:
        return None
    return max(tags, key=lambda t: tuple(int(n) for n in t[1:].split(".")))


def runner_target() -> str:
    """The Rust target triple of this runner, as the release archives name it."""
    arch = {"x86_64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(
        platform.machine()
    )
    if platform.system() != "Linux" or arch is None:
        raise CheckError(f"no release archive for {platform.system()} {platform.machine()}")
    return f"{arch}-unknown-linux-gnu"


def verify_signature(archive: Path, version: str) -> None:
    """The minisign signature checks, and its trusted comment names this file and release."""
    release_signing.require_key(release_signing.PUBKEY)
    signature = archive.with_name(archive.name + release_signing.SIGNATURE_SUFFIX)
    done = subprocess.run(
        [
            release_signing.minisign_binary(),
            "-V",
            "-p",
            str(release_signing.PUBKEY),
            "-m",
            str(archive),
            "-x",
            str(signature),
        ],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=False,
    )
    if done.returncode != 0:
        raise CheckError(f"signature check failed for {archive.name}: {done.stderr.strip()}")
    wanted = release_signing.trusted_comment(archive.name, version)
    comments = [
        line.removeprefix("Trusted comment: ")
        for line in done.stdout.splitlines()
        if line.startswith("Trusted comment: ")
    ]
    if comments != [wanted]:
        raise CheckError(f"{archive.name}: trusted comment {comments!r}, expected {wanted!r}")


def unpack_binary(archive: Path, dest: Path) -> Path:
    with tarfile.open(archive) as tar:
        members = [m for m in tar.getmembers() if m.isfile() and Path(m.name).name == "slopvac"]
        if len(members) != 1:
            raise CheckError(f"{archive.name} holds {len(members)} slopvac binaries, expected 1")
        tar.extract(members[0], dest, filter="data")
    binary = dest / members[0].name
    binary.chmod(0o755)
    return binary


def release(env: dict[str, str], dest: Path) -> dict[str, str]:
    repo = env["REPO"]
    tag = latest_v3_tag(repo)
    if tag is None:
        print(
            f"::notice::{repo} has no published v3 release yet, so the plugins are not "
            "checked against a released binary"
        )
        return {"found": "false"}
    version = release_smoke.parse_tag(tag).version
    name = f"slopvac-{runner_target()}.tar.gz"
    dest.mkdir(parents=True, exist_ok=True)
    gh(
        "release", "download", tag, "--repo", repo, "--dir", str(dest),
        "--pattern", name,
        "--pattern", f"{name}.sha256",
        "--pattern", f"{name}{release_signing.SIGNATURE_SUFFIX}",
    )
    archive = dest / name
    try:
        release_smoke.verify_sha256(archive, dest / f"{name}.sha256")
        verify_signature(archive, version)
    except (OSError, ValueError, release_signing.SigningError) as error:
        raise CheckError(f"{tag}: {error}") from error
    binary = unpack_binary(archive, dest / "unpacked")
    done = subprocess.run(
        [str(binary), "--version"], capture_output=True, text=True, check=False
    )
    try:
        release_smoke.expect_version(tag, done.stdout)
    except ValueError as error:
        raise CheckError(f"{tag}: {error}") from error
    print(f"Checking against the {tag} release binary")
    return {"found": "true", "tag": tag, "bin": str(binary)}


# --- run ------------------------------------------------------------------------


def run_checks(root: Path, env: dict[str, str], slopvac: str, label: str) -> list[str]:
    problems: list[str] = []
    for name in json.loads(env.get("DIRS", "[]")):
        directory = str(root / PLUGINS_DIR / name)
        for command in ("validate", "test"):
            print(f"::group::{label}: slopvac plugins {command} plugins/{name}")
            code = execute([slopvac, "plugins", command, directory])
            print("::endgroup::")
            if code != 0:
                kind = "incomplete" if code == 2 else "failed"
                problems.append(
                    f"plugins/{name}: `plugins {command}` {kind} with the {label} binary "
                    f"(exit {code})"
                )
    # STUB(slopvac-8l4.14.ci-checks-plugins.implement.1): plugins build twice and compare
    # the OCI layout digests, once plugins build lands.
    return problems


# --- entry point ----------------------------------------------------------------


def write_outputs(outputs: dict[str, str]) -> None:
    target = os.environ.get("GITHUB_OUTPUT")
    if not target:
        return
    with open(target, "a", encoding="utf-8") as handle:
        handle.writelines(f"{key}={value}\n" for key, value in outputs.items())


def main(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path("."))
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("select")
    sub.add_parser("metadata")
    rel = sub.add_parser("release")
    rel.add_argument("--dest", type=Path, required=True)
    run = sub.add_parser("run")
    run.add_argument("--slopvac", required=True)
    run.add_argument("--label", required=True)
    args = parser.parse_args(argv)
    env = dict(os.environ)
    try:
        if args.command == "select":
            write_outputs(select(args.root, env))
            return 0
        if args.command == "release":
            write_outputs(release(env, args.dest))
            return 0
        if args.command == "metadata":
            problems = metadata(args.root, env)
        else:
            problems = run_checks(args.root, env, args.slopvac, args.label)
    except CheckError as error:
        problems = [str(error)]
    for problem in problems:
        print(f"::error::{problem}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
