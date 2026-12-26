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
# The portable pin of `terms` at `plugins/terms`, written out rather than derived, so a drift of the
# script and the binary from the formula on both sides still fails.
PORTABLE = "sha256:47885372da813087c48609ec5bd04d950d7540cf6abe2d14e7e648efdcca69e1"
BUILD, PUBLISH, SELECT = "trust-pin-build", "trust-pin-publish", "trust-pin-select"
MINT = "actions/create-github-app-token@"
CHECKOUT = "actions/checkout@"
RECORD = "Record the head as current"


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


def lock(tree: str | None = None, version: str = "0.1.1") -> bytes:
    """The lock of `terms`: by its path alone, or with the content digest `tree` of an older lock."""
    digest = f'digest = "{tree}"\n' if tree else ""
    return (
        f'schema_version = 3\n\n[[plugins]]\nid = "terms"\nkind = "data"\nversion = "{version}"\n'
        f'slopvac_api = 1\nsource = "plugins/terms"\n{digest}'
    ).encode()


def pin_file(tree: str | None = None) -> bytes:
    """The portable pin, or the pin an older release derived from the content digest `tree`."""
    return ((pin.terms_trust.trust_hash(tree) if tree else PORTABLE) + "\n").encode()


class FakeApi:
    """The GitHub API calls of the script, answered from fixed data, with every call kept.

    A path in `contents` that is absent answers like `gh_api` does on a 404: None when the
    caller passed `missing_ok`, else an exit. A path in `failures` exits on any call.
    """

    def __init__(self, prs: list[dict], files: dict[int, list[str]], *, heads=None,
                 contents=None, graphql=None, runs=None, run_jobs=None, failures=()):
        self.prs = prs
        self.files = files
        self.heads = heads or {}
        self.contents = contents or {}
        self.graphql = graphql
        self.runs = runs or []
        self.run_jobs = run_jobs or {}
        self.failures = set(failures)
        self.mutations: list[dict] = []

    def __call__(self, path: str, *, paginate: bool = False, body: dict | None = None,
                 missing_ok: bool = False):
        if path == "graphql":
            assert body is not None
            self.mutations.append(body["variables"]["input"])
            return self.graphql or {"data": {"createCommitOnBranch": {"commit": {"oid": "f" * 40}}}}
        if path.startswith(f"repos/{REPO}/pulls?"):
            return self.prs
        if "/files?" in path:
            number = int(path.split("/pulls/")[1].split("/")[0])
            return [{"filename": name} for name in self.files[number]]
        if "/actions/workflows/release-please.yml/runs?" in path:
            return {"workflow_runs": self.runs}
        if "/actions/runs/" in path:
            return {"jobs": self.run_jobs[int(path.split("/actions/runs/")[1].split("/")[0])]}
        if "/git/ref/heads/" in path:
            return {"object": {"sha": self.heads[path.split("/git/ref/heads/")[1]]}}
        if "/contents/" in path:
            name = path.split("/contents/")[1].split("?")[0]
            if name in self.failures:
                raise SystemExit(f"gh api {path} failed: HTTP 502")
            if name not in self.contents:
                if missing_ok:
                    return None
                raise SystemExit(f"gh api {path} failed: HTTP 404")
            return {"type": "file", "encoding": "base64",
                    "content": base64.b64encode(self.contents[name]).decode()}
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
        contents={pin.PIN: pin_file(OLD_TREE), pin.LOCK: lock(OLD_TREE, "0.1.0")},
    )


