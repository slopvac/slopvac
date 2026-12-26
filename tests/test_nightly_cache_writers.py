"""What nightly.yml took over from the removed test.yml schedule.

The daily run of test.yml was the only automatic check of every first-party plugin against
both this checkout and the latest stable v3, and, with a dispatch, the only main-branch
writer of two cargo caches that test.yml saves on main but whose jobs skip pushes. nightly.yml
keeps both as narrow jobs that reuse the same script and cache keys.
"""

from __future__ import annotations

from pathlib import Path

import pytest

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
RUST_CACHE = "Swatinem/rust-cache@"


TEST = load("test.yml")["jobs"]
NIGHTLY = load("nightly.yml")["jobs"]
MAIN = "${{ github.ref == 'refs/heads/main' }}"

# (test.yml job, nightly.yml job, the cache key that both must save)
WRITERS = [
    ("fast-checks", "plugins-check", "plugins"),
    ("fast-checks", "cache-generated", "generated"),
]


def cache_step(job: dict, key: str) -> dict:
    steps = [
        s
        for s in job["steps"]
        if s.get("uses", "").startswith(RUST_CACHE) and s["with"].get("key") == key
    ]
    assert len(steps) == 1
    return steps[0]


def named(job: dict, name: str) -> dict:
    steps = [s for s in job["steps"] if s.get("name") == name]
    assert len(steps) == 1, name
    return steps[0]


def test_the_nightly_plugin_job_exists_and_checks_every_plugin():
    job = NIGHTLY["plugins-check"]
    # No `if` and no needs: it runs on every schedule and dispatch of the workflow.
    assert "if" not in job and "needs" not in job
    select = named(job, "Plugins: Select every plugin")
    # The nightly events reach plugins_check.py as EVENT_NAME, and base_of() answers
    # "every plugin" for them (tests/test_plugins_check.py covers the script).
    assert select["env"] == {"EVENT_NAME": "${{ github.event_name }}"}
    assert select["run"] == "python3 scripts/ci/plugins_check.py select"
    assert set(load("nightly.yml")["on"]) == {"schedule", "workflow_dispatch"}


def test_the_nightly_plugin_steps_are_the_pr_steps():
    # Same script, same inputs: the run and release steps may not fork from test.yml's.
    tested = TEST["fast-checks"]
    nightly = NIGHTLY["plugins-check"]
    for name in (
        "Plugins: Build the slopvac binary",
        "Plugins: Validate, test and double-build with the HEAD binary",
        "Plugins: Install minisign",
        "Plugins: Download and verify the latest v3 release",
        "Plugins: Validate, test and double-build with the release binary",
    ):
        # The merged job gates each step on its own setup (`if`) and names some (`id`).
        def body(step: dict) -> dict:
            return {k: v for k, v in step.items() if k not in ("if", "id")}

        assert body(named(nightly, name)) == body(named(tested, name)), name


def test_the_nightly_plugin_job_checks_head_and_the_latest_release():
    runs = [s.get("run", "") for s in NIGHTLY["plugins-check"]["steps"]]
    head = [r for r in runs if "plugins_check.py run" in r and "--label HEAD" in r]
    release = [r for r in runs if "plugins_check.py run" in r and "--release" in r]
    assert len(head) == 1 and len(release) == 1
    assert any("plugins_check.py release" in r for r in runs)


@pytest.mark.parametrize(("tested", "nightly", "key"), WRITERS)
def test_the_nightly_job_saves_the_cache_key_that_test_yml_restores(tested, nightly, key):
    a = cache_step(TEST[tested], key)["with"]
    b = cache_step(NIGHTLY[nightly], key)["with"]
    assert a == b
    assert a["key"] == key
    # Without the job id the key no longer depends on which job writes it.
    assert a["add-job-id-key"] == "false"
    assert a["save-if"] == MAIN
    # rust-cache hashes CARGO_* and RUST* variables into the key.
    for job in (TEST[tested], NIGHTLY[nightly]):
        env = job.get("env", {})
        assert not [k for k in env if k.startswith(("CARGO", "RUST"))]


def test_the_plugin_and_generated_keys_differ():
    # One job holds both caches, so each step is found by its own key.
    assert cache_step(TEST["fast-checks"], "plugins") is not cache_step(
        TEST["fast-checks"], "generated"
    )


def test_the_nightly_cache_writers_build_the_same_toolchain_as_test_yml():
    for tested, nightly, _ in WRITERS:
        install = "bash scripts/ci/install-rust-toolchain.sh"
        assert any(s.get("run") == install for s in TEST[tested]["steps"])
        assert any(s.get("run") == install for s in NIGHTLY[nightly]["steps"])


# --- accuracy.yml reads the cache of test.yml's warm-up job ---------------------

# The variable prefixes rust-cache hashes into its key (the default of its `env-vars` input).
CACHE_KEY_ENV = ("CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST")


def only_rust_cache(job: dict) -> dict:
    steps = [s for s in job["steps"] if s.get("uses", "").startswith(RUST_CACHE)]
    assert len(steps) == 1
    return steps[0]


def cache_key_env(workflow: dict, job: dict, step: dict) -> dict:
    env = {**workflow.get("env", {}), **job.get("env", {}), **step.get("env", {})}
    return {k: v for k, v in env.items() if k.startswith(CACHE_KEY_ENV)}


def test_the_accuracy_gate_restores_the_warm_up_cache_and_saves_none():
    # No job writes a key of the accuracy gate's own, so it must read the warm-up job's: the
    # same shared key and the same hashed variables give the same restore key.
    tested = load("test.yml")
    warm_job = tested["jobs"]["rust-cache-warm"]
    warm = only_rust_cache(warm_job)
    accuracy = load("accuracy.yml")
    job = accuracy["jobs"]["accuracy"]
    step = only_rust_cache(job)
    assert step["uses"] == warm["uses"]
    assert step["with"] == {"shared-key": warm["with"]["shared-key"], "save-if": "false"}
    assert cache_key_env(accuracy, job, step) == cache_key_env(tested, warm_job, warm)
