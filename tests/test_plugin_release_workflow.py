"""Structure of plugin-release.yml, the first-party plugin release workflow, and its helper."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import render, run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "plugin-release.yml"
SCRIPTS = ROOT / "scripts"


def _load(name: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


prov = _load("release_provenance")
helper = _load("plugin_release")

SIGN_JOBS = {"sign-data": "plugins-signing", "sign-code": "plugins-signing-code"}
INDEX_JOBS = ("index-build", "index-sign", "index-push")
PUBLISH_JOBS = ("ruleset", *SIGN_JOBS, "push", *INDEX_JOBS)
VERIFY = 'python3 scripts/release_provenance.py verify-tag "$TAG" "$SHA"'


@pytest.fixture(scope="module")
def workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


@pytest.fixture(scope="module")
def jobs(workflow: dict) -> dict:
    return workflow["jobs"]


def _triggers(workflow: dict) -> dict:
    # PyYAML reads the bare key `on` as True.
    return workflow.get("on") or workflow[True]


def _step(job: dict, name: str) -> dict:
    return next(s for s in job["steps"] if s.get("name") == name)


def _names(job: dict) -> list[str | None]:
    return [s.get("name") for s in job["steps"]]


def _text(node: object) -> str:
    return json.dumps(node)


def test_only_plugin_tags_and_manual_runs_start_it(workflow: dict) -> None:
    triggers = _triggers(workflow)
    assert set(triggers) == {"push", "workflow_dispatch"}
    assert triggers["push"] == {"tags": ["plugin-*-v*"]}
    inputs = triggers["workflow_dispatch"]["inputs"]
    assert set(inputs) == {"tag", "dry-run", "first_index_publication"}
    assert inputs["dry-run"]["default"] is True
    assert inputs["first_index_publication"]["default"] is False


def test_each_job_holds_only_its_own_permissions(workflow: dict, jobs: dict) -> None:
    assert workflow["permissions"] == {}
    for job_id, job in jobs.items():
        want = {"contents": "read"}
        if job_id in ("push", "index-push"):
            want = {"contents": "read", "packages": "write"}
        if job_id == "index-build":
            want = {"contents": "read", "packages": "read"}
        assert job["permissions"] == want, job_id


def test_route_build_and_smoke_read_no_secret(jobs: dict) -> None:
    for job_id in ("route", "build", "smoke"):
        assert "secrets." not in _text(jobs[job_id]), job_id
        assert "environment" not in jobs[job_id], job_id


def test_the_push_job_holds_the_workflow_token_and_nothing_else(jobs: dict) -> None:
    push = jobs["push"]
    assert set(re.findall(r"secrets\.(\w+)", _text(push))) == {"GITHUB_TOKEN"}
    assert "environment" not in push
    # Only the publish and the login step see the token; the build before them does not.
    holders = [s["name"] for s in push["steps"] if "secrets." in _text(s)]
    assert holders == ["Publish", "Log in to GHCR"]
    assert _names(push).index("Build slopvac from the tagged commit") < _names(push).index("Publish")


def test_only_the_sign_step_reads_the_plugins_key(jobs: dict) -> None:
    for job_id, job in jobs.items():
        readers = [s.get("name") for s in job["steps"] if "MINISIGN" in _text(s)]
        if job_id in (*SIGN_JOBS, "index-sign"):
            name = "Sign the index statement" if job_id == "index-sign" else "Sign the statement"
            assert readers == [name], job_id
            step = _step(job, name)
            assert step["env"] == {
                "MINISIGN_PLUGINS_SECRET_KEY": "${{ secrets.MINISIGN_PLUGINS_SECRET_KEY }}"
            }
            assert "MINISIGN" not in _text({k: v for k, v in job.items() if k != "steps"})
        else:
            assert readers == [], job_id


def test_the_ruleset_job_reads_rulesets_with_a_read_only_app_token(jobs: dict) -> None:
    ruleset = jobs["ruleset"]
    mint = _step(ruleset, "Mint the ruleset read token")
    grants = {k: v for k, v in mint["with"].items() if k.startswith("permission-")}
    assert grants == {"permission-administration": "read"}
    check = _step(ruleset, "Require an immutable, App-created tag")
    assert check["run"] == 'python3 scripts/release_ruleset.py check "$TAG" --repo "$REPO"'
    assert check["env"] == {
        "TAG": "${{ inputs.tag || github.ref_name }}",
        "REPO": "${{ github.repository }}",
        "GH_TOKEN": "${{ steps.ruleset-token.outputs.token }}",
    }


def test_the_signing_environment_follows_the_plugin_kind(jobs: dict) -> None:
    assert prov.PLUGIN_ENVIRONMENTS == {"data": "plugins-signing", "code": "plugins-signing-code"}
    for job_id, environment in SIGN_JOBS.items():
        job = jobs[job_id]
        # A literal name, so the secret-environment test can check it.
        assert job["environment"] == environment
        assert f"needs.route.outputs.environment == '{environment}'" in job["if"]
        assert job["needs"] == ["route", "ruleset", "build"]


def test_the_two_sign_jobs_run_the_same_steps(jobs: dict) -> None:
    assert jobs["sign-data"]["steps"] == jobs["sign-code"]["steps"]
    assert jobs["sign-data"]["env"] == jobs["sign-code"]["env"]


def test_signing_compares_a_rebuilt_statement_before_it_signs(jobs: dict) -> None:
    job = jobs["sign-data"]
    names = _names(job)
    order = [
        "Require the tag to still point at the built commit",
        "Rebuild the plugin layout",
        "Download the built layout",
        "Require the same statement as the build",
        "Sign the statement",
        "Upload the signature",
    ]
    assert [names.index(n) for n in order] == sorted(names.index(n) for n in order)
    compare = _step(job, "Require the same statement as the build")["run"]
    assert compare.startswith("cmp -- ") and "statement.json" in compare
    sign = _step(job, "Sign the statement")["run"]
    assert "plugin_release.py sign-statement" in sign
    upload = _step(job, "Upload the signature")["with"]
    assert upload["path"].endswith("/statement.json.minisig")
    # The rebuild does not run the plugin's tests, so it needs no other tool.
    assert "plugins test" not in _text(job) and "plugins validate" not in _text(job)


def test_the_build_and_its_rebuild_use_the_same_command(jobs: dict) -> None:
    build = _step(jobs["build"], "Build the plugin layout")["run"]
    rebuild = _step(jobs["sign-data"], "Rebuild the plugin layout")["run"]
    assert build == rebuild
    assert 'SOURCE_DATE_EPOCH="$(git log -1 --format=%ct HEAD)"' in build
    assert '--to "oci://$REGISTRY/$NAME" --key-id "$PLUGINS_KEY_ID"' in build


def test_the_workflow_names_the_plugins_key_and_registry(workflow: dict) -> None:
    assert workflow["env"]["REGISTRY"] == "ghcr.io/slopvac/plugins"
    assert workflow["env"]["PLUGINS_KEY_ID"] == "089DF22CF142CD2B"
    assert (ROOT / "keys" / "slopvac-plugins.pub").is_file()
    assert helper.PUBKEY == ROOT / "keys" / "slopvac-plugins.pub"


def test_the_build_checks_with_head_and_the_newest_release(jobs: dict) -> None:
    build = jobs["build"]
    head = _step(build, "Validate and test with the tagged slopvac")["run"]
    assert "plugins validate" in head and "plugins test" in head
    release = _step(build, "Validate and test with the release")
    assert release["if"] == "${{ steps.release.outputs.tag != '' }}"
    assert "plugins validate" in release["run"] and "plugins test" in release["run"]
    skipped = _step(build, "Say that the release leg is skipped")
    assert skipped["if"] == "${{ steps.release.outputs.tag == '' }}"
    assert "::notice::" in skipped["run"]
    install = _step(build, "Install the release")["run"]
    assert "release_signing.py verify" in install
    assert install.index("release_signing.py verify") < install.index("tar -xzf")
    ceiling = _step(build, "Check the plugin's slopvac_api")["run"]
    assert "plugin_release.py api-ceiling" in ceiling
    names = _names(build)
    assert names.index("Check the plugin's slopvac_api") < names.index("Build the plugin layout")


def test_a_dry_run_routes_and_builds_only(jobs: dict) -> None:
    assert "if" not in jobs["route"] and "if" not in jobs["build"]
    for job_id in PUBLISH_JOBS:
        assert "needs.route.outputs.publish == 'true'" in jobs[job_id]["if"], job_id
    # The smoke test runs only after a successful push. Only one sign job runs, so the
    # condition names `push`'s result instead of relying on the implicit success().
    assert jobs["smoke"]["needs"] == ["route", "push"]
    assert jobs["smoke"]["if"] == "${{ !cancelled() && needs.push.result == 'success' }}"


def test_jobs_that_sign_or_push_run_only_in_the_slopvac_repository(jobs: dict) -> None:
    for job_id in PUBLISH_JOBS:
        assert "github.repository == 'slopvac/slopvac'" in jobs[job_id]["if"], job_id


def test_the_push_needs_exactly_the_sign_job_of_the_kind(jobs: dict) -> None:
    push = jobs["push"]
    assert push["needs"] == ["route", "sign-data", "sign-code"]
    condition = " ".join(push["if"].split())
    assert condition.startswith("${{ !cancelled() && ")
    assert (
        "(needs.route.outputs.kind == 'data' && needs.sign-data.result == 'success'"
        " && needs.sign-code.result == 'skipped')"
    ) in condition
    assert (
        "(needs.route.outputs.kind == 'code' && needs.sign-code.result == 'success'"
        " && needs.sign-data.result == 'skipped')"
    ) in condition


def _group(workflow: dict, context: dict) -> str:
    return render(workflow["concurrency"]["group"], context)


def _push(tag: str) -> dict:
    return {"github.event_name": "push", "github.ref_name": tag, "github.run_id": "11"}


def _dispatch(tag: str, dry_run: bool, run_id: str) -> dict:
    return {
        "github.event_name": "workflow_dispatch",
        "github.ref_name": tag,
        "github.run_id": run_id,
        "inputs.tag": tag,
        "inputs.dry-run": dry_run,
    }


def test_runs_queue_and_are_never_cancelled(workflow: dict, jobs: dict) -> None:
    # GitHub keeps one pending run per group and cancels it when the next one arrives.
    # `queue: max` would keep more, but actionlint rejects the key. So no job sets a group
    # of its own, and only runs that publish the same tag, and so the same commit, share one.
    assert workflow["concurrency"]["cancel-in-progress"] is False
    assert set(workflow["concurrency"]) == {"group", "cancel-in-progress"}
    # The index jobs add one fixed group for index-push alone (test below).
    assert all("concurrency" not in job for job_id, job in jobs.items() if job_id != "index-push")
    publish = {
        _group(workflow, _push("plugin-a-v1.0.0")),
        _group(workflow, _dispatch("plugin-a-v1.0.0", False, "12")),
    }
    assert publish == {"plugin-release-plugin-a-v1.0.0-publish"}
    # Another version of the plugin gets a group of its own and leaves pending runs alone.
    assert _group(workflow, _push("plugin-a-v1.1.0")) == "plugin-release-plugin-a-v1.1.0-publish"


def test_a_dispatch_from_another_ref_never_shares_the_publish_group_of_its_tag(
    workflow: dict,
) -> None:
    # A real dispatch from main with tag=X must not replace the pending tag-push run of X.
    off_ref = _dispatch("plugin-a-v1.0.0", False, "15")
    off_ref["github.ref_name"] = "main"
    group = _group(workflow, off_ref)
    assert group == "plugin-release-main-publish"
    assert group != _group(workflow, _push("plugin-a-v1.0.0"))


def test_a_dry_run_has_a_group_of_its_own(workflow: dict) -> None:
    # A dry run that shared the tag's group would cancel a pending publishing run of it.
    first = _group(workflow, _dispatch("plugin-a-v1.0.0", True, "13"))
    second = _group(workflow, _dispatch("plugin-a-v1.0.0", True, "14"))
    assert first == "plugin-release-plugin-a-v1.0.0-13"
    assert second == "plugin-release-plugin-a-v1.0.0-14"
    assert _group(workflow, _push("plugin-a-v1.0.0")) not in {first, second}


def _checkouts(job: dict) -> list[dict]:
    return [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/checkout@")]


def test_every_job_checks_out_the_run_commit(jobs: dict) -> None:
    # A dispatch starts on the tag, so the run's commit is the tag's commit and its cache
    # scope is the tag. No job checks out a ref that the dispatch input or a job chose.
    for job_id, job in jobs.items():
        (checkout,) = _checkouts(job)
        assert checkout["with"]["ref"] == "${{ github.sha }}", job_id
        assert checkout["with"]["persist-credentials"] is False, job_id


def test_no_checkout_ref_comes_from_an_input_or_a_job_output() -> None:
    refs = re.findall(r"^\s*ref:\s*(.+)$", WORKFLOW.read_text(encoding="utf-8"), re.MULTILINE)
    assert refs
    for ref in refs:
        assert not any(source in ref for source in ("inputs.", "needs.", "steps.", "github.ref")), ref


def test_route_checks_a_publishing_run_against_main_and_the_tag(jobs: dict) -> None:
    assert "commit" not in jobs["route"]["outputs"]
    for name in ("Require the commit to be on main", "Require the tag to point at the commit"):
        assert _step(jobs["route"], name)["if"] == "${{ steps.mode.outputs.publish == 'true' }}"
    assert "origin/main" in _step(jobs["route"], "Require the commit to be on main")["run"]
    assert _step(jobs["route"], "Require the tag to point at the commit")["run"] == VERIFY


def test_the_tag_must_still_point_at_the_commit_right_before_publish(jobs: dict) -> None:
    push = jobs["push"]
    names = _names(push)
    verify = _step(push, "Require the tag to still point at the built commit")
    assert verify["env"] == {
        "TAG": "${{ inputs.tag || github.ref_name }}",
        "SHA": "${{ github.sha }}",
    }
    assert verify["run"] == VERIFY
    assert names.index(verify["name"]) == names.index("Publish") - 1
    publish = _step(push, "Publish")["run"]
    destination = "oci://$REGISTRY/$NAME"
    assert publish == (
        "set -euo pipefail\n"
        '"$GITHUB_WORKSPACE/target/debug/slopvac" plugins publish "plugins/$NAME" \\\n'
        f'  --to "{destination}" \\\n'
        '  --signature "$RUNNER_TEMP/signature/statement.json.minisig" \\\n'
        '  --format json | tee "$RUNNER_TEMP/publish.json"\n'
    )
    # Publish, the registry read-back and the smoke add all name one destination.
    check = _step(push, "Check what the registry serves")["run"]
    assert f'--destination "{destination}"' in check
    smoke = _step(jobs["smoke"], "Sync the pushed version into an empty project")["run"]
    assert f'--source "{destination}"' in smoke
    assert "latest" not in _text(push)


def test_the_push_reads_the_tag_back_and_exports_the_digest(jobs: dict) -> None:
    push = jobs["push"]
    check = _step(push, "Check what the registry serves")
    assert check["id"] == "pushed"
    assert 'oras manifest fetch "$REGISTRY/$NAME:$VERSION"' in check["run"]
    assert "plugin_release.py check-pushed" in check["run"]
    # The read-back consumes the file that Publish tees: one path, named once by each step.
    published = '"$RUNNER_TEMP/publish.json"'
    assert f'tee {published}' in _step(push, "Publish")["run"]
    assert f"--publish-output {published}" in check["run"]
    login = _step(push, "Log in to GHCR")["run"]
    assert "--password-stdin" in login
    # The seam for the index job: what was pushed, by digest.
    assert push["outputs"] == {
        "name": "${{ needs.route.outputs.name }}",
        "version": "${{ needs.route.outputs.version }}",
        "digest": "${{ steps.pushed.outputs.digest }}",
    }


def test_the_smoke_test_syncs_into_an_empty_home(jobs: dict) -> None:
    smoke = jobs["smoke"]
    assert smoke["env"]["DIGEST"] == "${{ needs.push.outputs.digest }}"
    run = _step(smoke, "Sync the pushed version into an empty project")["run"]
    assert 'scratch="$(mktemp -d "$RUNNER_TEMP/smoke.XXXXXX")"' in run
    for variable in ("HOME", "SLOPVAC_CACHE_DIR", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"):
        assert f'{variable}="$scratch/$1/' in run, variable
    assert '"$bin" plugins add "$NAME" --source "oci://$REGISTRY/$NAME" --version "=$VERSION"' in run
    assert "lock-digest .slopvac/plugins.lock" in run
    assert run.rstrip().endswith('"$bin" plugins sync')


def test_untrusted_values_reach_the_shell_through_env_only(jobs: dict) -> None:
    for job_id, job in jobs.items():
        for step in job["steps"]:
            assert "${{" not in step.get("run", ""), (job_id, step.get("name"))


def test_every_action_is_pinned_by_a_full_sha() -> None:
    uses = re.findall(r"uses:\s*(\S+)(.*)", WORKFLOW.read_text(encoding="utf-8"))
    assert uses
    for action, comment in uses:
        assert re.fullmatch(r"[\w.-]+/[\w.-]+@[0-9a-f]{40}", action), action
        assert re.fullmatch(r"\s*# v\d+\.\d+\.\d+", comment), action


# --- The index jobs: build, sign and push the first-party plugin index.

index = _load("plugin_index")

PUBLISH_ROUTE = {"publish": "true", "kind": "data", "environment": "plugins-signing"}
REPO = {"github.repository": "slopvac/slopvac"}


def _ran(jobs: dict, route: dict, fail: frozenset[str] = frozenset()) -> set[str]:
    return run_jobs(jobs, REPO, {"route": route}, fail=fail)


def test_the_index_jobs_run_after_the_push_of_a_publishing_run(jobs: dict) -> None:
    assert set(INDEX_JOBS) <= _ran(jobs, PUBLISH_ROUTE)
    assert jobs["index-build"]["needs"] == ["route", "push", "smoke"]
    assert jobs["index-sign"]["needs"] == ["route", "index-build"]
    assert jobs["index-push"]["needs"] == ["route", "index-build", "index-sign"]


def test_a_dry_run_skips_the_index_jobs(jobs: dict) -> None:
    ran = _ran(jobs, {**PUBLISH_ROUTE, "publish": "false"})
    assert ran == {"route", "build"}


@pytest.mark.parametrize("failed", ["push", "index-build", "index-sign"])
def test_no_index_is_pushed_after_a_failed_job(jobs: dict, failed: str) -> None:
    assert "index-push" not in _ran(jobs, PUBLISH_ROUTE, frozenset({failed}))


def test_a_failed_smoke_test_keeps_the_index_from_running(jobs: dict) -> None:
    ran = _ran(jobs, PUBLISH_ROUTE, frozenset({"smoke"}))
    assert "smoke" in ran
    assert ran.isdisjoint(INDEX_JOBS)


def test_the_index_push_is_in_one_fixed_group_and_never_cancelled(jobs: dict) -> None:
    assert jobs["index-push"]["concurrency"] == {
        "group": "plugin-index",
        "cancel-in-progress": False,
    }


def test_the_index_push_holds_the_workflow_token_and_nothing_else(jobs: dict) -> None:
    push = jobs["index-push"]
    assert set(re.findall(r"secrets\.(\w+)", _text(push))) == {"GITHUB_TOKEN"}
    assert "environment" not in push
    holders = [s["name"] for s in push["steps"] if "secrets." in _text(s)]
    assert holders == ["Log in to GHCR"]


def test_the_index_build_reads_the_registry_with_a_read_only_token(jobs: dict) -> None:
    build = jobs["index-build"]
    assert set(re.findall(r"secrets\.(\w+)", _text(build))) == {"GITHUB_TOKEN"}
    assert "environment" not in build
    assert build["env"]["DIGEST"] == "${{ needs.push.outputs.digest }}"
    # The first step records the start time that becomes the statement's notBefore.
    assert build["steps"][0]["name"] == "Record the start time"
    fetch = _step(build, "Read the published index and the listed plugin tags")
    assert fetch["env"]["NOT_BEFORE"] == "${{ steps.start.outputs.not-before }}"
    assert fetch["env"]["RUN_NUMBER"] == "${{ github.run_number }}"
    assert "plugin_index.py fetch" in fetch["run"]


def test_only_a_manual_run_with_the_opt_in_starts_from_no_index(jobs: dict) -> None:
    fetch = _step(jobs["index-build"], "Read the published index and the listed plugin tags")
    assert fetch["env"]["FIRST_INDEX"] == "${{ inputs.first_index_publication }}"
    assert 'if [[ "$FIRST_INDEX" == "true" ]]; then\n  args+=(--first-publication)' in fetch["run"]
    assert _text(jobs).count("--first-publication") == 1


def test_the_index_sign_job_rebuilds_and_compares_before_it_signs(jobs: dict) -> None:
    job = jobs["index-sign"]
    assert job["environment"] == "plugins-signing"
    assert "GITHUB_TOKEN" not in _text(job)
    names = _names(job)
    order = [
        "Require the tag to still point at the built commit",
        "Download the built index",
        "Rebuild the index",
        "Require the same index as the build",
        "Sign the index statement",
        "Upload the signature",
    ]
    assert [names.index(n) for n in order] == sorted(names.index(n) for n in order)
    compare = _step(job, "Require the same index as the build")["run"]
    assert compare.count("cmp -- ") == 2
    assert "plugin-index.json" in compare and "statement.json" in compare
    sign = _step(job, "Sign the index statement")["run"]
    assert "plugin_release.py sign-statement" in sign and "--name plugin-index" in sign
    build = _step(jobs["index-build"], "Build the index")["run"]
    rebuild = _step(job, "Rebuild the index")["run"]
    assert "plugin_index.py build --snapshot" in build and "plugin_index.py build --snapshot" in rebuild


def test_the_index_push_checks_the_registry_before_any_write(jobs: dict) -> None:
    push = jobs["index-push"]
    names = _names(push)
    order = [
        "Verify the signature against the committed plugins key",
        "Require the tag to still point at the built commit",
        "Require the registry that the build read",
        "Push the index under its version",
        "Check what the registry serves",
        "Move latest to the pushed index",
    ]
    assert [names.index(n) for n in order] == sorted(names.index(n) for n in order)
    check = _step(push, "Require the registry that the build read")
    assert check["id"] == "current"
    assert "plugin_index.py check-current" in check["run"]
    assert '>> "$GITHUB_OUTPUT"' in check["run"]
    # The push and the move of latest are the only writes, and both follow the check.
    writers = [
        s["name"] for s in push["steps"] if re.search(r"oras -- (push|tag) ", s.get("run", ""))
    ]
    assert writers == [
        "Push the index under its version",
        "Move latest to the pushed index",
    ]
    pushed = _step(push, "Push the index under its version")
    assert pushed["if"] == "${{ steps.current.outputs.tagged == 'false' }}"
    assert 'oras -- push "$INDEX:$VERSION"' in pushed["run"] and "latest" not in pushed["run"]
    move = _step(push, "Move latest to the pushed index")
    assert move["env"] == {"DIGEST": "${{ steps.pushed.outputs.digest }}"}
    assert 'oras -- tag "$INDEX@$DIGEST" latest' in move["run"]
    assert '--digest "$DIGEST"' in move["run"]
    holders = [s["name"] for s in push["steps"] if "latest" in _text(s)]
    assert holders == ["Move latest to the pushed index"]


ORAS_HELPER = 'python3 "$GITHUB_WORKSPACE/scripts/plugin_index.py" oras'


def test_every_oras_call_of_the_index_jobs_goes_through_the_escaping_helper(
    jobs: dict,
) -> None:
    # The helper relays what oras prints through workflow_escape (tests/test_plugin_index.py).
    calls = 0
    for name in INDEX_JOBS:
        for step in jobs[name]["steps"]:
            run = step.get("run", "")
            calls += run.count(ORAS_HELPER)
            rest = run.replace(ORAS_HELPER, "").replace("scripts/install_oras.sh", "")
            assert re.search(r"\boras\b", rest) is None, (name, step.get("name"))
    # Two logins, the push, the tag and two manifest fetches.
    assert calls == 6


def test_the_index_jobs_name_the_contract_artifact(jobs: dict) -> None:
    env = jobs["index-push"]["env"]
    assert env["INDEX"] == index.INDEX_REPOSITORY == "ghcr.io/slopvac/plugin-index"
    assert env["ARTIFACT_TYPE"] == index.ARTIFACT_TYPE_INDEX
    assert env["MEDIA_INDEX"] == index.MEDIA_PLUGIN_INDEX
    assert env["MEDIA_STATEMENT"] == index.MEDIA_STATEMENT == helper.MEDIA_STATEMENT
    assert env["MEDIA_SIGNATURE"] == index.MEDIA_MINISIG == helper.MEDIA_MINISIG
    assert index.PUBKEY == helper.PUBKEY


# --- The route and mode steps, run with bash against a fixture checkout.


def _checkout(tmp_path: Path) -> Path:
    (tmp_path / "scripts").mkdir()
    for script in ("release_provenance.py", "workflow_escape.py"):
        shutil.copy(SCRIPTS / script, tmp_path / "scripts")
    return tmp_path


def _plugin(root: Path, name: str, plugin_id: str, version: str, kind: str = "data") -> None:
    directory = root / "plugins" / name
    directory.mkdir(parents=True)
    (directory / "slopvac-plugin.toml").write_text(
        f'schema_version = 3\nid = "{plugin_id}"\nversion = "{version}"\n'
        f'slopvac_api = 1\nkind = "{kind}"\n',
        encoding="utf-8",
    )


def _run_step(root: Path, script: str, env: dict[str, str]) -> subprocess.CompletedProcess:
    output = root / "out"
    output.write_text("", encoding="utf-8")
    return subprocess.run(
        ["bash", "-c", script],
        cwd=root,
        env={
            **env,
            "GITHUB_OUTPUT": str(output),
            # The runner's python3 is newer; use the interpreter running the tests.
            "PATH": f"{Path(sys.executable).parent}:/usr/bin:/bin",
        },
        capture_output=True,
        text=True,
        check=False,
    )


def _route(tmp_path: Path, jobs: dict, tag: str) -> subprocess.CompletedProcess:
    script = _step(jobs["route"], "Resolve the plugin")["run"]
    return _run_step(tmp_path, script, {"TAG": tag})


def test_a_tag_that_names_the_manifest_routes_to_the_data_environment(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    _plugin(root, "terms", "terms", "1.2.0")
    done = _route(root, jobs, "plugin-terms-v1.2.0")
    assert done.returncode == 0, done.stderr
    assert (root / "out").read_text(encoding="utf-8") == (
        "name=terms\nversion=1.2.0\nkind=data\nenvironment=plugins-signing\nslopvac_api=1\n"
    )


def test_a_code_plugin_routes_to_the_code_environment(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    _plugin(root, "fmt", "fmt", "0.3.1", kind="code")
    done = _route(root, jobs, "plugin-fmt-v0.3.1")
    assert done.returncode == 0, done.stderr
    assert "environment=plugins-signing-code\n" in (root / "out").read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("name", "plugin_id", "version", "tag", "message"),
    [
        ("terms", "terms", "1.2.0", "plugin-terms-v1.3.0", "names 1.3.0, but plugins/terms/slopvac-plugin.toml has '1.2.0'"),
        ("terms", "terms", "1.2.0", "plugin-rules-v1.2.0", "plugins/rules/ is not a directory"),
        ("terms", "words", "1.2.0", "plugin-terms-v1.2.0", "id 'words' does not match the tag name 'terms'"),
        ("terms", "terms", "1.2.0", "plugin-terms-v1.2", "not a plugin tag"),
        ("terms", "terms", "1.2.0", "slopvac-plugin-v1.2.0", "not a plugin tag"),
    ],
)
def test_route_refuses_a_tag_the_checkout_does_not_match(
    tmp_path: Path, jobs: dict, name: str, plugin_id: str, version: str, tag: str, message: str
) -> None:
    root = _checkout(tmp_path)
    _plugin(root, name, plugin_id, version)
    done = _route(root, jobs, tag)
    assert done.returncode == 1
    assert message in done.stderr
    assert (root / "out").read_text(encoding="utf-8") == ""


# A tag input that tries to write a workflow command into the log.
FORGED = "plugin-a-v1.0.0\n::error::forged\n::add-mask::x"


def _log_commands(text: str) -> list[str]:
    return [line for line in text.splitlines() if line.lstrip().startswith(("::", "##["))]


def test_route_escapes_a_rejected_tag_in_its_message(tmp_path: Path, jobs: dict) -> None:
    root = _checkout(tmp_path)
    done = _route(root, jobs, FORGED)
    assert done.returncode == 1
    assert _log_commands(done.stderr) == []
    assert "plugin-a-v1.0.0%0A%3A%3Aerror%3A%3Aforged" in done.stderr
    assert (root / "out").read_text(encoding="utf-8") == ""


def test_release_provenance_escapes_every_error_it_prints(capsys) -> None:
    assert prov.main(["route-tag", FORGED]) == 1
    err = capsys.readouterr().err
    assert _log_commands(err) == []
    assert err.count("\n") == 1 and "%0A%3A%3Aerror%3A%3Aforged" in err

@pytest.mark.parametrize(
    ("env", "publish"),
    [
        ({"EVENT": "push", "DRY_RUN": "", "INPUT_TAG": "", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "true"),
        ({"EVENT": "workflow_dispatch", "DRY_RUN": "true", "INPUT_TAG": "plugin-a-v1.0.0", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "false"),
        ({"EVENT": "workflow_dispatch", "DRY_RUN": "false", "INPUT_TAG": "plugin-a-v1.0.0", "REF_TYPE": "tag", "REF_NAME": "plugin-a-v1.0.0"}, "true"),
    ],
)
def test_the_mode_step_publishes_only_on_the_tag(tmp_path: Path, jobs: dict, env: dict, publish: str) -> None:
    done = _run_step(tmp_path, _step(jobs["route"], "Decide whether this run may publish")["run"], env)
    assert done.returncode == 0, done.stderr
    assert (tmp_path / "out").read_text(encoding="utf-8") == f"publish={publish}\n"


REFUSAL = (
    "start this workflow on the tag that the tag input names:\n"
    "gh workflow run plugin-release.yml --ref <tag> -f tag=<tag>\n"
)


@pytest.mark.parametrize("dry_run", ["true", "false"])
@pytest.mark.parametrize(
    ("ref_type", "ref_name", "tag"),
    [
        ("branch", "main", "plugin-a-v1.0.0"),
        # A branch named like the tag: the run's commit is the branch's, not the tag's.
        ("branch", "plugin-a-v1.0.0", "plugin-a-v1.0.0"),
        ("tag", "plugin-a-v1.0.0", "plugin-b-v1.0.0"),
        ("branch", FORGED, FORGED),
        ("tag", "plugin-a-v1.0.0", FORGED),
    ],
)
def test_a_dispatch_off_the_tag_is_refused_with_a_fixed_message(
    tmp_path: Path, jobs: dict, dry_run: str, ref_type: str, ref_name: str, tag: str
) -> None:
    env = {"EVENT": "workflow_dispatch", "DRY_RUN": dry_run, "INPUT_TAG": tag, "REF_TYPE": ref_type, "REF_NAME": ref_name}
    done = _run_step(tmp_path, _step(jobs["route"], "Decide whether this run may publish")["run"], env)
    assert done.returncode == 1
    # The message is fixed text, so the input cannot write a workflow command to the log.
    assert done.stderr == REFUSAL
    assert (tmp_path / "out").read_text(encoding="utf-8") == ""


# --- scripts/plugin_release.py


def _release(tag: str, draft: bool = False, pre: bool = False) -> dict:
    return {"tag_name": tag, "draft": draft, "prerelease": pre}


def test_newest_release_takes_the_highest_published_v3() -> None:
    releases = [
        _release("v3.1.0"),
        _release("v3.10.0"),
        _release("v3.11.0", draft=True),
        _release("v3.12.0", pre=True),
        _release("v4.0.0"),
        _release("v2.9.0"),
        _release("rc/v3.13.0-rc.1"),
        _release("slopvac-plugin-v9.0.0"),
    ]
    assert helper.newest_release(releases) == "v3.10.0"


def test_newest_release_reads_every_page() -> None:
    first_page = [_release(f"v2.{n}.0") for n in range(100)]
    second_page = [_release("v3.4.0"), _release("v3.2.0")]
    assert helper.newest_release([first_page, second_page]) == "v3.4.0"
    # The old lookup read only the first page and found no v3 release.
    assert helper.newest_release([first_page]) is None


def test_newest_release_is_none_before_the_first_v3() -> None:
    assert helper.newest_release([_release("v2.9.0"), _release("rc/v3.0.0-rc.1", pre=True)]) is None
    assert helper.newest_release([]) is None
    with pytest.raises(TypeError):
        helper.newest_release({"tag_name": "v3.0.0"})


def test_newest_release_prints_an_empty_tag_when_there_is_none(tmp_path: Path, capsys) -> None:
    releases = tmp_path / "releases.json"
    releases.write_text("[]", encoding="utf-8")
    assert helper.main(["newest-release", str(releases)]) == 0
    assert capsys.readouterr().out == "tag=\n"


@pytest.mark.parametrize(("api", "supported"), [(1, [1]), (1, [1, 2]), (2, [2])])
def test_api_ceiling_accepts_an_api_the_binary_implements(api: int, supported: list) -> None:
    assert helper.api_ceiling({"slopvac_api": api}, {"slopvac_api": supported}) == max(supported)


def test_api_ceiling_refuses_a_manifest_api_that_is_no_integer() -> None:
    with pytest.raises(TypeError, match="is not an integer"):
        helper.api_ceiling({"slopvac_api": "1"}, {"slopvac_api": [1]})


@pytest.mark.parametrize(
    ("manifest", "doc", "message"),
    [
        ({"slopvac_api": 2}, {"slopvac_api": [1]}, "needs slopvac_api 2, but the binary implements at most 1"),
        ({"slopvac_api": 1}, {"slopvac_api": []}, "lists no slopvac_api values"),
        ({"slopvac_api": 1}, {}, "lists no slopvac_api values"),
        ({"slopvac_api": 1}, {"slopvac_api": [True]}, "lists no slopvac_api values"),
    ],
)
def test_api_ceiling_refuses_a_plugin_above_the_binary(manifest: dict, doc: dict, message: str) -> None:
    with pytest.raises(ValueError, match=re.escape(message)):
        helper.api_ceiling(manifest, doc)


DEST = "oci://ghcr.io/slopvac/plugins/terms"


def _digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def _layout(tmp_path: Path) -> tuple[Path, Path, bytes]:
    """A layout as plugins build writes it, its signature and the manifest publish would push."""
    layout = tmp_path / "layout"
    blobs = layout / "blobs" / "sha256"
    blobs.mkdir(parents=True)
    config = b"{}"
    layer = b"layer bytes"
    built = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.slopvac.plugin.data.v1",
        "config": {"mediaType": "application/vnd.oci.empty.v1+json", "digest": _digest(config), "size": 2},
        "layers": [
            {"mediaType": "application/vnd.slopvac.plugin.layer.v1.tar+gzip", "digest": _digest(layer), "size": len(layer)}
        ],
        "annotations": {"dev.slopvac.id": "terms", "dev.slopvac.version": "1.2.0"},
    }
    manifest = json.dumps(built).encode()
    (blobs / _digest(manifest).removeprefix("sha256:")).write_bytes(manifest)
    (layout / "index.json").write_text(
        json.dumps({"schemaVersion": 2, "manifests": [{"digest": _digest(manifest), "size": len(manifest)}]}),
        encoding="utf-8",
    )
    statement = b'{"id":"terms"}'
    (layout / "statement.json").write_bytes(statement)
    signature = tmp_path / "statement.json.minisig"
    signature.write_bytes(b"untrusted comment: x\nsig\n")
    pushed = dict(built)
    pushed["layers"] = [
        *built["layers"],
        {"mediaType": helper.MEDIA_STATEMENT, "digest": _digest(statement), "size": len(statement)},
        {"mediaType": helper.MEDIA_MINISIG, "digest": _digest(signature.read_bytes()), "size": len(signature.read_bytes())},
    ]
    return layout, signature, json.dumps(pushed, separators=(",", ":")).encode()


def _doc(digest: object = ..., *, dest: str = DEST, version: str = "1.2.0", outcome: str = "published") -> str:
    result: dict[str, object] = {"id": "terms", "version": version, "destination": dest, "outcome": outcome}
    if digest is not ...:
        result["digest"] = digest
    return json.dumps({"schema_version": 3, "command": "publish", "result": result, "notices": []})


@pytest.mark.parametrize("outcome", ["published", "unchanged"])
def test_check_pushed_reads_the_digest_of_the_json_document(tmp_path: Path, outcome: str) -> None:
    layout, signature, served = _layout(tmp_path)
    output = _doc(_digest(served), outcome=outcome)
    assert helper.check_pushed(layout, signature, output, served, DEST, "1.2.0") == _digest(served)


def test_check_pushed_refuses_message_text_alone(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    output = f"published {DEST}:1.2.0 as {_digest(served)}\n"
    with pytest.raises(ValueError, match="did not print a JSON document"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_a_tag_that_names_another_digest(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    with pytest.raises(ValueError, match="but plugins publish reported"):
        helper.check_pushed(layout, signature, _doc(f"sha256:{'0' * 64}"), served, DEST, "1.2.0")


@pytest.mark.parametrize(
    ("output", "message"),
    [
        ("", "did not print a JSON document"),
        ("[]", "no result object"),
        (json.dumps({"command": "publish", "error": {"code": "x"}}), "no result object"),
        (_doc(), "missing or malformed digest"),
        (_doc(None), "missing or malformed digest"),
        (_doc(7), "missing or malformed digest"),
        (_doc("sha256:abc"), "missing or malformed digest"),
        (_doc(f"sha256:{'0' * 64}", version="1.2.1"), "not oci://"),
        (_doc(f"sha256:{'0' * 64}", dest="oci://ghcr.io/slopvac/plugins/other"), "not oci://"),
    ],
)
def test_check_pushed_refuses_a_document_without_a_usable_digest(tmp_path: Path, output: str, message: str) -> None:
    layout, signature, served = _layout(tmp_path)
    with pytest.raises(ValueError, match=message):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_other_layers(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    signature.write_bytes(b"another signature\n")
    output = _doc(_digest(served))
    with pytest.raises(ValueError, match="not the build's layers"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_check_pushed_refuses_another_artifact_type(tmp_path: Path) -> None:
    layout, signature, served = _layout(tmp_path)
    changed = json.loads(served)
    changed["artifactType"] = "application/vnd.slopvac.plugin.code.v1"
    served = json.dumps(changed).encode()
    output = _doc(_digest(served))
    with pytest.raises(ValueError, match="another artifactType"):
        helper.check_pushed(layout, signature, output, served, DEST, "1.2.0")


def test_lock_digest_reads_the_one_entry_for_the_plugin() -> None:
    lock = {"schema_version": 1, "plugins": [{"id": "terms", "digest": "sha256:abc"}, {"id": "x", "digest": "d"}]}
    assert helper.lock_digest(lock, "terms") == "sha256:abc"
    with pytest.raises(ValueError, match="0 entries for fmt"):
        helper.lock_digest(lock, "fmt")
    with pytest.raises(TypeError, match="no plugins list"):
        helper.lock_digest({}, "terms")


def test_signing_refuses_an_environment_without_the_key(tmp_path: Path) -> None:
    statement = tmp_path / "statement.json"
    statement.write_text("{}", encoding="utf-8")
    with pytest.raises(helper.SigningError, match="MINISIGN_PLUGINS_SECRET_KEY is not set"):
        helper.sign_statement(statement, tmp_path / "sig", "terms", "1.2.0", {"MINISIGN_PLUGINS_SECRET_KEY": " \n"})
    assert not (tmp_path / "sig").exists()


NEEDS_MINISIGN = pytest.mark.skipif(shutil.which("minisign") is None, reason="needs minisign")


@NEEDS_MINISIGN
def test_signing_makes_a_prehashed_signature_the_public_key_verifies(tmp_path: Path, monkeypatch) -> None:
    monkeypatch.delenv("MINISIGN", raising=False)
    pub, sec = tmp_path / "test.pub", tmp_path / "test.key"
    subprocess.run(
        ["minisign", "-G", "-W", "-p", str(pub), "-s", str(sec)],
        stdin=subprocess.DEVNULL, capture_output=True, check=True,
    )
    statement = tmp_path / "statement.json"
    statement.write_text('{"id":"terms"}', encoding="utf-8")
    out = tmp_path / "statement.json.minisig"
    env = {"MINISIGN_PLUGINS_SECRET_KEY": sec.read_text(encoding="utf-8"), "RUNNER_TEMP": str(tmp_path)}
    helper.sign_statement(statement, out, "terms", "1.2.0", env, pubkey=pub)
    lines = out.read_text(encoding="utf-8").splitlines()
    # ED is the prehashed algorithm; a legacy (Ed) signature is refused by sync.
    assert base64.b64decode(lines[1])[:2] == b"ED"
    assert lines[2] == "trusted comment: slopvac-plugin id:terms version:1.2.0"
    # The key file is gone; only the keypair and the outputs stay.
    assert sorted(p.name for p in tmp_path.iterdir()) == sorted(
        ["test.pub", "test.key", "statement.json", "statement.json.minisig"]
    )
    statement.write_text('{"id":"other"}', encoding="utf-8")
    failed = subprocess.run(
        ["minisign", "-V", "-q", "-p", str(pub), "-m", str(statement), "-x", str(out)],
        capture_output=True, check=False,
    )
    assert failed.returncode != 0
    assert os.environ.get("MINISIGN_PLUGINS_SECRET_KEY") is None