@pytest.fixture
def artifact(tmp_path: Path) -> Path:
    (tmp_path / "ci-trust.txt").write_bytes(pin_file())
    (tmp_path / "plugins.lock").write_bytes(lock())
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
    runs = [s["run"] for s in publish["steps"] if "run" in s and s["name"] != RECORD]
    assert len(runs) == 2 and all(
        "uv run --locked --script scripts/ci/release_trust_pin.py " in r for r in runs)
    record = step(publish, RECORD)
    assert record["if"] == "steps.publish.outputs.outcome == 'current'"
    assert record["run"] == 'echo "${SHA} carries the current trust pin"'
    assert step(publish, "publish")["name"] == "Commit the pin when it changed"
    uv = step(publish, "Install uv")
    assert uv["with"] == {"version": "0.14.0", "enable-cache": False}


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
    assert added == {".slopvac/ci-trust.txt": pin_file(), ".slopvac/plugins.lock": lock()}
    assert set(mutation["fileChanges"]) == {"additions"}


def test_a_current_pin_makes_no_commit(artifact):
    api = release_prs()
    api.contents = {pin.PIN: pin_file(), pin.LOCK: lock()}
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
        text = lock().decode()
        (artifact / "plugins.lock").write_text(text + text.split("\n\n", 1)[1])
    else:
        (artifact / "plugins.lock").write_bytes(lock().replace(b"plugins/terms", b"x"))
    api = release_prs()
    with pytest.raises(SystemExit):
        pin.publish(args(artifact), api)
    assert api.mutations == []


def test_a_digest_free_artifact_with_the_portable_pin_is_accepted(artifact):
    # The pin validated is the literal portable pin, which the script derives from the path.
    assert pin.terms_trust.portable_pin() == PORTABLE
    assert pin.validated(artifact) == {".slopvac/ci-trust.txt": (PORTABLE + "\n").encode(),
                                       ".slopvac/plugins.lock": lock()}


def test_a_legacy_lock_with_the_pin_of_its_digest_publishes_nothing(artifact):
    # The binary never reads the digest of a directory source, so it would not honour this pin.
    (artifact / "plugins.lock").write_bytes(lock(TREE))
    (artifact / "ci-trust.txt").write_bytes(pin_file(TREE))
    api = release_prs()
    with pytest.raises(SystemExit, match="portable pin"):
        pin.publish(args(artifact), api)
    assert api.mutations == []


def test_a_legacy_lock_with_the_portable_pin_is_accepted_as_the_binary_ignores_its_digest(artifact):
    (artifact / "plugins.lock").write_bytes(lock(TREE))
    assert pin.validated(artifact)[".slopvac/ci-trust.txt"] == pin_file()


@pytest.mark.parametrize(
    "damage",
    [
        pytest.param(lambda text: text.replace("schema_version = 3", "schema_version = true"),
                     id="schema-version-true"),
        pytest.param(lambda text: text.replace('kind = "data"\n', ""), id="no-kind"),
    ],
)
def test_a_lock_outside_the_schema_publishes_nothing_even_with_a_matching_pin(artifact, damage):
    (artifact / "plugins.lock").write_text(damage(lock().decode()))
    api = release_prs()
    with pytest.raises(SystemExit, match="plugins-lock.schema.json"):
        pin.verify(args(artifact), api)
    with pytest.raises(SystemExit, match="plugins-lock.schema.json"):
        pin.publish(args(artifact), api)
    assert api.mutations == []


# The size cap.


def largest(artifact: Path) -> int:
    return max(len((artifact / name).read_bytes()) for name in ("ci-trust.txt", "plugins.lock"))


def test_an_artifact_file_at_the_size_cap_is_accepted(artifact, monkeypatch):
    monkeypatch.setattr(pin, "MAX_BYTES", largest(artifact))
    assert set(pin.validated(artifact)) == {".slopvac/ci-trust.txt", ".slopvac/plugins.lock"}


def test_an_artifact_file_one_byte_over_the_size_cap_publishes_nothing(artifact, monkeypatch):
    monkeypatch.setattr(pin, "MAX_BYTES", largest(artifact) - 1)
    api = release_prs()
    with pytest.raises(SystemExit, match="exceeds"):
        pin.publish(args(artifact), api)
    assert api.mutations == []


