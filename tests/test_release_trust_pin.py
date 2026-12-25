"""The release PR trust-pin refresh of release-please.yml and scripts/ci/release_trust_pin.py.

A release PR that edits `plugins/terms` needs `.slopvac/ci-trust.txt` and
`.slopvac/plugins.lock` regenerated on its branch. These tests read the parsed workflow, run
its job graph through `tests.workflow_expr`, and drive the script's functions with a recorded
fake of the GitHub API, so no network or build runs.
"""

from __future__ import annotations

import argparse
import base64
import importlib.util
import sys
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import evaluate, run_jobs

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "release-please.yml"
SCRIPT = ROOT / "scripts" / "ci" / "release_trust_pin.py"
_spec = importlib.util.spec_from_file_location("release_trust_pin", SCRIPT)
assert _spec and _spec.loader
pin = importlib.util.module_from_spec(_spec)
sys.modules["release_trust_pin"] = pin
_spec.loader.exec_module(pin)

REPO = "slopvac/slopvac"
BOT = "sjorsr-release-bot[bot]"
ROOT_BRANCH = "release-please--branches--main--components--rc"
TERMS_BRANCH = "release-please--branches--main--components--plugin-terms"
ROOT_SHA = "1" * 40
TERMS_SHA = "2" * 40
MOVED_SHA = "3" * 40
TREE = "sha256:" + "ab" * 32
OLD_TREE = "sha256:" + "cd" * 32
BUILD, PUBLISH, SELECT = "trust-pin-build", "trust-pin-publish", "trust-pin-select"
MINT = "actions/create-github-app-token@"
CHECKOUT = "actions/checkout@"


def jobs() -> dict:
    return yaml.safe_load(WORKFLOW.read_text())["jobs"]


def mentions(node: object, needle: str) -> bool:
    if isinstance(node, str):
        return needle in node
    if isinstance(node, dict):
        return any(mentions(k, needle) or mentions(v, needle) for k, v in node.items())
    if isinstance(node, list):
        return any(mentions(item, needle) for item in node)
    return False


def step(job: dict, name: str) -> dict:
    return next(s for s in job["steps"] if name in (s.get("id"), s.get("name")))


def pr(number: int, branch: str, sha: str, *, login: str = BOT, repo: str = REPO) -> dict:
    return {
        "number": number, "state": "open", "user": {"login": login}, "base": {"ref": "main"},
        "head": {"ref": branch, "sha": sha, "repo": {"full_name": repo}},
    }


def lock(tree: str) -> bytes:
    return (
        'schema_version = 3\n\n[[plugins]]\nid = "terms"\nkind = "data"\nversion = "0.1.0"\n'
        f'slopvac_api = 1\nsource = "plugins/terms"\ndigest = "{tree}"\n'
    ).encode()


def pin_file(tree: str) -> bytes:
    return (pin.terms_trust.trust_hash(tree) + "\n").encode()


class FakeApi:
    """The GitHub API calls of the script, answered from fixed data, with every call kept."""

    def __init__(self, prs: list[dict], files: dict[int, list[str]], *, heads=None,
                 contents=None, graphql=None):
        self.prs = prs
        self.files = files
        self.heads = heads or {}
        self.contents = contents or {}
        self.graphql = graphql
        self.mutations: list[dict] = []

    def __call__(self, path: str, *, paginate: bool = False, body: dict | None = None):
        if path == "graphql":
            assert body is not None
            self.mutations.append(body["variables"]["input"])
            return self.graphql or {"data": {"createCommitOnBranch": {"commit": {"oid": "f" * 40}}}}
        if path.startswith(f"repos/{REPO}/pulls?"):
            return self.prs
        if "/files?" in path:
            number = int(path.split("/pulls/")[1].split("/")[0])
            return [{"filename": name} for name in self.files[number]]
        if "/git/ref/heads/" in path:
            return {"object": {"sha": self.heads[path.split("/git/ref/heads/")[1]]}}
        if "/contents/" in path:
            name = path.split("/contents/")[1].split("?")[0]
            return {"content": base64.b64encode(self.contents[name]).decode()}
        number = int(path.rsplit("/", 1)[1])
        return next(p for p in self.prs if p["number"] == number)


ROOT_FILES = [".release-please-manifest.json", "CHANGELOG.md", "Cargo.toml", "Cargo.lock"]
TERMS_FILES = [".release-please-manifest.json", "plugins/terms/CHANGELOG.md"]


