#!/usr/bin/env python3
"""Fail closed unless a reviewed ruleset makes a release tag immutable.

A tag-writer who can move a ``vX.Y.Z`` tag after the provenance check could
publish a different commit under it. Only a repository ruleset that blocks
updates, deletions and non-fast-forward pushes on ``refs/tags/v*`` closes that
window, and only a maintainer can create it. Plugin release tags
(``plugin-<name>-vX.Y.Z``) get the same protection from their own ruleset on
``refs/tags/plugin-*``. Each protected tag family is a ``RulesetSpec``.

Plugin tags also need a creation-only ruleset on ``refs/tags/plugin-*``: its one
rule is ``creation`` and its bypass list is the release GitHub App (plus admins),
so only that App creates plugin tags. It must not carry the update, deletion or
non-fast-forward rules, because the App bypass would then lift them too.

GitHub shows ``bypass_actors`` only to callers that can write the ruleset, so the
read-only release token cannot inspect them. Instead ``check`` trusts a ruleset
only when its ID and ``updated_at`` match a committed pin (``updated_at`` changes
on every edit) and GitHub reports ``current_user_can_bypass`` as ``never`` for the
reading token. ``update-pins`` is the only writer of the pin file and needs an
admin token, which sees ``bypass_actors``. It also records the release App's ID,
resolved from its slug, as the one non-admin actor a creation ruleset may list.

Usage:
    release_ruleset.py check TAG --repo OWNER/NAME
    release_ruleset.py update-pins --repo OWNER/NAME [--spec release|plugin ...]
        [--release-app SLUG]
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

REQUIRED_RULES = frozenset({"update", "deletion", "non_fast_forward"})
CREATION_RULE = "creation"
PER_PAGE = 100
MAX_PAGES = 5
_NUM = r"(?:0|[1-9][0-9]*)"  # SemVer: no leading zeros
_SEMVER = rf"v{_NUM}\.{_NUM}\.{_NUM}"
_WIDE_INCLUDES = ("~ALL", "refs/tags/*", "refs/tags/**/*", "refs/tags/**")


@dataclass(frozen=True)
class RulesetSpec:
    """One protected tag family: what its tags look like and which include patterns cover it."""

    key: str
    label: str
    tag: re.Pattern[str]
    sample_tag: str
    includes: frozenset[str]
    # True when a pinned creation-only ruleset must limit who creates the tags.
    creation_limited: bool = False


RELEASE = RulesetSpec(
    key="release",
    label="vX.Y.Z",
    tag=re.compile(_SEMVER),
    sample_tag="v3.0.0",
    includes=frozenset({*_WIDE_INCLUDES, "refs/tags/v*"}),
)
PLUGIN = RulesetSpec(
    key="plugin",
    label="plugin-<name>-vX.Y.Z",
    tag=re.compile(rf"plugin-[a-z0-9]+(?:-[a-z0-9]+)*-{_SEMVER}"),
    sample_tag="plugin-example-v1.0.0",
    includes=frozenset({*_WIDE_INCLUDES, "refs/tags/plugin-*"}),
    creation_limited=True,
)
SPECS = {spec.key: spec for spec in (RELEASE, PLUGIN)}

PINS_PATH = Path(__file__).with_name("release_ruleset_pins.json")
PINS_COMMENT = (
    "Tag rulesets that protect release tags, pinned by ID and updated_at. "
    "Change this file only through release_ruleset.py update-pins, and review it "
    "like a change to the ruleset itself."
)

Runner = Callable[[Sequence[str]], str]

HINT = (
    "Create a repository ruleset that targets the tags to protect (refs/tags/v* "
    "or refs/tags/plugin-*), is active, and has the update, deletion and non_fast_forward rules (see "
    "docs/release/distribution.md). Plugin tags also need a creation-only ruleset "
    "on refs/tags/plugin-* whose bypass is the release App. If you changed or added a ruleset, review it, "
    "then have a repository admin run `scripts/release_ruleset.py update-pins "
    "--repo OWNER/NAME --release-app SLUG` and commit the pin file."
)


def run_command(argv: Sequence[str]) -> str:
    done = subprocess.run(argv, capture_output=True, text=True, check=False)
    if done.returncode != 0:
        raise RuntimeError(f"{' '.join(argv)} failed: {done.stderr.strip()}")
    return done.stdout


def _get(path: str, runner: Runner) -> object:
    return json.loads(
        runner(["gh", "api", "-H", "X-GitHub-Api-Version: 2022-11-28", path])
    )


def _list_tag_rulesets(repo: str, runner: Runner) -> list[dict]:
    found: list[dict] = []
    for page in range(1, MAX_PAGES + 1):
        batch = _get(
            f"repos/{repo}/rulesets?targets=tag&per_page={PER_PAGE}&page={page}",
            runner,
        )
        if not isinstance(batch, list):
            raise TypeError("the rulesets response is not a list")
        found.extend(batch)
        if len(batch) < PER_PAGE:
            return found
    raise ValueError(f"more than {MAX_PAGES * PER_PAGE} rulesets; refusing to guess")


# GitHub matches ruleset ref patterns with fnmatch under File::FNM_PATHNAME and adds
# the tokens ~ALL and ~DEFAULT_BRANCH (docs.github.com, "Creating rulesets for a
# repository", "Targeting by name"). Python's fnmatch lets `*` cross `/` and has no
# `**/` zero-directory rule, so it must not decide here. Instead only include
# patterns known to cover every ref of the spec (``RulesetSpec.includes``) count, and
# any exclude that might match counts as excluding. Both choices fail closed.
_WILDCARDS = "*?[\\"


def _includes(pattern: str, ref: str, spec: RulesetSpec) -> bool:
    return pattern == ref or pattern in spec.includes


def _might_exclude(pattern: str, ref: str) -> bool:
    """False only when ``pattern`` provably cannot match ``ref``."""
    if pattern == "~ALL":
        return True
    if pattern == "~DEFAULT_BRANCH":
        return False  # a branch token; it never names a tag
    cut = min((pattern.find(c) for c in _WILDCARDS if c in pattern), default=-1)
    if cut == -1:
        return pattern == ref
    # A wildcard only widens the match after its literal prefix.
    return ref.startswith(pattern[:cut])


def _covers(ruleset: dict, ref: str, spec: RulesetSpec) -> bool:
    """The ruleset's ref conditions surely include ``ref`` and no exclude may match it."""
    ref_name = (ruleset.get("conditions") or {}).get("ref_name") or {}
    included = any(_includes(p, ref, spec) for p in ref_name.get("include", []))
    excluded = any(_might_exclude(p, ref) for p in ref_name.get("exclude", []))
    return included and not excluded


