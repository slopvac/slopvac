"""The aqua registry cache: aqua-registry-cache.yml writes it on main, test.yml only restores it.

pinact-action bootstraps aqua, which fetches its package registry from
raw.githubusercontent.com. test.yml's `fast-checks` job restores the registry before the pin
check, but that job skips pushes to main, and a pull request's or a merge-queue entry's cache
is scoped to its own ref: both read only what main saved. aqua-registry-cache.yml is that
writer. These checks keep its key and path equal to the restore's, its save confirmed by an
exact-key lookup, its rights read-only, its runs serialized and free of a retry.
"""

from __future__ import annotations

import functools
import importlib.util
import re

import pytest
import yaml

from tests.workflow_files import WORKFLOWS, load

WRITER_FILE = "aqua-registry-cache.yml"
WRITER_JOB = "warm-registry"
REGISTRY_PATH = "~/.local/share/aquaproj-aqua/registries"
RESTORE = "actions/cache/restore@"
SAVE = "actions/cache/save@"
PINACT = "suzuki-shunsuke/pinact-action@"
SHA_PIN = re.compile(r"^[\w.-]+/[\w./-]+@[0-9a-f]{40}$")
RETRY = re.compile(r"retry|\bfor\b|\bwhile\b|\buntil\b", re.IGNORECASE)


def _writer() -> dict:
    return load(WRITER_FILE)


def _steps(job: dict, uses: str) -> list[dict]:
    return [s for s in job.get("steps", []) if s.get("uses", "").startswith(uses)]


def _registry_step(job: dict, uses: str) -> dict:
    (step,) = [s for s in _steps(job, uses) if s["with"]["path"] == REGISTRY_PATH]
    return step


def _fast_checks_restore() -> dict:
    return _registry_step(load("test.yml")["jobs"]["fast-checks"], RESTORE)


def _around_the_save(job: dict) -> tuple[list[dict], dict, list[dict]]:
    """The writer's steps before its registry save, the save, and the steps after it."""
    steps = job["steps"]
    save = _registry_step(job, SAVE)
    at = steps.index(save)
    return steps[:at], save, steps[at + 1 :]


def test_the_writer_runs_on_pushes_to_main_and_weekly():
    triggers = _writer()["on"]
    assert set(triggers) == {"push", "schedule"}
    assert triggers["push"] == {"branches": ["main"]}
    (schedule,) = triggers["schedule"]
    minute, hour, day_of_month, month, day_of_week = schedule["cron"].split()
    assert (day_of_month, month) == ("*", "*")
    assert day_of_week.isdigit()


def test_the_writer_runs_are_serialized_and_never_canceled():
    assert _writer()["concurrency"] == {
        "group": "aqua-registry-cache",
        "cancel-in-progress": "false",
    }


def test_the_writer_saves_the_key_and_path_that_fast_checks_restores():
    restore = _fast_checks_restore()["with"]
    job = _writer()["jobs"][WRITER_JOB]
    before, save_step, _ = _around_the_save(job)
    save = save_step["with"]
    (lookup,) = [s["with"] for s in before if s.get("uses", "").startswith(RESTORE)]
    assert save == {"path": restore["path"], "key": restore["key"]}
    assert lookup == {"path": restore["path"], "key": restore["key"], "lookup-only": "true"}
    # The registry version in the key is the one the pinned pinact-action reads, so the
    # writer runs the same pin, and its check of the fetched directory names the same version.
    (fast_pinact,) = _steps(load("test.yml")["jobs"]["fast-checks"], PINACT)
    (writer_pinact,) = _steps(job, PINACT)
    assert writer_pinact["uses"] == fast_pinact["uses"]
    version = restore["key"].rpartition("-")[2]
    (check,) = [s for s in job["steps"] if f"/aqua-registry/{version}" in s.get("run", "")]
    assert check["run"].startswith("test -d ")


def test_the_writer_fails_unless_its_key_is_found_after_the_save():
    # actions/cache/save can report success after a failed upload, so the writer looks the
    # exact key up again after the save and fails on a miss.
    _, save, after = _around_the_save(_writer()["jobs"][WRITER_JOB])
    (verify,) = [s for s in after if s.get("uses", "").startswith(RESTORE)]
    assert verify["with"] == {
        "path": save["with"]["path"],
        "key": save["with"]["key"],
        "lookup-only": "true",
        "fail-on-cache-miss": "true",
    }
    assert "if" not in verify
    assert "continue-on-error" not in verify


def test_the_writer_reads_the_repository_only():
    workflow = _writer()
    assert workflow["permissions"] == {"contents": "read"}
    assert "permissions" not in workflow["jobs"][WRITER_JOB]
    assert "secrets." not in (WORKFLOWS / WRITER_FILE).read_text()


def test_the_writer_never_retries():
    for step in _writer()["jobs"][WRITER_JOB]["steps"]:
        assert not RETRY.search(step.get("name", "")), step
        assert "retry" not in step.get("uses", ""), step
        assert not RETRY.search(step.get("run", "")), step


def test_every_writer_action_is_sha_pinned():
    for step in _writer()["jobs"][WRITER_JOB]["steps"]:
        if "uses" in step:
            assert SHA_PIN.match(step["uses"]), step["uses"]


PULL_REQUEST_EVENTS = {"pull_request", "pull_request_target", "merge_group"}


