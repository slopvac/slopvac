from __future__ import annotations

import importlib.util
import json
import re
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Callable
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
provenance = importlib.util.module_from_spec(SPEC)
sys.modules.setdefault(SPEC.name, provenance)
SPEC.loader.exec_module(provenance)

CONFIG = json.loads((ROOT / "release-please-config.json").read_text(encoding="utf-8"))
MANIFEST = json.loads(
    (ROOT / ".release-please-manifest.json").read_text(encoding="utf-8")
)
ROOT_PACKAGE = CONFIG["packages"]["."]
PLUGIN_PATHS = [path for path in CONFIG["packages"] if path != "."]
# Keys that switch release-please into candidate mode. Only the root package may
# carry them, so the plugin packages keep cutting plain releases.
CANDIDATE_KEYS = {"versioning", "prerelease", "prerelease-type", "tag-separator"}


def _setting(package: dict, key: str, default=None):
    """A package setting, falling back to the top level as release-please does."""
    return package.get(key, CONFIG.get(key, default))


def _tag(package: dict, version: str) -> str:
    """The tag release-please 17 cuts for ``version`` (TagName.toString)."""
    v = "v" if _setting(package, "include-v-in-tag", True) else ""
    component = package.get("component")
    if component and _setting(package, "include-component-in-tag", True):
        return f"{component}{_setting(package, 'tag-separator', '-')}{v}{version}"
    return f"{v}{version}"


def _extra_files() -> list[dict]:
    return [f for f in ROOT_PACKAGE["extra-files"] if isinstance(f, dict)]


def test_every_workspace_crate_version_is_bumped_in_cargo_lock():
    crates = {
        p.name for p in (ROOT / "crates").iterdir() if (p / "Cargo.toml").is_file()
    }
    bumped = {
        f["jsonpath"].split("'")[1] for f in _extra_files() if f["path"] == "Cargo.lock"
    }
    assert crates == bumped


def test_workspace_version_is_bumped_in_cargo_toml():
    paths = {(f["path"], f["jsonpath"]) for f in _extra_files() if f["type"] == "toml"}
    assert ("Cargo.toml", "$.workspace.package.version") in paths


def test_the_root_package_cuts_rc_prereleases():
    assert ROOT_PACKAGE["versioning"] == "prerelease"
    assert ROOT_PACKAGE["prerelease"] is True
    assert ROOT_PACKAGE["prerelease-type"] == "rc"


def test_the_candidate_tag_keeps_the_rc_prefix():
    # publish-pypi.yml, the candidate-signing environment, the rc/v* ruleset and
    # the provenance gate all match rc/vX.Y.Z-rc.N.
    tag = _tag(ROOT_PACKAGE, "3.0.0-rc.4")
    assert tag == "rc/v3.0.0-rc.4"
    assert provenance.tag_kind(tag) == "rc"
    candidate = provenance.parse_candidate_tag(tag)
    assert (candidate.cargo_version, candidate.pypi_version) == ("3.0.0-rc.4", "3.0.0rc4")


def test_the_manifest_holds_the_last_candidate_so_the_next_bump_increments_n():
    # The prerelease strategy bumps X.Y.Z-rc.N to X.Y.Z-rc.N+1. A stable version
    # here would restart the count at rc.1 and reuse a published PyPI version.
    version = MANIFEST["."]
    assert re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*", version)
    assert provenance.tag_kind(_tag(ROOT_PACKAGE, version)) == "rc"


def test_no_release_as_pins_a_version():
    # A left-over release-as would cut the same version again after it ships.
    assert "release-as" not in CONFIG
    assert all("release-as" not in p for p in CONFIG["packages"].values())


def test_candidate_mode_is_set_on_the_root_package_only():
    assert not CANDIDATE_KEYS & set(CONFIG)
    for path in PLUGIN_PATHS:
        assert not CANDIDATE_KEYS & set(CONFIG["packages"][path]), path


def _extra_file_paths() -> set[str]:
    return {f if isinstance(f, str) else f["path"] for f in ROOT_PACKAGE["extra-files"]}