# The repository admin role. Admins can change any ruleset anyway, so a bypass for
# them adds no power; any other bypass actor can move or delete a protected tag.
ADMIN_ROLE_ID = 5


def _is_admin(actor: object) -> bool:
    return isinstance(actor, dict) and (
        actor.get("actor_type") == "OrganizationAdmin"
        or (
            actor.get("actor_type") == "RepositoryRole"
            and actor.get("actor_id") == ADMIN_ROLE_ID
        )
    )


def _admin_only_bypass(actors: object) -> bool:
    """True when every bypass actor is the repository admin role or an organization admin."""
    if not isinstance(actors, list):
        return False
    return all(_is_admin(actor) for actor in actors)


def _rule_types(ruleset: dict) -> set[str]:
    types = (rule.get("type") for rule in ruleset.get("rules", []))
    return {t for t in types if isinstance(t, str)}


def _creation_only(ruleset: dict) -> bool:
    return _rule_types(ruleset) == {CREATION_RULE}


# Bypass modes that let the App push a tag directly; `pull_request` does not apply
# to tags, so an App with that mode could not create one.
_DIRECT_BYPASS = frozenset({"always", "exempt"})


def _creator_bypass(actors: object, app_id: int | None) -> bool:
    """True when the bypass list is the release App plus, at most, admins."""
    if not isinstance(actors, list) or not isinstance(app_id, int):
        return False
    app = [
        a
        for a in actors
        if isinstance(a, dict)
        and a.get("actor_type") == "Integration"
        and a.get("actor_id") == app_id
    ]
    rest = [a for a in actors if a not in app]
    return (
        bool(app)
        and all(a.get("bypass_mode") in _DIRECT_BYPASS for a in app)
        and _admin_only_bypass(rest)
    )


def _instant(value: object) -> datetime | None:
    """Parse a GitHub timestamp so equal instants compare equal across UTC offsets."""
    if not isinstance(value, str):
        return None
    try:
        parsed = datetime.fromisoformat(value)
    except ValueError:
        return None
    return parsed if parsed.tzinfo is not None else None


def load_pins(repo: str, path: Path = PINS_PATH) -> dict[int, datetime]:
    """Return the pinned ``updated_at`` instant by ruleset ID for ``repo``."""
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("repo") != repo:
        raise ValueError(f"{path.name} pins rulesets of {data.get('repo')}, not {repo}")
    pins: dict[int, datetime] = {}
    for key, entry in data.get("rulesets", {}).items():
        instant = _instant(entry.get("updated_at"))
        if instant is None:
            raise ValueError(f"{path.name}: ruleset {key} has no valid updated_at")
        pins[int(key)] = instant
    return pins


