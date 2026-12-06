#!/usr/bin/env python3
"""Check the first-party plugins under plugins/<name>/ that a change touches.

The `plugins` job in .github/workflows/test.yml runs these subcommands in order. Each one
reads its inputs from the environment, so no event text reaches a shell script:

  select    Decide which plugin directories to check. A pull request diffs against
            PR_BASE_SHA and a merge-queue entry against QUEUE_BASE_SHA. A scheduled or
            dispatched run checks every plugin. Git paths are read NUL-delimited and the
            entry types come from the HEAD tree. A plugin whose directory is absent from
            HEAD is not checked. A changed plugins/<name> that is a symlink, or a
            directory without a regular slopvac-plugin.toml, fails. Writes `changed`,
            `dirs` (a JSON list) and `base` to GITHUB_OUTPUT.
  metadata  For each plugin in DIRS: the manifest version is SemVer, and the top version
            heading of its CHANGELOG.md outside fenced code blocks, when it has one,
            equals that version. When the manifest raises slopvac_api above the base
            manifest's, the PR title must mark a breaking change (`type!:` or
            `type(scope)!:`), unless the manifest major is above the base's, as in a
            release-please release PR. A new plugin passes. The title comes from the
            GitHub API, so a re-run sees the current title. The PR number is PR_NUMBER on
            a pull request. In the merge queue it comes from QUEUE_REF, and the raise is
            measured against the parent of the queue commit, so only this entry counts.
  release   Find the newest stable v3 release of REPO, download its archive for this
            runner, check the published sha256 and the minisign signature with its
            trusted comment, and extract the binary into --dest. A release listing that
            is not well-formed fails. With no v3 release in a well-formed listing it
            prints a notice and writes `found=false`. Any API, download or verification
            error fails, and so does a `--version` that exits non-zero.
  run       Run `plugins validate` and `plugins test` on each plugin in DIRS with the
            binary in --slopvac. Any exit but 0 fails, including 2 (incomplete).

No symlink is followed: the plugin directory, its manifest and its CHANGELOG.md must be a
real directory and regular files under plugins/. Every failure exits 1 with `::error::`
lines. Text from the change (manifest values, file names, titles, tool output) is escaped
with scripts/workflow_escape.py before it reaches the log.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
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
from workflow_escape import escape_workflow_data

# The squash commit takes the PR title, and release-please bumps the major on a `!` title.
# The scope, when present, is not empty.
BREAKING_TITLE = re.compile(r"[a-z]+(?:\([^()\s]+\))?!: \S")
# gh-readonly-queue/<base>/pr-<number>-<head sha>, with or without refs/heads/.
QUEUE_REF = re.compile(r"(?:refs/heads/)?gh-readonly-queue/[^/]+/pr-([1-9][0-9]*)-[0-9a-f]{40}")
PR_NUMBER = re.compile(r"[1-9][0-9]*")
# A Markdown heading whose first word is a version, as release-please writes it:
# `## 1.2.0`, `## [1.2.0](https://...) (2026-01-01)` or `## v1.2.0`.
VERSION_HEADING = re.compile(
    r"#{1,6}[ \t]+\[?v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)\]?(?=[ \t(]|$)"
)
# A CommonMark code fence: up to three spaces, then three or more backticks or tildes.
FENCE = re.compile(r" {0,3}(`{3,}|~{3,})")
# Stable release tags of major 3. Candidates are left out, as `slopvac self update` does.
V3_TAG = re.compile(r"v3\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")
SHA = re.compile(r"[0-9a-f]{40}")
# Git tree entry modes.
TREE = "040000"
REGULAR = ("100644", "100755")
SYMLINK = "120000"
CHANGELOG = "CHANGELOG.md"


class CheckError(Exception):
    """A check failed or could not run; the job must fail."""


@dataclass(frozen=True)
class Manifest:
    version: str
    slopvac_api: int


# --- process boundaries; tests replace these ----------------------------------


def git(root: Path, *args: str) -> str:
    # surrogateescape keeps a path that is not UTF-8 intact instead of failing to decode.
    done = subprocess.run(
        ["git", *args],
        cwd=root,
        capture_output=True,
        encoding="utf-8",
        errors="surrogateescape",
        check=False,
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


def execute(argv: Sequence[str], env: dict[str, str] | None = None) -> int:
    """Run a command and copy its output to the log one escaped line at a time."""
    done = subprocess.run(
        list(argv),
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    for line in done.stdout.decode("utf-8", "replace").splitlines():
        say(line)
    return done.returncode


def say(text: str) -> None:
    """Print text that may come from the change, so the runner reads no command in it."""
    print(escape_workflow_data(text))


# --- select ---------------------------------------------------------------------


def tree_entries(root: Path, treeish: str) -> dict[str, str]:
    """The entries of a git tree, by name, with their modes."""
    entries = {}
    for record in git(root, "ls-tree", "-z", treeish).split("\0"):
        if not record:
            continue
        meta, _, name = record.partition("\t")
        entries[name] = meta.split(" ", 1)[0]
    return entries


def head_plugins(root: Path) -> dict[str, str]:
    """The entries directly under plugins/ at HEAD, or none when HEAD has no plugins/."""
    mode = tree_entries(root, "HEAD").get(PLUGINS_DIR)
    if mode is None:
        return {}
    if mode != TREE:
        raise CheckError(f"{PLUGINS_DIR} is not a directory at HEAD")
    return tree_entries(root, f"HEAD:{PLUGINS_DIR}")


def is_plugin(root: Path, name: str, mode: str | None) -> bool:
    """Whether plugins/<name> at HEAD is a plugin; fails for one that is not checkable.

    An absent entry, or a regular file such as a README, is no plugin. A symlink, a
    submodule, a name outside the plugin name rule, or a directory without a regular
    manifest fails, so such a change cannot drop out of the check.
    """
    if mode is None or mode in REGULAR:
        return False
    where = f"{PLUGINS_DIR}/{name}"
    if mode == SYMLINK:
        raise CheckError(f"{where} is a symlink at HEAD; a plugin must be a directory")
    if mode != TREE:
        raise CheckError(f"{where} is not a directory at HEAD (mode {mode})")
    if not PLUGIN_NAME.fullmatch(name):
        raise CheckError(f"{PLUGINS_DIR}/{name!r} does not fit the plugin name rule")
    manifest = tree_entries(root, f"HEAD:{where}").get(PLUGIN_MANIFEST)
    if manifest not in REGULAR:
        raise CheckError(f"{where}/ has no regular {PLUGIN_MANIFEST} at HEAD")
    return True


def plugin_dirs(root: Path) -> list[str]:
    """Every plugin directory under plugins/ at HEAD, sorted."""
    entries = head_plugins(root)
    return sorted(name for name, mode in entries.items() if is_plugin(root, name, mode))


def changed_plugins(root: Path, base: str) -> list[str]:
    """The plugin directories that differ from `base` and still exist at HEAD."""
    names = git(
        root, "diff", "-z", "--name-only", "--no-renames", base, "HEAD", "--", PLUGINS_DIR
    )
    # plugins/<name> itself counts too: it is how a symlink or a file in its place shows.
    touched = {
        parts[1]
        for parts in (n.split("/") for n in names.split("\0") if n)
        if len(parts) >= 2 and parts[0] == PLUGINS_DIR
    }
    entries = head_plugins(root)
    return sorted(name for name in touched if is_plugin(root, name, entries.get(name)))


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
    listed = git(root, "ls-tree", "-z", "--name-only", base, "--", path)
    if not listed.strip("\0"):
        return None
    return parse_manifest(git(root, "show", f"{base}:{path}"), f"{path} at {base[:12]}")


def api_base(root: Path, env: dict[str, str], base: str) -> str:
    """The commit whose manifests the slopvac_api rule compares against.

    On a pull request that is the PR base. In the merge queue, `base` also holds the
    entries queued ahead of this one. The ruleset "main: PR and CI" sets the queue's
    merge_method to SQUASH, the only method the repository allows. So GitHub builds each
    entry's queue commit as one squash commit whose only parent is the previous entry's
    queue commit, or the base for the first entry. Comparing HEAD with its parent then
    measures this entry alone. A queue commit with any other parent count fails, since
    that assumption no longer holds.
    """
    if env.get("EVENT_NAME") != "merge_group":
        return base
    commits = git(root, "rev-list", "--parents", "-n", "1", "HEAD").split()
    if len(commits) != 2:
        raise CheckError(
            f"the merge-queue commit has {len(commits) - 1} parents; "
            "the slopvac_api rule expects a squash commit with one parent"
        )
    return commits[1]


def top_changelog_version(text: str) -> str | None:
    """Return the version in the top version heading, skipping fenced code blocks."""
    fence: str | None = None
    for line in text.splitlines():
        marker = FENCE.match(line)
        rest = line[marker.end() :] if marker else ""
        if fence is not None:
            # A closing fence uses the same character, is at least as long and has no info.
            closes = marker and marker[1][0] == fence[0] and len(marker[1]) >= len(fence)
            if closes and not rest.strip():
                fence = None
            continue
        # A backtick fence's info string has no backtick; otherwise it is inline code.
        if marker and not (marker[1][0] == "`" and "`" in rest):
            fence = marker[1]
            continue
        heading = VERSION_HEADING.match(line)
        if heading:
            return heading[1]
    return None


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
    """The current title of the PR, from the API, so a re-run sees a corrected title."""
    if env.get("EVENT_NAME") == "pull_request":
        number = env.get("PR_NUMBER", "")
        if not PR_NUMBER.fullmatch(number):
            raise CheckError(f"PR_NUMBER {number!r} is not a pull request number")
    else:
        number = str(queue_pr_number(env.get("QUEUE_REF", "")))
    # The pulls endpoint needs `pull-requests: read`, which the workflow grants.
    text = gh("api", f"repos/{env['REPO']}/pulls/{number}")
    try:
        pull = json.loads(text)
    except json.JSONDecodeError as error:
        raise CheckError(f"pull request {number} is not JSON: {error}") from error
    title = pull.get("title") if isinstance(pull, dict) else None
    if not isinstance(title, str):
        raise CheckError(f"pull request {number} has no string title")
    return title.strip()


def plugin_dir(root: Path, name: object) -> Path:
    """plugins/<name> as a real directory inside plugins/, never through a symlink."""
    if not isinstance(name, str) or not PLUGIN_NAME.fullmatch(name):
        raise CheckError(f"{name!r} is not a plugin directory name")
    plugins = root / PLUGINS_DIR
    directory = plugins / name
    for path, where in ((plugins, PLUGINS_DIR), (directory, f"{PLUGINS_DIR}/{name}")):
        try:
            mode = path.lstat().st_mode
        except FileNotFoundError:
            raise CheckError(f"{where} does not exist") from None
        if not stat.S_ISDIR(mode):
            raise CheckError(f"{where} is not a directory")
    return directory


def read_regular(path: Path, where: str, required: bool) -> str | None:
    """The text of a regular file; a symlink or any other kind of entry fails."""
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        if required:
            raise CheckError(f"{where} does not exist") from None
        return None
    if not stat.S_ISREG(mode):
        raise CheckError(f"{where} is not a regular file")
    # O_NOFOLLOW refuses a symlink that appears between the check and the open.
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(descriptor, encoding="utf-8") as handle:
        return handle.read()


def selected_dirs(root: Path, env: dict[str, str]) -> list[tuple[str, Path]]:
    """The plugins in DIRS, each with its checked directory."""
    try:
        names = json.loads(env.get("DIRS", "[]"))
    except json.JSONDecodeError as error:
        raise CheckError(f"DIRS is not JSON: {error}") from error
    if not isinstance(names, list):
        raise CheckError("DIRS is not a JSON list")
    return [(name, plugin_dir(root, name)) for name in names]


def metadata(root: Path, env: dict[str, str]) -> list[str]:
    dirs = selected_dirs(root, env)
    base = env.get("BASE_SHA") or None
    against = api_base(root, env, base) if base is not None else None
    cached: list[str] = []

    def title() -> str:
        if not cached:
            cached.append(pr_title(env))
        return cached[0]

    problems: list[str] = []
    for name, directory in dirs:
        where = f"{PLUGINS_DIR}/{name}/{PLUGIN_MANIFEST}"
        text = read_regular(directory / PLUGIN_MANIFEST, where, required=True)
        assert text is not None
        head = parse_manifest(text, where)
        changelog = read_regular(
            directory / CHANGELOG, f"{PLUGINS_DIR}/{name}/{CHANGELOG}", required=False
        )
        problems += version_problems(name, head, changelog)
        if against is not None:
            problem = api_problem(name, head, base_manifest(root, against, name), title)
            if problem:
                problems.append(problem)
        say(f"plugins/{name}: version {head.version}, slopvac_api {head.slopvac_api}")
    return problems


# --- release --------------------------------------------------------------------


def stable_tags(text: str) -> list[str]:
    """The tags of the published, non-prerelease releases in a `--slurp` listing.

    Every page must be a list of release objects. Each record needs a string
    `tag_name`, an `assets` list and a boolean for each release-state flag the filter
    reads; anything else fails rather than reading as no release.
    """
    try:
        pages = json.loads(text)
    except json.JSONDecodeError as error:
        raise CheckError(f"the release listing is not JSON: {error}") from error
    # An empty repository still prints one empty page, so no page means the read failed.
    if not isinstance(pages, list) or not pages:
        raise CheckError("the release listing is not a non-empty list of pages")
    tags = []
    for page_number, page in enumerate(pages, 1):
        if not isinstance(page, list):
            raise CheckError(f"the release listing page {page_number} is not a list")
        for index, record in enumerate(page):
            where = f"the release listing page {page_number} record {index}"
            if not isinstance(record, dict):
                raise CheckError(f"{where} is not an object")
            tag = record.get("tag_name")
            draft = record.get("draft")
            prerelease = record.get("prerelease")
            if not isinstance(tag, str):
                raise CheckError(f"{where} has no string tag_name")
            if not isinstance(draft, bool) or not isinstance(prerelease, bool):
                raise CheckError(f"{where} has no boolean draft and prerelease")
            if not isinstance(record.get("assets"), list):
                raise CheckError(f"{where} has no assets list")
            if not draft and not prerelease:
                tags.append(tag)
    return tags


def latest_v3_tag(repo: str) -> str | None:
    """The newest published stable v3 release tag, by version, or None."""
    listed = gh("api", "--paginate", "--slurp", f"repos/{repo}/releases")
    tags = [t for t in stable_tags(listed) if V3_TAG.fullmatch(t)]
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
    release_signing.verify_trusted(
        archive,
        release_signing.PUBKEY,
        release_signing.trusted_comment(archive.name, version),
    )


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
            f"::notice::{escape_workflow_data(repo)} has no published v3 release yet, so "
            "the plugins are not checked against a released binary"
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
        [str(binary), "--version"],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=False,
    )
    if done.returncode != 0:
        raise CheckError(f"{tag}: `slopvac --version` exited {done.returncode}")
    try:
        release_smoke.expect_version(tag, done.stdout)
    except ValueError as error:
        raise CheckError(f"{tag}: {error}") from error
    print(f"Checking against the {tag} release binary")
    return {"found": "true", "tag": tag, "bin": str(binary)}


# --- run ------------------------------------------------------------------------


# `plugins build` refuses to run without SOURCE_DATE_EPOCH, which sets the statement's
# notBefore time. Fixing it makes two builds of one tree comparable.
BUILD_EPOCH = "1700000000"
# `plugins build` needs a key id and a target name, but only writes them into the unsigned
# statement; it reads no key and needs no secret or network. These stand-ins are fixed
# for the same reason as the epoch.
BUILD_KEY_ID = "0123456789ABCDEF"
BUILD_TARGET = "oci://registry.invalid/slopvac-ci/"
# Build output lives under the plugin's top-level `target` directory.
LAYOUT_SUBPATH = Path("target") / "plugin"
# The form of an OCI manifest digest that `plugins build` writes. Two builds that both write
# an empty or malformed digest must not pass as equal.
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
# What clap prints, with its usage exit code, when a release predates the `build`
# subcommand. Only this answer skips the release double-build; any other probe failure
# is a problem.
UNKNOWN_SUBCOMMAND = "unrecognized subcommand 'build'"
USAGE_EXIT = 2


def layout_digest(layout: Path) -> str:
    """The manifest digest that the layout's `index.json` names."""
    try:
        index = json.loads((layout / "index.json").read_text(encoding="utf-8"))
        digest = index["manifests"][0]["digest"]
    except (OSError, ValueError, LookupError, TypeError) as error:
        raise CheckError(f"{layout}: cannot read a manifest digest from index.json: {error}") from error
    if not isinstance(digest, str) or not DIGEST.fullmatch(digest):
        raise CheckError(f"{layout}: the index.json manifest digest is not a sha256 OCI digest")
    return digest