# release-please's Generic updater rewrites the version on each marker line and
# keeps whatever precedes it, a literal `v` included.
_MARKER = "x-release-please-version"
_SEMVER = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?")


def _generic_bump(text: str, version: str) -> str:
    """release-please's Generic updater: a marker line, or a start/end block, takes the version."""
    out: list[str] = []
    in_block = False
    for line in text.splitlines(keepends=True):
        if "x-release-please-start-version" in line:
            in_block = True
        elif "x-release-please-end" in line:
            in_block = False
        elif in_block or _MARKER in line:
            line = _SEMVER.sub(version, line)
        out.append(line)
    return "".join(out)


def test_a_prerelease_bump_cannot_rewrite_the_readme_hook_ref():
    # The pre-commit example pins `rev: vX.Y.Z`. A candidate bump would write
    # `v3.0.0-rc.4`, a tag that does not exist: candidates are tagged rc/v...
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    hook = next(line for line in readme.splitlines() if line.strip().startswith("rev: v"))
    bumped = readme
    if "README.md" in _extra_file_paths():
        bumped = _generic_bump(readme, "3.0.0-rc.4")
    assert hook in bumped.splitlines()
    assert "v3.0.0-rc.4" not in bumped


def test_no_candidate_bump_writes_a_v_prefixed_tag_ref():
    # Any marker line in a bumped file whose version follows a `v` is a tag ref,
    # and no `vX.Y.Z-rc.N` tag exists.
    for path in _extra_file_paths():
        text = (ROOT / path).read_text(encoding="utf-8")
        for line in _generic_bump(text, "3.0.0-rc.4").splitlines():
            assert "v3.0.0-rc.4" not in line, (path, line)


def _promote_section() -> str:
    text = (ROOT / "docs" / "release" / "candidates.md").read_text(encoding="utf-8")
    return text.split("## Promote to stable", 1)[1].split("\n## ", 1)[0]


def test_the_promotion_doc_tracks_the_version_only_gate():
    # The gate accepts version-only differences (slopvac-8l4.13.127), so the
    # doc no longer calls stable promotion blocked. It keeps the path that cuts
    # the final candidate from the stable release PR.
    section = _promote_section()
    assert "slopvac-8l4.13.127" not in section
    assert "Stable promotion of an automated candidate is blocked" not in section
    assert "differs only in the version that release-please promotes" in section
    assert "release-please--branches--main" in section
    assert "git push origin rc/v" in section
    assert "in one pull request" not in section


# The tests that hold only while the root package is in candidate mode. The
# going-stable pull request rewrites each to its stable-mode invariant.
RC_MODE_TESTS = (
    "test_the_root_package_cuts_rc_prereleases",
    "test_the_candidate_tag_keeps_the_rc_prefix",
    "test_the_manifest_holds_the_last_candidate_so_the_next_bump_increments_n",
    "test_a_prerelease_bump_cannot_rewrite_the_readme_hook_ref",
    "test_no_candidate_bump_writes_a_v_prefixed_tag_ref",
)


def test_the_promotion_doc_names_the_rc_mode_tests_it_changes():
    section = _promote_section()
    assert "tests/test_release_please_config.py" in section
    for name in RC_MODE_TESTS:
        assert callable(globals().get(name)), name
        assert f"`{name}`" in section, name


def test_the_promotion_pins_the_stable_version_with_release_as():
    # A Release-As footer wins over the computed bump, and the newest one in
    # range wins. A replayed `Release-As: X.Y.Z-rc.N` would make the stable release PR
    # propose a candidate again, so the promotion commit pins X.Y.Z itself and
    # the steps check the version the release PR proposes.
    section = _promote_section()
    assert re.search(r"`Release-As: X\.Y\.Z`", section)
    assert "Release-As: X.Y.Z-rc.N" in section
    assert "git show \"$head:.release-please-manifest.json\"" in section
    tag_step = section.index("git tag rc/vX.Y.Z-rc.N")
    assert section.index(".release-please-manifest.json\"") < tag_step