@dataclass(frozen=True)
class Creator:
    """The release App that alone creates plugin tags, and its vetted creation rulesets."""

    app_id: int
    rulesets: dict[int, datetime]


# The one scope a creation ruleset may have. A wider one would also stop maintainers
# creating other tags, such as the rc/v* candidate tags; a narrower one leaves some
# plugin tags open to anyone with write access.
CREATION_SCOPE = {"include": ["refs/tags/plugin-*"], "exclude": []}


def _scope(ruleset: dict) -> dict[str, list]:
    ref_name = (ruleset.get("conditions") or {}).get("ref_name") or {}
    return {
        "include": list(ref_name.get("include") or []),
        "exclude": list(ref_name.get("exclude") or []),
    }


def load_creator(repo: str, path: Path = PINS_PATH) -> Creator | None:
    """Return the pinned release App and its creation rulesets, or ``None`` when unpinned."""
    data = json.loads(path.read_text(encoding="utf-8"))
    if data.get("repo") != repo:
        raise ValueError(f"{path.name} pins rulesets of {data.get('repo')}, not {repo}")
    creator = data.get("plugin_tag_creator")
    if creator is None:
        return None
    if not isinstance(creator, dict):
        raise TypeError(f"{path.name}: plugin_tag_creator is not an object")
    app_id = creator.get("app_id")
    if type(app_id) is not int:
        raise TypeError(f"{path.name}: plugin_tag_creator has no valid app_id")
    entries = creator.get("rulesets")
    if not isinstance(entries, dict) or not entries:
        raise ValueError(f"{path.name}: plugin_tag_creator pins no creation ruleset")
    rulesets: dict[int, datetime] = {}
    for key, entry in entries.items():
        instant = _instant(entry.get("updated_at")) if isinstance(entry, dict) else None
        if instant is None:
            raise ValueError(
                f"{path.name}: plugin_tag_creator ruleset {key} has no valid updated_at"
            )
        rulesets[int(key)] = instant
    return Creator(app_id, rulesets)


def _rejection(ruleset: dict, pins: dict[int, datetime]) -> str | None:
    """Why a covering immutability ruleset cannot be trusted, or ``None`` when it can."""
    rid = ruleset.get("id")
    pinned = pins.get(rid) if isinstance(rid, int) else None
    if pinned is None:
        return f"ruleset {rid} is not pinned"
    if _instant(ruleset.get("updated_at")) != pinned:
        return f"ruleset {rid} changed since it was pinned (updated_at {ruleset.get('updated_at')})"
    if ruleset.get("current_user_can_bypass") != "never":
        return f"ruleset {rid} lets the reading token bypass it (current_user_can_bypass={ruleset.get('current_user_can_bypass')})"
    if "bypass_actors" in ruleset and not _admin_only_bypass(ruleset["bypass_actors"]):
        return f"ruleset {rid} has a bypass for a non-admin actor"
    return None


def _creation_rejection(ruleset: dict, creator: Creator) -> str | None:
    """Why a pinned creation ruleset does not limit plugin tag creation, or ``None``.

    The reading token may bypass it: the release workflows read rulesets with the
    release App token, and the App is this ruleset's bypass actor. update-pins vetted
    the bypass list for the App; when GitHub shows the list, it is checked again.
    """
    rid = ruleset.get("id")
    pinned = creator.rulesets.get(rid) if isinstance(rid, int) else None
    if pinned is None or _instant(ruleset.get("updated_at")) != pinned:
        return f"ruleset {rid} changed since it was pinned (updated_at {ruleset.get('updated_at')})"
    if not _creation_only(ruleset):
        return f"ruleset {rid} has rules besides creation"
    if _scope(ruleset) != CREATION_SCOPE:
        return f"ruleset {rid} must include exactly refs/tags/plugin-* and exclude nothing"
    if "bypass_actors" in ruleset and not _creator_bypass(
        ruleset["bypass_actors"], creator.app_id
    ):
        return f"ruleset {rid} does not limit creation to the pinned release App"
    return None