def test_each_artifact_file_is_read_once_and_no_further_than_the_cap(artifact, monkeypatch):
    # Every way the script could read an artifact file is recorded: the builtin `open` and
    # the `Path` readers. Each recorded read names the size it asked for, None for all of it.
    reads: list[tuple[str, int | None]] = []

    class Recorder:
        def __init__(self, handle, name):
            self.handle, self.name = handle, name

        def __enter__(self):
            return self

        def __exit__(self, *exc):
            self.handle.close()

        def fileno(self):
            return self.handle.fileno()

        def read(self, size=None):
            reads.append((self.name, size))
            return self.handle.read(size)

    def recorded(opener):
        def wrapper(file, mode="r", *a, **k):
            handle = opener(file, mode, *a, **k)
            if Path(file).parent == artifact and "r" in mode:
                return Recorder(handle, Path(file).name)
            return handle
        return wrapper

    def read_bytes(self):
        with recorded(Path.open)(self, "rb") as handle:
            return handle.read()

    monkeypatch.setattr(pin, "open", recorded(open), raising=False)
    monkeypatch.setattr(Path, "open", recorded(Path.open))
    monkeypatch.setattr(Path, "read_bytes", read_bytes)
    monkeypatch.setattr(pin, "MAX_BYTES", 8)
    (artifact / "plugins.lock").write_bytes(lock() * 100)
    with pytest.raises(SystemExit, match="exceeds"):
        pin.validated(artifact)
    assert reads and all(size == 9 for _, size in reads)
    monkeypatch.setattr(pin, "MAX_BYTES", 64 * 1024)
    (artifact / "plugins.lock").write_bytes(lock())
    reads.clear()
    pin.validated(artifact)
    assert sorted(reads) == [("ci-trust.txt", 64 * 1024 + 1), ("plugins.lock", 64 * 1024 + 1)]


# A pin file missing from the release head.


def test_a_missing_pin_file_is_created_and_its_current_sibling_left_alone(artifact):
    api = release_prs()
    api.contents = {".slopvac/ci-trust.txt": pin_file()}  # the lock is absent at the head
    assert pin.publish(args(artifact), api).startswith("committed")
    [mutation] = api.mutations
    added = {a["path"]: base64.b64decode(a["contents"]) for a in mutation["fileChanges"]["additions"]}
    assert added == {".slopvac/plugins.lock": lock()}


def test_a_failed_file_lookup_other_than_a_404_publishes_nothing(artifact):
    api = release_prs()
    api.failures = {".slopvac/plugins.lock"}
    with pytest.raises(SystemExit, match="502"):
        pin.publish(args(artifact), api)
    assert api.mutations == []


class Completed:
    """A stand-in for `subprocess.run` that answers one `gh api --include` call."""

    def __init__(self, returncode: int, stdout: str, stderr: str = ""):
        self.returncode, self.stdout, self.stderr = returncode, stdout, stderr
        self.argv: list[str] = []

    def __call__(self, argv, **kwargs):
        self.argv = argv
        return self


@pytest.mark.parametrize(
    ("returncode", "stdout", "expected"),
    [
        (1, 'HTTP/2.0 404 Not Found\nX-A: b\n\n{"message":"Not Found"}', None),
        (0, 'HTTP/2.0 200 OK\nX-A: b\n\n{"content":""}', {"content": ""}),
    ],
    ids=["404", "200"],
)
def test_a_lookup_that_may_be_missing_reads_the_http_status(monkeypatch, returncode, stdout,
                                                             expected):
    done = Completed(returncode, stdout, "gh: Not Found (HTTP 404)" if returncode else "")
    monkeypatch.setattr(pin.subprocess, "run", done)
    assert pin.gh_api("repos/x/y/contents/z?ref=1", missing_ok=True) == expected
    assert "--include" in done.argv


