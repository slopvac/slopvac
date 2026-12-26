"""`migrate --preserve-behavior` reproduces the frozen 2.x results (docs/contract/profiles.md, section 4).

The 2.x engine results are recorded once as data in ``fixtures/profile_mapping_2x.json``
(``profile_mapping_2x.py``). These tests run the 3.0 binary: ``slopvac migrate
--preserve-behavior`` on each 2.x config, then ``slopvac lint --explain-config``, and
compare every rule level (checked and judgement), category budget and weight with the
frozen results, for strict, normal and relaxed and for each scenario of
``test_profile_mapping.py``. Only the test marked ``pre30_2x`` starts 2.x: it records the
results again and compares them with the frozen data, once before the 3.0 release.

The fixture costs about 3.5 s on a debug build: one migrate run and four explain runs over
every scenario. It guards the preserve promise through the shipped binary, so a pull
request that changes `slopvac-migrate` or the resolver catches a lost 2.x level before merge.
"""

from __future__ import annotations

import json
import re
import subprocess
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from preserve_expansion import ROOT, mapping
from profile_mapping_2x import DEFAULT_PATH, RECORDED, load, record, source_sha256

from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

PROFILES = mapping.PROFILES
RENAMES = ROOT / "crates" / "slopvac-migrate" / "data" / "renames.toml"
# `migrate --preserve-behavior` refuses these scenarios under the E3 limit
# (docs/contract/profiles.md, section 4): a top-level category with a profile switch.
REFUSED = {
    "authored-budget-survives-a-switch",
    "profile-override-keeps-top-authored-category",
}
# Paths that 3.0 does not lint: no file kind matches a name without an extension.
UNLINTABLE = {"docs/api"}
PRESETS = ROOT / "docs" / "contract" / "compat" / "profiles"


# --- the 3.0 binary against the frozen 2.x results --------------------------


def _toml_value(value) -> str:
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, list):
        return "[" + ", ".join(_toml_value(v) for v in value) + "]"
    return (
        "{"
        + ", ".join(f"{json.dumps(k)} = {_toml_value(v)}" for k, v in value.items())
        + "}"
    )


def _write_2x_project(directory: Path, config2: dict, paths: list[str]) -> None:
    directory.mkdir(parents=True)
    text = "".join(f"{key} = {_toml_value(value)}\n" for key, value in config2.items())
    (directory / "slopvac.toml").write_text(text, encoding="utf-8")
    for path in paths:
        target = directory / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("A short document.\n", encoding="utf-8")


def _migrate(binary: Path, root: Path) -> subprocess.CompletedProcess:
    command = [str(binary), "--offline", "migrate", "--preserve-behavior", "--write", "."]
    return subprocess.run(command, cwd=root, capture_output=True, text=True, check=False)


def _diagnostic_codes(stderr: str) -> list[str]:
    """The codes of the `error[<code>]: ` diagnostics on stderr, in order."""
    return re.findall(r"^error\[([a-z0-9-]+)\]: ", stderr, flags=re.MULTILINE)


def _snapshot(root: Path) -> dict[str, bytes]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes()
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


def _setting_key(key: str) -> tuple[str, str] | None:
    """``categories.<name>.<dial>`` as (name without the pack prefix, dial)."""
    if not key.startswith("categories."):
        return None
    name, _, dial = key.removeprefix("categories.").rpartition(".")
    return name.strip('"').removeprefix("core:"), dial


def _levels_3x(
    entry: dict, shipped: dict[str, str], weights: dict[str, float]
) -> tuple[dict, dict]:
    """Rule levels by 3.0 id, and category dials by (name, dial), of one explained input.

    A rule that no layer levels has its shipped level, and a category that no layer weighs
    has the weight of its pack.
    """
    levels = dict(shipped)
    levels.update({rule["id"]: rule["level"] for rule in entry["configured_rules"]})
    dials = {(name, "weight"): weight for name, weight in weights.items()}
    for setting in entry["settings"]:
        key = _setting_key(setting["key"])
        if key is not None and not (key[1] == "weight" and setting["value"] is None):
            dials[key] = setting["value"]
    return levels, dials