def check_tag_protection(
    tag: str,
    repo: str,
    runner: Runner | None = None,
    pins: dict[int, datetime] | None = None,
    creator: Creator | None = None,
) -> None:
    """Raise ``ValueError`` unless pinned, active tag rulesets cover ``tag`` with every required rule.

    The spec comes from the tag: ``vX.Y.Z`` is a release tag, ``plugin-<name>-vX.Y.Z`` a plugin tag.
    The update, deletion and non-fast-forward rules count only from immutability pins. A plugin
    tag also needs the ``creation`` rule, which counts only from a creation ruleset pinned under
    the release App in ``creator``. Pins and the creator come from the pin file unless ``pins``
    is given.
    """
    spec = next((s for s in SPECS.values() if s.tag.fullmatch(tag)), None)
    if spec is None:
        expected = " or ".join(s.label for s in SPECS.values())
        raise ValueError(f"not a release tag (expected {expected}): {tag}")
    runner = runner or run_command
    if pins is None:
        pins = load_pins(repo)
        creator = load_creator(repo) if spec.creation_limited else None
    required = REQUIRED_RULES | ({CREATION_RULE} if spec.creation_limited else set())
    ref = f"refs/tags/{tag}"
    enforced: set[str] = set()
    rejected: list[str] = []
    if spec.creation_limited and creator is None:
        rejected.append("no release App is pinned as plugin_tag_creator")
    for summary in _list_tag_rulesets(repo, runner):
        ruleset = _get(f"repos/{repo}/rulesets/{summary['id']}", runner)
        if not isinstance(ruleset, dict):
            raise TypeError("a ruleset response is not an object")
        if ruleset.get("target") != "tag" or ruleset.get("enforcement") != "active":
            continue
        if spec.creation_limited and creator and ruleset.get("id") in creator.rulesets:
            reason = _creation_rejection(ruleset, creator)
            if reason is None:
                enforced.add(CREATION_RULE)
            else:
                rejected.append(reason)
            continue
        if not _covers(ruleset, ref, spec):
            continue
        reason = _rejection(ruleset, pins)
        if reason is None:
            enforced |= _rule_types(ruleset) - {CREATION_RULE}
        else:
            rejected.append(reason)
    missing = sorted(required - enforced)
    if missing:
        detail = f" ({'; '.join(rejected)})" if rejected else ""
        raise ValueError(
            f"no trusted active tag ruleset covers {ref} with the rules: {', '.join(missing)}{detail}"
        )


def _pin_entry(ruleset: dict) -> dict[str, str]:
    if _instant(ruleset.get("updated_at")) is None:
        raise ValueError(f"ruleset {ruleset.get('id')} has no valid updated_at")
    return {"name": str(ruleset.get("name", "")), "updated_at": ruleset["updated_at"]}


def _require_bypass_actors(ruleset: dict) -> None:
    if "bypass_actors" not in ruleset:
        raise ValueError(
            f"ruleset {ruleset.get('id')} shows no bypass_actors: run update-pins with a repository admin token"
        )


def _creation_entries(
    details: Sequence[dict], ref: str, spec: RulesetSpec, app_id: int | None
) -> dict[str, dict[str, str]]:
    """Pin the creation-only rulesets that cover ``ref``; refuse unless one limits creation to the App."""
    if app_id is None:
        raise ValueError(
            "plugin tags need --release-app SLUG, the release App that creates them"
        )
    entries: dict[str, dict[str, str]] = {}
    for ruleset in details:
        types = _rule_types(ruleset)
        if CREATION_RULE not in types or types & REQUIRED_RULES:
            continue  # an immutability ruleset; its admin-only bypass is checked there
        aimed = any(
            p.startswith("refs/tags/plugin-") for p in _scope(ruleset)["include"]
        )
        if not _covers(ruleset, ref, spec) and not aimed:
            continue  # a creation ruleset for other tags, such as rc/v*
        _require_bypass_actors(ruleset)
        if _scope(ruleset) != CREATION_SCOPE:
            raise ValueError(
                f"ruleset {ruleset.get('id')} must include exactly refs/tags/plugin-* and exclude nothing"
            )
        if not _creation_only(ruleset):
            raise ValueError(
                f"ruleset {ruleset.get('id')} has rules besides creation; the release App bypass would lift them too"
            )
        if not _creator_bypass(ruleset["bypass_actors"], app_id):
            raise ValueError(
                f"ruleset {ruleset.get('id')} must list the release App (id {app_id}) with bypass mode "
                "always, and no other actor except admins"
            )
        entries[str(ruleset["id"])] = _pin_entry(ruleset)
    if not entries:
        raise ValueError(
            f"no active creation-only tag ruleset covers {ref} with the release App (id {app_id}) as its bypass"
        )
    return entries


