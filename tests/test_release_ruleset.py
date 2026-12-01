from __future__ import annotations

import importlib.util
import json
import sys
from datetime import datetime
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_ruleset.py"
SPEC = importlib.util.spec_from_file_location("release_ruleset", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
rs = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = rs
SPEC.loader.exec_module(rs)

ALL_RULES = ["update", "deletion", "non_fast_forward"]
STAMP = "2026-11-17T19:07:26.613+04:00"


def ruleset(
    id_=1,
    *,
    target="tag",
    enforcement="active",
    include=("refs/tags/v*",),
    exclude=(),
    rules=ALL_RULES,
    bypass=None,
    updated_at=STAMP,
    can_bypass="never",
):
    """A ruleset as the read-only release token sees it: no `bypass_actors` unless given."""
    result = {
        "id": id_,
        "name": f"ruleset {id_}",
        "updated_at": updated_at,
        "current_user_can_bypass": can_bypass,
        "target": target,
        "enforcement": enforcement,
        "conditions": {
            "ref_name": {"include": list(include), "exclude": list(exclude)}
        },
        "rules": [{"type": r} for r in rules],
    }
    if bypass is not None:
        result["bypass_actors"] = list(bypass)
    return result


def fake_api(
    rulesets: list[dict],
    *,
    summary_only_fields=("id", "target", "enforcement"),
    apps: dict[str, int] | None = None,
):
    """List endpoint returns summaries without rules; the item endpoint returns everything."""

    def runner(argv):
        assert argv[:2] == ["gh", "api"]
        path = argv[-1]
        if path.startswith("apps/"):
            slug = path.removeprefix("apps/")
            known = apps or {}
            if slug not in known:
                raise RuntimeError("gh api failed: HTTP 404: Not Found")
            return json.dumps({"id": known[slug], "slug": slug})
        if "/rulesets?" in path:
            query = dict(p.split("=") for p in path.split("?")[1].split("&"))
            page, per_page = int(query["page"]), int(query["per_page"])
            assert query["targets"] == "tag"
            batch = rulesets[(page - 1) * per_page : page * per_page]
            return json.dumps([{k: r[k] for k in summary_only_fields} for r in batch])
        ruleset_id = int(path.rsplit("/", 1)[1])
        return json.dumps(next(r for r in rulesets if r["id"] == ruleset_id))

    return runner


def pinned(rulesets):
    return {r["id"]: datetime.fromisoformat(r["updated_at"]) for r in rulesets}


APP_ID = 4242
APP_SLUG = "slopvac-release"


def creation_ruleset(id_=900, *, bypass=None, **kwargs):
    """The creation-only plugin ruleset; pass ``bypass`` for the admin view."""
    kwargs.setdefault("include", ("refs/tags/plugin-*",))
    return ruleset(id_, rules=["creation"], bypass=bypass, **kwargs)


def _creation_only(r):
    return [rule["type"] for rule in r["rules"]] == ["creation"]


def check(
    rulesets,
    tag="v3.0.0",
    pins=None,
    creation=True,
    creator: int | None = APP_ID,
    creation_pins=None,
):
    """Check ``tag``; a plugin tag gets the pinned creation ruleset unless ``creation`` is False.

    Creation-only rulesets are pinned under the release App (``creator``), the rest
    as immutability rulesets, unless ``pins`` or ``creation_pins`` say otherwise.
    """
    if creation and tag.startswith("plugin-"):
        rulesets = [*rulesets, creation_ruleset()]
    if pins is None:
        pins = pinned([r for r in rulesets if not _creation_only(r)])
    if creation_pins is None:
        creation_pins = pinned([r for r in rulesets if _creation_only(r)])
    pin = None if creator is None else rs.Creator(creator, creation_pins)
    rs.check_tag_protection(tag, "o/r", fake_api(rulesets), pins, pin)


def test_an_active_tag_ruleset_with_all_three_rules_passes():
    check([ruleset()])


def test_rules_may_come_from_several_active_rulesets():
    check(
        [
            ruleset(1, rules=["update"]),
            ruleset(2, rules=["deletion", "non_fast_forward"]),
        ]
    )


@pytest.mark.parametrize(
    "include",
    [
        ["~ALL"],
        ["refs/tags/*"],
        ["refs/tags/**"],
        ["refs/tags/**/*"],
        ["refs/tags/v*"],
        ["refs/tags/v3.0.0"],
    ],
)
def test_other_patterns_that_cover_the_tag_pass(include):
    check([ruleset(include=include)])


@pytest.mark.parametrize(
    ("rulesets", "message"),
    [
        ([], "deletion, non_fast_forward, update"),
        ([ruleset(enforcement="evaluate")], "update"),
        ([ruleset(enforcement="disabled")], "update"),
        ([ruleset(target="branch")], "update"),
        ([ruleset(include=["refs/tags/release-*"])], "update"),
        ([ruleset(include=["refs/heads/v*"])], "update"),
        ([ruleset(include=["refs/*"])], "update"),
        ([ruleset(include=["refs/**"])], "update"),
        ([ruleset(include=["~DEFAULT_BRANCH"])], "update"),
        ([ruleset(exclude=["refs/tags/**/v*"])], "update"),
        ([ruleset(exclude=["refs/tags/v?.0.0"])], "update"),
        ([ruleset(exclude=["refs/tags/[v]3.0.0"])], "update"),
        ([ruleset(exclude=["~ALL"])], "update"),
        ([ruleset(exclude=["refs/tags/v3.0.0"])], "update"),
        ([ruleset(exclude=["refs/tags/v3.*"])], "update"),
        ([ruleset(rules=["update", "deletion"])], "non_fast_forward"),
        ([ruleset(rules=["deletion", "non_fast_forward"])], "update"),
        ([ruleset(rules=["creation", "update", "non_fast_forward"])], "deletion"),
        (
            [
                ruleset(1, rules=["update"]),
                ruleset(
                    2, enforcement="disabled", rules=["deletion", "non_fast_forward"]
                ),
            ],
            "deletion",
        ),
    ],
)
def test_missing_or_inactive_protection_fails(rulesets, message):
    with pytest.raises(ValueError, match=message):
        check(rulesets)


@pytest.mark.parametrize(
    "exclude",
    [
        ["refs/heads/**"],
        ["refs/tags/release-*"],
        ["~DEFAULT_BRANCH"],
        ["refs/tags/v2.0.0"],
        ["refs/tags/legacy/**"],
    ],
)
def test_excludes_that_cannot_match_the_tag_do_not_exclude_it(exclude):
    check([ruleset(exclude=exclude)])


# --- both tag families: release `v*` and plugin `plugin-*` ------------------------

SPEC_CASES = [
    pytest.param("v3.0.0", "refs/tags/v*", "refs/tags/plugin-*", id="release"),
    pytest.param(
        "plugin-example-v1.0.0", "refs/tags/plugin-*", "refs/tags/v*", id="plugin"
    ),
]


@pytest.mark.parametrize(("tag", "own", "other"), SPEC_CASES)
def test_each_tag_family_passes_with_its_own_ruleset(tag, own, other):
    check([ruleset(include=[own])], tag=tag)


@pytest.mark.parametrize(("tag", "own", "other"), SPEC_CASES)
def test_the_other_families_ruleset_does_not_cover_the_tag(tag, own, other):
    with pytest.raises(ValueError, match="deletion, non_fast_forward, update"):
        check([ruleset(include=[other])], tag=tag)


@pytest.mark.parametrize(("tag", "own", "other"), SPEC_CASES)
@pytest.mark.parametrize(
    ("rules", "missing"),
    [
        (["deletion", "non_fast_forward"], "update"),
        (["update", "non_fast_forward"], "deletion"),
        (["update", "deletion"], "non_fast_forward"),
    ],
)
def test_each_tag_family_needs_all_three_rules(tag, own, other, rules, missing):
    with pytest.raises(ValueError, match=missing):
        check([ruleset(include=[own], rules=rules)], tag=tag)


@pytest.mark.parametrize(("tag", "own", "other"), SPEC_CASES)
@pytest.mark.parametrize(
    "narrow",
    ["refs/tags/{p}x*", "refs/tags/{p}*-v1.0.0", "refs/tags/release-*"],
)
def test_an_include_narrower_than_the_family_fails(tag, own, other, narrow):
    prefix = own.removeprefix("refs/tags/").removesuffix("*")
    pattern = narrow.format(p=prefix)
    with pytest.raises(ValueError, match="update"):
        check([ruleset(include=[pattern])], tag=tag)


@pytest.mark.parametrize(("tag", "own", "other"), SPEC_CASES)
@pytest.mark.parametrize("exclude", ["refs/tags/**", "~ALL"])
def test_an_exclude_that_hits_the_family_fails(tag, own, other, exclude):
    with pytest.raises(ValueError, match="update"):
        check([ruleset(include=[own], exclude=[exclude])], tag=tag)


@pytest.mark.parametrize(
    "tag",
    [
        "plugin-v1.0.0",
        "plugin-Example-v1.0.0",
        "plugin-example-v01.0.0",
        "plugin-example-v1.0.0$(id)",
        "plugin-example",
        "plugin--example-v1.0.0",
    ],
)
def test_a_tag_that_is_not_a_plugin_tag_is_rejected(tag):
    with pytest.raises(ValueError, match="not a release tag"):
        check([ruleset(include=["refs/tags/plugin-*"])], tag=tag)


def test_the_release_spec_is_unchanged():
    assert rs.RELEASE.sample_tag == "v3.0.0"
    assert rs.RELEASE.includes == {
        "~ALL",
        "refs/tags/*",
        "refs/tags/**/*",
        "refs/tags/**",
        "refs/tags/v*",
    }
    assert rs.PLUGIN.includes == (rs.RELEASE.includes - {"refs/tags/v*"}) | {
        "refs/tags/plugin-*"
    }


@pytest.mark.parametrize("tag", ["v3.0.0$(id)", "v03.0.0", "v3.00.0", "v3.0.00"])
def test_a_tag_that_is_not_a_release_tag_is_rejected(tag):
    with pytest.raises(ValueError, match="not a release tag"):
        check([ruleset()], tag=tag)


def test_an_api_error_fails_closed():
    def runner(argv):
        raise RuntimeError(
            "gh api failed: HTTP 403: Resource not accessible by integration"
        )

    with pytest.raises(RuntimeError, match="403"):
        rs.check_tag_protection("v3.0.0", "o/r", runner, {})


def test_a_non_list_response_fails_closed():
    with pytest.raises(TypeError, match="not a list"):
        rs.check_tag_protection(
            "v3.0.0", "o/r", lambda argv: json.dumps({"message": "Not Found"}), {}
        )


def test_a_ruleset_on_the_second_page_counts():
    filler = [ruleset(i, enforcement="disabled") for i in range(1, rs.PER_PAGE + 1)]
    check([*filler, ruleset(rs.PER_PAGE + 1)])


def test_more_pages_than_the_cap_fail_closed():
    filler = [
        ruleset(i, enforcement="disabled")
        for i in range(1, rs.PER_PAGE * rs.MAX_PAGES + 1)
    ]
    with pytest.raises(ValueError, match="refusing to guess"):
        check([*filler, ruleset(rs.PER_PAGE * rs.MAX_PAGES + 1)])


def test_the_command_exits_one_with_the_hint_when_the_api_fails(capsys, monkeypatch):
    def boom(argv):
        raise RuntimeError("gh api failed: HTTP 403")

    monkeypatch.setattr(rs, "run_command", boom)
    monkeypatch.setattr(rs, "load_pins", lambda repo: {})
    assert rs.main(["check", "v3.0.0", "--repo", "o/r"]) == 1
    err = capsys.readouterr().err
    assert "HTTP 403" in err
    assert "refs/tags/v*" in err


def actor(actor_type, actor_id, mode="always"):
    return {"actor_type": actor_type, "actor_id": actor_id, "bypass_mode": mode}


ADMIN = actor("RepositoryRole", 5)
ORG_ADMIN = actor("OrganizationAdmin", None)


@pytest.mark.parametrize(
    "bypass",
    [
        [ADMIN],
        [ORG_ADMIN],
        [actor("OrganizationAdmin", 1)],
        [ADMIN, ORG_ADMIN],
        [actor("RepositoryRole", 5, "exempt")],
    ],
)
def test_no_bypass_or_admin_only_bypass_passes(bypass):
    check([ruleset(bypass=bypass)])


@pytest.mark.parametrize(
    "bypass",
    [
        [actor("RepositoryRole", 4)],  # write role
        [actor("RepositoryRole", 2, "pull_request")],
        [actor("Team", 77)],
        [actor("Integration", 1234)],
        [actor("User", 9)],
        [actor("DeployKey", None)],
        [ADMIN, actor("Team", 77)],
        [actor("Team", 5)],  # id 5 is the admin role only for RepositoryRole
        [actor("Integration", 5)],
        [actor("DeployKey", 5)],
    ],
)
def test_any_non_admin_bypass_is_insufficient(bypass):
    with pytest.raises(ValueError, match="bypass for a non-admin actor"):
        check([ruleset(bypass=bypass)])


def test_a_ruleset_with_a_non_admin_bypass_adds_no_rules():
    # The clean ruleset lacks `deletion`; the complete one has a team bypass.
    with pytest.raises(ValueError, match="deletion"):
        check(
            [
                ruleset(1, rules=["update", "non_fast_forward"]),
                ruleset(2, bypass=[actor("Team", 77)]),
            ]
        )


def test_a_response_without_bypass_actors_passes_when_pinned_and_unbypassable():
    check([ruleset(bypass=None, can_bypass="never")])


def test_an_uncovering_ruleset_that_is_unpinned_is_ignored():
    check(
        [ruleset(1), ruleset(2, include=["refs/heads/*"])],
        pins={1: pinned([ruleset(1)])[1]},
    )


def test_an_unpinned_ruleset_is_rejected():
    with pytest.raises(ValueError, match="ruleset 1 is not pinned"):
        check([ruleset(1)], pins={})


def test_a_pin_for_another_ruleset_does_not_trust_this_one():
    with pytest.raises(ValueError, match="ruleset 1 is not pinned"):
        check([ruleset(1)], pins=pinned([ruleset(2)]))


def test_a_ruleset_edited_since_it_was_pinned_is_rejected():
    edited = ruleset(1, updated_at="2026-11-18T09:00:00.000+04:00")
    with pytest.raises(ValueError, match="ruleset 1 changed since it was pinned"):
        check([edited], pins=pinned([ruleset(1)]))


def test_the_same_instant_in_another_utc_offset_matches_the_pin():
    check(
        [ruleset(1, updated_at="2026-11-17T15:07:26.613Z")], pins=pinned([ruleset(1)])
    )


@pytest.mark.parametrize("stamp", ["yesterday", "2026-11-17T19:07:26.613", None])
def test_an_unreadable_updated_at_never_matches(stamp):
    with pytest.raises(ValueError, match="changed since it was pinned"):
        check([ruleset(1, updated_at=stamp)], pins=pinned([ruleset(1)]))


@pytest.mark.parametrize("can_bypass", ["always", "pull_requests_only", "exempt", None])
def test_a_ruleset_the_reading_token_can_bypass_is_rejected(can_bypass):
    with pytest.raises(ValueError, match="lets the reading token bypass it"):
        check([ruleset(can_bypass=can_bypass)])


def test_a_rejected_ruleset_adds_no_rules():
    # The trusted ruleset lacks `deletion`; the complete one is unpinned.
    trusted = ruleset(1, rules=["update", "non_fast_forward"])
    with pytest.raises(ValueError, match="deletion"):
        check([trusted, ruleset(2)], pins=pinned([trusted]))


def test_the_error_names_every_rejected_covering_ruleset():
    with pytest.raises(
        ValueError, match="ruleset 1 is not pinned; ruleset 2 is not pinned"
    ):
        check([ruleset(1), ruleset(2)], pins={})


# --- pins ------------------------------------------------------------------------


def test_pins_of_another_repository_are_refused(tmp_path):
    path = tmp_path / "pins.json"
    path.write_text(json.dumps({"repo": "a/b", "rulesets": {}}), encoding="utf-8")
    with pytest.raises(ValueError, match="not o/r"):
        rs.load_pins("o/r", path)


def test_the_committed_pin_file_names_valid_rulesets():
    pins = rs.load_pins("slopvac/slopvac")
    assert pins
    assert all(isinstance(key, int) for key in pins)


ADMIN_VIEW = {"bypass": [ADMIN], "can_bypass": "always"}


def test_update_pins_writes_the_pins_of_the_covering_rulesets(tmp_path):
    complete = ruleset(7, **ADMIN_VIEW)
    creation = ruleset(8, rules=["creation"], bypass=[actor("Integration", 1)])
    elsewhere = ruleset(9, include=["refs/tags/rc/v*"], bypass=[ADMIN])
    path = tmp_path / "pins.json"
    rs.update_pins("o/r", fake_api([complete, creation, elsewhere]), path)
    written = json.loads(path.read_text(encoding="utf-8"))
    assert written["repo"] == "o/r"
    assert written["rulesets"] == {"7": {"name": "ruleset 7", "updated_at": STAMP}}
    assert "update-pins" in written["_comment"]


def test_update_pins_refuses_when_bypass_actors_are_hidden(tmp_path):
    path = tmp_path / "pins.json"
    with pytest.raises(ValueError, match="admin token"):
        rs.update_pins("o/r", fake_api([ruleset(7)]), path)
    assert not path.exists()


def test_update_pins_refuses_a_non_admin_bypass(tmp_path):
    path = tmp_path / "pins.json"
    with pytest.raises(ValueError, match="non-admin actor"):
        rs.update_pins("o/r", fake_api([ruleset(7, bypass=[actor("Team", 77)])]), path)
    assert not path.exists()


def test_update_pins_refuses_when_a_required_rule_is_not_enforced(tmp_path):
    path = tmp_path / "pins.json"
    only = ruleset(7, rules=["update"], bypass=[])
    with pytest.raises(ValueError, match="deletion, non_fast_forward"):
        rs.update_pins("o/r", fake_api([only]), path)
    assert not path.exists()


def test_the_update_pins_command_exits_one_with_the_hint_when_refused(
    capsys, monkeypatch
):
    monkeypatch.setattr(rs, "run_command", fake_api([ruleset(7)]))
    assert rs.main(["update-pins", "--repo", "o/r"]) == 1
    err = capsys.readouterr().err
    assert "admin token" in err
    assert "update-pins" in err


PLUGIN_RULESET = {"include": ["refs/tags/plugin-*"], **ADMIN_VIEW}
APP = actor("Integration", APP_ID)
CREATION_ADMIN_VIEW = creation_ruleset(bypass=[APP])


def pin_plugins(rulesets, path, specs, release_app: str | None = APP_SLUG):
    api = fake_api(rulesets, apps={APP_SLUG: APP_ID})
    rs.update_pins("o/r", api, path, specs, release_app)


def test_update_pins_for_all_specs_pins_both_rulesets(tmp_path):
    release = ruleset(7, **ADMIN_VIEW)
    plugin = ruleset(8, **PLUGIN_RULESET)
    path = tmp_path / "pins.json"
    pin_plugins([release, plugin, CREATION_ADMIN_VIEW], path, list(rs.SPECS.values()))
    written = json.loads(path.read_text(encoding="utf-8"))
    assert sorted(written["rulesets"]) == ["7", "8"]
    assert written["plugin_tag_creator"] == {
        "app_slug": APP_SLUG,
        "app_id": APP_ID,
        "rulesets": {"900": {"name": "ruleset 900", "updated_at": STAMP}},
    }


def test_update_pins_for_the_plugin_spec_skips_the_release_ruleset(tmp_path):
    release = ruleset(7, **ADMIN_VIEW)
    plugin = ruleset(8, **PLUGIN_RULESET)
    path = tmp_path / "pins.json"
    pin_plugins([release, plugin, CREATION_ADMIN_VIEW], path, [rs.PLUGIN])
    written = json.loads(path.read_text(encoding="utf-8"))
    assert sorted(written["rulesets"]) == ["8"]
    assert sorted(written["plugin_tag_creator"]["rulesets"]) == ["900"]


def test_update_pins_refuses_when_a_spec_has_no_ruleset(tmp_path):
    path = tmp_path / "pins.json"
    with pytest.raises(ValueError, match="refs/tags/plugin-example-v1.0.0"):
        rs.update_pins(
            "o/r",
            fake_api([ruleset(7, **ADMIN_VIEW)]),
            path,
            list(rs.SPECS.values()),
        )
    assert not path.exists()


def test_one_wide_ruleset_pins_once_and_serves_both_specs(tmp_path):
    wide = ruleset(7, include=["refs/tags/*"], **ADMIN_VIEW)
    path = tmp_path / "pins.json"
    pin_plugins([wide, CREATION_ADMIN_VIEW], path, list(rs.SPECS.values()))
    written = json.loads(path.read_text(encoding="utf-8"))
    assert sorted(written["rulesets"]) == ["7"]
    assert sorted(written["plugin_tag_creator"]["rulesets"]) == ["900"]


@pytest.mark.parametrize(
    ("flags", "expected"),
    [([], ["release", "plugin"]), (["--spec", "plugin"], ["plugin"])],
)
def test_the_update_pins_command_selects_specs(monkeypatch, flags, expected):
    seen = []
    monkeypatch.setattr(
        rs,
        "update_pins",
        lambda repo, specs, release_app: seen.append([s.key for s in specs]),
    )
    assert rs.main(["update-pins", "--repo", "o/r", *flags]) == 0
    assert seen == [expected]


# --- plugin tag creation: a creation-only ruleset with the release App bypass -------

PLUGIN_TAG = "plugin-example-v1.0.0"


def test_a_plugin_tag_without_a_creation_ruleset_fails():
    with pytest.raises(ValueError, match="rules: creation"):
        check([ruleset(include=["refs/tags/plugin-*"])], tag=PLUGIN_TAG, creation=False)


def test_a_release_tag_needs_no_creation_ruleset():
    check([ruleset()])


def test_an_unpinned_creation_ruleset_does_not_count():
    immutable = ruleset(include=["refs/tags/plugin-*"])
    creation = creation_ruleset()
    with pytest.raises(ValueError, match="creation.*ruleset 900 is not pinned"):
        check(
            [immutable, creation],
            tag=PLUGIN_TAG,
            pins=pinned([immutable]),
            creation=False,
            creation_pins={},
        )


def test_the_admin_view_of_the_creation_ruleset_passes_with_the_pinned_app():
    immutable = ruleset(include=["refs/tags/plugin-*"], bypass=[ADMIN])
    creation = creation_ruleset(bypass=[APP, ADMIN])
    check([immutable, creation], tag=PLUGIN_TAG, creation=False)


@pytest.mark.parametrize(
    "bypass",
    [
        [actor("Integration", 1)],  # another App
        [APP, actor("Team", 77)],
        [actor("Integration", APP_ID, "pull_request")],
        [ADMIN],  # admin-only: nothing proves the pinned App is the creator
        [],
    ],
)
def test_a_creation_ruleset_with_another_bypass_is_rejected(bypass):
    immutable = ruleset(include=["refs/tags/plugin-*"], bypass=[ADMIN])
    creation = creation_ruleset(bypass=bypass)
    with pytest.raises(
        ValueError, match="ruleset 900 does not limit creation to the pinned release App"
    ):
        check([immutable, creation], tag=PLUGIN_TAG, creation=False)


def test_the_app_bypass_is_never_allowed_on_an_immutability_ruleset():
    both = ruleset(
        include=["refs/tags/plugin-*"], rules=[*ALL_RULES, "creation"], bypass=[APP]
    )
    with pytest.raises(ValueError, match="ruleset 1 has a bypass for a non-admin actor"):
        check([both], tag=PLUGIN_TAG, creation=False)


def test_update_pins_for_plugins_needs_the_release_app(tmp_path):
    path = tmp_path / "pins.json"
    plugin = ruleset(8, **PLUGIN_RULESET)
    with pytest.raises(ValueError, match="--release-app"):
        pin_plugins([plugin, CREATION_ADMIN_VIEW], path, [rs.PLUGIN], release_app=None)
    assert not path.exists()


def test_update_pins_refuses_when_no_creation_ruleset_exists(tmp_path):
    path = tmp_path / "pins.json"
    with pytest.raises(ValueError, match="no active creation-only tag ruleset"):
        pin_plugins([ruleset(8, **PLUGIN_RULESET)], path, [rs.PLUGIN])
    assert not path.exists()


@pytest.mark.parametrize(
    "bypass",
    [
        [],
        [ADMIN],
        [actor("Integration", 1)],
        [APP, actor("User", 9)],
        [actor("Integration", APP_ID, "pull_request")],
    ],
)
def test_update_pins_refuses_a_creation_ruleset_without_only_the_app(tmp_path, bypass):
    path = tmp_path / "pins.json"
    creation = creation_ruleset(bypass=bypass)
    with pytest.raises(ValueError, match=f"must list the release App \\(id {APP_ID}\\)"):
        pin_plugins([ruleset(8, **PLUGIN_RULESET), creation], path, [rs.PLUGIN])
    assert not path.exists()


def test_update_pins_refuses_a_creation_ruleset_with_other_rules(tmp_path):
    path = tmp_path / "pins.json"
    creation = ruleset(
        900,
        include=["refs/tags/plugin-*"],
        rules=["creation", "required_signatures"],
        bypass=[APP],
    )
    with pytest.raises(ValueError, match="rules besides creation"):
        pin_plugins([ruleset(8, **PLUGIN_RULESET), creation], path, [rs.PLUGIN])


def test_update_pins_refuses_when_the_creation_ruleset_hides_bypass_actors(tmp_path):
    path = tmp_path / "pins.json"
    with pytest.raises(ValueError, match="admin token"):
        pin_plugins([ruleset(8, **PLUGIN_RULESET), creation_ruleset()], path, [rs.PLUGIN])


@pytest.mark.parametrize("slug", ["unknown-app", "Bad Slug", "../repos"])
def test_update_pins_refuses_an_app_slug_github_does_not_know(tmp_path, slug):
    path = tmp_path / "pins.json"
    with pytest.raises((ValueError, RuntimeError)):
        pin_plugins(
            [ruleset(8, **PLUGIN_RULESET), CREATION_ADMIN_VIEW],
            path,
            [rs.PLUGIN],
            release_app=slug,
        )
    assert not path.exists()


def test_pins_written_for_plugins_round_trip_into_check(tmp_path):
    immutable = ruleset(8, **PLUGIN_RULESET)
    path = tmp_path / "pins.json"
    pin_plugins([immutable, CREATION_ADMIN_VIEW], path, [rs.PLUGIN])
    # The release token sees neither bypass list and cannot bypass either ruleset.
    reader_view = [
        ruleset(8, include=["refs/tags/plugin-*"]),
        creation_ruleset(),
    ]
    creator = rs.load_creator("o/r", path)
    assert creator == rs.Creator(APP_ID, {900: datetime.fromisoformat(STAMP)})
    rs.check_tag_protection(
        PLUGIN_TAG, "o/r", fake_api(reader_view), rs.load_pins("o/r", path), creator
    )


CREATION_PIN = {"900": {"name": "c", "updated_at": STAMP}}


@pytest.mark.parametrize(
    "creator",
    [
        {"app_id": "4242", "rulesets": CREATION_PIN},
        {"app_id": True, "rulesets": CREATION_PIN},
        "4242",
        {"app_id": APP_ID},
        {"app_id": APP_ID, "rulesets": {}},
        {"app_id": APP_ID, "rulesets": {"900": {"updated_at": "yesterday"}}},
    ],
)
def test_a_malformed_creator_pin_is_refused(tmp_path, creator):
    path = tmp_path / "pins.json"
    path.write_text(
        json.dumps({"repo": "o/r", "rulesets": {}, "plugin_tag_creator": creator}),
        encoding="utf-8",
    )
    with pytest.raises((TypeError, ValueError), match="plugin_tag_creator"):
        rs.load_creator("o/r", path)


def test_the_update_pins_command_passes_the_release_app(monkeypatch):
    seen = []
    monkeypatch.setattr(
        rs,
        "update_pins",
        lambda repo, specs, release_app: seen.append(release_app),
    )
    assert rs.main(["update-pins", "--repo", "o/r", "--release-app", APP_SLUG]) == 0
    assert seen == [APP_SLUG]


@pytest.mark.parametrize("can_bypass", ["always", "pull_requests_only"])
def test_the_release_app_may_read_its_own_creation_ruleset(can_bypass):
    # release.yml reads rulesets with a release App token; the App bypasses creation.
    immutable = ruleset(include=["refs/tags/plugin-*"])
    creation = creation_ruleset(can_bypass=can_bypass)
    check([immutable, creation], tag=PLUGIN_TAG, creation=False)


def test_a_bypassable_ruleset_with_creation_and_immutability_rules_is_rejected():
    both = ruleset(
        include=["refs/tags/plugin-*"], rules=[*ALL_RULES, "creation"], can_bypass="always"
    )
    with pytest.raises(ValueError, match="lets the reading token bypass it"):
        check([both], tag=PLUGIN_TAG, creation=False)


# --- review of #891: creation counts only from a creation pin vetted for the App -----

COMBINED = [*ALL_RULES, "creation"]


@pytest.mark.parametrize("bypass", [None, [ADMIN], []], ids=["hidden", "admin", "empty"])
def test_creation_from_an_immutability_pin_without_a_creator_pin_fails(bypass):
    # An admin-only ruleset with every rule, and no release App pinned at all.
    both = ruleset(include=["refs/tags/plugin-*"], rules=COMBINED, bypass=bypass)
    with pytest.raises(ValueError, match="rules: creation.*no release App is pinned"):
        check([both], tag=PLUGIN_TAG, creation=False, creator=None)


@pytest.mark.parametrize("bypass", [None, [ADMIN]], ids=["hidden", "admin"])
def test_creation_from_an_immutability_pin_does_not_count_with_a_creator_pin(bypass):
    both = ruleset(include=["refs/tags/plugin-*"], rules=COMBINED, bypass=bypass)
    with pytest.raises(ValueError, match="rules: creation"):
        check([both], tag=PLUGIN_TAG, creation=False, creation_pins={})


@pytest.mark.parametrize("bypass", [None, [ADMIN]], ids=["hidden", "admin"])
def test_a_creation_only_ruleset_pinned_as_immutability_does_not_count(bypass):
    immutable = ruleset(include=["refs/tags/plugin-*"])
    creation = creation_ruleset(bypass=bypass)
    with pytest.raises(ValueError, match="rules: creation"):
        check(
            [immutable, creation],
            tag=PLUGIN_TAG,
            pins=pinned([immutable, creation]),
            creation=False,
            creation_pins={},
        )


def test_a_proper_creation_ruleset_without_a_creator_pin_fails():
    immutable = ruleset(include=["refs/tags/plugin-*"])
    with pytest.raises(ValueError, match="no release App is pinned"):
        check([immutable], tag=PLUGIN_TAG, creator=None)


def test_a_creation_pin_edited_since_pinning_is_rejected():
    immutable = ruleset(include=["refs/tags/plugin-*"])
    creation = creation_ruleset(updated_at="2026-11-18T00:00:00+00:00")
    with pytest.raises(ValueError, match="ruleset 900 changed since it was pinned"):
        check(
            [immutable, creation],
            tag=PLUGIN_TAG,
            creation=False,
            creation_pins=pinned([creation_ruleset()]),
        )


SCOPES = [
    pytest.param({"include": ["~ALL"]}, id="all"),
    pytest.param({"include": ["refs/tags/*"]}, id="all-tags"),
    pytest.param({"include": ["refs/tags/plugin-*", "refs/tags/rc/v*"]}, id="extra"),
    pytest.param({"include": ["refs/tags/plugin-example-*"]}, id="narrower"),
    pytest.param(
        {"include": ["refs/tags/plugin-*"], "exclude": ["refs/tags/plugin-x-*"]},
        id="exclude",
    ),
]


@pytest.mark.parametrize("scope", SCOPES)
def test_a_creation_pin_outside_the_exact_plugin_scope_is_rejected(scope):
    immutable = ruleset(include=["refs/tags/plugin-*"])
    creation = creation_ruleset(**scope)
    with pytest.raises(ValueError, match="ruleset 900 must include exactly refs/tags/plugin-"):
        check([immutable, creation], tag=PLUGIN_TAG, creation=False)


@pytest.mark.parametrize("scope", SCOPES)
def test_update_pins_refuses_a_creation_ruleset_outside_the_exact_plugin_scope(
    tmp_path, scope
):
    path = tmp_path / "pins.json"
    creation = creation_ruleset(bypass=[APP], **scope)
    with pytest.raises(ValueError, match="ruleset 900 must include exactly refs/tags/plugin-"):
        pin_plugins([ruleset(8, **PLUGIN_RULESET), creation], path, [rs.PLUGIN])
    assert not path.exists()


def test_update_pins_ignores_creation_rulesets_for_other_tags(tmp_path):
    candidates = creation_ruleset(901, include=["refs/tags/rc/v*"], bypass=[ADMIN])
    path = tmp_path / "pins.json"
    pin_plugins(
        [ruleset(8, **PLUGIN_RULESET), CREATION_ADMIN_VIEW, candidates], path, [rs.PLUGIN]
    )
    written = json.loads(path.read_text(encoding="utf-8"))
    assert sorted(written["plugin_tag_creator"]["rulesets"]) == ["900"]
