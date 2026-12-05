from __future__ import annotations

import fnmatch
import importlib.util
import json
import re
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_provenance.py"
SPEC = importlib.util.spec_from_file_location("release_provenance", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
prov = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = prov
SPEC.loader.exec_module(prov)


@pytest.mark.parametrize(
    ("tag", "cargo", "pypi"),
    [
        ("rc/v3.0.0-rc.1", "3.0.0-rc.1", "3.0.0rc1"),
        ("rc/v3.10.2-rc.12", "3.10.2-rc.12", "3.10.2rc12"),
    ],
)
def test_candidate_tag_maps_to_cargo_and_pypi_versions(tag, cargo, pypi):
    assert prov.parse_candidate_tag(tag) == prov.Candidate(cargo, pypi)


@pytest.mark.parametrize(
    "tag",
    [
        "v3.0.0-rc.1",
        "rc/v3.0.0",
        "rc/v3.0-rc.1",
        "rc/v3.0.0-rc.0",
        "rc/v03.0.0-rc.1",
        "rc/v3.00.0-rc.1",
        "rc/v3.0.00-rc.1",
        "rc/v3.0.0-rc.01",
        "rc/v3.0.0-rc.1x",
        "rc/v3.0.0-beta.1",
    ],
)
def test_bad_candidate_tags_are_rejected(tag):
    with pytest.raises(ValueError, match="not a candidate tag"):
        prov.parse_candidate_tag(tag)


@pytest.mark.parametrize(
    ("tag", "cargo", "pypi", "stable", "active"),
    [
        ("rc/v3.0.0-rc.1", "3.0.0-rc.1", "3.0.0rc1", False, True),
        ("v3.0.0", "3.0.0", "3.0.0", True, True),
        ("v3.4.12", "3.4.12", "3.4.12", True, True),
        ("v2.9.1", "2.9.1", "2.9.1", True, False),
    ],
)
def test_release_tags_map_to_versions_and_say_whether_pypi_publishing_applies(
    tag, cargo, pypi, stable, active
):
    assert prov.parse_release_tag(tag) == prov.ReleaseTag(cargo, pypi, stable, active)


def good_run(candidate: str, **overrides):
    run = {
        "conclusion": "success",
        "status": "completed",
        "event": "push",
        "head_sha": f"sha-{candidate}",
        "head_branch": candidate,
        "path": ".github/workflows/publish-pypi.yml",
    }
    return {**run, **overrides}


def make_runner(trees: dict[str, str], tags: list[str], runs: dict[str, list[dict]]):
    """Fake git and gh. ``runs`` maps a candidate commit sha to workflow run objects."""

    def runner(argv):
        if argv[:2] == ["git", "rev-parse"]:
            ref = argv[2]
            name, kind = ref.rsplit("^", 1)
            return (trees[name] if kind == "{tree}" else f"sha-{name}") + "\n"
        if argv[:2] == ["git", "tag"]:
            return "\n".join(t for t in tags if fnmatch.fnmatchcase(t, argv[3]))
        assert argv[:2] == ["gh", "api"]
        query = dict(part.split("=") for part in argv[2].split("?")[1].split("&"))
        page, per_page = int(query["page"]), int(query["per_page"])
        batch = runs.get(query["head_sha"], [])
        return json.dumps(
            {"workflow_runs": batch[(page - 1) * per_page : page * per_page]}
        )

    return runner


STABLE_SHA = "sha-v3.0.0"
RC1 = "rc/v3.0.0-rc.1"
RC2 = "rc/v3.0.0-rc.2"


def test_stable_passes_with_a_successful_candidate_on_the_same_tree():
    runner = make_runner(
        {"v3.0.0": "T1", RC1: "T1"}, [RC1], {f"sha-{RC1}": [good_run(RC1)]}
    )
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC1


def test_stable_uses_a_later_candidate_when_the_first_failed():
    runner = make_runner(
        {"v3.0.0": "T2", RC1: "T1", RC2: "T2"},
        [RC1, RC2],
        {f"sha-{RC2}": [good_run(RC2, conclusion="failure"), good_run(RC2)]},
    )
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


@pytest.mark.parametrize(
    ("trees", "tags", "runs", "message"),
    [
        ({"v3.0.0": "T1"}, [], {}, "no candidate tag"),
        ({"v3.0.0": "T1", RC1: "T0"}, [RC1], {}, "tree differs"),
        ({"v3.0.0": "T1", RC1: "T1"}, [RC1], {}, "no successful"),
    ],
)
def test_stable_is_blocked_without_a_passed_candidate(trees, tags, runs, message):
    with pytest.raises(ValueError, match=message):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, make_runner(trees, tags, runs))