class BuildFailed(Exception):
    """One build attempt did not produce a layout digest."""


def copy_inputs(directory: Path, copy: Path) -> None:
    """Copy the plugin as the builder would see it: all but the top-level `target`.

    Only the top-level output directory is left out; a nested `target` is an input.
    A top-level `target` that is not a real directory is refused, because leaving it out
    would hide it from the builder. Symlinks are copied as links, so the builder
    validates them itself.
    """
    top = directory / "target"
    if top.is_symlink() or (top.exists() and not top.is_dir()):
        raise BuildFailed("the top-level `target` entry is not a directory")

    def skip(current: str, names: list[str]) -> set[str]:
        return {"target"} & set(names) if Path(current) == directory else set()

    shutil.copytree(directory, copy, ignore=skip, symlinks=True)


def build_once(directory: Path, name: str, slopvac: str, scratch: Path) -> str:
    """Build a fresh copy of the plugin and return its layout digest."""
    copy = scratch / name
    copy_inputs(directory, copy)
    env = {**os.environ, "SOURCE_DATE_EPOCH": BUILD_EPOCH}
    code = execute(
        [slopvac, "plugins", "build", str(copy), "--to", BUILD_TARGET + name,
         "--key-id", BUILD_KEY_ID],
        env,
    )
    if code != 0:
        kind = "incomplete" if code == 2 else "failed"
        raise BuildFailed(f"`plugins build` {kind} (exit {code})")
    try:
        return layout_digest(copy / LAYOUT_SUBPATH)
    except CheckError as error:
        raise BuildFailed(f"`plugins build` exited 0 but {error}") from error