def release_prs() -> FakeApi:
    """The root PR first and the terms PR second, as the live list of #1742 and #1736 reads."""
    return FakeApi(
        [pr(1742, ROOT_BRANCH, ROOT_SHA), pr(1736, TERMS_BRANCH, TERMS_SHA)],
        {1742: ROOT_FILES, 1736: TERMS_FILES},
        heads={TERMS_BRANCH: TERMS_SHA},
        contents={pin.PIN: pin_file(OLD_TREE), pin.LOCK: lock(OLD_TREE)},
    )


@pytest.fixture
def artifact(tmp_path: Path) -> Path:
    (tmp_path / "ci-trust.txt").write_bytes(pin_file(TREE))
    (tmp_path / "plugins.lock").write_bytes(lock(TREE))
    return tmp_path


def args(directory: Path, *, number: int = 1736, sha: str = TERMS_SHA) -> argparse.Namespace:
    return argparse.Namespace(
        repo=REPO, bot=BOT, number=number, branch=TERMS_BRANCH, sha=sha, dir=str(directory))


# Selection.


def test_the_terms_pr_is_selected_when_the_root_pr_comes_first():
    assert pin.select(REPO, BOT, release_prs()) == [
        {"number": 1736, "branch": TERMS_BRANCH, "sha": TERMS_SHA}]


@pytest.mark.parametrize(
    "other",
    [
        pr(9, TERMS_BRANCH, TERMS_SHA, login="someone"),
        pr(9, TERMS_BRANCH, TERMS_SHA, repo="fork/slopvac"),
        pr(9, "feature/terms", TERMS_SHA),
        {**pr(9, TERMS_BRANCH, TERMS_SHA), "base": {"ref": "other"}},
        pr(9, TERMS_BRANCH, "not-a-sha"),
    ],
    ids=["other-author", "fork-head", "other-branch", "other-base", "bad-sha"],
)
def test_a_pr_that_is_not_an_app_release_pr_is_never_selected(other):
    api = FakeApi([other], {9: TERMS_FILES})
    assert pin.select(REPO, BOT, api) == []


def test_no_job_reads_the_pr_outputs_of_the_release_please_action():
    assert not mentions(jobs(), "steps.release.outputs")


@pytest.mark.parametrize(
    ("prs", "expected"),
    [
        ("[]", {"release-please", SELECT}),
        ('[{"number": 1736}]', {"release-please", SELECT, BUILD, PUBLISH}),
    ],
    ids=["no-eligible-pr", "eligible-pr"],
)
def test_a_run_whose_release_please_step_opened_no_pr_still_refreshes_an_open_pr(prs, expected):
    # A dispatch that changes no release notes gives release-please no PR output at all.
    outputs = {"release-please": {"app-slug": "sjorsr-release-bot"}, SELECT: {"prs": prs}}
    assert run_jobs(jobs(), {}, outputs) == expected


def test_a_failed_build_of_one_pr_leaves_the_publish_legs_to_run():
    outputs = {"release-please": {}, SELECT: {"prs": '[{"number": 1736}]'}}
    assert PUBLISH in run_jobs(jobs(), {}, outputs, fail=frozenset({BUILD}))


def test_a_cancelled_run_publishes_nothing():
    context = {f"needs.{SELECT}.result": "success", f"needs.{SELECT}.outputs.prs": "[{}]"}
    assert not evaluate(jobs()[PUBLISH]["if"], context, status="cancelled")


def test_the_build_and_publish_matrices_are_the_selection():
    selected = f"${{{{ fromJSON(needs.{SELECT}.outputs.prs) }}}}"
    assert jobs()[BUILD]["strategy"]["matrix"] == {"pr": selected}
    assert jobs()[PUBLISH]["strategy"]["matrix"] == {"pr": selected}
    assert jobs()[SELECT]["outputs"]["prs"] == "${{ steps.select.outputs.prs }}"


# Isolation of the build.


def test_the_build_job_holds_no_environment_secret_or_write_token():
    build = jobs()[BUILD]
    assert "environment" not in build
    assert build["permissions"] == {"contents": "read"}
    for needle in ("secrets.", "github.token", "GITHUB_TOKEN", "outputs.token", MINT):
        assert not mentions(build, needle), needle


def test_the_build_job_checks_out_the_selected_sha_without_credentials():
    checkout = jobs()[BUILD]["steps"][0]
    assert checkout["uses"].startswith(CHECKOUT)
    assert checkout["with"] == {"ref": "${{ matrix.pr.sha }}", "persist-credentials": False}


