"""Behaviour of the generated docs site builder, through its public interface."""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Callable, Mapping
from pathlib import Path

import pytest
import yaml
from markdown_it import MarkdownIt

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import pack_inventory
import rules_listing

GENRES_DIR = ROOT / "crates/slopvac-context/src/builtin/genres"
REAL_SCHEMAS = ROOT / "schemas" / "v3"
# The committed schemas carry schema_base as their $id prefix; the fixture schemas share it.
SCHEMA_BASE = build_site.load_site().schema_base

DATA_PACK = """\
schema_version = 3
id = "style-pack"
version = "1.2.0"
slopvac_api = 1
kind = "data"
description = "Styles and terms."
license = "MIT"

[provides]
styles = ["styles/*.toml"]
terms = ["terms/a.toml", "terms/b.toml"]

[[requires]]
id = "plug"
version = "^0.1"
"""

PLUGIN_PACK = """\
schema_version = 3
id = "plug"
version = "0.1.0"
slopvac_api = 1
kind = "code"
description = "A | plugin."

[plugin]
command = "python"
args = ["run.py", "--fast"]
env = ["HOME_DIR"]
network = true

[[plugin.hooks]]
kind = "tagger"
id = "fences"
tags = ["fence"]

[plugin.features]
required = []
optional = ["document-path"]
"""

CODES_FILE = "plugin-protocol-codes.json"
# The baseline is every row of the real generated tables, so an equality check cannot fail
# because a fixture left a normal row out.
CODES = json.loads((ROOT / "docs" / "reference" / CODES_FILE).read_text())


FIXTURE_CONFIG = {
    "description": "Demo config.",
    "required": ["schema_version"],
    "properties": {
        "schema_version": {"const": 3, "description": "Version."},
        "mode": {"enum": ["a", "b"], "default": "a", "description": "A | mode."},
        "packs": {"type": "array", "items": {"$ref": "#/$defs/Source"}},
        "tricky": {
            "enum": ["a|b", "c`d"],
            "default": "e`|f",
            "description": "See [docs](nowhere.md) and ![i](x.png) *now* `code`.",
        },
        "levels": {
            "type": "object",
            "propertyNames": {"$ref": "#/$defs/Name"},
            "additionalProperties": {"enum": ["on", "off"]},
        },
    },
    "$defs": {
        "Name": {
            "type": "string",
            "pattern": "^[a-z]+$",
            "description": "A data name; the `x-` rule does not apply.",
        },
        "Source": {
            "type": "object",
            "required": ["id"],
            "properties": {"id": {"type": "string", "description": "Use <id>."}},
        },
    },
}


def _schema(name: str, **extra: object) -> str:
    body = {"$id": SCHEMA_BASE + name, "title": f"{name} title", **extra}
    return json.dumps(body, indent=2) + "\n"


def _write_pack_files(folder: Path) -> None:
    """The files DATA_PACK provides: one style and two terms files."""
    (folder / "styles").mkdir()
    (folder / "styles" / "tidy.toml").write_text(
        'schema_version = 3\ndescription = "A tidy style."\n'
    )
    (folder / "terms").mkdir()
    for name, term in (("a", "Alpha Service"), ("b", "Beta Service")):
        (folder / "terms" / f"{name}.toml").write_text(
            f'schema_version = 3\nterms = [{{ term = "{term}", kind = "product" }}]\n'
        )


