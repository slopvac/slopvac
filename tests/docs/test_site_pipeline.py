"""The docs site pipeline: embeds, links, the provenance gate, llms files and fragments.

Tests that need the binary run the real build once (module scope) and assert on the
generated page inventory. They compare sets and parsed fields, never prose.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import fragments
import guide_pages
import lint_guides
import llms
import starlight
import yaml

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

REPO = "https://github.com/example/repo"
TAG = "v9.9.9"


def _guides(tmp_path: Path, **files: str) -> Path:
    directory = tmp_path / "guides"
    directory.mkdir(parents=True)
    for name, text in files.items():
        (directory / f"{name}.md").write_text(text)
    return directory


def _gen(directory: Path, **kwargs):
    return guide_pages.generate_guides(directory, REPO, tag=TAG, **kwargs)


# --- embeds and links --------------------------------------------------------


def test_embed_marker_expands_to_the_fragment(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n<!-- embed: frag/one -->\n\nAfter.\n")
    pages = _gen(d, embeds={"frag/one": "FRAGMENT\n"})
    assert pages["guides/a.md"] == "# A\n\nFRAGMENT\n\nAfter.\n"


def test_unknown_embed_fails_the_build(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n<!-- embed: nope -->\n")
    with pytest.raises(SystemExit, match="unknown embed 'nope'"):
        _gen(d)


def test_links_resolve_to_a_route_before_the_tag_and_never_to_main(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n[x](../reference/cli.md) [y](../contract/y.md)\n")
    pages = _gen(d, routes={"docs/reference/cli.md": "cli/index.md"}, inventory={"cli/index.md"})
    body = pages["guides/a.md"]
    assert "[x](../cli/index.md)" in body
    assert f"({REPO}/blob/{TAG}/docs/contract/y.md)" in body
    assert "blob/main" not in body


def test_a_route_to_a_missing_page_fails(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n[x](../reference/cli.md)\n")
    with pytest.raises(SystemExit, match="not published"):
        _gen(d, routes={"docs/reference/cli.md": "cli/index.md"}, inventory=set())


def test_index_lists_extra_pages_in_the_fixed_order(tmp_path: Path) -> None:
    d = _guides(tmp_path, zeta="# Zeta\n", ci="# CI\n", **{"quick-start": "# Quick\n"})
    pages = _gen(d, extra={"guides/examples.md": "# Examples\n"})
    links = [line for line in pages["guides/index.md"].splitlines() if line.startswith("- ")]
    assert links == [
        "- [Quick](quick-start.md)",
        "- [Examples](examples.md)",
        "- [CI](ci.md)",
        "- [Zeta](zeta.md)",
    ]


# --- provenance gate ------------------------------------------------------------


def test_a_hand_written_command_block_fails_the_gate(tmp_path: Path) -> None:
    """The red run: any fence language counts, so a yaml or toml block fails like a shell one."""
    for lang in ("sh", "yaml", "toml", "python", ""):
        d = _guides(tmp_path / (lang or "bare"), a=f"# A\n\n```{lang}\nx\n```\n")
        with pytest.raises(SystemExit, match="provenance gate"):
            _gen(d)


def test_an_embed_and_an_inert_block_pass_the_gate(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n<!-- embed: e -->\n\n```text\nplain\n```\n")
    assert "guides/a.md" in _gen(d, embeds={"e": "```sh\nslopvac lint\n```\n"})


def test_the_baseline_only_shrinks(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n")
    (d / guide_pages.BASELINE).write_text('a = 2\n')
    with pytest.raises(SystemExit, match="lower it"):
        _gen(d)


def test_the_repository_baseline_is_exact() -> None:
    counts = {
        p.stem: guide_pages.hand_written_fences(p.read_text())
        for p in build_site.GUIDES_DIR.glob("*.md")
    }
    baseline = guide_pages.load_baseline(build_site.GUIDES_DIR)
    assert guide_pages.provenance_problems(counts, baseline) == []


# --- llms files and the raw text writer --------------------------------------------


def _pages() -> dict[str, str]:
    return {
        "guides/index.md": "# Guides\n",
        "guides/quick-start.md": "# Quick start\n\nText.\n",
        "cli/index.md": "# Command line\n",
        "reference/error-codes.md": "# Error codes\n",
        "config/index.md": "# Configuration\n",
    }


def test_llms_pair_has_canonical_links_and_v3_pages_only() -> None:
    out = llms.generate_llms(_pages(), "https://x.org/base/", "v3")
    assert set(out) == {"llms.txt", "llms-full.txt"}
    links = re.findall(r"\]\((\S+)\)", out["llms.txt"])
    assert links
    assert all(link.startswith("https://x.org/base/v3/") for link in links)
    assert "https://x.org/base/v3/guides/quick-start/" in links
    assert "Source: https://x.org/base/v3/guides/quick-start/" in out["llms-full.txt"]


@pytest.mark.parametrize("phrase", ["recipe apply", "Recipe  Apply", "built on PyO3"])
def test_llms_refuses_an_unshipped_feature(phrase: str) -> None:
    pages = _pages()
    pages["guides/quick-start.md"] += phrase + "\n"
    with pytest.raises(SystemExit, match="unshipped"):
        llms.generate_llms(pages, "https://x.org/", "v3")


def test_starlight_writes_txt_files_to_public(tmp_path: Path) -> None:
    out = llms.generate_llms(_pages(), "https://x.org/base/", "v3")
    starlight.write_site({**_pages(), **out}, tmp_path, "v3", "https://x.org", "/base/")
    assert (tmp_path / "public" / "llms.txt").read_text() == out["llms.txt"]
    assert not (tmp_path / "src/content/docs/v3/llms.txt").exists()


# --- the real build ----------------------------------------------------------------


@pytest.fixture(scope="module")
def site() -> dict[str, str]:
    return build_site.build(build_site.load_site())


def test_real_build_publishes_one_llms_pair_and_no_main_links(site: dict[str, str]) -> None:
    assert sorted(p for p in site if p.endswith(".txt")) == ["llms-full.txt", "llms.txt"]
    assert "blob/main" not in "".join(t for p, t in site.items() if p.startswith("guides/"))
    assert build_site.broken_links(site) == []
    guides = {p for p in site if p.startswith("guides/") and p != "guides/index.md"}
    for page in guides:
        slug = page.removeprefix("guides/").removesuffix(".md")
        assert f"/v3/guides/{slug}/" in site["llms.txt"]


def test_real_guides_and_llms_name_no_unshipped_feature(site: dict[str, str]) -> None:
    names = [p for p in site if p.startswith("guides/")] + ["llms.txt", "llms-full.txt"]
    assert llms.forbidden_problems(site, names) == []


def test_index_orders_start_integrate_extend_reference(site: dict[str, str]) -> None:
    heads = [line for line in site["index.md"].splitlines() if line.startswith("## ")]
    assert heads == ["## Start", "## Integrate", "## Extend", "## Reference"]


def test_error_code_page_equals_the_committed_registry(site: dict[str, str]) -> None:
    registry = json.loads((ROOT / "docs/reference/error-codes.json").read_text())["codes"]
    active = {c["code"] for c in registry if not c["retired"]}
    retired = {c["code"] for c in registry if c["retired"]}
    head, _, tail = site["reference/error-codes.md"].partition("## Retired codes")
    tail = tail.split("\n## ")[0]
    row = re.compile(r"^\| `([a-z0-9-]+)` \|", re.M)
    page_active, page_retired = set(row.findall(head)), set(row.findall(tail))
    assert page_active == active
    # The registry flags only the codes that the catalogs still list as retired. The page
    # also lists the older retirements, which exist only in the append-only lock.
    assert retired <= page_retired
    assert not page_retired & page_active
    shipped = {line.split()[0] for line in (ROOT / "docs/reference/error-codes.lock").read_text().splitlines()
               if line and not line.startswith("#")}
    assert page_retired <= shipped


def test_cli_pages_cover_the_commands_of_the_cli_reference(site: dict[str, str]) -> None:
    heading = re.compile(r"^#{1,6} `?slopvac ([^`\n]+?)`?$", re.M)
    reference = set(heading.findall((ROOT / "docs/reference/cli.md").read_text()))
    pages = {
        c
        for path, text in site.items()
        if path.startswith("cli/") and path != "cli/index.md"
        for c in heading.findall(text)
    }
    assert pages == reference


# --- fragments --------------------------------------------------------------------


def test_action_inputs_table_names_every_input_of_action_yml() -> None:
    names = fragments.action_input_names(build_site.ACTION_YML)
    table = fragments.action_inputs(build_site.ACTION_YML)
    assert set(re.findall(r"^\| `([\w-]+)` \|", table, re.M)) == names


def test_example_workflows_use_only_real_action_inputs_and_no_dead_paths() -> None:
    names = fragments.action_input_names(build_site.ACTION_YML)
    for example in sorted((ROOT / "examples").glob("github-workflow-*.yml")):
        workflow = yaml.safe_load(example.read_text())
        for job in workflow["jobs"].values():
            for step in job["steps"]:
                if str(step.get("uses", "")).startswith("slopvac/slopvac@"):
                    inputs = step.get("with", {})
                    assert set(inputs) <= names, example.name
                    assert not ("paths" in inputs and inputs.get("changed-files-only")), example.name


def test_format_table_matches_the_formats_of_lint_help() -> None:
    help_text = (
        "      --format <FORMAT>\n          Report. [possible values: text, json, sarif]\n"
        "      --json\n          Alias for --format json.\n"
    )
    formats, aliases = fragments.lint_formats(help_text)
    assert formats == ["text", "json", "sarif"]
    assert aliases == {"json": "--json"}
    assert "| `text` | none |" in fragments.format_table(help_text)


def test_real_format_table_has_every_clap_format(site: dict[str, str]) -> None:
    text = site["guides/output-formats.md"]
    formats = ["text", "pretty", "full", "json", "github", "sarif", "rdjsonl", "codeclimate",
               "junit", "checkstyle", "markdown", "html"]
    for fmt in formats:
        assert re.search(rf"^\| `{fmt}` \|", text, re.M), fmt


def test_prime_fragments_ignore_project_and_user_notes(tmp_path: Path, slopvac_binary: Path) -> None:  # noqa: F811
    """The synthetic note appears in a project run, and never in the generated fragment."""
    marker = "SYNTHETIC-NOTE-7f3a"
    (tmp_path / ".slopvac").mkdir()
    (tmp_path / ".slopvac" / "PRIME.md").write_text(f"<!-- slopvac:topic write -->\n{marker}\n")
    planted = fragments.cli(slopvac_binary, "prime", "write", cwd=tmp_path)
    assert marker in planted  # the plant works, so the absence below proves something
    generated = fragments.cli_fragments(slopvac_binary)
    assert marker not in "".join(generated.values())


def test_prime_fragments_are_built_in_guidance_for_both_topics(slopvac_binary: Path) -> None:  # noqa: F811
    generated = fragments.cli_fragments(slopvac_binary)
    assert {"prime/write", "prime/review", "format-table", "harness-table"} <= generated.keys()
    assert all(generated[k].startswith("`") for k in ("prime/write", "prime/review"))


# --- staged guide lint --------------------------------------------------------------


def test_staging_writes_guide_pages_only_and_counts_them(tmp_path: Path) -> None:
    pages = {"guides/a.md": "# A\n", "guides/index.md": "# G\n", "cli/index.md": "# C\n"}
    staged = lint_guides.stage(pages, tmp_path)
    assert sorted(p.relative_to(tmp_path).as_posix() for p in staged) == ["guides/a.md", "guides/index.md"]
    assert lint_guides.inventory_count(pages) == 2


def test_lint_refuses_a_zero_or_mismatched_page_count(tmp_path: Path) -> None:
    assert lint_guides.lint(Path("/bin/false"), [], 0) == 2
    assert lint_guides.lint(Path("/bin/false"), [tmp_path / "a.md"], 2) == 2


def test_staging_directory_is_outside_the_lint_excludes(tmp_path: Path) -> None:
    config = (ROOT / "slopvac.toml").read_text()
    staged = lint_guides.stage({"guides/a.md": "# A\n"}, tmp_path)[0]
    assert "build" not in staged.parts and "dist" not in staged.parts
    assert "**/build/**" in config