def test_plugin_tags_are_unchanged():
    assert PLUGIN_PATHS
    for path in PLUGIN_PATHS:
        package = CONFIG["packages"][path]
        tag = _tag(package, "0.2.0")
        assert tag == f"{package['component']}-v0.2.0", path
        assert provenance.tag_kind(tag) is None, path
        assert path in ROOT_PACKAGE["exclude-paths"], path


def _release_pr_title(package: dict, version: str) -> str:
    """The title release-please 17 gives a component release PR (PullRequestTitle.toString).

    ``${component}`` expands to `` <component>`` with its own leading space, so a
    pattern that adds a space before it doubles the space.
    """
    pattern = package["pull-request-title-pattern"]
    component = f" {package['component']}" if package.get("component") else ""
    return pattern.replace("${component}", component).replace("${version}", version).strip()


@pytest.mark.parametrize("path", PLUGIN_PATHS)
def test_a_plugin_release_pr_title_has_single_spaces(path):
    title = _release_pr_title(CONFIG["packages"][path], "0.1.0")
    assert title == f"chore: release {CONFIG['packages'][path]['component']} 0.1.0"
    assert "  " not in title


# Port of `generateMatchPattern` from release-please 17.13.1,
# src/util/pull-request-title.ts (tag v17.13.1), which `PullRequestTitle.parse`
# uses to match a release PR title. The regex fragments are copied verbatim from
# upstream. The brackets and parentheses are escaped everywhere (a global regex
# since 17.6.0's first-occurrence `String.replace`), the placeholders at their first
# occurrence. The two changes: `(?<name>` is `(?P<name>` in Python, and the `-` in
# `[\w-./]` is escaped because Python rejects `\w-.` as a range. Bumping
# release-please in this repository needs this port re-checked against the new tag.
def _title_match_pattern(pattern: str) -> re.Pattern[str]:
    def sub(text: str, old: str, new: str) -> str:
        return text.replace(old, new, 1)

    text = pattern
    for old, new in (("[", "\\["), ("]", "\\]"), ("(", "\\("), (")", "\\)")):
        text = text.replace(old, new)
    for old, new in (
        ("${scope}", "(\\((?P<branch>[\\w\\-./]+)\\))?"),
        ("${component}", " ?(?P<component>@?[\\w\\-./]*)?"),
        ("${version}", "v?(?P<version>[0-9].*)"),
        ("${branch}", "(?P<branch>[\\w\\-./]+)?"),
    ):
        text = sub(text, old, new)
    return re.compile(f"^{text}$")


def _parse_title(title: str, pattern: str) -> dict[str, str] | None:
    match = _title_match_pattern(pattern).match(title)
    if match is None:
        return None
    return {"component": match["component"], "version": match["version"]}


# The title of the open release PRs before the pattern fix: two spaces.
_DOUBLE_SPACE = "chore: release  {component} 0.1.0"


@pytest.mark.parametrize("path", PLUGIN_PATHS)
def test_release_please_parses_the_single_space_plugin_title(path):
    """Match the plugin titles with the ported 17.13.1 ``PullRequestTitle`` parser.

    The old double-space form must not parse: release-please leaves the title
    of an open release PR alone when its body is unchanged, so #1019 and #1028
    need a retitle right after this change merges.
    """
    package = CONFIG["packages"][path]
    component = package["component"]
    pattern = package["pull-request-title-pattern"]
    title = _release_pr_title(package, "0.1.0")
    assert title == f"chore: release {component} 0.1.0"
    assert _parse_title(title, pattern) == {"component": component, "version": "0.1.0"}
    old = _DOUBLE_SPACE.format(component=component)
    assert _parse_title(old, pattern) is None, "the double-space title must not parse"


def test_the_ported_title_parser_matches_upstream_on_known_titles():
    # Upstream's default pattern parses its own default titles.
    default = "chore${scope}: release${component} ${version}"
    assert _parse_title("chore: release 1.2.3", default) == {
        "component": "",
        "version": "1.2.3",
    }
    assert _parse_title("chore(main): release foo 1.2.3", default) == {
        "component": "foo",
        "version": "1.2.3",
    }


