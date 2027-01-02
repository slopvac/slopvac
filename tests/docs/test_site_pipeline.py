"""The docs site pipeline: embeds, links, the provenance gate, llms files and fragments.

Tests that need the binary run the real build once (module scope) and assert on the
generated page inventory. They compare sets and parsed fields, never prose.
"""

from __future__ import annotations

import dataclasses
import json
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlsplit

import pytest
from markdown_it import MarkdownIt

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import capabilities
import fragments
import guide_pages
import lint_guides
import llms
import mdlinks
import nav
import sdk_pages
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


def test_links_resolve_to_a_route_before_the_tag_and_never_to_main(
    tmp_path: Path,
) -> None:
    d = _guides(tmp_path, a="# A\n\n[x](../reference/cli.md) [y](../contract/y.md)\n")
    pages = _gen(
        d, routes={"docs/reference/cli.md": "cli/index.md"}, inventory={"cli/index.md"}
    )
    body = pages["guides/a.md"]
    assert "[x](../cli/index.md)" in body
    assert f"({REPO}/blob/{TAG}/docs/contract/y.md)" in body
    assert "blob/main" not in body


def test_a_candidate_build_publishes_the_release_version_and_tag() -> None:
    assert build_site.release_version("3.0.0-rc.9") == "3.0.0"
    assert build_site.release_version("3.0.0") == "3.0.0"
    assert build_site.RELEASE_TAG == f"v{build_site.CORE_VERSION}"
    assert "-" not in build_site.CORE_VERSION


def test_a_page_that_names_a_release_candidate_fails_the_build() -> None:
    repo = build_site.REPO_URL
    slug = repo.removeprefix("https://github.com/")
    pages = {
        "link.md": f"[x]({repo}/blob/rc/v1.2.3-rc.4/x.md)",
        "version.md": "slopvac 1.2.3-rc.4",
        "code.md": "Install slopvac `3.0.0-rc.17`, or `slopvac` `3.0.0-rc.17`",
        "action.md": f"uses: {slug}@rc/v1.2.3-rc.4",
        "pypi.md": "pip install slopvac==1.2.3rc4",
        "placeholder.md": "slopvac 1.2.3, and `<version>-rc.<n>`",
        # A plugin's own prerelease and another repository's candidate name no slopvac release.
        "inventory.md": "| fence-tagger | 0.3.0-rc.1 |",
        "plugin.md": "slopvac-plugin 1.2.3-rc.4, [y](https://example.test/blob/rc/v1.2.3-rc.4/y.md)",
        "plugin-code.md": "slopvac-plugin `1.2.3-rc.4`",
    }
    assert [p.split(":", 1)[0] for p in build_site.candidate_pin_problems(pages)] == [
        "link.md",
        "version.md",
        "code.md",
        "action.md",
        "pypi.md",
    ]