@pytest.mark.parametrize(
    "override",
    [
        {"conclusion": "failure"},
        {"conclusion": "cancelled"},
        {"status": "in_progress"},
        {"event": "workflow_dispatch"},
        {"head_branch": "main"},
        {"head_branch": RC2},
        {"head_sha": "sha-other"},
        {"path": ".github/workflows/publish-lint.yml"},
    ],
)
def test_a_run_must_be_the_candidate_workflow_push_run_of_that_tag_and_commit(override):
    runner = make_runner(
        {"v3.0.0": "T1", RC1: "T1"},
        [RC1],
        {f"sha-{RC1}": [good_run(RC1, **override)]},
    )
    with pytest.raises(ValueError, match="no successful"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("tag", ["v03.0.0", "v3.00.0", "v3.0.00"])
def test_check_stable_rejects_a_leading_zero_in_any_field(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.check_stable(tag, "o/r", "x", make_runner({}, [], {}))


@pytest.mark.parametrize("tag", ["v03.0.0", "v3.00.0", "v3.0.00"])
def test_verify_tag_and_check_draft_reject_a_leading_zero(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.verify_tag(tag, "aaa", remote(""))
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.check_draft(tag, "o/r", "", release_view(True, "github-actions[bot]"))


def test_a_prerelease_tag_is_not_a_stable_tag():
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.check_stable("v3.0.0-rc.1", "o/r", "x", make_runner({}, [], {}))


def test_candidate_tags_of_other_versions_do_not_count():
    other = "rc/v3.1.0-rc.1"
    runner = make_runner(
        {"v3.0.0": "T1", other: "T1"}, [other], {f"sha-{other}": [good_run(other)]}
    )
    with pytest.raises(ValueError, match="no candidate tag rc/v3.0.0-rc.N"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_stable_is_blocked_when_the_tag_moved_off_the_workflow_commit():
    runner = make_runner(
        {"v3.0.0": "T1", RC1: "T1"}, [RC1], {f"sha-{RC1}": [good_run(RC1)]}
    )
    with pytest.raises(ValueError, match="not the workflow commit"):
        prov.check_stable("v3.0.0", "o/r", "sha-of-the-original-commit", runner)


def test_a_passing_run_on_the_second_page_counts():
    filler = [good_run(RC1, conclusion="failure") for _ in range(prov.PER_PAGE)]
    runner = make_runner(
        {"v3.0.0": "T1", RC1: "T1"}, [RC1], {f"sha-{RC1}": [*filler, good_run(RC1)]}
    )
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC1


def test_more_pages_than_the_cap_fail_closed():
    filler = [
        good_run(RC1, conclusion="failure")
        for _ in range(prov.PER_PAGE * prov.MAX_PAGES)
    ]
    runner = make_runner(
        {"v3.0.0": "T1", RC1: "T1"}, [RC1], {f"sha-{RC1}": [*filler, good_run(RC1)]}
    )
    with pytest.raises(ValueError, match="refusing to guess"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def remote(lines: str):
    def runner(argv):
        assert argv[:4] == ["git", "ls-remote", "--tags", "origin"]
        return lines

    return runner


def test_verify_tag_accepts_an_unmoved_lightweight_tag():
    prov.verify_tag("v3.0.0", "aaa", remote("aaa\trefs/tags/v3.0.0\n"))


def test_verify_tag_peels_an_annotated_tag():
    lines = "tagobj\trefs/tags/v3.0.0\naaa\trefs/tags/v3.0.0^{}\n"
    prov.verify_tag("v3.0.0", "aaa", remote(lines))


@pytest.mark.parametrize(
    ("lines", "message"),
    [
        ("bbb\trefs/tags/v3.0.0\n", "moved to bbb"),
        ("tagobj\trefs/tags/v3.0.0\nbbb\trefs/tags/v3.0.0^{}\n", "moved to bbb"),
        ("", "does not exist"),
    ],
)
def test_verify_tag_rejects_a_moved_or_missing_tag(lines, message):
    with pytest.raises(ValueError, match=message):
        prov.verify_tag("v3.0.0", "aaa", remote(lines))


@pytest.mark.parametrize(
    ("version", "gated"),
    [
        ("2.9.1", False),
        ("2.0.0", False),
        ("3.0.0", True),
        ("3.1.4", True),
        ("10.0.0", True),
        ("3.0.0rc1", False),
        ("2.9.1rc2", False),
    ],
)
def test_only_stable_releases_from_major_three_are_gated(version, gated):
    assert prov.requires_gate(version) is gated


@pytest.mark.parametrize(
    "version",
    [
        "03.0.0",
        "3.00.0",
        "3.0.00",
        "03.0.0rc1",
        "3.00.0rc1",
        "3.0.00rc1",
        "\u0663.0.0",
    ],
)
def test_a_version_with_a_leading_zero_is_an_error(capsys, version):
    with pytest.raises(ValueError, match="not a version"):
        prov.requires_gate(version)
    with pytest.raises(ValueError, match="not a version"):
        prov.is_legacy_version(version)
    assert prov.main(["is-legacy", version]) == 1
    assert capsys.readouterr().out == ""


@pytest.mark.parametrize(
    ("version", "legacy"),
    [
        ("2.9.1", True),
        ("0.1.0", True),
        ("2.9.1rc2", True),
        ("3.0.0", False),
        ("3.1.4", False),
        ("3.0.0rc1", False),
        ("10.0.0", False),
    ],
)
def test_publish_lint_may_publish_only_versions_below_major_three(
    capsys, version, legacy
):
    assert prov.is_legacy_version(version) is legacy
    assert prov.main(["is-legacy", version]) == 0
    assert capsys.readouterr().out == f"{'true' if legacy else 'false'}\n"


def test_a_malformed_version_is_an_error():
    with pytest.raises(ValueError, match="not a version"):
        prov.requires_gate("three")


@pytest.mark.parametrize(
    ("tag", "gated"),
    [("v2.19.0", False), ("v2.0.0", False), ("v3.0.0", True), ("v12.1.0", True)],
)
def test_tags_route_by_major_version(tag, gated):
    assert prov.route_tag(tag) is gated


@pytest.mark.parametrize(
    "tag",
    [
        "v3",
        "3.0.0",
        "v3.0.0-rc.1",
        "rc/v3.0.0-rc.1",
        "v3.0.0$(id)",
        "",
        "v03.0.0",
        "v3.00.0",
        "v3.0.00",
        "v\u0663.0.0",
    ],
)
def test_a_tag_that_is_not_vx_y_z_is_an_error_not_a_skip(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.route_tag(tag)


def test_the_route_command_prints_the_output_line(capsys):
    assert prov.main(["route-tag", "v2.19.0"]) == 0
    assert capsys.readouterr().out == "gated=false\n"
    assert prov.main(["route-tag", "v3.0.0"]) == 0
    assert capsys.readouterr().out == "gated=true\n"
    assert prov.main(["route-tag", "v3.0"]) == 1


@pytest.mark.parametrize(
    "tag", ["v03.0.0", "v3.00.0", "v3.0.00", "v003.0.0", "v3.0.01"]
)
@pytest.mark.parametrize("command", ["route-tag", "check-stable"])
def test_the_stable_commands_exit_one_on_a_leading_zero(capsys, command, tag):
    extra = ["--repo", "o/r", "--sha", "x"] if command == "check-stable" else []
    assert prov.main([command, tag, *extra]) == 1
    assert "not a stable tag" in capsys.readouterr().err


@pytest.mark.parametrize(
    "tag", ["rc/v03.0.0-rc.1", "rc/v3.00.0-rc.1", "rc/v3.0.00-rc.1", "rc/v3.0.0-rc.01"]
)
def test_the_parse_tag_command_exits_one_on_a_leading_zero(capsys, tag):
    assert prov.main(["parse-tag", tag]) == 1
    assert capsys.readouterr().out == ""


def release_view(is_draft, login):
    def runner(argv):
        assert argv[:3] == ["gh", "release", "view"]
        return json.dumps({"isDraft": is_draft, "author": {"login": login}})

    return runner


@pytest.mark.parametrize(
    ("login", "slug"),
    [("github-actions[bot]", ""), ("release-app[bot]", "release-app")],
)
def test_an_unpublished_release_by_a_release_bot_passes(login, slug):
    prov.check_draft("v2.19.0", "o/r", slug, release_view(True, login))


@pytest.mark.parametrize(
    ("is_draft", "login", "slug", "message"),
    [
        (False, "github-actions[bot]", "", "already published"),
        (True, "some-maintainer", "", "was created by 'some-maintainer'"),
        (True, "other-app[bot]", "release-app", "was created by 'other-app\\[bot\\]'"),
        (True, "release-app[bot]", "", "was created by 'release-app\\[bot\\]'"),
        (True, None, "", "was created by None"),
    ],
)
def test_a_published_release_or_a_human_author_is_rejected(
    is_draft, login, slug, message
):
    with pytest.raises(ValueError, match=message):
        prov.check_draft("v2.19.0", "o/r", slug, release_view(is_draft, login))


def test_a_missing_release_fails_closed():
    def runner(argv):
        raise RuntimeError("release not found")

    with pytest.raises(RuntimeError, match="not found"):
        prov.check_draft("v2.19.0", "o/r", "", runner)


# The plugin SDK publisher (publish-plugin-sdk.yml) checks its tag right before upload.
def test_verify_tag_accepts_an_unmoved_sdk_tag():
    tag = "slopvac-plugin-v0.2.0"
    prov.verify_tag(tag, "aaa", remote(f"aaa\trefs/tags/{tag}\n"))


def test_verify_tag_rejects_a_moved_sdk_tag():
    tag = "slopvac-plugin-v0.2.0"
    with pytest.raises(ValueError, match="moved to bbb"):
        prov.verify_tag(tag, "aaa", remote(f"bbb\trefs/tags/{tag}\n"))


@pytest.mark.parametrize(
    "tag",
    ["slopvac-plugin-v02.0.0", "slopvac-plugin-v0.2", "plugin-terms-0.2.0", "slopvac-plugin-0.2.0"],
)
def test_verify_tag_rejects_other_sdk_like_tags(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.verify_tag(tag, "aaa", remote(""))


# plugin-release.yml checks a first-party plugin tag before it signs and pushes.
def test_verify_tag_accepts_an_unmoved_plugin_tag():
    tag = "plugin-vendor-terms-v1.2.0"
    prov.verify_tag(tag, "aaa", remote(f"aaa\trefs/tags/{tag}\n"))


def test_verify_tag_rejects_a_moved_plugin_tag():
    tag = "plugin-terms-v0.2.0"
    with pytest.raises(ValueError, match="moved to bbb"):
        prov.verify_tag(tag, "aaa", remote(f"bbb\trefs/tags/{tag}\n"))


@pytest.mark.parametrize(
    "tag",
    [
        "plugin-terms-v0.2",
        "plugin-terms-v0.2.0-rc.1",
        "plugin-terms-v02.0.0",
        "plugin--v1.0.0",
        "plugin-Terms-v1.0.0",
        "plugin-terms--v1.0.0",
        "plugins-terms-v1.0.0",
    ],
)
def test_verify_tag_rejects_malformed_plugin_tags(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.verify_tag(tag, "aaa", remote(""))


def _plugin(root: Path, name: str, body: str) -> None:
    directory = root / "plugins" / name
    directory.mkdir(parents=True)
    (directory / "slopvac-plugin.toml").write_text(body, encoding="utf-8")


def _manifest(plugin_id: str = "terms", version: str = "1.2.0", kind: str = "data", api: str = "1") -> str:
    return (
        f'schema_version = 3\nid = "{plugin_id}"\nversion = "{version}"\n'
        f'slopvac_api = {api}\nkind = "{kind}"\n'
    )


@pytest.mark.parametrize(
    ("kind", "environment"),
    [("data", "plugins-signing"), ("code", "plugins-signing-code")],
)
def test_route_plugin_reads_the_tagged_manifest(tmp_path, kind, environment):
    _plugin(tmp_path, "terms", _manifest(kind=kind))
    assert prov.route_plugin("plugin-terms-v1.2.0", tmp_path) == prov.PluginRoute(
        "terms", "1.2.0", kind, environment, 1
    )


def test_route_plugin_splits_a_name_that_holds_a_v(tmp_path):
    _plugin(tmp_path, "v2-rules", _manifest(plugin_id="v2-rules", version="0.1.0"))
    routed = prov.route_plugin("plugin-v2-rules-v0.1.0", tmp_path)
    assert (routed.name, routed.version) == ("v2-rules", "0.1.0")


@pytest.mark.parametrize(
    ("tag", "manifest", "message"),
    [
        ("plugin-terms-v1.3.0", _manifest(), "names 1.3.0, but plugins/terms/slopvac-plugin.toml has '1.2.0'"),
        ("plugin-terms-v1.2.0", _manifest(plugin_id="other"), "id 'other' does not match the tag name 'terms'"),
        ("plugin-terms-v1.2.0", _manifest(kind="binary"), "kind 'binary' is not data or code"),
        ("plugin-terms-v1.2.0", _manifest(kind="[]", api="1").replace('"[]"', "[]"), "kind [] is not data or code"),
        ("plugin-terms-v1.2.0", _manifest(plugin_id="x").replace('id = "x"', "id = []"), "id [] does not match"),
        ("plugin-terms-v1.2.0", _manifest(version="1").replace('version = "1"', "version = [1]"), "has [1]"),
        ("plugin-terms-v1.2.0", _manifest(api="0"), "slopvac_api 0 is not a positive integer"),
        ("plugin-terms-v1.2.0", _manifest(api="true"), "slopvac_api True is not a positive integer"),
        ("plugin-terms-v1.2.0", _manifest(api='"1"'), "slopvac_api '1' is not a positive integer"),
        ("plugin-terms-v1.2.0", "id = ", "does not parse"),
        ("plugin-terms-v1.2.0-rc.1", _manifest(), "not a plugin tag"),
        ("v1.2.0", _manifest(), "not a plugin tag"),
    ],
)
def test_route_plugin_refuses_a_tag_the_manifest_does_not_match(tmp_path, tag, manifest, message):
    _plugin(tmp_path, "terms", manifest)
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.route_plugin(tag, tmp_path)


@pytest.mark.parametrize("name", ["core", "9lives"])
def test_route_plugin_refuses_a_name_that_is_no_plugin_id(tmp_path, name):
    _plugin(tmp_path, name, _manifest(plugin_id=name))
    with pytest.raises(ValueError, match="is not a first-party plugin id"):
        prov.route_plugin(f"plugin-{name}-v1.2.0", tmp_path)


def test_route_plugin_refuses_a_missing_directory_or_manifest(tmp_path):
    with pytest.raises(ValueError, match=re.escape("plugins/terms/ is not a directory")):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)
    (tmp_path / "plugins" / "terms").mkdir(parents=True)
    with pytest.raises(ValueError, match=re.escape("plugins/terms/slopvac-plugin.toml is missing")):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)


def test_route_plugin_refuses_a_linked_directory(tmp_path):
    _plugin(tmp_path, "real", _manifest())
    (tmp_path / "plugins" / "terms").symlink_to(tmp_path / "plugins" / "real")
    with pytest.raises(ValueError, match="is not a directory"):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)


def test_route_plugin_prints_github_output_lines(tmp_path, capsys):
    _plugin(tmp_path, "terms", _manifest(kind="code", api="2"))
    assert prov.main(["route-plugin", "plugin-terms-v1.2.0", "--root", str(tmp_path)]) == 0
    assert capsys.readouterr().out == (
        "name=terms\nversion=1.2.0\nkind=code\n"
        "environment=plugins-signing-code\nslopvac_api=2\n"
    )
