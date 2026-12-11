"""Every `github:` tool in mise.toml has a release asset for linux-arm64.

`github:DevinR528/cargo-sort` ships no linux-arm64 asset, so `mise install` failed on
arm64 Linux. A parse of mise.toml is cheaper than an arm64 runner and catches the same
mistake at the pin: a new `github:` tool must be listed here once someone has checked
its release, or declare `os` limits, or use a backend that builds from source.
"""

from __future__ import annotations

import tomllib

from tests.test_ci_routing import ROOT

TOOLS = tomllib.loads((ROOT / "mise.toml").read_text())["tools"]
# Releases checked to carry an aarch64-unknown-linux asset.
HAS_LINUX_ARM64_ASSET = {"github:sharkdp/hyperfine", "github:Boshen/cargo-shear"}


def test_every_github_tool_has_a_linux_arm64_asset_or_a_platform_limit():
    for name, spec in TOOLS.items():
        if not name.startswith("github:"):
            continue
        limited = isinstance(spec, dict) and "os" in spec
        assert limited or name in HAS_LINUX_ARM64_ASSET, name


def test_cargo_sort_builds_from_crates_io():
    assert "github:DevinR528/cargo-sort" not in TOOLS
    assert TOOLS["cargo:cargo-sort"] == "2.1.4"