def probe(argv: Sequence[str]) -> tuple[int, str]:
    """Run a short command and return its exit code and combined output."""
    done = subprocess.run(
        list(argv),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    return done.returncode, done.stdout.decode("utf-8", "replace")


def release_build_support(slopvac: str) -> bool | str:
    """Whether a release binary has `plugins build`: True, False, or a problem.

    Only clap's unknown-subcommand answer means the release predates the command.
    Any other failure of the probe is reported, not skipped.
    """
    code, output = probe([slopvac, "plugins", "build", "--help"])
    if code == 0:
        return True
    if code == USAGE_EXIT and any(
        line.startswith("error") and UNKNOWN_SUBCOMMAND in line for line in output.splitlines()
    ):
        return False
    return f"`plugins build --help` failed (exit {code})"


def double_build(
    directory: Path, name: str, slopvac: str, label: str, release: bool = False
) -> list[str]:
    """Build the plugin twice, each in its own copy, and report differing layout digests.

    The HEAD binary always builds. Only a release binary that predates `plugins build`
    is skipped, with a notice.
    """
    title = f"{label}: slopvac plugins build plugins/{name} (twice)"
    print(f"::group::{escape_workflow_data(title)}")
    digests: list[str] = []
    try:
        if release:
            support = release_build_support(slopvac)
            if isinstance(support, str):
                return [f"plugins/{name}: the {label} binary: {support}"]
            if not support:
                print(
                    f"::notice::the {escape_workflow_data(label)} release has no "
                    f"`plugins build`, so plugins/{escape_workflow_data(name)} is not "
                    "double-built with it"
                )
                return []
        with tempfile.TemporaryDirectory(prefix="plugins-build-") as temp:
            for attempt in (1, 2):
                scratch = Path(temp) / str(attempt)
                scratch.mkdir()
                try:
                    digests.append(build_once(directory, name, slopvac, scratch))
                except (BuildFailed, OSError, shutil.Error) as error:
                    slots = [*digests, "unavailable", "unavailable"][:2]
                    return [
                        (
                            f"plugins/{name}: build attempt {attempt} of 2 with the {label} "
                            f"binary: {error}; layout digests: first {slots[0]}, "
                            f"second {slots[1]}"
                        )
                    ]
    finally:
        print("::endgroup::")
    if digests[0] != digests[1]:
        return [
            (
                f"plugins/{name}: two `plugins build` runs gave different OCI layout "
                f"digests with the {label} binary: {digests[0]} and {digests[1]}"
            )
        ]
    return []


def run_checks(
    root: Path, env: dict[str, str], slopvac: str, label: str, release: bool = False
) -> list[str]:
    problems: list[str] = []
    for name, directory in selected_dirs(root, env):
        for command in ("validate", "test"):
            title = f"{label}: slopvac plugins {command} plugins/{name}"
            print(f"::group::{escape_workflow_data(title)}")
            code = execute([slopvac, "plugins", command, str(directory)])
            print("::endgroup::")
            if code != 0:
                kind = "incomplete" if code == 2 else "failed"
                problems.append(
                    f"plugins/{name}: `plugins {command}` {kind} with the {label} binary "
                    f"(exit {code})"
                )
        problems.extend(double_build(directory, name, slopvac, label, release))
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
    run.add_argument(
        "--release",
        action="store_true",
        help="the binary is a published release, which may predate `plugins build`",
    )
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
            problems = run_checks(args.root, env, args.slopvac, args.label, args.release)
    except CheckError as error:
        problems = [str(error)]
    for problem in problems:
        print(f"::error::{escape_workflow_data(problem)}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