def _differences(want: dict, levels: dict, dials: dict, renames: dict[str, str]) -> dict:
    """Where 3.0 differs from one frozen 2.x result: rule levels, then live category dials.

    A rule that 3.0 removed has no 3.0 level: the recorder leaves it out
    (`profile_mapping_2x._resolved`), and so does this comparison for data recorded
    before the removal.
    """
    wrong = {}
    removed = mapping.load_removed_rules()
    live = {qid: level for qid, level in want["rules"].items() if qid not in removed}
    for qid, level in live.items():
        got = levels.get(renames[qid])
        if got != level:
            wrong[qid] = (got, level)
    # 2.x gave the generated spelling rule the dials of `ste-words`; 3.0 moved it to `spelling`.
    pairs = [(name, name) for name in want["categories"]] + [("ste-words", "spelling")]
    for name2, name3 in pairs:
        dials2 = want["categories"][name2]
        if dials2["severity"] == "off":
            # An off category reports nothing and weighs 0 in both scores.
            continue
        for dial in ("max_per_100_words", "weight"):
            got = dials.get((name3, dial))
            if got != dials2[dial]:
                wrong[f"categories.{name3}.{dial}"] = (got, dials2[dial])
        if dials.get((name3, "severity")) == "off":
            wrong[f"categories.{name3}.severity"] = ("off", dials2["severity"])
    # 2.x had no such category and reported nothing in it.
    for name3 in mapping.ADDED_IN_3:
        if dials.get((name3, "severity")) != "off":
            wrong[f"categories.{name3}.severity"] = (
                dials.get((name3, "severity")),
                "off",
            )
    return wrong


def _explain(binary: Path, root: Path, shown: list[str]) -> list[dict]:
    command = [str(binary), "--offline", "lint", "--explain-config", "--format", "json"]
    done = subprocess.run(
        [*command, "--", *shown], cwd=root, capture_output=True, text=True, check=False
    )
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)["inputs"]