def test_a_route_to_a_missing_page_fails(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n[x](../reference/cli.md)\n")
    with pytest.raises(SystemExit, match="not published"):
        _gen(d, routes={"docs/reference/cli.md": "cli/index.md"}, inventory=set())


def test_the_guide_index_follows_the_navigation_order(tmp_path: Path) -> None:
    d = _guides(
        tmp_path,
        zeta="# Zeta\n",
        ci="---\nsection: get-started\norder: 40\n---\n# CI\n",
        **{"quick-start": "---\nsection: get-started\norder: 20\n---\n# Quick\n"},
    )
    pages = _gen(d, extra={"guides/examples.md": "# Examples\n"})
    links = [
        line for line in pages["guides/index.md"].splitlines() if line.startswith("- ")
    ]
    assert links == [
        "- [Quick](quick-start.md)",
        "- [CI](ci.md)",
        "- [Examples](examples.md)",
        "- [Zeta](zeta.md)",
    ]


# --- provenance gate ------------------------------------------------------------


def test_a_hand_written_command_block_fails_the_gate(tmp_path: Path) -> None:
    """The red run: any fence language counts, and so does a command in a plain-text block."""
    for lang, body in (
        ("sh", "x"),
        ("yaml", "x"),
        ("toml", "x"),
        ("python", "x"),
        ("", "x"),
        ("text", "$ slopvac lint a.md"),
        ("markdown", "slopvac lint a.md"),
    ):
        d = _guides(
            tmp_path / (lang or "bare") / body[:2], a=f"# A\n\n```{lang}\n{body}\n```\n"
        )
        with pytest.raises(SystemExit, match="provenance gate"):
            _gen(d)


def test_an_embed_and_an_inert_block_pass_the_gate(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n<!-- embed: e -->\n\n```text\nplain\n```\n")
    assert "guides/a.md" in _gen(d, embeds={"e": "```sh\nslopvac lint\n```\n"})


def _pin(directory: Path, slug: str, *blocks: str) -> None:
    digests = [guide_pages.hand_written_fences(f"```sh\n{b}\n```\n")[0] for b in blocks]
    pins = ", ".join(f'"{x}"' for x in digests)
    (directory / guide_pages.BASELINE).write_text(f'"{slug}" = [{pins}]\n')


def test_a_pinned_block_passes_and_a_same_count_replacement_fails(tmp_path: Path) -> None:
    d = _guides(tmp_path / "ok", a="# A\n\n```sh\nold\n```\n")
    _pin(d, "a", "old")
    assert "guides/a.md" in _gen(d)
    # One block before, one after, so a count-only gate would pass. The content differs.
    swapped = _guides(tmp_path / "swap", a="# A\n\n```sh\nnew\n```\n")
    _pin(swapped, "a", "old")
    with pytest.raises(SystemExit, match="not in the baseline") as raised:
        _gen(swapped)
    assert "no block matches" in str(raised.value)


def test_a_second_copy_of_a_pinned_block_fails(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n\n```sh\nold\n```\n\n```sh\nold\n```\n")
    _pin(d, "a", "old")
    with pytest.raises(SystemExit, match="not in the baseline"):
        _gen(d)


def test_a_pin_without_its_block_is_stale(tmp_path: Path) -> None:
    d = _guides(tmp_path, a="# A\n")
    _pin(d, "a", "gone")
    with pytest.raises(SystemExit, match="remove it"):
        _gen(d)


@pytest.mark.parametrize(
    "fence_close",
    ["````", "```` "],
)
def test_a_longer_closing_fence_still_hashes_the_block(fence_close: str) -> None:
    """CommonMark closes a three-backtick block at four backticks; the block renders as code."""
    text = f"# A\n\n```sh\nslopvac lint .\n{fence_close}\n"
    assert len(guide_pages.hand_written_fences(text)) == 1
    assert (
        len(guide_pages.hand_written_fences("# A\n\n~~~sh\nslopvac lint .\n~~~~~\n")) == 1
    )


def test_fence_parsing_follows_commonmark_lengths(tmp_path: Path) -> None:
    # A shorter or other-character line inside a block does not close it: one block, one digest.
    inner = "# A\n\n````sh\nslopvac lint .\n```\n~~~~\nstill inside\n````\n"
    assert len(guide_pages.hand_written_fences(inner)) == 1
    # An unclosed block runs to the end of the guide and still counts.
    assert len(guide_pages.hand_written_fences("# A\n\n```sh\nslopvac lint .\n")) == 1
    d = _guides(tmp_path, a="# A\n\n```sh\nslopvac lint .\n````\n")
    with pytest.raises(SystemExit, match="provenance gate"):
        _gen(d)


@pytest.mark.parametrize(
    ("env", "required"),
    [
        ({}, False),
        ({"CI": "false"}, False),
        ({"CI": "true"}, True),
        ({"GITHUB_ACTIONS": "true"}, True),
        ({"SLOPVAC_DOCS_REQUIRE_BASE": "1"}, True),
    ],
)
def test_a_missing_merge_base_is_an_error_only_in_ci(
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    env: dict[str, str],
    required: bool,
) -> None:
    for name in ("CI", "GITHUB_ACTIONS", "SLOPVAC_DOCS_REQUIRE_BASE"):
        monkeypatch.delenv(name, raising=False)
    for name, value in env.items():
        monkeypatch.setenv(name, value)
    monkeypatch.setattr(guide_pages, "merge_base", lambda repo, ref: None)
    if required:
        with pytest.raises(SystemExit, match="no merge base"):
            build_site._grandfathered_blocks(build_site.GUIDES_DIR)
    else:
        assert build_site._grandfathered_blocks(build_site.GUIDES_DIR) is None
        assert "no merge base" in capsys.readouterr().err


def _git(repo: Path, *args: str) -> None:
    subprocess.run(
        [
            "git",
            "-C",
            str(repo),
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.org",
            *args,
        ],
        check=True,
        capture_output=True,
    )


def test_the_baseline_cannot_grow_against_the_merge_base(tmp_path: Path) -> None:
    guides = tmp_path / "docs" / "guides"
    guides.mkdir(parents=True)
    (guides / "a.md").write_text("# A\n\n```sh\nold\n```\n")
    _git(tmp_path, "init", "-q", "-b", "main")
    _git(tmp_path, "add", ".")
    _git(tmp_path, "commit", "-q", "-m", "base")
    at_base = guide_pages.base_fences(tmp_path, ["a", "b"], "HEAD")
    old = guide_pages.hand_written_fences("```sh\nold\n```\n")
    new = guide_pages.hand_written_fences("```sh\nnew\n```\n")
    assert guide_pages.growth_problems({"a": old}, at_base) == []
    assert guide_pages.growth_problems({"a": []}, at_base) == []
    # A replaced block, an added block and a block of a new guide are all growth.
    assert len(guide_pages.growth_problems({"a": new}, at_base)) == 1
    assert len(guide_pages.growth_problems({"a": [*old, *old]}, at_base)) == 1
    assert len(guide_pages.growth_problems({"b": old}, at_base)) == 1


def test_the_build_checks_baseline_growth_with_the_merge_base_blocks(
    tmp_path: Path,
) -> None:
    d = _guides(tmp_path, a="# A\n\n```sh\nnew\n```\n")
    _pin(d, "a", "new")
    with pytest.raises(SystemExit, match="merge base does not hold"):
        _gen(d, base_blocks={"a": []})
    assert "guides/a.md" in _gen(
        d, base_blocks={"a": guide_pages.hand_written_fences("```sh\nnew\n```\n")}
    )


# --- llms files and the raw text writer --------------------------------------------


def _pages() -> dict[str, str]:
    return {
        "guides/index.md": "# Guides\n",
        "guides/quick-start.md": "# Quick start\n\nText.\n",
        "cli/index.md": "# Command line\n",
        "reference/error-codes.md": "# Error codes\n",
        "config/index.md": "# Configuration\n",
    }


@pytest.mark.parametrize(
    ("docs_base", "root"),
    [
        (None, "https://x.org/base/"),
        ("/", "https://x.org/"),
        ("/preview/", "https://x.org/preview/"),
    ],
)
def test_llms_pair_has_canonical_links_and_v3_pages_only(
    docs_base: str | None, root: str
) -> None:
    out = llms.generate_llms(_pages(), "https://x.org/base/", "v3", docs_base=docs_base)
    assert set(out) == {"llms.txt", "llms-full.txt"}
    links = re.findall(r"\]\((\S+)\)", out["llms.txt"])
    # The full text export sits beside the index, at the site base; every other link is v3.
    assert f"{root}llms-full.txt" in links
    assert all(link.startswith(f"{root}v3/") for link in links if link != f"{root}llms-full.txt")
    assert f"{root}v3/guides/quick-start/" in links
    assert f"Source: {root}v3/guides/quick-start/" in out["llms-full.txt"]
    assert "/base/" not in out["llms-full.txt"] or root.endswith("/base/")


@pytest.mark.parametrize(
    ("docs_base", "root"), [(None, "https://x.org/base/"), ("/", "https://x.org/")]
)
def test_llms_full_body_links_point_at_their_canonical_pages(
    docs_base: str | None, root: str
) -> None:
    pages = _pages()
    pages["guides/quick-start.md"] += (
        '[a](agent-setup.md#top "Setup") [c](../cli/index.md) [e](../reference/error-codes.md)\n'
    )
    pages["guides/agent-setup.md"] = "# Agent setup\n"
    pages["guides/quick-start.md"] += "[h](#step-1) `[code](#not)`\n"
    out = llms.generate_llms(pages, "https://x.org/base/", "v3", docs_base=docs_base)
    body = out["llms-full.txt"]
    # A heading link of the same page loses its page in the concatenated export.
    assert f"[h]({root}v3/guides/quick-start/#step-1)" in body
    assert "`[code](#not)`" in body
    assert f'[a]({root}v3/guides/agent-setup/#top "Setup")' in body
    assert f"[c]({root}v3/cli/)" in body
    assert f"[e]({root}v3/reference/error-codes/)" in body
    assert not re.search(r"\]\((?!https://)", body.replace("`[code](#not)`", ""))
    pages["guides/quick-start.md"] += "[x](nowhere.md)\n"
    with pytest.raises(SystemExit, match="not published"):
        llms.generate_llms(pages, "https://x.org/", "v3")


@pytest.mark.parametrize(
    "phrase",
    [
        "built on PyO3",
        "Install the Python SDK.",
        'pip install "slopvac-plugin[conformance]"',
        "run slopvac-plugin-conformance",
    ],
)
def test_llms_refuses_an_unshipped_feature(phrase: str) -> None:
    pages = _pages()
    pages["guides/quick-start.md"] += phrase + "\n"
    with pytest.raises(SystemExit, match="unshipped"):
        llms.generate_llms(pages, "https://x.org/", "v3")


@pytest.mark.parametrize(
    "text",
    [
        "Use reviewdog with `-reporter=github-pr-review`.",
        "A binary-extractor hook, a provider plugin.",
        "Edit `slopvac-plugin.toml`.",
        'Set `kind = "binary-extractor"` in `[[plugin.hooks]]`.',
        "Write reporter plugins.",
        "Use it for a tagger, extractor, reporter or provider.",
        "kind = 'reporter'",
        "a fixer hook",
        "Use it for a tagger, extractor, fixer or provider.",
        'Set `kind = "fixer"` in `[[plugin.hooks]]`.',
        "kind = 'fixer'",
    ],
)
def test_llms_keeps_words_that_name_no_unshipped_hook(text: str) -> None:
    pages = _pages()
    pages["guides/quick-start.md"] += text + "\n"
    assert "llms.txt" in llms.generate_llms(pages, "https://x.org/", "v3")


def _plant_plugin_crates(
    root: Path, kinds: tuple[str, ...], used: tuple[str, ...]
) -> None:
    plugins = root / "crates" / "slopvac-plugins" / "src"
    plugins.mkdir(parents=True)
    schema = root / "schemas" / "v3" / "plugin-protocol.schema.json"
    schema.parent.mkdir(parents=True)
    arms = [
        {"if": {"properties": {"method": {"const": f"{re.sub(r'(?<=[a-z])(?=[A-Z])', '-', k).lower()}/run"}}}}
        for k in kinds
    ]
    schema.write_text(json.dumps({"$defs": {"Call": {"allOf": [{"if": {"const": "initialize"}}, *arms]}}}))
    (plugins / "api.rs").write_text(
        "impl Plugin {\n    pub fn tag(&self) {\n        call(HookKind::Tagger);\n    }\n"
        "    pub fn recipe(&self) {\n        call(HookKind::Recipe);\n    }\n}\n"
    )
    app = root / "crates" / "slopvac" / "src"
    app.mkdir(parents=True)
    (app / "main.rs").write_text("".join(f"let _ = HookKind::{k};\n" for k in used))


def test_wired_hook_kinds_come_from_code_outside_the_plugin_api(tmp_path: Path) -> None:
    _plant_plugin_crates(tmp_path, ("Tagger", "Recipe", "Scorer"), used=("Tagger",))
    assert capabilities.hook_kinds(tmp_path) == ["Tagger", "Recipe", "Scorer"]
    assert capabilities.wired_hook_kinds(tmp_path) == {"Tagger"}
    # Wiring the kind changes what the pages may say, with no wording list to edit.
    patterns = capabilities.unwired_kind_patterns(tmp_path)
    assert any(p.search("a recipe hook") for p in patterns)
    assert not any(p.search("a tagger hook") for p in patterns)
    _plant_plugin_crates(
        tmp_path / "shipped", ("Tagger", "Recipe"), used=("Tagger", "Recipe")
    )
    assert not capabilities.unwired_kind_patterns(tmp_path / "shipped")


@pytest.mark.parametrize(
    ("page", "measured"),
    [
        # A base rate per 10k words, a count "N of M", reviewed hits and a percent precision.
        ("rules/prose-inflation/vague-quantifier.md", True),
        ("rules/ai-tells-formatting/title-case-heading.md", True),
        ("rules/prose-agency/agentless-passive.md", True),
        ("rules/ai-tells-register/corporate-analytic-filler-core.md", True),
        # A threshold that nobody measured.
        ("rules/ai-tells-formatting/inline-header-list.md", False),
    ],
)
def test_a_rule_note_with_a_measured_figure_says_where_it_comes_from(
    site: dict[str, str], page: str, measured: bool
) -> None:
    disclaimer = "The measured figures in this note come from development runs"
    assert (disclaimer in site[page]) == measured


def test_starlight_writes_txt_files_to_public(tmp_path: Path) -> None:
    out = llms.generate_llms(_pages(), "https://x.org/base/", "v3")
    starlight.write_site({**_pages(), **out}, tmp_path, "v3", "https://x.org", "/base/")
    assert (tmp_path / "public" / "llms.txt").read_text() == out["llms.txt"]
    assert not (tmp_path / "src/content/docs/v3/llms.txt").exists()


# --- the real build ----------------------------------------------------------------


# The guides and llms files of a release that publishes no SDK section. The committed flags
# in docs/site.toml are not read here, so setting one to true cannot break these tests; the
# agreement test below holds the configured flags to the real inventory.
NO_SDK = frozenset()


@pytest.fixture(scope="module")
def site() -> dict[str, str]:
    return build_site.build(
        dataclasses.replace(build_site.load_site(), sdk_published=NO_SDK)
    )


@pytest.fixture(scope="module")
def all_enabled_site() -> dict[str, str]:
    """The real build with every SDK language published, whatever docs/site.toml says."""
    return build_site.build(
        dataclasses.replace(
            build_site.load_site(), sdk_published=frozenset(sdk_pages.LANGUAGES)
        )
    )


def test_the_all_enabled_build_reaches_every_sdk_section_from_the_home_page(
    all_enabled_site: dict[str, str],
) -> None:
    pages = all_enabled_site
    assert build_site.broken_links(pages) == []

    def targets(page: str) -> set[str]:
        return {
            posixpath.normpath(posixpath.join(posixpath.dirname(page), link.target))
            for link in mdlinks.find_links(pages[page])
        }

    assert "sdk/index.md" in targets("index.md")
    assert targets("sdk/index.md") >= {f"sdk/{lang}.md" for lang in sdk_pages.LANGUAGES}


def _guide_sdk_links(pages: dict[str, str]) -> set[str]:
    """The SDK pages that the plugin guide links to."""
    links = mdlinks.find_links(pages["guides/writing-plugins.md"])
    return {link.target for link in links if link.target.startswith("../sdk/")}


@pytest.mark.parametrize(
    "published",
    [NO_SDK, frozenset({"python"}), frozenset(sdk_pages.LANGUAGES)],
    ids=["none", "python-only", "all"],
)
def test_the_plugin_guide_links_exactly_the_published_sdks(
    published: frozenset[str], request: pytest.FixtureRequest
) -> None:
    if published == NO_SDK:
        pages = request.getfixturevalue("site")
    elif published == frozenset(sdk_pages.LANGUAGES):
        pages = request.getfixturevalue("all_enabled_site")
    else:
        pages = build_site.build(
            dataclasses.replace(build_site.load_site(), sdk_published=published)
        )
    assert _guide_sdk_links(pages) == {f"../sdk/{lang}.md" for lang in published}
    assert build_site.broken_links(pages) == []


def test_the_configured_sdk_flags_agree_with_the_real_inventory(
    site: dict[str, str],
) -> None:
    configured = build_site.load_site()
    pages = site if configured.sdk_published == NO_SDK else build_site.build(configured)
    inventory = {lang for lang in sdk_pages.LANGUAGES if f"sdk/{lang}.md" in pages}
    assert inventory == set(configured.sdk_published)
    assert ("sdk/index.md" in pages) == bool(configured.sdk_published)
    assert ("## SDKs" in pages["llms.txt"]) == bool(configured.sdk_published)
    assert all(
        (f"/sdk/{lang}/" in pages["llms.txt"]) == (lang in inventory)
        for lang in sdk_pages.LANGUAGES
    )
    assert build_site.broken_links(pages) == []


def test_real_build_publishes_one_llms_pair_and_no_main_links(
    site: dict[str, str],
) -> None:
    assert sorted(p for p in site if p.endswith(".txt")) == ["llms-full.txt", "llms.txt"]
    assert "blob/main" not in "".join(
        t for p, t in site.items() if p.startswith("guides/")
    )
    assert build_site.broken_links(site) == []
    guides = {p for p in site if p.startswith("guides/") and p != "guides/index.md"}
    for page in guides:
        slug = page.removeprefix("guides/").removesuffix(".md")
        assert f"/v3/guides/{slug}/" in site["llms.txt"]


def test_the_real_build_links_llms_files_under_the_docs_base(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """DOCS_BASE changes the Astro routes, so both llms files follow it."""
    monkeypatch.setenv("DOCS_BASE", "/preview/")
    site = dataclasses.replace(build_site.load_site(), sdk_published=NO_SDK)
    pages = build_site.build(site)
    host = site.url.removesuffix(urlsplit(site.url).path)
    for name in ("llms.txt", "llms-full.txt"):
        urls = re.findall(r"https://\S+?/v3/\S*", pages[name])
        assert urls
        published = (f"{host}/preview/v3/", f"{host}/preview/schemas/v3/")
        assert all(u.startswith(published) for u in urls), name


def test_the_core_crate_and_the_sdk_bindings_do_not_wire_a_kind(tmp_path: Path) -> None:
    """The core declares every kind and the SDK dispatches every kind; neither is a host wiring."""
    _plant_plugin_crates(tmp_path, ("Tagger", "Recipe", "BinaryExtractor"), used=("Tagger",))
    for crate in ("slopvac-plugin", "slopvac-plugin-node", "slopvac-plugin-py"):
        src = tmp_path / "crates" / crate / "src"
        src.mkdir(parents=True)
        (src / "driver.rs").write_text("let _ = [HookKind::Recipe, HookKind::BinaryExtractor];\n")
    assert capabilities.hook_kinds(tmp_path) == ["Tagger", "Recipe", "BinaryExtractor"]
    assert capabilities.wired_hook_kinds(tmp_path) == {"Tagger"}


def test_a_route_kind_is_wired_only_when_the_host_calls_it(tmp_path: Path) -> None:
    """The host refuses a route kind it does not call, even where other code names the kind."""
    _plant_plugin_crates(
        tmp_path, ("Tagger", "Recipe", "Provider"), used=("Tagger", "Recipe", "Provider")
    )
    host = tmp_path / "crates/slopvac/src/plugin_host.rs"
    host.parent.mkdir(parents=True, exist_ok=True)
    host.write_text(
        "pub(crate) enum RouteKind {\n    /// doc\n    Tagger,\n    Recipe,\n}\n\n"
        "impl RouteKind {\n    pub(crate) const fn is_called(self) -> bool {\n        match self {\n"
        "            Self::Tagger => true,\n            // later\n            Self::Recipe => false,\n"
        "        }\n    }\n}\n"
    )
    assert capabilities.wired_hook_kinds(tmp_path) == {"Tagger", "Provider"}


def test_real_guides_and_llms_teach_no_unwired_hook_and_no_sdk(
    site: dict[str, str],
) -> None:
    # llms-full.txt also carries the generated reference pages, which list every error code
    # the binary holds, including those that refuse an unwired hook kind. The guides and the
    # index are what teach, so those are checked; the guides reach llms-full.txt unchanged.
    names = [p for p in site if p.startswith("guides/")] + ["llms.txt"]
    assert llms.forbidden_problems(site, names) == []
    # A direct check that does not use the gate's own patterns.
    unreleased = re.compile(
        r"\bSDK\b|slopvac-plugin-conformance|packages/slopvac-plugin", re.I
    )
    assert [n for n in names if unreleased.search(site[n])] == []


def _index_links(text: str) -> list[list[str]]:
    """The link targets of each ``h2`` section of the index, parsed as Markdown."""
    sections: list[list[str]] = []
    for token in MarkdownIt().parse(text):
        if token.type == "heading_open" and token.tag == "h2":
            sections.append([])
        for child in token.children or ():
            if child.type == "link_open" and sections:
                sections[-1].append(str(child.attrs["href"]))
    return sections


def test_the_navigation_starts_with_install_and_quick_start(site: dict[str, str]) -> None:
    tree = json.loads(site[nav.NAV_FILE])["sections"]
    assert [s["id"] for s in tree] == ["get-started", "guides", "concepts", "reference", "contributing"]
    assert [i["target"] for i in tree[0]["items"]] == [
        "guides/install.md",
        "guides/quick-start.md",
        "guides/quick-start.md#step-1-create-a-config",
        "guides/ci.md",
        f"{build_site.REPO_URL}/blob/{build_site.RELEASE_TAG}/docs/migrate-2-to-3.md",
    ]
    assert "cli/index.md" in [i["target"] for i in tree[3]["items"]]


def test_the_index_lists_the_navigation_in_its_order(site: dict[str, str]) -> None:
    tree = json.loads(site[nav.NAV_FILE])["sections"]
    assert _index_links(site["index.md"]) == [[i["target"] for i in s["items"]] for s in tree]


def _retired_by_kind() -> dict[str, str]:
    """The retired codes and their kinds, from the ``RETIRED`` table in the source."""
    text = (ROOT / "crates/slopvac/src/messages.rs").read_text()
    table = text[text.index("pub static RETIRED") :].split("\n];")[0]
    return {
        code: kind.lower()
        for code, kind in re.findall(r'code: "([^"]+)",\s*kind: Kind::(\w+),', table)
    }


def test_error_code_page_equals_the_committed_registry(site: dict[str, str]) -> None:
    registry = json.loads((ROOT / "docs/reference/error-codes.json").read_text())["codes"]
    active = {c["code"] for c in registry if not c["retired"]}
    registry_retired = {c["code"]: c["kind"] for c in registry if c["retired"]}
    head, _, tail = site["reference/error-codes.md"].partition("## Retired codes")
    tail = tail.split("\n## ")[0]
    row = re.compile(r"^\| `([a-z0-9-]+)` \|", re.M)
    page_active, page_retired = set(row.findall(head)), set(row.findall(tail))
    retired = _retired_by_kind()
    assert page_active == active
    # The page lists every retirement, text ids included. The JSON lists only the retired
    # error and notice codes, because a text id is not a code (`messages.rs`, `code_kind`).
    assert page_retired == set(retired)
    assert registry_retired == {
        c: k for c, k in retired.items() if k in ("error", "notice")
    }
    lock = dict(
        line.split()[:2]
        for line in (ROOT / "docs/reference/error-codes.lock").read_text().splitlines()
        if line and not line.startswith("#")
    )
    assert {c: lock[c] for c in retired} == retired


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
                    assert not ("paths" in inputs and inputs.get("changed-files-only")), (
                        example.name
                    )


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
    formats = [
        "text",
        "pretty",
        "full",
        "json",
        "github",
        "sarif",
        "rdjsonl",
        "codeclimate",
        "junit",
        "checkstyle",
        "markdown",
        "html",
    ]
    for fmt in formats:
        assert re.search(rf"^\| `{fmt}` \|", text, re.M), fmt


def test_prime_fragments_ignore_project_and_user_notes(
    tmp_path: Path,
    slopvac_binary: Path,  # noqa: F811
) -> None:
    """The synthetic note appears in a project run, and never in the generated fragment."""
    marker = "SYNTHETIC-NOTE-7f3a"
    (tmp_path / ".slopvac").mkdir()
    (tmp_path / ".slopvac" / "PRIME.md").write_text(
        f"<!-- slopvac:topic write -->\n{marker}\n"
    )
    planted = fragments.cli(slopvac_binary, "prime", "write", cwd=tmp_path)
    assert marker in planted  # the plant works, so the absence below proves something
    generated = fragments.cli_fragments(slopvac_binary)
    assert marker not in "".join(generated.values())


def test_prime_fragments_are_built_in_guidance_for_both_topics(
    slopvac_binary: Path,  # noqa: F811
) -> None:
    generated = fragments.cli_fragments(slopvac_binary)
    assert {
        "prime/write",
        "prime/review",
        "format-table",
        "harness-table",
    } <= generated.keys()
    assert all(generated[k].startswith("`") for k in ("prime/write", "prime/review"))


# --- staged guide lint --------------------------------------------------------------


def test_staging_writes_guide_pages_only_and_counts_them(tmp_path: Path) -> None:
    pages = {"guides/a.md": "# A\n", "guides/index.md": "# G\n", "cli/index.md": "# C\n"}
    staged = lint_guides.stage(pages, tmp_path)
    assert sorted(p.relative_to(tmp_path).as_posix() for p in staged) == [
        "guides/a.md",
        "guides/index.md",
    ]
    assert lint_guides.inventory_count(pages) == 2


def test_lint_refuses_a_zero_or_mismatched_page_count(tmp_path: Path) -> None:
    assert lint_guides.lint(Path("/bin/false"), [], 0) == 2
    assert lint_guides.lint(Path("/bin/false"), [tmp_path / "a.md"], 2) == 2


def _fake_linter(tmp_path: Path, report: dict, code: int) -> Path:
    script = tmp_path / "fake-slopvac"
    script.write_text(f"#!/bin/sh\ncat <<'EOF'\n{json.dumps(report)}\nEOF\nexit {code}\n")
    script.chmod(0o755)
    return script


def test_lint_checks_the_documents_the_report_names(tmp_path: Path) -> None:
    staged = lint_guides.stage({"guides/a.md": "# A\n", "guides/b.md": "# B\n"}, tmp_path)
    both = {"documents": [{"path": p.name, "findings": []} for p in staged]}
    assert lint_guides.lint(_fake_linter(tmp_path, both, 0), staged, 2) == 0
    # A skipped page leaves a clean exit with partial coverage: that must fail.
    one = {"documents": both["documents"][:1]}
    assert lint_guides.lint(_fake_linter(tmp_path, one, 0), staged, 2) == 2
    # The right count with the wrong page fails too.
    wrong = {"documents": [both["documents"][0], {"path": "c.md", "findings": []}]}
    assert lint_guides.lint(_fake_linter(tmp_path, wrong, 0), staged, 2) == 2
    assert lint_guides.lint(_fake_linter(tmp_path, both, 1), staged, 2) == 1


def test_binary_extractor_wording_is_not_the_extractor_kind(tmp_path: Path) -> None:
    """The binary extractor is wired while the segment extractor is not, so only the latter is flagged."""
    _plant_plugin_crates(
        tmp_path, ("Extractor", "BinaryExtractor"), used=("BinaryExtractor",)
    )
    patterns = capabilities.unwired_kind_patterns(tmp_path)
    assert not any(
        p.search("A trusted binary-extractor plugin receives the container")
        for p in patterns
    )
    assert any(p.search("Write an extractor plugin") for p in patterns)


def test_a_braced_match_arm_still_counts_as_wired(tmp_path: Path) -> None:
    """rustfmt wraps a long `=> true` arm in braces; the reader must still see it."""
    _plant_plugin_crates(tmp_path, ("Tagger", "Recipe"), used=())
    host = tmp_path / "crates/slopvac/src/plugin_host.rs"
    host.parent.mkdir(parents=True, exist_ok=True)
    host.write_text(
        "pub(crate) enum RouteKind {\n    Tagger,\n    Recipe,\n}\n\n"
        "impl RouteKind {\n    pub(crate) const fn is_called(self) -> bool {\n        match self {\n"
        "            Self::Tagger | Self::Recipe => {\n                true\n            }\n"
        "        }\n    }\n}\n"
    )
    assert capabilities.wired_hook_kinds(tmp_path) == {"Tagger", "Recipe"}


def test_the_guide_lint_reads_its_trust_pin_through_the_one_validating_reader(monkeypatch, tmp_path):
    # The committed pin: the reader accepts only the trust hash that the binary computes.
    good = (ROOT / ".slopvac" / "ci-trust.txt").read_text(encoding="utf-8").strip()
    stale = "sha256:" + "ab12" * 16
    pin = tmp_path / ".slopvac" / "ci-trust.txt"
    pin.parent.mkdir()
    monkeypatch.setattr(lint_guides.build_site, "ROOT", tmp_path)
    pin.write_text(good + "\n", encoding="utf-8")
    assert lint_guides.pinned_trust() == good
    for bad in (good + "," + good + "\n", good[:30] + "\n" + good[30:] + "\n", "", stale + "\n"):
        pin.write_text(bad, encoding="utf-8")
        with pytest.raises(SystemExit):
            lint_guides.pinned_trust()
    pin.unlink()
    with pytest.raises(SystemExit):
        lint_guides.pinned_trust()
