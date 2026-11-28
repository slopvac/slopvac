"""The rule pages match what the binary ships and what its reports link to.

The oracle is the ``rules`` command of the binary built from this checkout. It is not
the generator's own loader and not the 2.x rule files.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site


def _built_catalogue() -> dict:
    """``slopvac rules --format json``, run by cargo in an empty directory."""
    prebuilt = os.environ.get("SLOPVAC_BIN")
    command = (
        [prebuilt]
        if prebuilt
        else [
            "cargo", "run", "--quiet", "--locked",
            "--manifest-path", str(ROOT / "Cargo.toml"),
            "-p", "slopvac", "--",
        ]
    )  # fmt: skip
    with tempfile.TemporaryDirectory() as tmp:
        result = subprocess.run(
            [*command, "rules", "--format", "json"],
            cwd=tmp,
            capture_output=True,
            text=True,
            check=False,
        )
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


@pytest.fixture(scope="module")
def catalogue() -> dict:
    return _built_catalogue()


@pytest.fixture(scope="module")
def pages() -> dict[str, str]:
    return build_site.build(build_site.load_site())


def _core_ids(catalogue: dict) -> list[str]:
    return sorted(r["id"] for r in catalogue["rules"] if r["id"].startswith("core:"))


def test_the_catalogue_lists_the_rules_this_test_covers(catalogue: dict) -> None:
    ids = _core_ids(catalogue)
    assert "core:terms.casing" in ids
    assert "core:orwell.not-un" in ids


def test_every_core_rule_of_the_built_catalogue_has_a_generated_page(
    catalogue: dict, pages: dict[str, str]
) -> None:
    missing = []
    for rule in catalogue["rules"]:
        if not rule["id"].startswith("core:"):
            continue
        local = rule["id"].removeprefix("core:")
        category = rule["category"]
        # The link a report carries: the category once, then the local id without it.
        name = local.removeprefix(f"{category}.")
        if f"rules/{category}/{name}.md" not in pages:
            missing.append(rule["id"])
    assert missing == []


def test_every_rule_page_belongs_to_a_core_rule_of_the_catalogue(
    catalogue: dict, pages: dict[str, str]
) -> None:
    expected = {
        f"rules/{r['category']}/{r['id'].removeprefix('core:').removeprefix(r['category'] + '.')}.md"
        for r in catalogue["rules"]
        if r["id"].startswith("core:")
    }
    generated = {
        path
        for path in pages
        if path.startswith("rules/") and not path.endswith("index.md")
    }
    assert generated == expected


def test_the_page_of_a_rule_sits_at_the_url_the_binary_prints(
    catalogue: dict,
) -> None:
    site = build_site.load_site()
    for rule in catalogue["rules"]:
        if rule["id"].startswith("core:"):
            local = rule["id"].removeprefix("core:")
            assert build_site.rule_url(rule["category"], local, site) == rule["url"]


@pytest.mark.parametrize(
    ("category", "local", "path"),
    [
        pytest.param("orwell", "orwell.not-un", "v3/rules/orwell/not-un/", id="orwell"),
        pytest.param(
            "prose-inflation",
            "prose-inflation.slop-lexicon",
            "v3/rules/prose-inflation/slop-lexicon/",
            id="hyphenated-category",
        ),
        pytest.param("terms", "terms.casing", "v3/rules/terms/casing/", id="casing"),
        pytest.param("demo", "hit", "v3/rules/demo/hit/", id="no-category-prefix"),
        pytest.param(
            "ste", "ste-words.spelling", "v3/rules/ste/ste-words.spelling/",
            id="prefix-without-dot",
        ),
    ],
)  # fmt: skip
def test_rule_url_follows_the_report_crate_rule(
    category: str, local: str, path: str
) -> None:
    # Expected paths come from crates/slopvac-report/tests/conformance.rs and the
    # rustdoc of `RenderOptions::rule_url`, not from the code under test.
    site = build_site.load_site()
    assert urlsplit(build_site.rule_url(category, local, site)).path.endswith(
        "/" + path
    )


def test_a_prebuilt_binary_named_by_the_environment_does_not_supply_the_pages(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    # A binary from another commit could list other rules than this checkout ships.
    stale = tmp_path / "slopvac-stale"
    stale.write_text(
        "#!/bin/sh\n"
        "echo '{\"schema_version\":3,\"plugin\":\"core\",\"plugins\":[],"
        "\"categories\":[],\"rules\":[]}'\n"
    )
    stale.chmod(0o755)
    monkeypatch.setenv("SLOPVAC_BIN", str(stale))
    build_site.rules_listing.cache_clear()
    try:
        ids = [r["id"] for r in build_site.rules_listing()["rules"]]
    finally:
        build_site.rules_listing.cache_clear()
    assert "core:terms.casing" in ids