@pytest.fixture
def sources(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> dict[str, Path]:
    monkeypatch.setattr(build_site, "rules_listing", lambda: rules_listing.DEMO)
    schemas = tmp_path / "schemas"
    schemas.mkdir()
    (schemas / "a.schema.json").write_text(
        _schema(
            "a.schema.json", properties={"b": {"$ref": SCHEMA_BASE + "b.schema.json"}}
        )
    )
    (schemas / "b.schema.json").write_text(_schema("b.schema.json"))
    for name in ("plugin-protocol", "plugin-manifest", "common", "plugin-protocol-codes", "version"):
        shutil.copy(REAL_SCHEMAS / f"{name}.schema.json", schemas)
    (schemas / "config.schema.json").write_text(
        _schema("config.schema.json", **FIXTURE_CONFIG)
    )
    packs = tmp_path / "packs"
    for pack_id, body in (("style-pack", DATA_PACK), ("plug", PLUGIN_PACK)):
        (packs / pack_id).mkdir(parents=True)
        (packs / pack_id / "slopvac-plugin.toml").write_text(body)
    _write_pack_files(packs / "style-pack")
    contract = tmp_path / "contract"
    contract.mkdir()
    reference = tmp_path / "reference"
    reference.mkdir()
    (reference / CODES_FILE).write_text(json.dumps(CODES, indent=2) + "\n")
    config = tmp_path / "site.toml"
    config.write_text(
        'site_url = "https://docs.example.org/tools/"\napi_version = "v3"\n'
        f'schema_base = "{SCHEMA_BASE}"\n'
    )
    return {
        "schemas": schemas,
        "packs": packs,
        "contract": contract,
        "reference": reference,
        "config": config,
        "out": tmp_path / "out",
    }


def _run(sources: dict[str, Path], *extra: str) -> int:
    return build_site.main(
        [
            "--out", str(sources["out"]),
            "--config", str(sources["config"]),
            "--schemas-dir", str(sources["schemas"]),
            "--plugins-dir", str(sources["packs"]),
            "--reference-dir", str(sources["reference"]),
            *extra,
        ]
    )  # fmt: skip


def _read(sources: dict[str, Path], path: str) -> str:
    return (sources["out"] / path).read_text()


def test_build_writes_rule_page_with_required_fields(sources: dict[str, Path]) -> None:
    assert _run(sources) == 0
    page = _read(sources, "rules/demo/no-foo.md")
    assert page.startswith("# Avoid foo\n")
    assert "| Ships as | error |" in page
    assert "| Text type | any |" in page
    assert "Delete foo." in page
    assert "<https://example.test/foo>" in page


def test_unicode_dashes_in_catalogue_prose_become_ascii(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "Hand written -- draft" in page
    assert "\u2014" not in page


def test_message_slots_render_as_visible_text_not_html_tags(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "foo found: &lt;match&gt; -- use &lt;replacement&gt;" in page
    assert "<match>" not in page
    assert "Demo &lt;category&gt;" in _read(sources, "rules/demo/index.md")


def test_preserved_example_is_kept_as_written_with_its_reason(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "### Example 1: flagged" in page
    assert "### Example 2: kept as written" in page
    assert "Reason: instruction naming a real alternative" in page
    kept = page.split("### Example 2")[1].split("### Example 3")[0]
    assert "Rewrite" not in kept


def test_empty_rewrite_and_note_are_rendered(sources: dict[str, Path]) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "Rewrite: delete the text." in page
    assert "Note: The ending is dropped." in page


def test_exceptions_show_their_description_beside_the_name(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "- quotation\n" in page
    assert "- figure-caption: A caption names its figure." in page


def test_the_citation_references_reach_the_page(sources: dict[str, Path]) -> None:
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "STE reference: `9:1.2`" in page
    assert "Orwell reference: `Rule 3`" in page


def test_the_citation_note_is_rendered_as_fenced_quoted_text(
    sources: dict[str, Path],
) -> None:
    # The note can quote the very phrases the rule flags, so it sits in a fence that the
    # page gate skips, and its text is not HTML-escaped.
    _run(sources)
    page = _read(sources, "rules/demo/no-foo.md")
    assert "Note:\n\n```text\nChecked <by> hand.\n```\n" in page


def test_the_category_page_lists_the_genres_it_suits(sources: dict[str, Path]) -> None:
    _run(sources)
    assert "Recommended for: `consumer`, `internal`." in _read(
        sources, "rules/demo/index.md"
    )


def test_category_and_root_indexes_link_each_page(sources: dict[str, Path]) -> None:
    _run(sources)
    assert "[Avoid foo](no-foo.md): `core:demo.no-foo`" in _read(
        sources, "rules/demo/index.md"
    )
    assert "(demo/index.md): 1 rules" in _read(sources, "rules/index.md")


def test_protocol_methods_table_lists_requests_and_notifications(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/protocol.md")
    assert (
        "| `initialize` | request | [`InitializeParams`](#initializeparams) "
        "| [`InitializeResult`](#initializeresult) |"
    ) in page
    assert "| `shutdown` | request | none | `null` |" in page
    assert "| `exit` | notification | none | none |" in page


def test_protocol_hook_points_pair_each_kind_with_its_method_and_types(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/protocol.md")
    assert (
        "| `tagger` | `tagger/tag` | [`TagParams`](#tagparams) "
        "| [`TagResult`](#tagresult) | Run the named tagger over each document. |"
    ) in page
    assert "| `binary-extractor` | `binary-extractor/extract` |" in page
    kinds = page.split("## Hook points")[1].split("## Capabilities")[0]
    schema = json.loads(
        (REAL_SCHEMAS / "plugin-protocol.schema.json").read_text(encoding="utf-8")
    )
    methods = [
        call["if"]["properties"]["method"]["const"]
        for call in schema["$defs"]["Call"]["allOf"]
    ]
    assert re.findall(r"\n\| `[^`]+` \| `([^`]+)` \|", kinds) == [
        m for m in methods if "/" in m and not m.startswith("$/")
    ]


def test_protocol_capabilities_show_declaration_offer_and_reply_fields(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/protocol.md")
    capabilities = page.split("## Capabilities")[1].split("## Errors")[0]
    assert "| `features.optional` |" in capabilities
    assert "| `limits.maxBatchDocuments` | integer | yes | minimum 1 |" in capabilities
    assert "| `capabilities.requiresNetwork` | boolean | yes |" in capabilities


def test_protocol_definitions_follow_the_schema_with_fields(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/protocol.md")
    definition = page.split("### CancelParams")[1].split("###")[0]
    assert "| `id` | integer ([`RequestId`](#requestid)) | yes |" in definition


def test_manifest_reference_documents_fields_and_the_kind_rule(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/manifest.md")
    top_level = page.split("## Top-level fields", 1)[1].split("\n## ", 1)[0]
    assert "| `id` | string (`ExternalPluginId`) | yes |" in top_level
    assert "- When `kind` is `code`, the manifest requires `plugin`." in page
    assert "- For any other kind, the manifest forbids `plugin`." in page
    assert "Keys that start with `x-` are extensions" in page


def test_manifest_reference_has_a_section_for_each_nested_table(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/manifest.md")
    provides = page.split("## `provides`")[1].split("## `")[0]
    assert "| `genres` | array of string (`PackPath`) | no |" in provides
    requires = page.split("## `requires`")[1].split("## `")[0]
    assert "| `version` | string (`VersionReq`) | yes |" in requires
    plugin = page.split("## `plugin`")[1]
    assert "| `command` | string | yes | minimum length 1 |" in plugin
    assert "| `features.required` |" in plugin


def test_pack_page_renders_a_data_pack_from_its_manifest(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert page.startswith("# style-pack\n\nStyles and terms.\n")
    assert "| Version | 1.2.0 |" in page
    assert "| Kind | data |" in page
    assert "- styles: `styles/*.toml`" in page
    assert "- terms: `terms/a.toml`, `terms/b.toml`" in page
    assert "- [`plug`](../plug/index.md) `^0.1`" in page
    assert "## Plugin" not in page


def test_pack_page_renders_a_plugin_pack_declaration(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "plugins/bundled/plug/index.md")
    assert "Command: `python run.py --fast`" in page
    assert "Declared network requirement: yes" in page
    assert "- `HOME_DIR`" in page
    assert "| `tagger` | `fences` |" in page
    assert "Features required: none" in page
    assert "Features optional: `document-path`" in page
    assert page.startswith("# plug\n\nA | plugin.\n")


def test_packs_index_links_every_pack_page(sources: dict[str, Path]) -> None:
    assert _run(sources) == 0
    index = _read(sources, "plugins/bundled/index.md")
    assert "| [plug](plug/index.md) | 0.1.0 | code | A \\| plugin. |" in index
    assert (
        "| [style-pack](style-pack/index.md) | 1.2.0 | data | Styles and terms. |"
        in index
    )


def _index_rows(sources: dict[str, Path]) -> dict[str, list[str]]:
    """Rendered text of each body cell of the plugins table, keyed by the first cell."""
    tokens = MarkdownIt("commonmark").enable("table").parse(_read(sources, "plugins/bundled/index.md"))
    rows: list[list[str]] = []
    for token in tokens:
        if token.type == "tr_open":
            rows.append([])
        elif token.type == "inline" and rows:
            rows[-1].append(
                "".join(c.content for c in token.children or [] if c.type in {"text", "code_inline"})
            )
    return {cells[0]: cells[4:] for cells in rows[1:]}


def test_packs_index_says_what_each_pack_provides_and_how_to_install_it(
    sources: dict[str, Path], monkeypatch: pytest.MonkeyPatch
) -> None:
    # The directory that the default index reads is the one with the install lines.
    monkeypatch.setattr(build_site, "INDEXED_DIR", sources["packs"])
    assert _run(sources) == 0
    rows = _index_rows(sources)
    assert rows["style-pack"] == [
        "1 styles; 2 terms",
        "slopvac plugins add style-pack",
    ]
    assert rows["plug"] == ["No data files", "slopvac plugins add plug"]


def test_the_packs_index_names_both_ways_to_authorize_a_plugin_hash(
    sources: dict[str, Path], monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(build_site, "INDEXED_DIR", sources["packs"])
    assert _run(sources) == 0
    codes = {
        t.content
        for token in MarkdownIt("commonmark")
        .parse(_read(sources, "plugins/bundled/index.md"))
        if token.type == "inline"
        for t in token.children or []
        if t.type == "code_inline"
    }
    assert {"slopvac plugins trust <id>", "SLOPVAC_TRUST"} <= codes


def test_a_pack_outside_the_default_index_gets_no_install_line(sources: dict[str, Path]) -> None:
    assert _run(sources) == 0
    assert _index_rows(sources)["plug"][1] == "Not in the plugin index"


def test_manifest_that_breaks_the_schema_stops_the_build(
    sources: dict[str, Path],
) -> None:
    path = sources["packs"] / "plug" / "slopvac-plugin.toml"
    path.write_text(PLUGIN_PACK.replace('kind = "code"', 'kind = "data"'))
    with pytest.raises(SystemExit, match="plug.*slopvac-plugin.toml.*does not match"):
        _run(sources)


def test_two_packs_with_one_id_stop_the_build(sources: dict[str, Path]) -> None:
    (sources["packs"] / "copy").mkdir()
    (sources["packs"] / "copy" / "slopvac-plugin.toml").write_text(PLUGIN_PACK)
    with pytest.raises(SystemExit, match="plugin id plug also appears"):
        _run(sources)


def test_no_packs_gives_an_index_that_says_so(sources: dict[str, Path]) -> None:
    empty = sources["packs"].parent / "empty"
    empty.mkdir()
    argv = [
        "--out", str(sources["out"]),
        "--config", str(sources["config"]),
        "--schemas-dir", str(sources["schemas"]),
        "--plugins-dir", str(empty),
        "--reference-dir", str(sources["reference"]),
    ]  # fmt: skip
    assert build_site.main(argv) == 0
    assert "No plugins are bundled" in _read(sources, "plugins/bundled/index.md")


def test_committed_schemas_contract_and_example_pack_render() -> None:
    sys.path.insert(0, str(ROOT / "scripts" / "docs"))
    import pack_inventory
    import plugin_pages

    schemas = plugin_pages.SchemaSet(REAL_SCHEMAS)
    protocol = plugin_pages.generate_protocol(schemas, ROOT / "docs" / "reference", "https://x.test/contract.md")
    assert "| -32002 | `required-feature-missing` |" in protocol["plugins/protocol.md"]
    packs = plugin_pages.generate_packs(
        schemas,
        ROOT / "packages" / "slopvac-plugin" / "examples",
        inventory=lambda found: pack_inventory.collect(build_site.slopvac_binary(), found),
    )
    assert "Command: `plugin.py`" in packs["plugins/bundled/fence-tagger/index.md"]


def test_schemas_publish_byte_for_byte_with_ids_from_schema_base(
    sources: dict[str, Path],
) -> None:
    """The site URL is not the schema base: the ids stay put, and the bytes are the committed ones."""
    assert _run(sources) == 0
    for name in ("a", "b", "plugin-protocol"):
        path = f"schemas/v3/{name}.schema.json"
        published = _read(sources, path)
        assert published == (sources["schemas"] / f"{name}.schema.json").read_text()
        assert json.loads(published)["$id"] == f"{SCHEMA_BASE}{name}.schema.json"


def test_a_schema_prefix_other_than_schema_base_stops_the_build(
    sources: dict[str, Path],
) -> None:
    config = sources["config"].read_text().replace(SCHEMA_BASE, "https://example.test/schemas/v3/")
    sources["config"].write_text(config)
    with pytest.raises(SystemExit, match="schema_base"):
        _run(sources)


def test_a_schema_base_without_the_api_path_fails(sources: dict[str, Path]) -> None:
    sources["config"].write_text(
        'site_url = "https://example.test/"\napi_version = "v3"\n'
        'schema_base = "https://example.test/schemas/"\n'
    )
    with pytest.raises(SystemExit, match="schema_base"):
        _run(sources)


def test_schema_index_links_resolve(sources: dict[str, Path]) -> None:
    _run(sources)
    assert "[a.schema.json](v3/a.schema.json): a.schema.json title" in _read(
        sources, "schemas/index.md"
    )
    assert (sources["out"] / "schemas/v3/a.schema.json").is_file()


def test_schemas_with_mixed_id_prefixes_fail(sources: dict[str, Path]) -> None:
    (sources["schemas"] / "b.schema.json").write_text(
        json.dumps({"$id": "https://other.example/b.schema.json"})
    )
    with pytest.raises(SystemExit, match="different"):
        _run(sources)


def test_site_url_without_trailing_slash_fails(sources: dict[str, Path]) -> None:
    sources["config"].write_text(
        'site_url = "https://example.test/docs"\napi_version = "v3"\n'
        f'schema_base = "{SCHEMA_BASE}"\n'
    )
    with pytest.raises(SystemExit, match="slash"):
        _run(sources)


def test_rule_url_uses_the_configured_site(sources: dict[str, Path]) -> None:
    site = build_site.load_site(sources["config"])
    assert (
        build_site.rule_url("demo", "demo.no-foo", site)
        == "https://docs.example.org/tools/v3/rules/demo/no-foo/"
    )


def test_check_passes_on_fresh_output_and_changes_nothing(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    before = {p: p.read_bytes() for p in sources["out"].rglob("*") if p.is_file()}
    assert _run(sources, "--check") == 0
    assert {
        p: p.read_bytes() for p in sources["out"].rglob("*") if p.is_file()
    } == before


def test_check_fails_on_edited_missing_and_obsolete_files(
    sources: dict[str, Path], capsys: pytest.CaptureFixture[str]
) -> None:
    _run(sources)
    (sources["out"] / "rules/demo/no-foo.md").write_text("edited\n")
    (sources["out"] / "styles/index.md").unlink()
    (sources["out"] / "old/page.md").parent.mkdir()
    (sources["out"] / "old/page.md").write_text("gone\n")
    assert _run(sources, "--check") == 1
    err = capsys.readouterr().err
    assert "rules/demo/no-foo.md: out of date" in err
    assert "styles/index.md: missing" in err
    assert "old/page.md: obsolete file" in err
    assert (sources["out"] / "old/page.md").exists()


def test_check_fails_when_nothing_was_generated(sources: dict[str, Path]) -> None:
    assert _run(sources, "--check") == 1
    assert not sources["out"].exists()


def test_broken_markdown_and_json_links_are_reported(sources: dict[str, Path]) -> None:
    pages = build_site.build(
        build_site.load_site(sources["config"]), rules_listing.DEMO, sources["schemas"]
    )
    pages["a/index.md"] = (
        "[x](missing.md) [y](../schemas/v3/none.json) [ok](../rules/index.md)"
    )
    assert build_site.broken_links(pages) == [
        "a/index.md: broken link missing.md",
        "a/index.md: broken link ../schemas/v3/none.json",
    ]


def test_real_data_builds_clean_with_the_rule_pages_in_place() -> None:
    site = build_site.load_site()
    pages = build_site.build(site)
    assert build_site.broken_links(pages) == []
    assert build_site.schema_id_problems(pages, site) == []


@pytest.mark.parametrize("preset", ["ste", "google"])
def test_every_bundled_style_preset_gets_a_generated_page(
    sources: dict[str, Path], preset: str
) -> None:
    assert _run(sources) == 0
    assert _read(sources, f"styles/{preset}.md").startswith(f"# Style: {preset}\n")


def test_styles_index_links_the_preset_pages_and_is_not_a_placeholder(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    index = _read(sources, "styles/index.md")
    assert "not generated yet" not in index
    assert "(ste.md)" in index
    assert "(google.md)" in index


def test_built_in_terms_page_is_generated_and_linked_from_the_root_index(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    assert _read(sources, "terms/index.md").startswith("# Built-in terms\n")
    assert "(terms/index.md)" in _read(sources, "index.md")


def test_a_failing_reference_example_stops_the_build_and_reports_its_stderr(
    sources: dict[str, Path], tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    fake_cargo = tmp_path / "fake-cargo"
    fake_cargo.write_text(
        "#!/bin/sh\necho 'boom: no such example xyzzy' >&2\nexit 101\n"
    )
    fake_cargo.chmod(0o755)
    build_site.rust_reference.cache_clear()
    monkeypatch.setattr(build_site, "CARGO", str(fake_cargo))
    try:
        with pytest.raises(SystemExit) as failure:
            _run(sources)
    finally:
        build_site.rust_reference.cache_clear()
    message = str(failure.value)
    assert "slopvac-styles" in message
    assert "boom: no such example xyzzy" in message


def test_genre_pages_come_from_the_registry_for_every_builtin_genre(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    ids = [yaml.safe_load(f.read_text())["id"] for f in sorted(GENRES_DIR.glob("*.yaml"))]
    written = {
        p.relative_to(sources["out"]).as_posix()
        for p in (sources["out"] / "genres").glob("*.md")
    }
    assert written == {"genres/index.md", *(f"genres/{i}.md" for i in ids)}
    index = _read(sources, "genres/index.md")
    assert "not generated yet" not in index
    assert all(f"({i}.md)" in index for i in ids)
    assert "Issue comments, discussions, blogs, drafts." in _read(
        sources, "genres/informal.md"
    )


# --- folded allOf branches -------------------------------------------------


def _definition(sources: dict[str, Path], name: str) -> str:
    page = _read(sources, "plugins/protocol.md")
    return page.split(f"### {name}\n")[1].split("\n### ")[0]


def _row(section: str, field: str) -> str:
    (row,) = [ln for ln in section.splitlines() if ln.startswith(f"| `{field}` |")]
    return row


@pytest.mark.parametrize(
    ("definition", "field", "required"),
    [
        ("TagResult", "results[].tags", False),
        ("ExtractResult", "results[].segments", False),
        ("FixResult", "results[].edits", False),
        ("FixParams", "documents[].findings", True),
        ("ScoreParams", "documents[].findings", True),
    ],
)
def test_fields_from_inline_allof_branches_reach_the_tables(
    sources: dict[str, Path], definition: str, field: str, required: bool
) -> None:
    _run(sources)
    row = _row(_definition(sources, definition), field)
    assert row.split(" | ")[2] == ("yes" if required else "no")


def test_inline_branch_fields_sit_beside_the_referenced_branch_fields(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    score = _definition(sources, "ScoreResult")
    assert _row(score, "results[].score").endswith("| number | no | minimum 0 |  |")
    assert "| `results[].document` | string | yes |" in score
    fix = _definition(sources, "FixParams")
    assert "| `documents[].text` | string | yes |" in fix


# --- hostile manifest values -----------------------------------------------

HOSTILE_PACK = """\
schema_version = 3
id = "hostile"
version = "1.0.0"
slopvac_api = 1
kind = "code"
description = "Use <script>alert(1)</script> or [click](javascript:alert(1)) | now"
license = "MIT`<img src=x onerror=alert(1)>"
homepage = "https://example.test/docs"

[provides]
styles = ["a`<script>alert(2)</script>`b.toml", "line\\nbreak|pipe.toml", "`lead`"]

[plugin]
command = "py`<b>x</b>`"
args = ["-c", "`tick`", " pad "]
network = false
hooks = []

[plugin.features]
required = []
optional = []
"""

_CODE_SPAN = re.compile(r"(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)")


def _write_styles(folder: Path, body: str) -> None:
    """A minimal style file for every style path the manifest in ``body`` lists."""
    for name in tomllib.loads(body).get("provides", {}).get("styles", []):
        (folder / name).parent.mkdir(parents=True, exist_ok=True)
        (folder / name).write_text('schema_version = 3\ndescription = "x"\n')


Collect = Callable[[Path, Mapping[str, Path]], pack_inventory.Inventory]


def _hostile_inventory(real: Collect) -> Collect:
    """An inventory that takes the `hostile` pack's `provides` entries as written and asks the
    binary for every other pack.

    The loader refuses the hostile names of these fixtures (a pack file name takes letters,
    digits, `.`, `_` and `-` only), so a real inventory never reaches the page with them.
    These tests check how the page escapes whatever the manifest holds.
    """

    def collect(binary: Path, packs: Mapping[str, Path]) -> pack_inventory.Inventory:
        others = {i: p for i, p in packs.items() if i != "hostile"}
        found = dict(real(binary, others))
        if "hostile" in packs:
            text = (packs["hostile"] / "slopvac-plugin.toml").read_text()
            provides = tomllib.loads(text).get("provides", {})
            found["hostile"] = {k: list(provides.get(k, [])) for k in pack_inventory.KINDS}
        return found

    return collect


def _hostile(sources: dict[str, Path], body: str = HOSTILE_PACK) -> str:
    folder = sources["packs"] / "hostile"
    folder.mkdir()
    (folder / "slopvac-plugin.toml").write_text(body)
    _write_styles(folder, body)
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(pack_inventory, "collect", _hostile_inventory(pack_inventory.collect))
        assert _run(sources) == 0
    return _read(sources, "plugins/bundled/hostile/index.md")


def test_no_hostile_manifest_value_leaves_raw_html_outside_code_spans(
    sources: dict[str, Path],
) -> None:
    page = _hostile(sources) + _read(sources, "plugins/bundled/index.md")
    for line in page.splitlines():
        assert "<" not in _CODE_SPAN.sub("", line), line


def test_values_with_backticks_get_a_longer_fence(sources: dict[str, Path]) -> None:
    page = _hostile(sources)
    assert "| License | ``MIT`<img src=x onerror=alert(1)>`` |" in page
    assert "| Homepage | `https://example.test/docs` |" in page
    assert "Command: ``py`<b>x</b>` -c `tick` pad``" in page


def test_newlines_in_paths_become_spaces_and_list_pipes_stay_literal(
    sources: dict[str, Path],
) -> None:
    page = _hostile(sources)
    assert (
        "- styles: ``a`<script>alert(2)</script>`b.toml``, `line break|pipe.toml`, `` `lead` ``"
        in page
    )


def test_markdown_in_a_pack_description_is_escaped(sources: dict[str, Path]) -> None:
    page = _hostile(sources)
    expected = (
        "Use &lt;script&gt;alert\\(1\\)&lt;/script&gt; or "
        "\\[click\\]\\(javascript:alert\\(1\\)\\) | now"
    )
    assert f"\n\n{expected}\n" in page
    cell_text = expected.replace("|", "\\|")
    assert f"| {cell_text} |" in _read(sources, "plugins/bundled/index.md")


def test_a_pipe_in_a_table_value_cannot_split_the_cell(
    sources: dict[str, Path],
) -> None:
    body = HOSTILE_PACK.replace("MIT`<img src=x onerror=alert(1)>", "A|B")
    assert "| License | `A\\|B` |" in _hostile(sources, body)


# --- provides --------------------------------------------------------------


def test_provides_lists_declared_keys_and_ignores_extensions(
    sources: dict[str, Path],
) -> None:
    body = DATA_PACK.replace(
        'terms = ["terms/a.toml", "terms/b.toml"]',
        'terms = ["terms/a.toml"]\nx-count = 3\nx-files = ["secret.toml"]',
    )
    (sources["packs"] / "style-pack" / "slopvac-plugin.toml").write_text(body)
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "- styles: `styles/*.toml`\n- terms: `terms/a.toml`\n" in page
    assert "x-count" not in page
    assert "secret.toml" not in page


# --- page paths ------------------------------------------------------------


def test_a_pack_named_index_does_not_replace_the_packs_index(
    sources: dict[str, Path],
) -> None:
    folder = sources["packs"] / "idx"
    folder.mkdir()
    body = DATA_PACK.replace('id = "style-pack"', 'id = "index"')
    body = body.replace('[[requires]]\nid = "plug"\nversion = "^0.1"\n', "")
    (folder / "slopvac-plugin.toml").write_text(body)
    _write_pack_files(folder)
    assert _run(sources) == 0
    assert _read(sources, "plugins/bundled/index/index.md").startswith("# index\n")
    index = _read(sources, "plugins/bundled/index.md")
    assert index.startswith("# Bundled plugins\n")
    assert "| [index](index/index.md) |" in index


# --- error tables ----------------------------------------------------------


def _expected_rows(codes: dict) -> list[str]:
    rows = [f"| {r['code']} | `{r['slopvac_code']}` | {r['meaning']} |" for r in codes["rpc"]]
    rows += [f"| `{r['slopvac_code']}` | {r['cause']} |" for r in codes["host"]]
    return rows


def _published_rows(sources: dict[str, Path]) -> list[str]:
    errors = _read(sources, "plugins/protocol.md").split("## Errors")[1]
    errors = errors.split("## Definitions")[0]
    headers = ("| Code |", "| `slopvac_code` |", "| ---")
    return [
        line
        for line in errors.splitlines()
        if line.startswith("|") and not line.startswith(headers)
    ]


def test_an_escaped_pipe_stays_inside_its_error_table_cell(
    sources: dict[str, Path],
) -> None:
    codes = json.loads((sources["reference"] / CODES_FILE).read_text())
    codes["rpc"][0]["meaning"] = "Takes a | b."
    (sources["reference"] / CODES_FILE).write_text(json.dumps(codes))
    _run(sources)
    assert "| -32700 | `parse-error` | Takes a \\| b. |" in _published_rows(sources)


def _codes_file(sources: dict[str, Path], mutate) -> None:
    path = sources["reference"] / CODES_FILE
    codes = json.loads(path.read_text())
    path.write_text(mutate(codes))


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(lambda c: "{not json", id="not-json"),
        pytest.param(lambda c: "[]", id="not-an-object"),
        pytest.param(lambda c: json.dumps({"rpc": c["rpc"]}), id="host-missing"),
        pytest.param(lambda c: json.dumps({"host": c["host"]}), id="rpc-missing"),
        pytest.param(lambda c: json.dumps({**c, "rpc": []}), id="no-numeric-rows"),
        pytest.param(lambda c: json.dumps({**c, "host": []}), id="no-host-rows"),
        pytest.param(lambda c: json.dumps({**c, "extra": 1}), id="unknown-key"),
        pytest.param(
            lambda c: json.dumps(
                {**c, "rpc": [{**c["rpc"][0], "code": "-32700"}, *c["rpc"][1:]]}
            ),
            id="code-is-text",
        ),
        pytest.param(
            lambda c: json.dumps({**c, "host": [{"slopvac_code": "x"}]}),
            id="row-missing-a-key",
        ),
    ],
)
def test_a_malformed_codes_file_stops_the_build(
    sources: dict[str, Path], mutate
) -> None:
    _codes_file(sources, mutate)
    with pytest.raises(SystemExit, match="plugin-protocol-codes"):
        _run(sources)


def test_a_missing_codes_file_stops_the_build(sources: dict[str, Path]) -> None:
    (sources["reference"] / CODES_FILE).unlink()
    with pytest.raises(SystemExit, match="plugin-protocol-codes"):
        _run(sources)


def _rows(kind: str) -> str:
    if kind == "rpc-codes":
        return "".join(
            f"| {r['code']} | `{r['slopvac_code']}` | {r['meaning']} |\n"
            for r in CODES["rpc"]
        )
    return "".join(f"| `{r['slopvac_code']}` | {r['cause']} |\n" for r in CODES["host"])


_HEADERS = {
    "rpc-codes": "| Code | `slopvac_code` | Meaning |\n|---|---|---|\n",
    "host-codes": "| `slopvac_code` | Cause |\n|---|---|\n",
}
_EXTRA = "| -32099 | `extra` | Not in the generated file. |\n"


def _block(kind: str, inner: str = "", begin: str | None = None) -> str:
    """One generated block holding the real rows, with `inner` rows added at its end."""
    begin = begin or f"<!-- generated:{kind} begin -->"
    return (
        f"{begin}\n{_HEADERS[kind]}{_rows(kind)}{inner}"
        f"<!-- generated:{kind} end -->\n"
    )


def _section(body: str, heading: str = "## 10. Error codes") -> str:
    return (
        "# Contract\n\n## 9. Other\n\n| 1 | `ignored` | Not an error. |\n\n"
        f"{heading}\n\n{body}\n## 11. Security\n"
    )


_BASE = _block("rpc-codes") + "\n" + _block("host-codes")
_FENCED_IN_RPC = "```text\n" + _EXTRA + "```\n"
_FENCED_RUN = "```text\n``` not a closer\n| -32022 | `inside` | Still in the fence. |\n```\n"

# The documents that the round 2 and round 3 reviews found. The site reads the generated
# file only, so none of them may change the published rows.
ADVERSARIAL_DOCS = {
    "a-row-after-the-blocks": _section(_BASE + _EXTRA),
    "a-row-before-the-blocks": _section(_EXTRA + _BASE),
    "b-row-between-unrelated-markers": _section(
        _block("rpc-codes")
        + "<!-- other begin -->\n"
        + _EXTRA
        + "<!-- other end -->\n"
        + _block("host-codes")
    ),
    "c-row-inside-a-fence-in-each-block": _section(
        _block("rpc-codes", _FENCED_IN_RPC) + "\n" + _block("host-codes", _FENCED_IN_RPC)
    ),
    "d-renamed-error-heading": _section(_BASE + _EXTRA, "## 10. Failure list"),
    "d-second-error-codes-heading": (
        "## 8. Error codes\n\n" + _EXTRA + "\n" + _section(_BASE)
    ),
    # One document: a begin marker with a trailing space, an indented extra RPC row before
    # the real marker, and the real marker carrying an unrelated generated-begin prefix.
    "e-trailing-space-indented-row-and-prefixed-marker": _section(
        "<!-- generated:rpc-codes begin --> \n"
        + "  "
        + _EXTRA
        + _block(
            "rpc-codes",
            begin="<!-- generated:other begin --><!-- generated:rpc-codes begin -->",
        )
        + "\n"
        + _block("host-codes")
    ),
    "f-fence-closed-by-a-run-followed-by-text": _section(
        _block("rpc-codes", _FENCED_RUN + _EXTRA) + "\n" + _block("host-codes", _FENCED_RUN)
    ),
}


@pytest.mark.parametrize("doc", ADVERSARIAL_DOCS.values(), ids=ADVERSARIAL_DOCS.keys())
def test_the_published_rows_are_the_generated_rows_whatever_the_contract_says(
    sources: dict[str, Path], doc: str
) -> None:
    (sources["contract"] / "plugin-protocol.md").write_text(doc)
    _run(sources)
    assert _published_rows(sources) == _expected_rows(CODES)


def test_the_real_reference_file_is_published_row_for_row() -> None:
    sys.path.insert(0, str(ROOT / "scripts" / "docs"))
    import plugin_pages

    codes = json.loads((ROOT / "docs/reference" / CODES_FILE).read_text())
    schemas = plugin_pages.SchemaSet(REAL_SCHEMAS)
    page = plugin_pages.generate_protocol(schemas, ROOT / "docs" / "reference", "https://x.test/contract.md")
    errors = page["plugins/protocol.md"].split("## Errors")[1].split("## Definitions")[0]
    published = [
        line
        for line in errors.splitlines()
        if line.startswith("|")
        and not line.startswith(("| Code |", "| `slopvac_code` |", "| ---"))
    ]
    expected = [
        f"| {r['code']} | `{r['slopvac_code']}` | {r['meaning']} |" for r in codes["rpc"]
    ] + [f"| `{r['slopvac_code']}` | {r['cause']} |" for r in codes["host"]]
    assert published == expected
    assert len(published) == len(codes["rpc"]) + len(codes["host"])


# --- URLs and link structure -----------------------------------------------


@pytest.mark.parametrize(
    "homepage",
    [
        "ftp://example.test/",
        "javascript:alert(1)",
        "../manifest.md",
        "https://",
        "https:///no-host",
        "https://example.test/a b",
        "https://example.test/a\\tb",
        "https://example.test/`x`",
        "https://example.test/../a.md",
        "https://example.test/a..b",
    ],
)
def test_a_homepage_that_is_not_a_plain_http_url_stops_the_build(
    sources: dict[str, Path], homepage: str
) -> None:
    folder = sources["packs"] / "hostile"
    folder.mkdir()
    body = HOSTILE_PACK.replace("https://example.test/docs", homepage)
    (folder / "slopvac-plugin.toml").write_text(body)
    with pytest.raises(SystemExit, match="homepage"):
        _run(sources)


@pytest.mark.parametrize("homepage", ["https://example.test/docs", "http://a.test"])
def test_a_plain_http_or_https_homepage_is_kept(
    sources: dict[str, Path], homepage: str
) -> None:
    body = HOSTILE_PACK.replace("https://example.test/docs", homepage)
    assert f"| Homepage | `{homepage}` |" in _hostile(sources, body)


def _site(sources: dict[str, Path]) -> Path:
    return sources["out"].parent / "site"


def _starlight_page(sources: dict[str, Path], route: str) -> str:
    return (_site(sources) / "src/content/docs/v3" / route).read_text()


def test_hostile_values_stay_inside_their_code_spans_in_the_site_pages(
    sources: dict[str, Path],
) -> None:
    # A license that opens a link, and a description that closes one.
    body = HOSTILE_PACK.replace("MIT`<img src=x onerror=alert(1)>", "](../")
    folder = sources["packs"] / "hostile"
    folder.mkdir()
    (folder / "slopvac-plugin.toml").write_text(body)
    _write_styles(folder, body)
    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(pack_inventory, "collect", _hostile_inventory(pack_inventory.collect))
        assert _run(sources, "--starlight", str(_site(sources)), "--no-landing") == 0
    page = _starlight_page(sources, "plugins/bundled/hostile/index.md")
    assert "| License | `](../` |\n| Homepage | `https://example.test/docs` |" in page
    parser = MarkdownIt("commonmark", {"html": True}).enable("table")
    tokens = [t for block in parser.parse(page) for t in (block.children or [block])]
    html = [t for t in tokens if t.type.startswith("html")]
    assert not [t for t in html if "<script" in t.content]
    assert any(t.type == "code_inline" and "<script>" in t.content for t in tokens)


def test_link_like_text_in_a_code_span_is_not_checked_or_rewritten(
    sources: dict[str, Path],
) -> None:
    body = DATA_PACK.replace("styles/*.toml", "a](nothing.md)")
    pack = sources["packs"] / "style-pack"
    (pack / "slopvac-plugin.toml").write_text(body)
    (pack / "a](nothing.md)").write_text('schema_version = 3\ndescription = "x"\n')
    assert _run(sources, "--starlight", str(_site(sources)), "--no-landing") == 0
    page = _starlight_page(sources, "plugins/bundled/style-pack/index.md")
    assert "- styles: `a](nothing.md)`" in page


def test_link_like_text_in_a_rule_example_survives_the_site_rewrite(
    sources: dict[str, Path], monkeypatch: pytest.MonkeyPatch
) -> None:
    linked = rules_listing.listing(
        [rules_listing.category("more")],
        [
            rules_listing.rule(
                "more",
                "no-link",
                examples=[{"bad": "See [the page](protocol.md) here."}],
            )
        ],
    )
    monkeypatch.setattr(build_site, "rules_listing", lambda: linked)
    assert _run(sources, "--starlight", str(_site(sources)), "--no-landing") == 0
    page = _starlight_page(sources, "rules/more/no-link.md")
    assert "```text\nSee [the page](protocol.md) here.\n```" in page


def _json_keys(node: object) -> set[str]:
    """Every key of every ``properties`` object in a schema, by plain recursion."""
    found: set[str] = set()
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "properties" and isinstance(value, dict):
                found |= set(value)
            found |= _json_keys(value)
    elif isinstance(node, list):
        for item in node:
            found |= _json_keys(item)
    return found


def test_config_reference_shows_type_default_requirement_and_description(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "config/index.md")
    assert "| `schema_version` (required) | `3` | not set | Version. |" in page
    assert "| `mode` | one of `a`, `b` | `a` | A \\| mode. |" in page
    assert "| `packs[].id` (required) | string | not set | Use &lt;id&gt;. |" in page
    assert "(config/index.md)" in _read(sources, "index.md")


def test_config_cells_keep_pipes_backticks_and_link_shaped_text_inert(
    sources: dict[str, Path],
) -> None:
    assert _run(sources) == 0
    page = _read(sources, "config/index.md")
    row = next(r for r in page.splitlines() if r.startswith("| `tricky`"))
    assert row == (
        "| `tricky` | one of `a\\|b`, ``c`d`` | ``e`\\|f`` "
        "| See \\[docs\\]\\(nowhere.md\\) and \\!\\[i\\]\\(x.png\\) "
        "\\*now\\* \\`code\\`. |"
    )
    assert build_site.broken_links({"config/index.md": page, "index.md": ""}) == []


def test_map_keys_get_a_row_with_the_property_names_metadata(
    sources: dict[str, Path],
) -> None:
    _run(sources)
    page = _read(sources, "config/index.md")
    assert (
        "| `levels.<name>` | one of `on`, `off` | not set "
        "| A data name; the \\`x-\\` rule does not apply. "
        "Names match the pattern ^\\[a-z\\]+$ |"
    ) in page


def test_real_config_reference_lists_every_schema_key_with_a_type() -> None:
    schema = json.loads((build_site.SCHEMAS_DIR / "config.schema.json").read_text())
    page = build_site.build(build_site.load_site())["config/index.md"]
    rows = [r for r in page.splitlines() if r.startswith("| `")]
    segments = {
        part.removesuffix("[]") for row in rows for part in row.split("`")[1].split(".")
    }
    assert _json_keys(schema) <= segments
    assert all(r.split(" | ")[1].strip() for r in rows)
    assert "| `network.offline` | boolean | `false` |" in page
    assert (
        "| `guidance.level` | one of `brief`, `standard`, `full` | `standard` |" in page
    )


def test_cli_pages_come_from_the_clap_tree_and_are_covered_by_check(
    sources: dict[str, Path], capsys: pytest.CaptureFixture[str]
) -> None:
    _run(sources)
    assert "(cli/index.md)" in _read(sources, "index.md")
    index = _read(sources, "cli/index.md")
    assert "(lint.md)" in index and "## Exit codes" in index
    assert "`--format`" in _read(sources, "cli/lint.md")
    (sources["out"] / "cli/lint.md").write_text("edited\n")
    assert _run(sources, "--check") == 1
    assert "cli/lint.md: out of date" in capsys.readouterr().err


def test_rule_pages_and_indexes_skip_the_rules_3_0_removed() -> None:
    import tomllib

    shared = ROOT / "docs" / "contract" / "compat" / "removed-rules.toml"
    entries = tomllib.loads(shared.read_text(encoding="utf-8"))["rules"]
    removed = [entry["id"] for entry in entries]
    assert removed, "the shared list names the removed rules"
    listing = build_site.rules_listing()
    pages = build_site.generate_rules(listing)
    for key in removed:
        category, rule = key.split(".", 1)
        path = build_site.rule_page_path(category, rule)
        assert path not in pages, key
        # An index entry is the link to the page and the backticked rule id. The rule's
        # name can be an ordinary word of the category description, so match neither.
        index = pages.get(f"rules/{category}/index.md", "")
        assert f"]({rule}.md)" not in index, key
        assert f"`core:{key}`" not in index, key
        exact_id = re.compile(rf"(?<![\w.-]){re.escape(key)}(?![\w-])")
        link = f"{category}/{rule}.md"
        assert not [p for p, t in pages.items() if exact_id.search(t) or link in t], key
    # 3.0 builds before this one listed ``ste-words.spelling`` under this id.
    assert "rules/spelling/locale-variant.md" not in pages
    assert "](locale-variant.md)" not in pages.get("rules/spelling/index.md", "")
    assert not [p for p, t in pages.items() if "spelling/locale-variant.md" in t]
    # A rule next to the removed ones is still listed.
    assert "rules/ste-words/approved-word-substitution.md" in pages
    assert (
        "](approved-word-substitution.md): `core:ste-words.approved-word-substitution`"
        in pages["rules/ste-words/index.md"]
    )


def test_removed_rules_fails_when_the_contract_file_is_missing(
    monkeypatch, tmp_path
) -> None:
    monkeypatch.setattr(build_site, "REMOVED_RULES_FILE", tmp_path / "missing.toml")
    with pytest.raises(FileNotFoundError):
        build_site.removed_rules()


@pytest.mark.parametrize(
    "rules",
    [
        pytest.param([], id="no-rules"),
        pytest.param(
            [rules_listing.rule("demo", "x", plugin="acme")], id="rules-of-one-plugin"
        ),
    ],
)
def test_a_listing_without_core_rules_stops_the_build(rules: list) -> None:
    empty = rules_listing.listing([rules_listing.category("demo")], rules)
    with pytest.raises(SystemExit, match="no `core:` rule"):
        build_site.generate_rules(empty)


def _stop_message(action) -> str:
    """The message of the build stop that ``action`` raises; any other outcome fails."""
    try:
        action()
    except SystemExit as stop:
        return str(stop)
    except Exception as err:
        pytest.fail(f"raised {type(err).__name__}: {err}, not a build stop")
    pytest.fail("no build stop")


def _script(tmp_path: Path, body: str) -> Path:
    script = tmp_path / "slopvac-fake"
    script.write_text("#!/bin/sh\n" + body + "\n")
    script.chmod(0o755)
    return script


EMPTY_LISTING = (
    '{"schema_version":3,"plugin":"core","plugins":[],"categories":[],"rules":[]}'
)


def test_a_rules_command_that_runs_too_long_stops_the_build(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    slow = _script(tmp_path, f"sleep 3\necho '{EMPTY_LISTING}'")
    monkeypatch.setattr(build_site, "slopvac_binary", lambda: slow)
    monkeypatch.setattr(build_site, "LISTING_TIMEOUT", 1)
    build_site.rules_listing.cache_clear()
    try:
        message = _stop_message(build_site.rules_listing)
    finally:
        build_site.rules_listing.cache_clear()
    assert "timed out" in message


def test_a_binary_that_cannot_start_stops_the_build(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    missing = tmp_path / "no-such-binary"
    monkeypatch.setattr(build_site, "slopvac_binary", lambda: missing)
    build_site.rules_listing.cache_clear()
    try:
        message = _stop_message(build_site.rules_listing)
    finally:
        build_site.rules_listing.cache_clear()
    assert "could not run" in message


@pytest.mark.parametrize(
    ("output", "message"),
    [
        pytest.param("not json", "did not print JSON", id="not-json"),
        pytest.param("[]", "JSON object", id="not-an-object"),
        pytest.param('{"schema_version":3}', "lacks `categories`", id="missing-key"),
    ],
)
def test_a_rules_output_of_the_wrong_shape_stops_the_build(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, output: str, message: str
) -> None:
    monkeypatch.setattr(
        build_site, "slopvac_binary", lambda: _script(tmp_path, f"echo '{output}'")
    )
    build_site.rules_listing.cache_clear()
    try:
        stop = _stop_message(build_site.rules_listing)
    finally:
        build_site.rules_listing.cache_clear()
    assert message in stop


@pytest.fixture(scope="module")
def real_listing() -> dict:
    """The listing of the binary built from this checkout."""
    run = build_site.isolated_run(
        build_site.slopvac_binary(), "rules", "--format", "json"
    )
    assert run.returncode == 0, run.stderr
    return json.loads(run.stdout)


def _first_core(listing: dict) -> dict:
    return next(r for r in listing["rules"] if r["id"].startswith("core:"))


def _drop_id(listing: dict) -> None:
    del listing["rules"][0]["id"]


def _drop_url(listing: dict) -> None:
    del _first_core(listing)["url"]


def _category_of_the_wrong_type(listing: dict) -> None:
    listing["categories"][0] = "oops"


def _url_of_another_page(listing: dict) -> None:
    _first_core(listing)["url"] = "https://example.test/v3/rules/other/page/"


def _unknown_category(listing: dict) -> None:
    _first_core(listing)["category"] = "nowhere"


@pytest.mark.parametrize(
    ("damage", "message"),
    [
        pytest.param(_drop_id, "/rules/0: missing id", id="rule-without-id"),
        pytest.param(_drop_url, "has no `url`", id="rule-without-url"),
        pytest.param(
            _category_of_the_wrong_type, "/categories/0", id="category-of-wrong-type"
        ),
        pytest.param(_url_of_another_page, "does not end with", id="url-of-another-page"),
        pytest.param(_unknown_category, "no such category", id="unknown-category"),
    ],
)
def test_a_listing_that_breaks_the_schema_or_its_page_paths_stops_the_build(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    real_listing: dict,
    damage,
    message: str,
) -> None:
    damaged = json.loads(json.dumps(real_listing))
    damage(damaged)
    feed = tmp_path / "listing.json"
    feed.write_text(json.dumps(damaged))
    monkeypatch.setattr(
        build_site, "slopvac_binary", lambda: _script(tmp_path, f"cat {feed}")
    )
    build_site.rules_listing.cache_clear()
    try:
        stop = _stop_message(
            lambda: build_site.generate_rules(build_site.rules_listing())
        )
    finally:
        build_site.rules_listing.cache_clear()
    assert message in stop
    assert "oops" not in stop


def test_a_malformed_url_authority_stops_the_build_entry_point_without_echoing_it(
    tmp_path: Path, real_listing: dict
) -> None:
    # The schema accepts any nonempty url; `urlsplit` raises on an unclosed bracket.
    damaged = json.loads(json.dumps(real_listing))
    _first_core(damaged)["url"] = "https://[::1/x"
    rule_id = _first_core(damaged)["id"]
    feed = tmp_path / "listing.json"
    feed.write_text(json.dumps(damaged))
    fake = _script(tmp_path, f"cat {feed}")
    driver = (
        "import sys; from pathlib import Path; "
        f"sys.path.insert(0, {str(ROOT / 'scripts' / 'docs')!r}); "
        "import build_site; "
        f"build_site.slopvac_binary = lambda: Path({str(fake)!r}); "
        f"raise SystemExit(build_site.main(['--out', {str(tmp_path / 'out')!r}]))"
    )
    run = subprocess.run(
        [sys.executable, "-c", driver],
        capture_output=True,
        text=True,
        check=False,
        cwd=tmp_path,
    )
    assert run.returncode == 1, run.stderr
    assert rule_id in run.stderr
    assert "https://[::1/x" not in run.stderr
    assert "Traceback" not in run.stderr



# --- pack contents ---------------------------------------------------------


def test_a_pack_page_lists_the_styles_and_terms_its_files_hold(
    sources: dict[str, Path],
) -> None:
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "## Styles\n\n| Style | Description |\n| --- | --- |\n| `tidy` | A tidy style. |" in page
    assert "| `Alpha Service` | product | no |" in page
    assert "| `Beta Service` | product | no |" in page


def _set_terms(sources: dict[str, Path], entries: str) -> None:
    path = sources["packs"] / "style-pack" / "slopvac-plugin.toml"
    path.write_text(path.read_text().replace('["terms/a.toml", "terms/b.toml"]', entries))


# The three boundaries follow crates/slopvac-plugin-loader/src/expand.rs:63-70,103-117.
def test_a_missing_literal_path_stops_the_build(sources: dict[str, Path]) -> None:
    (sources["packs"] / "style-pack" / "terms" / "b.toml").unlink()
    with pytest.raises(SystemExit, match=r"terms/b\.toml: cannot read pack file"):
        _run(sources)


def test_a_glob_that_matches_no_file_adds_nothing(sources: dict[str, Path]) -> None:
    _set_terms(sources, '["terms/a.toml", "terms/none-*.toml"]')
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "| `Alpha Service` | product | no |" in page
    assert "Beta Service" not in page


def test_a_negated_class_glob_matches_the_files_globset_selects(
    sources: dict[str, Path],
) -> None:
    # globset reads `[^x]` as a negated class (expand.rs:298); the binary's loader expands it.
    _set_terms(sources, '["terms/[^x]*.toml"]')
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "Alpha Service" in page
    assert "Beta Service" in page


def test_a_negated_class_glob_leaves_out_the_files_it_excludes(
    sources: dict[str, Path],
) -> None:
    _set_terms(sources, '["terms/[^a]*.toml"]')
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "Beta Service" in page
    assert "Alpha Service" not in page


def _provide(sources: dict[str, Path], key: str, entry: str, files: dict[str, str]) -> None:
    path = sources["packs"] / "style-pack" / "slopvac-plugin.toml"
    path.write_text(path.read_text().replace("[provides]\n", f'[provides]\n{key} = ["{entry}"]\n'))
    for name, body in files.items():
        target = sources["packs"] / "style-pack" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(body)


@pytest.mark.parametrize(
    ("name", "body"),
    [
        pytest.param(
            "rules/cat.yaml",
            "schema_version: 3\nid: ycat\nrules:\n  - id: r1\n    name: Yaml rule\n    severity: error\n",
            id="yaml",
        ),
        pytest.param(
            "rules/cat.toml",
            'schema_version = 3\nid = "ycat"\n[[rules]]\nid = "r1"\nname = "Yaml rule"\nseverity = "error"\n',
            id="toml",
        ),
    ],
)
def test_a_non_json_category_file_renders_on_the_pack_page(
    sources: dict[str, Path], name: str, body: str
) -> None:
    _provide(sources, "categories", name, {name: body})
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert "### `ycat`" in page
    # A rule is named by its qualified id, `<plugin>:<category>.<rule>` (plugins.md section 2).
    assert "| `style-pack:ycat.r1` | Yaml rule | `error` |" in page


@pytest.mark.parametrize(
    ("match", "expected"),
    [
        pytest.param("", "`warning`", id="checked"),
        pytest.param("    match:\n      kind: judgement\n", "`suggestion`", id="judgement"),
    ],
)
def test_an_omitted_severity_shows_the_loader_default(
    sources: dict[str, Path], match: str, expected: str
) -> None:
    # crates/slopvac-rules/src/model.rs:1439-1444.
    body = f"schema_version: 3\nid: dcat\nrules:\n  - id: r1\n    name: Rule\n{match}"
    _provide(sources, "categories", "rules/cat.yaml", {"rules/cat.yaml": body})
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert f"| Rule | {expected} |" in page


def test_a_severity_outside_the_contract_stops_the_build(sources: dict[str, Path]) -> None:
    body = (
        "schema_version: 3\nid: bcat\nrules:\n  - id: r1\n    name: Rule\n"
        "    severity: '[x](https://example.com)'\n"
    )
    _provide(sources, "categories", "rules/cat.yaml", {"rules/cat.yaml": body})
    with pytest.raises(SystemExit, match="is not one of error, warning, suggestion"):
        _run(sources)


def test_a_tagger_with_when_shows_the_default_sentence_scope(
    sources: dict[str, Path],
) -> None:
    # declarative.rs:230 and docs/contract/plugins.md:84: `when` defaults to `sentence`.
    _provide(
        sources,
        "taggers",
        "t/*.yaml",
        {
            "t/lex.yaml": "id: lex\ntag: a\nmatch: [x]\n",
            "t/struct.yaml": "id: struct\ntag: b\nwhen: {block_kind: paragraph}\n",
            "t/para.yaml": "id: para\ntag: c\nscope: paragraph\nwhen: {block_kind: paragraph}\n",
        },
    )
    assert _run(sources) == 0
    rows = _read(sources, "plugins/bundled/style-pack/index.md").splitlines()
    scope = {r.split("|")[1].strip(): r.split("|")[3].strip() for r in rows if r.startswith("| `")}
    assert scope["`struct`"] == "`sentence`"
    assert scope["`para`"] == "`paragraph`"
    assert scope["`lex`"] == ""


def test_overlapping_entries_list_a_file_once_and_the_first_entry_wins(
    sources: dict[str, Path],
) -> None:
    _set_terms(sources, '["terms/b.toml", "terms/*.toml", "terms/a.toml"]')
    assert _run(sources) == 0
    page = _read(sources, "plugins/bundled/style-pack/index.md")
    assert page.count("| `Alpha Service` |") == 1
    assert page.count("| `Beta Service` |") == 1
    assert page.index("Beta Service") < page.index("Alpha Service")


def test_the_core_pack_shows_the_release_version_in_page_and_index(tmp_path: Path) -> None:
    import plugin_pages

    (tmp_path / "Cargo.toml").write_text('[workspace.package]\nversion = "3.1.0-rc.2"\n')
    pages = plugin_pages.generate_packs(
        plugin_pages.SchemaSet(REAL_SCHEMAS),
        [],
        core=(build_site.CORE_DIR, build_site.CORE_ROOTS),
        core_version=build_site.core_version(tmp_path),
        inventory=lambda found: {"core": {kind: [] for kind in plugin_pages.CONTENT_KEYS}},
    )
    page, index = pages["plugins/bundled/core/index.md"], pages["plugins/bundled/index.md"]
    assert "| Version | 3.1.0 |" in page
    assert "| [core](core/index.md) | 3.1.0 |" in index
    assert "3.1.0-rc.2" not in page + index
    assert build_site.CORE_VERSION == build_site.core_version(ROOT)


def test_plugins_dir_selects_the_whole_pack_set_without_checkout_core(
    sources: dict[str, Path], tmp_path: Path
) -> None:
    second = tmp_path / "more"
    shutil.copytree(sources["packs"] / "style-pack", second / "other")
    manifest = second / "other" / "slopvac-plugin.toml"
    manifest.write_text(
        manifest.read_text().replace('id = "style-pack"', 'id = "other"').split("[[requires]]")[0]
    )
    assert _run(sources, "--plugins-dir", str(second)) == 0
    out = sources["out"] / "plugins" / "bundled"
    assert sorted(p.name for p in out.iterdir() if p.is_dir()) == ["other", "plug", "style-pack"]


def test_without_plugins_dir_the_checkout_core_joins_the_default_packs(
    sources: dict[str, Path], monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(build_site, "PACKS_DIRS", [sources["packs"]])
    argv = [
        "--out", str(sources["out"]),
        "--config", str(sources["config"]),
        "--schemas-dir", str(sources["schemas"]),
        "--reference-dir", str(sources["reference"]),
    ]  # fmt: skip
    assert build_site.main(argv) == 0
    assert (sources["out"] / "plugins/bundled/core/index.md").is_file()
    assert (sources["out"] / "plugins/bundled/style-pack/index.md").is_file()


def test_the_core_page_shows_a_rule_that_ships_off_with_its_enabled_level() -> None:
    import plugin_pages

    # `engine` has no category file, so the core page takes it from the listing, as it takes
    # `terms` and `diagram`; `core_off_rules` holds the rules whose `effective_severity` is off.
    engine = {
        "id": "engine",
        "title": "Engine",
        "description": "Built by the engine.",
        "rules": [{"id": "quiet", "name": "Rule quiet", "severity": "warning"}],
    }
    pages = plugin_pages.generate_packs(
        plugin_pages.SchemaSet(REAL_SCHEMAS),
        [],
        core=(build_site.CORE_DIR, build_site.CORE_ROOTS),
        core_version="3.0.0",
        # One category file of the core pack, as the binary's inventory would list it.
        inventory=lambda found: {
            "core": {**{kind: [] for kind in plugin_pages.CONTENT_KEYS}, "categories": ["categories/ai-residue.json"]}
        },
        core_categories=[engine],
        core_off_rules={"core:engine.quiet"},
    )
    page = pages["plugins/bundled/core/index.md"]
    assert "| `core:engine.quiet` | Rule quiet | `off` (`warning` when enabled) |" in page
    assert "| `core:ai-residue.chat-leakage` | Delete chat-session leakage | `error` |" in page


def test_a_malformed_pack_file_stops_the_build(sources: dict[str, Path]) -> None:
    (sources["packs"] / "style-pack" / "terms" / "a.toml").write_text("terms = [")
    with pytest.raises(SystemExit, match="cannot read pack file"):
        _run(sources)


def test_the_core_pack_page_lists_its_rules_styles_genres_and_taggers() -> None:
    pages = build_site.build(build_site.load_site())
    page = pages["plugins/bundled/core/index.md"]
    assert "## Rules" in page
    assert (
        "| [`core:orwell.stale-figure`](../../../rules/orwell/stale-figure.md) | Cut the stale figure |"
        in page
    )
    assert "| `ste` | Simplified Technical English" in page
    assert "| `google` |" in page
    assert "| `agent-instructions` | `reference` |" in page
    assert "| `quote-block` | `quote` | `paragraph` |" in page
    assert "| [core](core/index.md) |" in pages["plugins/bundled/index.md"]
    assert build_site.broken_links(pages) == []


def test_the_terms_pack_page_lists_its_terms() -> None:
    page = build_site.build(build_site.load_site())["plugins/bundled/terms/index.md"]
    assert "| `Amazon Bedrock` | product | no |" in page
    assert "| `AWS Lambda` | product | yes |" in page