@pytest.mark.parametrize(
    "stdout",
    ['HTTP/2.0 502 Bad Gateway\n\n{"message":"Not Found (HTTP 404)"}', ""],
    ids=["502-with-404-text", "no-response"],
)
def test_a_lookup_that_may_be_missing_fails_on_any_other_status(monkeypatch, stdout):
    monkeypatch.setattr(pin.subprocess, "run", Completed(1, stdout, "gh: Not Found (HTTP 404)"))
    with pytest.raises(SystemExit, match="failed"):
        pin.gh_api("repos/x/y/contents/z?ref=1", missing_ok=True)


# A head that an earlier run already verified.


def run(run_id: int, *, branch: str = "main", event: str = "push", repo: str = REPO) -> dict:
    return {
        "id": run_id, "status": "completed", "event": event, "head_branch": branch,
        "path": ".github/workflows/release-please.yml",
        "repository": {"full_name": REPO}, "head_repository": {"full_name": repo},
    }


def job(name: str, conclusion: str = "success", record: str = "success") -> dict:
    """A completed job; `record` is the conclusion of its record step."""
    steps = [{"name": "Commit the pin when it changed", "conclusion": conclusion},
             {"name": RECORD, "conclusion": record}]
    return {"name": name, "status": "completed", "conclusion": conclusion, "steps": steps}


def test_a_head_whose_publish_job_succeeded_on_main_is_not_rebuilt():
    api = release_prs()
    api.runs = [run(7, event="workflow_dispatch"), run(8)]
    api.run_jobs = {7: [job(f"trust-pin-publish {ROOT_SHA}")],
                    8: [job("trust-pin-select"), job(f"trust-pin-publish {TERMS_SHA}")]}
    assert pin.select(REPO, BOT, api) == []


@pytest.mark.parametrize(
    ("record", "jobs_of_run"),
    [
        (run(8), [job(f"trust-pin-publish {TERMS_SHA}", "failure")]),
        (run(8), [job(f"trust-pin-publish {TERMS_SHA}", "cancelled")]),
        (run(8), [job(f"trust-pin-publish {TERMS_SHA}", record="skipped")]),
        (run(8), [{**job(f"trust-pin-publish {TERMS_SHA}"), "steps": []}]),
        (run(8), [job(f"trust-pin-build {TERMS_SHA}")]),
        (run(8), [job(f"trust-pin-publish {MOVED_SHA}")]),
        (run(8), [job(f"trust-pin-publish {TERMS_SHA} ")]),
        (run(8, branch="feature"), [job(f"trust-pin-publish {TERMS_SHA}")]),
        (run(8, event="pull_request"), [job(f"trust-pin-publish {TERMS_SHA}")]),
        (run(8, repo="fork/slopvac"), [job(f"trust-pin-publish {TERMS_SHA}")]),
        ({**run(8), "path": ".github/workflows/other.yml"},
         [job(f"trust-pin-publish {TERMS_SHA}")]),
    ],
    ids=["failed", "cancelled", "repaired-not-current", "no-record-step", "build-job", "other-sha", "padded-name", "other-branch",
         "pr-event", "fork-head", "other-workflow"],
)
def test_a_head_without_a_successful_publish_on_main_is_still_rebuilt(record, jobs_of_run):
    api = release_prs()
    api.runs = [record]
    api.run_jobs = {8: jobs_of_run}
    assert pin.select(REPO, BOT, api) == [
        {"number": 1736, "branch": TERMS_BRANCH, "sha": TERMS_SHA}]


def test_the_publish_job_name_carries_the_head_it_verified():
    assert jobs()[PUBLISH]["name"] == "trust-pin-publish ${{ matrix.pr.sha }}"
    assert jobs()[SELECT]["permissions"] == {
        "contents": "read", "pull-requests": "read", "actions": "read"}


@pytest.mark.parametrize(("outcome", "recorded"), [("current", True), ("committed", False)])
def test_only_a_head_that_needed_no_commit_is_recorded(outcome, recorded):
    condition = step(jobs()[PUBLISH], RECORD)["if"]
    assert evaluate(condition, {"steps.publish.outputs.outcome": outcome}) is recorded