@pytest.fixture(scope="module")
def migrated(slopvac_binary, tmp_path_factory):  # noqa: F811
    """Each 2.x config migrated and explained by the 3.0 binary, keyed like the frozen data.

    One project per profile and per scenario, all migrated in one run. The documents are
    written after `migrate`, which then has no files to lint before and after. 3.0 lints no
    file without an extension, so the literal path `docs/api` is left out; the file below it
    stays. Each config root costs the explain run its own resolution, so four runs share them.
    """
    root = tmp_path_factory.mktemp("preserve")
    projects: dict[str, tuple[dict, list[tuple[str, str]]]] = {}
    for profile in PROFILES:
        projects[f"profile-{profile}"] = ({"profile": profile}, [("profiles", profile)])
    for name, (config2, paths) in RECORDED.items():
        if name not in REFUSED:
            kept = [path for path in paths if path not in UNLINTABLE]
            projects[name] = (config2, [(name, path) for path in kept])
    for directory, (config2, _) in projects.items():
        _write_2x_project(root / directory, config2, [])
    done = _migrate(slopvac_binary, root)
    assert done.returncode == 0, done.stderr
    inputs: list[tuple[tuple[str, str], str]] = []
    for directory, (_, keys) in projects.items():
        for key in keys:
            path = DEFAULT_PATH if key[0] == "profiles" else key[1]
            inputs.append((key, f"{directory}/{path}"))
    for _, shown in inputs:
        (root / shown).parent.mkdir(parents=True, exist_ok=True)
        (root / shown).write_text("A short document.\n", encoding="utf-8")
    shown_all = [shown for _, shown in inputs]
    chunks = [shown_all[i::4] for i in range(4)]
    with ThreadPoolExecutor(max_workers=4) as pool:
        explained = list(pool.map(lambda c: _explain(slopvac_binary, root, c), chunks))
    entries = {entry["path"]: entry for chunk in explained for entry in chunk}
    assert set(entries) == set(shown_all)
    catalogue = subprocess.run(
        [str(slopvac_binary), "--offline", "rules", "--format", "json"],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    listed = json.loads(catalogue.stdout)
    shipped = {r["id"]: r["severity"] for r in listed["rules"]}
    weights = {c["id"]: c["weight"] for c in listed["categories"] if "weight" in c}
    return {key: _levels_3x(entries[shown], shipped, weights) for key, shown in inputs}


@pytest.fixture(scope="module")
def renames() -> dict[str, str]:
    return tomllib.loads(RENAMES.read_text(encoding="utf-8"))["rules"]


@pytest.fixture(scope="module")
def frozen() -> dict:
    return load()


@pytest.mark.parametrize("profile", PROFILES)
def test_every_rule_resolves_to_its_2x_state(profile, migrated, frozen, renames):
    # M1 and M2: a 2.x config that names only the profile, migrated and resolved by 3.0.
    levels, dials = migrated[("profiles", profile)]
    assert _differences(frozen["profiles"][profile], levels, dials, renames) == {}


def _expected_preset_dials(frozen_categories: dict) -> dict:
    """The dials a `legacy-*` preset must hold for the frozen 2.x categories.

    An off category reports nothing and weighs 0, so its entry is the bare `off`. Any
    other category holds all three dials. 3.0 added `diagram` and `terms` as off, and moved
    the generated spelling rule from `ste-words` to `spelling`, with the same dials.
    """
    expected = {}
    for name, dials in frozen_categories.items():
        if dials["severity"] == "off":
            expected[name] = {"severity": "off"}
        else:
            expected[name] = {
                key: value for key, value in dials.items() if value is not None
            }
    expected[mapping.SPELLING_CATEGORY_3X] = expected[mapping.SPELLING_CATEGORY_2X]
    for name in mapping.ADDED_IN_3:
        expected[name] = {"severity": "off"}
    return expected


@pytest.mark.parametrize("profile", PROFILES)
def test_legacy_preset_holds_the_frozen_dials_of_every_category(profile, frozen):
    # Exact, off categories included: a budget on an off category would come back to life
    # when a config turns the category on.
    preset = tomllib.loads((PRESETS / f"legacy-{profile}.toml").read_text("utf-8"))
    expected = _expected_preset_dials(frozen["profiles"][profile]["categories"])
    assert preset["categories"] == expected


def test_mapping_json_thresholds_match_2x(frozen):
    for profile in PROFILES:
        entry = json.loads((mapping.OUT / "mapping.json").read_text("utf-8"))["profiles"][
            profile
        ]
        assert entry["thresholds"] == frozen["profiles"][profile]["thresholds"], profile
        assert entry["severity_shift"] == 0
        assert entry["style"] == f"core:legacy-{profile}"


@pytest.mark.parametrize("name", sorted(set(RECORDED) - REFUSED))
def test_migrated_config_reproduces_2x_for_each_file(name, migrated, frozen, renames):
    # M7, with the real `migrate` and resolver.
    wrong = {}
    for path, want in frozen["scenarios"][name].items():
        if path in UNLINTABLE:
            continue
        levels, dials = migrated[(name, path)]
        if found := _differences(want, levels, dials, renames):
            wrong[path] = found
    assert wrong == {}


@pytest.mark.parametrize("name", sorted(REFUSED))
def test_migrate_refuses_a_scenario_under_the_e3_limit(name, slopvac_binary, tmp_path):  # noqa: F811
    config2, paths = RECORDED[name]
    _write_2x_project(tmp_path / "project", config2, paths)
    project = tmp_path / "project"
    before = _snapshot(project)
    done = _migrate(slopvac_binary, project)
    assert done.returncode == 2, done.stderr
    # `migrate` has no JSON output; its diagnostics are `error[<code>]: <message>` lines.
    assert _diagnostic_codes(done.stderr) == ["migrate-output-invalid"]
    # Nothing is written: the config is unchanged and no other file appears.
    assert _snapshot(project) == before


def test_the_frozen_data_covers_every_recorded_scenario_and_profile(frozen):
    assert set(frozen["scenarios"]) == set(RECORDED)
    assert set(frozen["profiles"]) == set(PROFILES)
    for name, (_, paths) in RECORDED.items():
        assert set(frozen["scenarios"][name]) == set(paths), name


@pytest.mark.pre30_2x
def test_pre30_2x_a_fresh_2x_recording_equals_the_frozen_data(frozen):
    assert frozen["_header"]["python_src_sha256"] == source_sha256()
    assert record() == {key: value for key, value in frozen.items() if key != "_header"}