def _registry_steps() -> list[tuple[str, str, bool, str]]:
    """(file, job, whether a pull request or the queue triggers it, action) of each
    step that names the registry path."""
    found = []
    for path in sorted(WORKFLOWS.glob("*.yml")):
        workflow = load(path.name)
        triggers = workflow["on"]
        triggers = {triggers} if isinstance(triggers, str) else set(triggers)
        pull_request = bool(triggers & PULL_REQUEST_EVENTS)
        for name, job in (workflow.get("jobs") or {}).items():
            found += [
                (path.name, name, pull_request, s["uses"].partition("@")[0])
                for s in job.get("steps", [])
                if s.get("with", {}).get("path") == REGISTRY_PATH
            ]
    return found


def test_pull_request_and_queue_runs_only_restore_the_registry():
    for file, name, pull_request, action in _registry_steps():
        if pull_request:
            assert action == RESTORE.rstrip("@"), (file, name)
        else:
            assert (file, name) == (WRITER_FILE, WRITER_JOB)


@functools.cache
def _check_module():
    path = WORKFLOWS.parent.parent / "scripts" / "ci" / "check_aqua_registry_key.py"
    spec = importlib.util.spec_from_file_location("check_aqua_registry_key", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_writer_checks_its_key_against_the_pinned_registry_on_every_run():
    job = _writer()["jobs"][WRITER_JOB]
    names = [s.get("name") for s in job["steps"]]
    (check,) = [s for s in job["steps"] if "check_aqua_registry_key.py" in s.get("run", "")]
    assert "if" not in check
    # It needs the checkout, and it comes before any step that a cache hit skips.
    assert names.index("Checkout") < job["steps"].index(check)
    assert "if" not in next(s for s in job["steps"] if s.get("name") == "Checkout")


STANDARD = {"type": "standard", "ref": "v4.581.0"}


@pytest.mark.parametrize(
    ("registries", "ref"),
    [
        pytest.param([STANDARD], "v4.581.0", id="standard"),
        pytest.param([{"ref": "v4.581.0", "type": "standard"}], "v4.581.0", id="ref-first"),
        pytest.param([{**STANDARD, "ref": "v4.581.0-rc1"}], "v4.581.0-rc1", id="suffix"),
        pytest.param(
            [{"type": "github_content", "ref": "v1.0.0"}, STANDARD], "v4.581.0", id="second"
        ),
        pytest.param([{"type": "standard"}], None, id="no-ref"),
        pytest.param([], None, id="no-registry"),
    ],
)
def test_the_key_check_reads_the_whole_ref_of_the_standard_registry(registries, ref):
    aqua_yaml = yaml.safe_dump({"registries": registries, "packages": []}, sort_keys=False)
    assert _check_module().registry_ref(aqua_yaml) == ref


def _cache_step(name: str, **keys: str) -> dict:
    return {"name": name, "uses": RESTORE + "0" * 40, "with": {"path": REGISTRY_PATH, **keys}}


def test_the_key_check_reads_each_key_and_the_directory_probe_whole():
    probe = (
        "test -d ~/.local/share/aquaproj-aqua/registries/github_content/github.com/aquaproj/"
        "aqua-registry/v4.581.0"
    )
    steps = [
        _cache_step("Look up", key="aqua-registry-${{ runner.os }}-v4.581.0-rc1"),
        # A restore-keys prefix names no version.
        _cache_step(
            "Restore",
            key="aqua-registry-${{ runner.os }}-v4.581.0",
            **{"restore-keys": "aqua-registry-${{ runner.os }}-"},
        ),
        {"name": "Probe", "run": probe},
        {"name": "Other", "run": "echo aqua"},
    ]
    assert _check_module().registry_fields({"jobs": {"warm": {"steps": steps}}}) == [
        ("warm / Look up: key", "v4.581.0-rc1"),
        ("warm / Restore: key", "v4.581.0"),
        ("warm / Probe: run", "v4.581.0"),
    ]


def test_the_key_check_flags_each_field_that_names_another_ref():
    check = _check_module()
    clean = [("job / step: key", "v4.581.0")]
    assert check.problems("v4.581.0", {"a.yml": clean, "b.yml": clean}) == []
    # A suffix is another version: the pinned ref is compared whole.
    (suffixed,) = check.problems("v4.581.0-rc1", {"a.yml": clean})
    assert "a.yml" in suffixed and "v4.581.0-rc1" in suffixed
    dirty = [*clean, ("job / probe: run", "v4.580.0")]
    (drifted,) = check.problems("v4.581.0", {"a.yml": clean, "b.yml": dirty})
    assert drifted.startswith("b.yml: job / probe: run")
    assert check.problems("v4.581.0", {"a.yml": []}) == ["a.yml names no registry version"]
    assert check.problems(None, {"a.yml": clean})


@pytest.mark.parametrize("name", ["test.yml", WRITER_FILE])
def test_each_workflow_field_names_the_version_of_the_writer_key(name):
    check = _check_module()
    key = _registry_step(_writer()["jobs"][WRITER_JOB], SAVE)["with"]["key"]
    version = key.removeprefix(check.KEY_PREFIX)
    fields = check.registry_fields(load(name))
    assert fields
    assert check.problems(version, {name: fields}) == []
    # The writer probes the fetched directory as well as naming the key.
    assert any(place.endswith(": run") for place, _ in fields) is (name == WRITER_FILE)