def test_the_publish_job_runs_only_the_workflow_commit_and_no_build():
    publish = jobs()[PUBLISH]
    checkouts = [s for s in publish["steps"] if str(s.get("uses", "")).startswith(CHECKOUT)]
    assert [s["with"] for s in checkouts] == [{"persist-credentials": False}]
    runs = [s["run"] for s in publish["steps"] if "run" in s]
    assert runs and all(r.lstrip().startswith("python3 scripts/ci/release_trust_pin.py") for r in runs)


def test_the_publish_job_verifies_before_it_mints_and_writes_only_contents():
    steps = jobs()[PUBLISH]["steps"]
    names = [s.get("name") for s in steps]
    assert names.index("Validate the files and the live PR") < names.index("Mint release-app token")
    mint = step(jobs()[PUBLISH], "app-token")
    assert {k: v for k, v in mint["with"].items() if k.startswith("permission-")} == {
        "permission-contents": "write"}
    commit = step(jobs()[PUBLISH], "Commit the pin when it changed")
    assert commit["env"]["SHA"] == "${{ matrix.pr.sha }}"
    assert commit["env"]["GH_TOKEN"] == "${{ steps.app-token.outputs.token }}"


# Publication.


def test_the_terms_branch_gets_both_files_at_the_selected_head(artifact):
    api = release_prs()
    assert pin.verify(args(artifact), api).startswith("PR #1736")
    assert pin.publish(args(artifact), api).startswith("committed")
    [mutation] = api.mutations
    assert mutation["branch"] == {"repositoryNameWithOwner": REPO, "branchName": TERMS_BRANCH}
    assert mutation["expectedHeadOid"] == TERMS_SHA
    added = {a["path"]: base64.b64decode(a["contents"]) for a in mutation["fileChanges"]["additions"]}
    assert added == {pin.PIN: pin_file(TREE), pin.LOCK: lock(TREE)}
    assert set(mutation["fileChanges"]) == {"additions"}


def test_a_current_pin_makes_no_commit(artifact):
    api = release_prs()
    api.contents = {pin.PIN: pin_file(TREE), pin.LOCK: lock(TREE)}
    assert pin.publish(args(artifact), api) == "current"
    assert api.mutations == []


def test_a_pr_advanced_after_selection_fails_the_verify_step(artifact):
    api = release_prs()
    api.prs[1]["head"]["sha"] = MOVED_SHA
    with pytest.raises(SystemExit, match="moved"):
        pin.verify(args(artifact), api)


def test_a_branch_advanced_after_the_verify_step_publishes_nothing(artifact):
    api = release_prs()
    api.heads[TERMS_BRANCH] = MOVED_SHA
    with pytest.raises(SystemExit, match="moved"):
        pin.publish(args(artifact), api)
    assert api.mutations == []


def test_a_commit_github_refuses_fails_the_job(artifact):
    api = release_prs()
    api.graphql = {"errors": [{"message": "Expected branch to point to ..."}], "data": None}
    with pytest.raises(SystemExit, match="refused"):
        pin.publish(args(artifact), api)


def test_a_failed_refresh_is_repaired_by_the_next_run(artifact):
    first = release_prs()
    first.graphql = {"errors": [{"message": "transient"}]}
    with pytest.raises(SystemExit):
        pin.publish(args(artifact), first)
    later = release_prs()  # the same open PR, still at its stale pin, on a later dispatch
    [selected] = pin.select(REPO, BOT, later)
    again = args(artifact, number=selected["number"], sha=selected["sha"])
    assert pin.publish(again, later).startswith("committed")


# Validation of the artifact.


@pytest.mark.parametrize(
    "damage",
    ["extra-file", "missing-file", "symlink", "mismatched-pin", "two-plugins", "other-source"],
)
def test_a_damaged_artifact_publishes_nothing(artifact, damage):
    if damage == "extra-file":
        (artifact / "Cargo.toml").write_text("")
    elif damage == "missing-file":
        (artifact / "plugins.lock").unlink()
    elif damage == "symlink":
        (artifact / "plugins.lock").unlink()
        (artifact / "plugins.lock").symlink_to(artifact / "ci-trust.txt")
    elif damage == "mismatched-pin":
        (artifact / "ci-trust.txt").write_bytes(pin_file(OLD_TREE))
    elif damage == "two-plugins":
        text = lock(TREE).decode()
        (artifact / "plugins.lock").write_text(text + text.split("\n\n", 1)[1])
    else:
        (artifact / "plugins.lock").write_bytes(lock(TREE).replace(b"plugins/terms", b"x"))
    api = release_prs()
    with pytest.raises(SystemExit):
        pin.publish(args(artifact), api)
    assert api.mutations == []