def pin_entries(
    repo: str,
    runner: Runner | None = None,
    specs: Sequence[RulesetSpec] = (RELEASE,),
    app_id: int | None = None,
) -> tuple[dict[str, dict[str, str]], dict[str, dict[str, str]]]:
    """Read the rulesets to pin, as immutability pins and the App's creation pins; raise unless the caller is an admin who sees them all.

    For each spec, pins every active tag ruleset that covers its sample tag and has
    a required rule, and refuses unless together they enforce all required rules.
    For a creation-limited spec it also pins the creation-only rulesets whose bypass
    is the release App ``app_id``, and refuses when there is none.
    A ruleset that covers several specs is pinned once.
    """
    runner = runner or run_command
    entries: dict[str, dict[str, str]] = {}
    creation: dict[str, dict[str, str]] = {}
    details: list[dict] = []
    for summary in _list_tag_rulesets(repo, runner):
        if summary.get("target") != "tag" or summary.get("enforcement") != "active":
            continue
        ruleset = _get(f"repos/{repo}/rulesets/{summary['id']}", runner)
        if not isinstance(ruleset, dict):
            raise TypeError("a ruleset response is not an object")
        details.append(ruleset)
    for spec in specs:
        ref = f"refs/tags/{spec.sample_tag}"
        enforced: set[str] = set()
        for ruleset in details:
            types = _rule_types(ruleset)
            if not _covers(ruleset, ref, spec) or not types & REQUIRED_RULES:
                continue
            _require_bypass_actors(ruleset)
            if not _admin_only_bypass(ruleset["bypass_actors"]):
                raise ValueError(
                    f"ruleset {ruleset.get('id')} has a bypass for a non-admin actor; fix the ruleset before pinning"
                )
            entries[str(ruleset["id"])] = _pin_entry(ruleset)
            enforced |= types
        missing = sorted(REQUIRED_RULES - enforced)
        if missing:
            raise ValueError(
                f"no active tag ruleset covers {ref} with the rules: {', '.join(missing)}"
            )
        if spec.creation_limited:
            creation.update(_creation_entries(details, ref, spec, app_id))
    return _ordered(entries), _ordered(creation)


def _ordered(pins: dict[str, dict[str, str]]) -> dict[str, dict[str, str]]:
    return dict(sorted(pins.items(), key=lambda item: int(item[0])))


_APP_SLUG = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")


def resolve_app_id(slug: str, runner: Runner | None = None) -> int:
    """The numeric ID of the GitHub App ``slug``, as bypass lists name it."""
    if not _APP_SLUG.fullmatch(slug):
        raise ValueError(f"not a GitHub App slug: {slug!r}")
    app = _get(f"apps/{slug}", runner or run_command)
    if not isinstance(app, dict) or app.get("slug") != slug:
        raise ValueError(f"GitHub returned no App for the slug {slug!r}")
    app_id = app.get("id")
    if type(app_id) is not int:
        raise TypeError(f"GitHub returned no numeric App ID for the slug {slug!r}")
    return app_id


def update_pins(
    repo: str,
    runner: Runner | None = None,
    path: Path = PINS_PATH,
    specs: Sequence[RulesetSpec] = (RELEASE,),
    release_app: str | None = None,
) -> None:
    """Rewrite the pin file from the live rulesets; the only writer of that file."""
    needs_app = any(spec.creation_limited for spec in specs)
    app_id = resolve_app_id(release_app, runner) if needs_app and release_app else None
    entries, creation = pin_entries(repo, runner, specs, app_id)
    document: dict[str, object] = {
        "_comment": PINS_COMMENT,
        "repo": repo,
        "rulesets": entries,
    }
    if app_id is not None:
        document["plugin_tag_creator"] = {
            "app_slug": release_app,
            "app_id": app_id,
            "rulesets": creation,
        }
    path.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    check = sub.add_parser("check")
    check.add_argument("tag")
    check.add_argument("--repo", required=True, help="owner/name")
    pins = sub.add_parser(
        "update-pins", help="rewrite the pin file; needs an admin token"
    )
    pins.add_argument("--repo", required=True, help="owner/name")
    pins.add_argument(
        "--spec",
        action="append",
        choices=sorted(SPECS),
        help="tag family to pin (repeatable); default: all",
    )
    pins.add_argument(
        "--release-app",
        metavar="SLUG",
        help="slug of the release GitHub App, the only non-admin that may create plugin tags; "
        "required when the plugin spec is pinned",
    )
    args = parser.parse_args(argv)
    try:
        if args.command == "check":
            check_tag_protection(args.tag, args.repo)
        else:
            update_pins(
                args.repo,
                specs=[SPECS[k] for k in args.spec or SPECS],
                release_app=args.release_app,
            )
    except (ValueError, TypeError, RuntimeError, KeyError, OSError) as err:
        print(f"error: {err}\n{HINT}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