# release-please rewrites a lockfile entry through the toml extra-file
# `$.package[?(@.name.value=='NAME')].version`, writing Version.toString().
_LOCK_ENTRY = re.compile(r"\$\.package\[\?\(@\.name\.value=='([^']+)'\)\]\.version")


def _repo_path(package_path: str, file: str) -> str:
    """Where release-please's addPath puts an extra-file of ``package_path``."""
    if package_path == "." or file.startswith("/"):
        return file.lstrip("/")
    return f"{package_path}/{file}"


def _bump_lock_entry(text: str, name: str, version: str) -> str:
    entry = re.compile(
        rf'(\[\[package\]\]\nname = "{re.escape(name)}"\nversion = ")[^"]*(")'
    )
    bumped, count = entry.subn(rf"\g<1>{version}\g<2>", text)
    assert count == 1, name
    return bumped


def _bumps(package_path: str, version: str) -> dict[str, Callable[[str], str]]:
    """The rewrite of each file a release PR of ``package_path`` changes."""
    package = CONFIG["packages"][package_path]
    bumps: dict[str, Callable[[str], str]] = {}
    if package["release-type"] == "python":
        # The python strategy's PyProjectToml updater sets project.version.
        bumps[_repo_path(package_path, "pyproject.toml")] = lambda text: re.sub(
            r'(?m)^version = "[^"]*"', f'version = "{version}"', text, count=1
        )
    for entry in package.get("extra-files", []):
        if isinstance(entry, str):
            bumps[_repo_path(package_path, entry)] = lambda text: _generic_bump(
                text, version
            )
            continue
        if entry["type"] == "generic":
            bumps[_repo_path(package_path, entry["path"])] = lambda text: _generic_bump(
                text, version
            )
            continue
        match = _LOCK_ENTRY.fullmatch(entry["jsonpath"])
        if entry["type"] == "toml" and match:
            path = _repo_path(package_path, entry["path"])
            previous = bumps.get(path, lambda text: text)
            bumps[path] = lambda text, name=match[1], previous=previous: (
                _bump_lock_entry(previous(text), name, version)
            )
    return bumps


def _uv_workspace_files() -> set[str]:
    pyproject = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    members = pyproject["tool"]["uv"]["workspace"]["members"]
    return {"pyproject.toml", "uv.lock", *(f"{m}/pyproject.toml" for m in members)}


@pytest.mark.skipif(shutil.which("uv") is None, reason="needs uv")
@pytest.mark.parametrize(
    ("package_path", "version"),
    [(".", "3.0.0-rc.9"), ("packages/slopvac-plugin", "0.2.0")],
)
def test_a_release_pr_keeps_uv_lock_in_step(tmp_path, package_path, version):
    # release-gate.yml runs `uv run --locked`, which refuses a lockfile whose
    # editable workspace versions differ from the members' pyproject.toml.
    bumps = _bumps(package_path, version)
    for name in _uv_workspace_files() | set(bumps):
        target = tmp_path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        text = (ROOT / name).read_text(encoding="utf-8")
        target.write_text(bumps.get(name, lambda t: t)(text), encoding="utf-8")
    done = subprocess.run(
        ["uv", "lock", "--check", "--offline", "--directory", str(tmp_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr


INTEGRATION_PINS = {
    "integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml": 1,
    "integrations/trunk/linters/slopvac/plugin.yaml": 2,
}
_PIN = re.compile(r"(?:slopvac==|known_good_version: )(?P<v>[0-9A-Za-z.+-]+)")


def test_release_please_rewrites_every_integration_pin():
    """A candidate bump moves each MegaLinter and Trunk pin through the generic updater."""
    generic = {f["path"] for f in _extra_files() if f.get("type") == "generic"}
    for path, count in INTEGRATION_PINS.items():
        assert path in generic, path
        text = (ROOT / path).read_text(encoding="utf-8")
        before = [m["v"] for m in _PIN.finditer(text)]
        assert len(before) == count, path
        bumped = _generic_bump(text, "9.8.7-rc.6")
        assert [m["v"] for m in _PIN.finditer(bumped)] == ["9.8.7-rc.6"] * count, path
        assert bumped.replace("9.8.7-rc.6", before[0]) == text, path
