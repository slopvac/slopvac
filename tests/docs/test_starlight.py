"""Behaviour of the Starlight adaptation, through the build CLI."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import rules_listing
import starlight

REAL_SCHEMAS = ROOT / "schemas" / "v3"
PREFIX = build_site.load_site().schema_base


def _build_site(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    monkeypatch.setattr(
        build_site,
        "rules_listing",
        lambda: rules_listing.listing(
            [rules_listing.category("demo", title="Demo", description="A demo.")],
            [
                rules_listing.rule(
                    "demo", "no-foo", name="Avoid foo", message='foo "quoted"'
                )
            ],
        ),
    )
    schemas = tmp_path / "schemas"
    schemas.mkdir()
    (schemas / "a.schema.json").write_text(
        json.dumps({"$id": f"{PREFIX}a.schema.json", "description": "d", "$defs": {}})
    )
    for name in (
        "plugin-protocol",
        "plugin-protocol-codes",
        "plugin-manifest",
        "config",
        "common",
        "version",
    ):
        shutil.copy(REAL_SCHEMAS / f"{name}.schema.json", schemas)
    packs = tmp_path / "packs" / "demo"
    packs.mkdir(parents=True)
    (packs / "slopvac-plugin.toml").write_text(
        'schema_version = 3\nid = "demo"\nversion = "1.0.0"\nslopvac_api = 1\n'
        'kind = "data"\n'
    )
    config = tmp_path / "site.toml"
    config.write_text(
        'site_url = "https://docs.example.org/tools/"\napi_version = "v3"\n'
        f'schema_base = "{PREFIX}"\n'
    )
    site = tmp_path / "site"
    code = build_site.main(
        [
            "--out", str(tmp_path / "out"),
            "--config", str(config),
            "--schemas-dir", str(schemas),
            "--plugins-dir", str(tmp_path / "packs"),
            "--starlight", str(site),
            "--no-landing",
        ]
    )  # fmt: skip
    assert code == 0
    return site


@pytest.fixture(scope="module")
def shared_site(tmp_path_factory: pytest.TempPathFactory) -> Path:
    """One build for the tests that only read the site."""
    with pytest.MonkeyPatch.context() as monkeypatch:
        return _build_site(tmp_path_factory.mktemp("starlight"), monkeypatch)


@pytest.fixture
def site_dir(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Path:
    """A fresh build, for the test that edits the site and rebuilds it."""
    return _build_site(tmp_path, monkeypatch)


def _page(site: Path, route: str) -> str:
    return (site / "src" / "content" / "docs" / "v3" / route).read_text()


def test_title_moves_into_front_matter(shared_site: Path) -> None:
    page = _page(shared_site, "rules/demo/no-foo.md")
    assert page.startswith('---\ntitle: "Avoid foo"\n---\n')
    assert "\n# Avoid foo" not in page


def test_links_become_route_relative_for_trailing_slash_urls(shared_site: Path) -> None:
    assert "(../)" in _page(shared_site, "rules/demo/no-foo.md")
    assert "(no-foo/)" in _page(shared_site, "rules/demo/index.md")
    assert "(demo/)" in _page(shared_site, "rules/index.md")
    assert "(rules/)" in _page(shared_site, "index.md")


def test_schema_index_links_to_the_raw_files_by_relative_path(shared_site: Path) -> None:
    index = _page(shared_site, "schemas/index.md")
    assert "(../../schemas/v3/a.schema.json)" in index
    published = json.loads((shared_site / "public/schemas/v3/a.schema.json").read_text())
    assert published["$id"] == f"{PREFIX}a.schema.json"


def test_site_config_splits_origin_and_base(shared_site: Path) -> None:
    config = json.loads((shared_site / "generated" / "site.json").read_text())
    assert config == {"site": "https://docs.example.org", "base": "/tools"}


def test_stale_generated_pages_are_removed_on_rebuild(site_dir: Path) -> None:
    stale = site_dir / "src/content/docs/v3/old.md"
    stale.write_text("x")
    (site_dir / "public/schemas/v3/old.schema.json").write_text("{}")
    build_site.main(
        [
            "--out", str(site_dir.parent / "out"),
            "--config", str(site_dir.parent / "site.toml"),
            "--schemas-dir", str(site_dir.parent / "schemas"),
            "--starlight", str(site_dir),
            "--no-landing",
        ]
    )  # fmt: skip
    assert not stale.exists()
    assert not (site_dir / "public/schemas/v3/old.schema.json").exists()


def test_pack_pages_keep_the_published_packs_urls(shared_site: Path) -> None:
    # /v3/plugins/bundled/ lists the plugin, and each plugin sits one level below it.
    assert "(demo/)" in _page(shared_site, "plugins/bundled/index.md")
    page = _page(shared_site, "plugins/bundled/demo/index.md")
    assert "(../../manifest/)" in page
    assert "(../../protocol/)" in page


@pytest.mark.parametrize("base", ["/", "/slopvac/"], ids=["root-base", "pages-base"])
def test_a_sidebar_link_with_a_fragment_keeps_the_slash_before_the_hash(base):
    # Starlight prefixes the site base to the link; the generated link stays base-free
    # and keeps the slash, so the built href is `<base>v3/guides/quick-start/#step`.
    item = {"label": "Create a config", "target": "guides/quick-start.md#step-1-create-a-config"}
    link = starlight._sidebar_item(item, "v3")["link"]
    assert link == "/v3/guides/quick-start/#step-1-create-a-config"
    assert "/#" in link
    built = base.rstrip("/") + link
    assert built.startswith(base.rstrip("/") + "/v3/")
    assert "/#step-1-create-a-config" in built
