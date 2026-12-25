"""Every `github:` tool in mise.toml has a release asset for linux-arm64.

`github:DevinR528/cargo-sort` ships no linux-arm64 asset, so `mise install` failed on
arm64 Linux. A parse of mise.toml is cheaper than an arm64 runner and catches the same
mistake at the pin. A `github:` tool passes when its exact name and version are listed
below, after someone checked that release for an aarch64 Linux asset, or when its `os`
list leaves out Linux arm64. Otherwise use a backend that builds from source.
"""

from __future__ import annotations

import tomllib

from tests.test_ci_routing import ROOT

TOOLS = tomllib.loads((ROOT / "mise.toml").read_text())["tools"]
# (tool, version) pairs whose release carries an aarch64-unknown-linux asset.
HAS_LINUX_ARM64_ASSET = {
    ("github:sharkdp/hyperfine", "2.0.0"),
    ("github:Boshen/cargo-shear", "1.14.1"),
}
LINUX_ARM64_NAMES = {"linux", "linux-arm64"}


def version_of(spec: str | dict) -> str:
    return spec if isinstance(spec, str) else str(spec.get("version", ""))


def excludes_linux_arm64(spec: str | dict) -> bool:
    """True when an `os` list is set and no entry enables Linux arm64."""
    if not isinstance(spec, dict) or "os" not in spec:
        return False
    names = spec["os"]
    if not isinstance(names, list) or not all(isinstance(n, str) for n in names):
        return False
    return not LINUX_ARM64_NAMES & set(names)


def tools_that_may_lack_linux_arm64(tools: dict) -> list[str]:
    return [
        name
        for name, spec in tools.items()
        if name.startswith("github:")
        and not excludes_linux_arm64(spec)
        and (name, version_of(spec)) not in HAS_LINUX_ARM64_ASSET
    ]


def test_every_github_tool_has_a_linux_arm64_asset_or_excludes_the_platform():
    assert tools_that_may_lack_linux_arm64(TOOLS) == []


def test_the_guard_rejects_what_it_should():
    sort = "github:DevinR528/cargo-sort"
    cases = {
        "an unchecked tool": {sort: "2.1.4"},
        "a linux os filter still enables arm64": {sort: {"version": "2.1.4", "os": ["linux"]}},
        "a linux-arm64 os filter": {sort: {"version": "2.1.4", "os": ["linux-arm64", "macos"]}},
        "a scalar os string is not a list": {sort: {"version": "2.1.4", "os": "linux"}},
        "a checked tool at another version": {"github:sharkdp/hyperfine": "2.1.0"},
        "a checked tool at another version, table form": {
            "github:Boshen/cargo-shear": {"version": "1.15.0"}
        },
    }
    for label, tools in cases.items():
        assert tools_that_may_lack_linux_arm64(tools) == list(tools), label


def test_the_guard_accepts_what_it_should():
    ok = {
        "github:sharkdp/hyperfine": "2.0.0",
        "github:Boshen/cargo-shear": {"version": "1.14.1"},
        "github:DevinR528/cargo-sort": {"version": "2.1.4", "os": ["macos", "linux-x64"]},
        "cargo:cargo-sort": "2.1.4",
    }
    assert tools_that_may_lack_linux_arm64(ok) == []


def test_cargo_sort_builds_from_crates_io():
    assert "github:DevinR528/cargo-sort" not in TOOLS
    assert TOOLS["cargo:cargo-sort"] == "2.1.5"
