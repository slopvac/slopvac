from __future__ import annotations

import copy
import fnmatch
import importlib.util
import json
import re
import sys
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release_provenance.py"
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
        "id": 1,
        "run_attempt": 1,
        "conclusion": "success",
        "status": "completed",
        "event": "push",
        "head_sha": f"sha-{candidate}",
        "head_branch": candidate,
        "path": ".github/workflows/publish-pypi.yml",
    }
    return {**run, **overrides}


SMOKE_RUNS_URL = re.compile(
    r"repos/o/r/actions/workflows/release-candidate-smoke\.yml/runs\?(?P<q>.*)"
)
SMOKE_JOBS_URL = re.compile(
    r"repos/o/r/actions/runs/(?P<id>[0-9]+)/attempts/(?P<attempt>[0-9]+)/jobs\?(?P<q>.*)"
)
SMOKE_TITLE_PREFIX = "Release candidate smoke test "


def good_smoke(candidate: str, **overrides):
    """A passed release-candidate-smoke.yml run that tested ``candidate``."""
    run = {
        "id": 100,
        "run_attempt": 1,
        "conclusion": "success",
        "status": "completed",
        "event": "workflow_dispatch",
        "head_sha": "sha-of-main",
        "head_branch": "main",
        "path": ".github/workflows/release-candidate-smoke.yml",
        "display_title": f"{SMOKE_TITLE_PREFIX}{candidate}",
    }
    return {**run, **overrides}


def evidence_job(commit: str, **overrides):
    """The smoke run's passed evidence job, named with the commit the tag peeled to."""
    job = {
        "id": 900,
        "name": f"Record the signed-artifact evidence for {commit}",
        "status": "completed",
        "conclusion": "success",
    }
    return {**job, **overrides}


def _page(url: re.Match[str], key: str, items: list) -> str:
    query = dict(part.split("=") for part in url["q"].split("&"))
    page, per_page = int(query["page"]), int(query["per_page"])
    return json.dumps(
        {"total_count": len(items), key: items[(page - 1) * per_page : page * per_page]}
    )


def with_smoke_endpoint(
    runner: Callable[[list[str]], str],
    smoke: list[dict[str, Any]] | None,
    smoke_jobs: dict[int, list[dict[str, Any]]] | None = None,
) -> Callable[[list[str]], str]:
    """``runner`` with the smoke workflow's runs and their jobs answered, page by page.

    ``None`` stands for a passed smoke run of each of RC1 and RC2. ``smoke_jobs`` maps a
    run id to its jobs; a run without an entry has the evidence job of the commit that the
    fake git gives the tag in its title. The jobs are answered only for the attempt that
    the run list reported.
    """
    listed = (
        [good_smoke(RC1, id=101), good_smoke(RC2, id=102)] if smoke is None else smoke
    )

    def jobs_of(run: dict) -> list[dict]:
        if smoke_jobs is not None and run["id"] in smoke_jobs:
            return smoke_jobs[run["id"]]
        return [evidence_job(f"sha-{run['display_title'].removeprefix(SMOKE_TITLE_PREFIX)}")]

    def answer(argv):
        if argv[:2] != ["gh", "api"]:
            return runner(argv)
        if (found := SMOKE_RUNS_URL.fullmatch(argv[2])) is not None:
            return _page(found, "workflow_runs", listed)
        if (found := SMOKE_JOBS_URL.fullmatch(argv[2])) is not None:
            run = next(run for run in listed if run["id"] == int(found["id"]))
            assert int(found["attempt"]) == run["run_attempt"]
            return _page(found, "jobs", jobs_of(run))
        return runner(argv)

    return answer


def _blob_id(content: str) -> str:
    return "blob-" + str(sum(map(ord, content))) + "-" + str(len(content))


def _raw_diff(old: dict, new: dict) -> str:
    """``git diff-tree -r --no-renames -z`` output between two fake trees.

    A file is ``content`` or ``(mode, content)``; a missing side is mode 000000.
    """
    absent = ("000000", "0" * 40)
    out = []
    for path in sorted(old.keys() | new.keys()):
        sides = []
        for files in (old, new):
            entry = files.get(path)
            if entry is None:
                sides.append(absent)
                continue
            mode, content = entry if isinstance(entry, tuple) else ("100644", entry)
            sides.append((mode, _blob_id(content)))
        if sides[0] == sides[1]:
            continue
        status = "A" if path not in old else "D" if path not in new else "M"
        (old_mode, old_id), (new_mode, new_id) = sides
        out.append(f":{old_mode} {new_mode} {old_id} {new_id} {status}\0{path}\0")
    return "".join(out)


def make_runner(
    trees: dict[str, str],
    tags: list[str],
    runs: dict[str, list[dict]],
    files: dict[str, dict] | None = None,
    fail: tuple[str, ...] = (),
    smoke: list[dict] | None = None,
    smoke_jobs: dict[int, list[dict]] | None = None,
):
    """Fake git and gh. ``runs`` maps a candidate commit sha to workflow run objects.

    ``smoke`` and ``smoke_jobs`` give the runs of the candidate smoke workflow and their
    jobs (see with_smoke_endpoint).

    ``files`` maps a tree id to its files, for the diff of a candidate and a
    stable tree. A git subcommand in ``fail``, or one without data, raises the
    RuntimeError that ``run_command`` raises for a failed command.
    """
    files = files or {}

    def blobs():
        for tree in files.values():
            for entry in tree.values():
                content = entry[1] if isinstance(entry, tuple) else entry
                yield _blob_id(content), content

    def runner(argv):
        if argv[0] == "git" and argv[1] in fail:
            raise RuntimeError(f"{' '.join(argv)} failed: fatal: simulated")
        if argv[:2] == ["git", "rev-parse"]:
            ref = argv[2]
            name, kind = ref.rsplit("^", 1)
            return (trees[name] if kind == "{tree}" else f"sha-{name}") + "\n"
        if argv[:2] == ["git", "tag"]:
            return "\n".join(t for t in tags if fnmatch.fnmatchcase(t, argv[3]))
        if argv[:2] == ["git", "diff-tree"]:
            assert argv[2:5] == ["-r", "--no-renames", "-z"]
            old, new = argv[5:]
            if old not in files or new not in files:
                raise RuntimeError(f"{' '.join(argv)} failed: bad object")
            return _raw_diff(files[old], files[new])
        if argv[:3] == ["git", "cat-file", "blob"]:
            rev = argv[3]
            if ":" in rev:
                tree, path = rev.split(":", 1)
                entry = files.get(tree, {}).get(path)
                if entry is not None:
                    return entry[1] if isinstance(entry, tuple) else entry
            else:
                found = dict(blobs())
                if rev in found:
                    return found[rev]
            raise RuntimeError(f"{' '.join(argv)} failed: not a valid object")
        if argv[0] == "git":
            raise RuntimeError(f"{' '.join(argv)} failed: unexpected command")
        assert argv[:2] == ["gh", "api"]
        query = dict(part.split("=") for part in argv[2].split("?")[1].split("&"))
        page, per_page = int(query["page"]), int(query["per_page"])
        batch = runs.get(query["head_sha"], [])
        return json.dumps(
            {"workflow_runs": batch[(page - 1) * per_page : page * per_page]}
        )

    return with_smoke_endpoint(runner, smoke, smoke_jobs)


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
        {f"sha-{RC2}": [good_run(RC2, id=2, conclusion="failure"), good_run(RC2)]},
    )
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


@pytest.mark.parametrize(
    ("trees", "tags", "runs", "message"),
    [
        ({"v3.0.0": "T1"}, [], {}, "no candidate tag"),
        # Trees without file data: the fake git fails, which fails the gate.
        ({"v3.0.0": "T1", RC1: "T0"}, [RC1], {}, "cannot compare the trees"),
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
        {"path": ".github/workflows/publish-other.yml"},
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


def same_tree_runner(**kwargs):
    """RC1 on the stable tree, with a passed publish run."""
    return make_runner(
        {"v3.0.0": "T1", RC1: "T1"}, [RC1], {f"sha-{RC1}": [good_run(RC1)]}, **kwargs
    )


def test_stable_is_blocked_without_a_smoke_run_of_the_candidate():
    with pytest.raises(ValueError, match=re.escape(f"{RC1}: no successful release-candidate")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, same_tree_runner(smoke=[]))


# A smoke run proves a candidate only when it passed on main and its title names that tag.
# A run from before the workflow had a run-name is titled with the workflow name alone.
@pytest.mark.parametrize(
    "override",
    [
        {"conclusion": "failure"},
        {"conclusion": "cancelled"},
        {"conclusion": None, "status": "in_progress"},
        {"event": "push"},
        {"head_branch": "release-verify/v3.0.0"},
        {"path": ".github/workflows/release-smoke.yml"},
        {"display_title": f"Release candidate smoke test {RC2}"},
        {"display_title": "Release candidate smoke test"},
        {"display_title": f"Release candidate smoke test {RC1} "},
    ],
)
def test_a_smoke_run_must_have_passed_on_main_for_that_candidate(override):
    runner = same_tree_runner(smoke=[good_smoke(RC1, **override)])
    with pytest.raises(ValueError, match=re.escape(f"{RC1}: no successful release-candidate")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_a_passed_smoke_run_among_failed_ones_proves_the_candidate(monkeypatch):
    monkeypatch.setattr(prov, "PER_PAGE", 2)
    failed = [good_smoke(RC1, id=n, conclusion="failure") for n in (1, 2)]
    runner = same_tree_runner(smoke=[*failed, good_smoke(RC1, id=3)])
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC1


# The smoke run's title names the tag, and its evidence job names the commit the tag peeled
# to when it ran. A candidate published at one commit is not tested by a smoke run of the
# same tag at another commit.
@pytest.mark.parametrize(
    ("commit", "passes"), [("sha-other", False), (f"sha-{RC1}", True)], ids=["other", "same"]
)
def test_the_smoke_evidence_must_name_the_published_candidate_commit(commit, passes):
    runner = same_tree_runner(
        smoke=[good_smoke(RC1, id=101)], smoke_jobs={101: [evidence_job(commit)]}
    )
    if passes:
        assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC1
        return
    with pytest.raises(ValueError, match=re.escape(f"{RC1}: no successful release-candidate")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


# A run from before the evidence job named the commit has the bare job name.
@pytest.mark.parametrize(
    "jobs",
    [
        [],
        [evidence_job(f"sha-{RC1}", conclusion="failure")],
        [evidence_job(f"sha-{RC1}", conclusion="skipped")],
        [evidence_job(f"sha-{RC1}", name="Record the signed-artifact evidence")],
        [evidence_job(f"sha-{RC1}", name=f"Install on sha-{RC1}")],
    ],
    ids=["no-jobs", "failed", "skipped", "no-commit", "other-job"],
)
def test_a_smoke_run_without_a_passed_evidence_job_for_the_commit_proves_nothing(jobs):
    runner = same_tree_runner(smoke=[good_smoke(RC1, id=101)], smoke_jobs={101: jobs})
    with pytest.raises(ValueError, match=re.escape(f"{RC1}: no successful release-candidate")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_the_evidence_job_is_read_from_the_attempt_the_run_list_reported():
    # The fake answers the jobs of attempt 3 only, so a read of another attempt fails.
    runner = same_tree_runner(smoke=[good_smoke(RC1, id=101, run_attempt=3)])
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC1


@pytest.mark.parametrize("url", [SMOKE_RUNS_URL, SMOKE_JOBS_URL], ids=["runs", "jobs"])
def test_a_smoke_list_shorter_than_its_total_fails_closed(url):
    inner = same_tree_runner()

    def runner(argv):
        text = inner(argv)
        if argv[0] != "gh" or url.fullmatch(argv[2]) is None:
            return text
        body = json.loads(text)
        body["total_count"] += 1
        return json.dumps(body)

    with pytest.raises(ValueError, match="total_count"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_a_smoke_run_without_a_publish_run_proves_nothing():
    runner = make_runner({"v3.0.0": "T1", RC1: "T1"}, [RC1], {})
    with pytest.raises(ValueError, match=re.escape(f"{RC1}: no successful publish-pypi.yml")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("tag", ["v03.0.0", "v3.00.0", "v3.0.00"])
def test_check_stable_rejects_a_leading_zero_in_any_field(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.check_stable(tag, "o/r", "x", make_runner({}, [], {}))


@pytest.mark.parametrize("tag", ["v03.0.0", "v3.00.0", "v3.0.00"])
def test_verify_tag_rejects_a_leading_zero(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.verify_tag(tag, "aaa", remote(""))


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
    filler = [good_run(RC1, id=n, conclusion="failure") for n in range(2, prov.PER_PAGE + 2)]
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


# A promotion: the stable tree is the candidate tree with the version swapped.
RELEASE_CONFIG = json.dumps(
    {
        "packages": {
            ".": {
                "release-type": "simple",
                "changelog-path": "CHANGELOG.md",
                "extra-files": [
                    "README.md",
                    "packages/pypi-fixture/pyproject.toml",
                    {"type": "toml", "path": "Cargo.toml", "jsonpath": "$.x"},
                    {"type": "toml", "path": "Cargo.lock", "jsonpath": "$.y"},
                ],
            },
            "plugins/terms": {"extra-files": ["slopvac-plugin.toml"]},
        }
    },
    indent=2,
)


def release_tree(
    cargo: str, pypi: str, changelog: str = "", changes: dict | None = None
) -> dict:
    """The release files at ``cargo`` and ``pypi``.

    ``changes`` sets files, or drops them with None.
    """
    files = {
        "release-please-config.json": RELEASE_CONFIG,
        ".release-please-manifest.json": (
            f'{{\n  ".": "{cargo}",\n  "packages/slopvac-plugin": "0.1.0"\n}}\n'
        ),
        "Cargo.toml": f'[workspace.package]\nversion = "{cargo}"\nedition = "2024"\n',
        "Cargo.lock": (
            f'[[package]]\nname = "slopvac"\nversion = "{cargo}"\n\n'
            '[[package]]\nname = "serde"\nversion = "1.0.0"\n'
        ),
        "packages/pypi-fixture/pyproject.toml": f'[project]\nversion = "{pypi}"\n',
        "README.md": f"# slopvac\n\nInstall {cargo} with `pip install slopvac=={pypi}`.\n",
        "CHANGELOG.md": f"# Changelog\n{changelog}",
        "src/main.rs": "fn main() {}\n",
        "plugins/terms/slopvac-plugin.toml": 'version = "0.1.0"\n',
    }
    for path, entry in (changes or {}).items():
        if entry is None:
            files.pop(path)
        else:
            files[path] = entry
    return files


def promotion_runner(stable: dict, candidate: dict | None = None, **kwargs):
    candidate = candidate or release_tree("3.0.0-rc.2", "3.0.0rc2")
    return make_runner(
        {"v3.0.0": "TS", RC2: "TC"},
        [RC2],
        {f"sha-{RC2}": [good_run(RC2)]},
        {"TS": stable, "TC": candidate},
        **kwargs,
    )


def test_stable_passes_when_only_the_version_and_the_changelog_changed():
    stable = release_tree("3.0.0", "3.0.0", "\n## 3.0.0\n\n* everything\n")
    assert (
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable)) == RC2
    )


def test_a_pep440_spelling_with_a_dash_is_also_a_version_swap():
    candidate = release_tree(
        "3.0.0-rc.2",
        "3.0.0-rc2",
        changes={"README.md": "Get 3.0.0rc2 or 3.0.0-rc.2.\n"},
    )
    stable = release_tree(
        "3.0.0", "3.0.0", changes={"README.md": "Get 3.0.0 or 3.0.0.\n"}
    )
    runner = promotion_runner(stable, candidate)
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("Get 3.0.0-rc.2.preview\n", "Get 3.0.0.preview\n"),
        ("Get 3.0.0-rc.2.1\n", "Get 3.0.0.1\n"),
        ("Get 3.0.0-rc.2-beta\n", "Get 3.0.0-beta\n"),
        ("Get 3.0.0-rc.2+build\n", "Get 3.0.0+build\n"),
        ("Get 3.0.0rc2x\n", "Get 3.0.0x\n"),
        ("Get x3.0.0-rc.2\n", "Get x3.0.0\n"),
        ("Get 1.3.0.0-rc.2\n", "Get 1.3.0.0\n"),
        ("Get 1+3.0.0-rc.2\n", "Get 1+3.0.0\n"),
        ("Get 1!3.0.0rc2\n", "Get 1!3.0.0\n"),
        ("Get 3.0.0rc2_post1\n", "Get 3.0.0_post1\n"),
        ("Get 3.0.0-rc.2_post1\n", "Get 3.0.0_post1\n"),
        ("Get 3.0.0rc2+local\n", "Get 3.0.0+local\n"),
        ("Get x_3.0.0rc2\n", "Get x_3.0.0\n"),
    ],
    ids=[
        "dot-word",
        "dot-number",
        "dash",
        "build",
        "letter",
        "letter-before",
        "dot-before",
        "plus-before",
        "epoch",
        "underscore",
        "underscore-semver",
        "local",
        "underscore-before",
    ],
)
def test_a_version_swap_must_replace_a_whole_version_token(before, after):
    candidate = release_tree("3.0.0-rc.2", "3.0.0rc2", changes={"README.md": before})
    stable = release_tree("3.0.0", "3.0.0", changes={"README.md": after})
    with pytest.raises(
        ValueError, match=re.escape("README.md: line 1 changes more than the version")
    ):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, candidate)
        )


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("Get 3.0.0-rc.2.\n", "Get 3.0.0.\n"),
        ("Tag v3.0.0-rc.2 (3.0.0rc2).\n", "Tag v3.0.0 (3.0.0).\n"),
        ('"3.0.0-rc.2", rc/v3.0.0-rc.2\n', '"3.0.0", rc/v3.0.0\n'),
    ],
    ids=["sentence-end", "v-prefix", "quoted"],
)
def test_a_version_swap_accepts_a_token_at_a_boundary(before, after):
    candidate = release_tree("3.0.0-rc.2", "3.0.0rc2", changes={"README.md": before})
    stable = release_tree("3.0.0", "3.0.0", changes={"README.md": after})
    runner = promotion_runner(stable, candidate)
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


@pytest.mark.parametrize(
    ("stable", "message"),
    [
        # A file that release-please does not version.
        (
            release_tree(
                "3.0.0",
                "3.0.0",
                changes={"src/main.rs": 'fn main() { println!("hi") }\n'},
            ),
            "src/main.rs: not a version-bearing file",
        ),
        # Another package's extra file is not the root package's.
        (
            release_tree(
                "3.0.0",
                "3.0.0",
                changes={"plugins/terms/slopvac-plugin.toml": 'version = "0.2.0"\n'},
            ),
            "plugins/terms/slopvac-plugin.toml: not a version-bearing file",
        ),
        # A version-bearing file with a change besides the version.
        (
            release_tree(
                "3.0.0",
                "3.0.0",
                changes={
                    "Cargo.toml": '[workspace.package]\nversion = "3.0.0"\nedition = "2021"\n'
                },
            ),
            "Cargo.toml: line 3 changes more than the version",
        ),
        # The dependency version in the lock file is not the release version.
        (
            {
                **release_tree("3.0.0", "3.0.0"),
                "Cargo.lock": (
                    '[[package]]\nname = "slopvac"\nversion = "3.0.0"\n\n'
                    '[[package]]\nname = "serde"\nversion = "1.0.1"\n'
                ),
            },
            "Cargo.lock: line 7 changes more than the version",
        ),
        # An added line in a version-bearing file.
        (
            release_tree(
                "3.0.0",
                "3.0.0",
                changes={
                    "README.md": (
                        "# slopvac\n\nInstall 3.0.0 with `pip install slopvac==3.0.0`.\n"
                        "new\n"
                    )
                },
            ),
            "README.md: lines added or removed",
        ),
        # A version bumped to a different stable version.
        (
            release_tree("3.0.1", "3.0.0"),
            "Cargo.toml: line 2 changes more than the version",
        ),
        # A file added, removed, or with its mode changed.
        (
            release_tree("3.0.0", "3.0.0", changes={"src/new.rs": "\n"}),
            "src/new.rs: added, removed or renamed",
        ),
        (
            release_tree("3.0.0", "3.0.0", changes={"README.md": None}),
            "README.md: added, removed or renamed",
        ),
        (
            release_tree(
                "3.0.0",
                "3.0.0",
                changes={
                    "Cargo.toml": (
                        "100755",
                        '[workspace.package]\nversion = "3.0.0"\nedition = "2024"\n',
                    )
                },
            ),
            "Cargo.toml: mode changed",
        ),
        # A binary version-bearing file is never compared as text.
        (
            release_tree("3.0.0", "3.0.0", changes={"README.md": "Install 3.0.0\0\n"}),
            "README.md: binary",
        ),
    ],
)
def test_stable_is_blocked_by_a_change_that_is_not_a_version_swap(stable, message):
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable))


def test_a_candidate_of_another_version_cannot_promote_by_a_version_swap():
    # The candidate's files say 3.0.1-rc.2, so the swap to 3.0.0 is no swap.
    candidate = release_tree("3.0.1-rc.2", "3.0.1rc2")
    stable = release_tree("3.0.0", "3.0.0")
    with pytest.raises(ValueError, match="changes more than the version"):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, candidate)
        )


def test_a_candidate_tag_of_another_version_is_never_compared():
    other = "rc/v3.0.1-rc.1"
    inner = make_runner(
        {"v3.0.0": "TS", other: "TC"},
        [other],
        {f"sha-{other}": [good_run(other)]},
        {
            "TS": release_tree("3.0.0", "3.0.0"),
            "TC": release_tree("3.0.1-rc.1", "3.0.1rc1"),
        },
    )

    def runner(argv):
        # A tag listing that ignores its pattern must not let 3.0.1 through.
        if argv[:2] == ["git", "tag"]:
            return other + "\n"
        return inner(argv)

    with pytest.raises(
        ValueError, match=r"rc/v3\.0\.1-rc\.1: not a candidate for 3\.0\.0"
    ):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("command", ["diff-tree", "cat-file"])
def test_a_git_error_in_the_promotion_diff_fails_closed(command):
    stable = release_tree("3.0.0", "3.0.0")
    with pytest.raises(ValueError, match="simulated"):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, fail=(command,))
        )


@pytest.mark.parametrize("command", ["diff-tree", "cat-file"])
def test_a_git_error_on_one_candidate_fails_the_gate_at_once(command):
    # RC1 has the stable tree and a passed run, but RC2 is compared first.
    stable = release_tree("3.0.0", "3.0.0")
    runner = make_runner(
        {"v3.0.0": "TS", RC1: "TS", RC2: "TC"},
        [RC1, RC2],
        {f"sha-{RC1}": [good_run(RC1)], f"sha-{RC2}": [good_run(RC2)]},
        {"TS": stable, "TC": release_tree("3.0.0-rc.2", "3.0.0rc2")},
        fail=(command,),
    )
    with pytest.raises(ValueError, match=rf"{re.escape(RC2)}: .*simulated"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_a_broken_release_config_fails_closed():
    stable = release_tree("3.0.0", "3.0.0", changes={"release-please-config.json": "{"})
    candidate = release_tree(
        "3.0.0-rc.2", "3.0.0rc2", changes={"release-please-config.json": "{"}
    )
    with pytest.raises(ValueError, match="release-please-config.json"):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, candidate)
        )


def test_a_version_swap_still_needs_a_passed_candidate_run():
    stable = release_tree("3.0.0", "3.0.0")
    runner = make_runner(
        {"v3.0.0": "TS", RC2: "TC"},
        [RC2],
        {f"sha-{RC2}": [good_run(RC2, conclusion="failure")]},
        {"TS": stable, "TC": release_tree("3.0.0-rc.2", "3.0.0rc2")},
    )
    with pytest.raises(ValueError, match="no successful"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


# The root package while it cuts candidates, as release-please-config.json has it.
RC_EXTRA_FILES = [
    "packages/pypi-fixture/pyproject.toml",
    {"type": "toml", "path": "Cargo.toml", "jsonpath": "$.x"},
    {"type": "toml", "path": "Cargo.lock", "jsonpath": "$.y"},
]
PIN_README = (
    "# slopvac\n\n```yaml\nrepos:\n  - repo: https://github.com/slopvac/slopvac\n"
    "    rev: v{rev} # x-release-please-version\n    hooks:\n      - id: slopvac\n```\n"
)


def candidate_config() -> dict:
    return copy.deepcopy(
        {
            "draft": False,
            "include-component-in-tag": False,
            "packages": {
                ".": {
                    "release-type": "simple",
                    "versioning": "prerelease",
                    "prerelease": True,
                    "prerelease-type": "rc",
                    "component": "rc",
                    "include-component-in-tag": True,
                    "tag-separator": "/",
                    "changelog-path": "CHANGELOG.md",
                    "extra-files": list(RC_EXTRA_FILES),
                },
                "plugins/terms": {"extra-files": ["slopvac-plugin.toml"]},
            },
        }
    )


def going_stable_config() -> dict:
    """The candidate config after the promotion pull request of step 4."""
    config = candidate_config()
    root = config["packages"]["."]
    root["prerelease"] = False
    root["skip-github-release"] = True
    for key in ("component", "include-component-in-tag", "tag-separator"):
        del root[key]
    return config


def going_stable_runner(
    stable_config: object = None,
    stable_readme: str | None = None,
    candidate_config_text: str | None = None,
    candidate_readme: str | None = None,
):
    """A candidate cut with README.md pinned to 2.18.1, and a stable tree."""
    candidate = release_tree(
        "3.0.0-rc.2",
        "3.0.0rc2",
        changes={
            "release-please-config.json": candidate_config_text
            or json.dumps(candidate_config(), indent=2),
            "README.md": candidate_readme or PIN_README.format(rev="2.18.1"),
        },
    )
    if stable_config is None:
        stable_config = going_stable_config()
    stable = release_tree(
        "3.0.0",
        "3.0.0",
        changes={
            "release-please-config.json": stable_config
            if isinstance(stable_config, str)
            else json.dumps(stable_config, indent=2),
            "README.md": stable_readme
            if stable_readme is not None
            else PIN_README.format(rev="3.0.0"),
        },
    )
    return promotion_runner(stable, candidate)


def test_the_going_stable_config_and_readme_pin_pass():
    runner = going_stable_runner(going_stable_config())
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


def test_a_readme_pin_swap_needs_no_config_change():
    runner = going_stable_runner(candidate_config())
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


def _changed_config(change: Callable[[dict], object]) -> dict:
    config = going_stable_config()
    change(config)
    return config


def _set_root(key: str, value: object) -> Callable[[dict], object]:
    return lambda config: config["packages"]["."].__setitem__(key, value)


def _drop_root(key: str) -> Callable[[dict], object]:
    return lambda config: config["packages"]["."].pop(key)


# Step 4 sets two keys and removes three. Keeping a key with another value, dropping
# a key that step 4 sets, and adding a README.md entry are other changes.
@pytest.mark.parametrize(
    ("change", "where"),
    [
        (lambda config: config.__setitem__("draft", True), '["draft"]'),
        # False and 0 are equal in Python, but not the same JSON.
        (lambda config: config.__setitem__("draft", 0), '["draft"]'),
        (
            lambda config: config["packages"]["plugins/terms"]["extra-files"].append(
                "x.toml"
            ),
            '["packages"]["plugins/terms"]["extra-files"]',
        ),
        (
            lambda config: config["packages"].__setitem__("new", {}),
            '["packages"]["new"]',
        ),
        (
            _set_root("release-type", "rust"),
            '["packages"]["."]["release-type"]',
        ),
        (_set_root("prerelease", None), '["packages"]["."]["prerelease"]'),
        (_set_root("prerelease", "false"), '["packages"]["."]["prerelease"]'),
        (_set_root("draft", True), '["packages"]["."]["draft"]'),
        (
            lambda config: config["packages"]["."]["extra-files"].append("src/x.rs"),
            '["packages"]["."]["extra-files"]',
        ),
        (
            lambda config: config["packages"]["."]["extra-files"].pop(),
            '["packages"]["."]["extra-files"]',
        ),
        (
            lambda config: config["packages"]["."]["extra-files"].reverse(),
            '["packages"]["."]["extra-files"]',
        ),
        (
            lambda config: config["packages"]["."]["extra-files"][2].__setitem__(
                "jsonpath", "$.z"
            ),
            '["packages"]["."]["extra-files"]',
        ),
        (_drop_root("prerelease"), '["packages"]["."]["prerelease"]'),
        (_drop_root("skip-github-release"), '["packages"]["."]["skip-github-release"]'),
        (_set_root("component", "slopvac"), '["packages"]["."]["component"]'),
        (_set_root("tag-separator", "-"), '["packages"]["."]["tag-separator"]'),
        (
            _set_root("include-component-in-tag", False),
            '["packages"]["."]["include-component-in-tag"]',
        ),
        (
            lambda config: config["packages"]["."]["extra-files"].insert(0, "README.md"),
            '["packages"]["."]["extra-files"]',
        ),
        (
            lambda config: config["packages"]["."]["extra-files"].append(
                {"type": "generic", "path": "README.md"}
            ),
            '["packages"]["."]["extra-files"]',
        ),
    ],
    ids=[
        "draft",
        "draft-zero",
        "other-package",
        "new-package",
        "release-type",
        "prerelease-null",
        "prerelease-string",
        "root-key-added",
        "extra-file-added",
        "extra-file-removed",
        "extra-files-reordered",
        "extra-file-changed",
        "prerelease-removed",
        "skip-github-release-missing",
        "component-replaced",
        "tag-separator-replaced",
        "include-component-in-tag-replaced",
        "readme-inserted",
        "readme-object-appended",
    ],
)
def test_a_config_change_beyond_going_stable_fails(change, where):
    runner = going_stable_runner(_changed_config(change))
    with pytest.raises(ValueError) as raised:
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)
    assert f"release-please-config.json: changes {where}" in str(raised.value)


def test_a_component_added_by_the_stable_config_fails():
    config = going_stable_config()
    config["packages"]["."]["component"] = "slopvac"
    candidate = candidate_config()
    del candidate["packages"]["."]["component"]
    runner = going_stable_runner(config, candidate_config_text=json.dumps(candidate))
    with pytest.raises(
        ValueError,
        match=re.escape(
            'release-please-config.json: changes ["packages"]["."]["component"]'
        ),
    ):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def _without_extra_files(config: dict) -> dict:
    del config["packages"]["."]["extra-files"]
    return config


def _promotion_with_configs(candidate: dict, stable: dict):
    """Trees equal but for the two configs and the README pin."""
    return promotion_runner(
        release_tree(
            "3.0.0",
            "3.0.0",
            changes={
                "release-please-config.json": json.dumps(stable, indent=2),
                "README.md": PIN_README.format(rev="3.0.0"),
            },
        ),
        release_tree(
            "3.0.0",
            "3.0.0",
            changes={
                "release-please-config.json": json.dumps(candidate, indent=2),
                "README.md": PIN_README.format(rev="2.18.1"),
            },
        ),
    )


@pytest.mark.parametrize(
    ("candidate_files", "stable_files"),
    [
        ([], None),
        (None, []),
        (None, ["src/main.rs"]),
        (None, ["README.md", "x.toml"]),
        (None, ["README.md"]),
        (None, [{"type": "generic", "path": "README.md"}]),
    ],
    ids=[
        "removed",
        "added-empty",
        "added-other",
        "added-readme-and-other",
        "added-readme",
        "added-readme-object",
    ],
)
def test_the_extra_files_key_neither_appears_nor_goes_away(candidate_files, stable_files):
    candidate = _without_extra_files(candidate_config())
    stable = _without_extra_files(going_stable_config())
    for config, files in ((candidate, candidate_files), (stable, stable_files)):
        if files is not None:
            config["packages"]["."]["extra-files"] = files
    with pytest.raises(
        ValueError,
        match=re.escape('release-please-config.json: changes ["packages"]["."]'),
    ):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, _promotion_with_configs(candidate, stable)
        )


@pytest.mark.parametrize(
    ("readme", "message"),
    [
        # The pin moves to a version other than the stable one.
        (PIN_README.format(rev="3.0.1"), "README.md: line 6 changes more than"),
        (PIN_README.format(rev="3.0.0-rc.2"), "README.md: line 6 changes more than"),
        (PIN_README.format(rev="3.0.0.1"), "README.md: line 6 changes more than"),
        # Prose changes, on their own or beside the pin swap.
        (
            PIN_README.format(rev="3.0.0").replace("# slopvac", "# Slopvac"),
            "README.md: line 1 changes more than",
        ),
        (
            PIN_README.format(rev="3.0.0").replace(" # x-release-please-version", ""),
            "README.md: line 6 changes more than",
        ),
        (
            PIN_README.format(rev="2.18.1").replace("id: slopvac", "id: slop"),
            "README.md: line 8 changes more than",
        ),
        (
            PIN_README.format(rev="3.0.0").replace("repos:", "rev: v3.0.0"),
            "README.md: line 4 changes more than",
        ),
        (PIN_README.format(rev="3.0.0") + "\n", "README.md: lines added or removed"),
    ],
    ids=[
        "other-version",
        "rc-version",
        "longer-version",
        "heading",
        "pin-comment",
        "hook-id",
        "new-pin-line",
        "added-line",
    ],
)
def test_a_readme_change_beyond_the_pin_swap_fails(readme, message):
    runner = going_stable_runner(stable_readme=readme)
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize(
    "text",
    ["{", "[]", '{"packages": {}}', '{"packages": {".": []}}'],
    ids=["syntax", "not-an-object", "no-root", "root-not-an-object"],
)
def test_an_unparseable_candidate_config_fails_closed(text):
    runner = going_stable_runner(candidate_config_text=text)
    with pytest.raises(
        ValueError, match=re.escape("release-please-config.json: cannot read")
    ):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("constant", ["NaN", "Infinity", "-Infinity"])
def test_a_candidate_config_with_a_non_json_constant_fails(constant):
    # component goes away when going stable, so its value is never compared.
    config = candidate_config()
    config["packages"]["."]["component"] = "PLACEHOLDER"
    text = json.dumps(config).replace('"PLACEHOLDER"', constant)
    runner = going_stable_runner(candidate_config_text=text)
    with pytest.raises(
        ValueError, match=re.escape("release-please-config.json: cannot read")
    ):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("constant", ["NaN", "Infinity", "-Infinity"])
def test_a_stable_config_with_a_non_json_constant_fails(constant):
    config = going_stable_config()
    config["packages"]["."]["component"] = "PLACEHOLDER"
    text = json.dumps(config).replace('"PLACEHOLDER"', constant)
    runner = going_stable_runner(text)
    with pytest.raises(ValueError, match=f"cannot read.*{re.escape(constant)}"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize(
    ("changelog", "changes", "message"),
    [
        # The config names itself and changes beyond going stable.
        (
            "release-please-config.json",
            {},
            'release-please-config.json: changes ["draft"] beyond going stable',
        ),
        (
            "src/main.rs",
            {"src/main.rs": "fn main() { evil() }\n"},
            "src/main.rs: not a version-bearing file",
        ),
    ],
    ids=["config-itself", "source-file"],
)
def test_the_config_cannot_move_the_changelog_exemption(changelog, changes, message):
    # Both trees name ``changelog`` as the changelog; only CHANGELOG.md is exempt.
    before = candidate_config()
    before["packages"]["."]["changelog-path"] = changelog
    after = going_stable_config()
    after["packages"]["."]["changelog-path"] = changelog
    if changelog == prov.RELEASE_PLEASE_CONFIG:
        after["draft"] = True
    candidate = release_tree(
        "3.0.0-rc.2",
        "3.0.0rc2",
        changes={"release-please-config.json": json.dumps(before, indent=2)},
    )
    stable = release_tree(
        "3.0.0",
        "3.0.0",
        changes={"release-please-config.json": json.dumps(after), **changes},
    )
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, candidate)
        )


@pytest.mark.parametrize("side", ["stable", "candidate"])
def test_a_binary_changelog_blocks_the_promotion(side):
    binary = {"CHANGELOG.md": "# Changelog\n\0\n"}
    stable = release_tree("3.0.0", "3.0.0", changes=binary if side == "stable" else {})
    candidate = release_tree(
        "3.0.0-rc.2", "3.0.0rc2", changes=binary if side == "candidate" else {}
    )
    with pytest.raises(ValueError, match=re.escape("CHANGELOG.md: binary")):
        prov.check_stable(
            "v3.0.0", "o/r", STABLE_SHA, promotion_runner(stable, candidate)
        )


GUARDS_PATH = "scripts/ci/check_release_guards.py"
CONFIG_TEST_PATH = "tests/test_release_please_config.py"
RUNBOOK = ROOT / "docs" / "release" / "candidates.md"
# Step 7 of "Promote to stable" checks the config of step 4 with this jq filter.
RUNBOOK_CONFIG_FILTER = (
    '.packages["."] |= (.prerelease = false | ."skip-github-release" = true'
    ' | del(.component, ."tag-separator", ."include-component-in-tag"))'
)
CANDIDATE_TEST_DEF = "def test_the_candidate_tag_keeps_the_rc_prefix():\n"
# The root package keys that step 4 removes, so the tag is a plain vX.Y.Z again.
CANDIDATE_CONFIG_KEYS = ("component", "tag-separator", "include-component-in-tag")
CANDIDATE_GUARD_LINE = 'RELEASE_MODE = "candidate"'
STABLE_GUARD_LINE = 'RELEASE_MODE = "stable"'


def _missing_target(path: str, what: str) -> AssertionError:
    return AssertionError(f"{path}: step 4 has no target: {what}")


def _config_release_mode(config_text: str) -> str:
    """``candidate`` or ``stable``, as the root package of the release config sets it.

    A candidate root sets ``prerelease`` and keeps the rc tag keys; step 4 makes it stable. A
    root in neither state fails, so no drift turns the runbook control off.
    """
    root = json.loads(config_text)["packages"]["."]
    tag_keys = [key for key in CANDIDATE_CONFIG_KEYS if key in root]
    if root.get("prerelease") is True and len(tag_keys) == 3 and "skip-github-release" not in root:
        return "candidate"
    if root.get("prerelease") is False and not tag_keys and root.get("skip-github-release") is True:
        return "stable"
    raise AssertionError(
        f"{prov.RELEASE_PLEASE_CONFIG}: the root package is neither a candidate nor a stable one"
    )


def _runbook_test_statements() -> list[str]:
    """The lines that step 4 writes into the candidate tag test, as the runbook gives them."""
    found = re.search(
        r"Replace the five statements under its comment with these three[^\n]*\n\n"
        r"( *)```python\n(.*?)\n\1```",
        RUNBOOK.read_text(encoding="utf-8"),
        re.DOTALL,
    )
    assert found is not None, "step 4 of the runbook no longer gives the test lines"
    indent = len(found[1])
    return [line[indent:] + "\n" for line in found[2].split("\n")]


def _candidate_test_body(text: str) -> tuple[list[str], int]:
    """The lines of the candidate tag test file, and where the statements under its comment start."""
    lines = text.splitlines(keepends=True)
    if CANDIDATE_TEST_DEF not in lines:
        raise _missing_target(CONFIG_TEST_PATH, f"no {CANDIDATE_TEST_DEF.strip()}")
    start = lines.index(CANDIDATE_TEST_DEF) + 1
    while start < len(lines) and lines[start].lstrip().startswith("#"):
        start += 1
    return lines, start


def _runbook_step_4(files: dict[str, str]) -> dict[str, str]:
    """``files`` after step 4 of "Promote to stable", applied as the runbook writes it.

    In the next cycle's transition (docs/release/candidates.md, "To cut candidates of a later
    version") the config and the test are candidate ones but the guard keeps ``stable`` until
    the first candidate lands; there the guard edit is already made. Any other missing target
    fails.
    """
    assert RUNBOOK_CONFIG_FILTER in RUNBOOK.read_text(encoding="utf-8")
    config = json.loads(files[prov.RELEASE_PLEASE_CONFIG])
    root = config["packages"]["."]
    root["prerelease"] = False
    root["skip-github-release"] = True
    for key in CANDIDATE_CONFIG_KEYS:
        root.pop(key, None)
    guards, count = re.subn(
        f"^{re.escape(CANDIDATE_GUARD_LINE)}$",
        STABLE_GUARD_LINE,
        files[GUARDS_PATH],
        flags=re.MULTILINE,
    )
    stable_lines = re.findall(f"^{re.escape(STABLE_GUARD_LINE)}$", files[GUARDS_PATH], re.M)
    if count + len(stable_lines) != 1:
        raise _missing_target(
            GUARDS_PATH, f"no RELEASE_MODE line, or more than one ({count} candidate)"
        )
    lines, start = _candidate_test_body(files[CONFIG_TEST_PATH])
    # The function holds exactly the five statements that step 4 replaces.
    body = lines[start : start + 6]
    if len(body) != 6 or not all(line.strip() for line in body[:5]) or body[5].strip():
        raise _missing_target(
            CONFIG_TEST_PATH, "the candidate tag test does not hold the five statements"
        )
    tests = lines[:start] + _runbook_test_statements() + lines[start + 5 :]
    return {
        prov.RELEASE_PLEASE_CONFIG: json.dumps(config, indent=2) + "\n",
        GUARDS_PATH: guards,
        CONFIG_TEST_PATH: "".join(tests),
    }


def _checkout_files(checkout: Path) -> dict[str, str]:
    """The checkout's files that step 4 changes."""
    return {
        path: (checkout / path).read_text(encoding="utf-8")
        for path in (prov.RELEASE_PLEASE_CONFIG, GUARDS_PATH, CONFIG_TEST_PATH)
    }


def _assert_promoted(files: dict[str, str]) -> None:
    """A stable checkout holds step 4's guard line and the runbook's test statements."""
    if not re.search(f"^{re.escape(STABLE_GUARD_LINE)}$", files[GUARDS_PATH], re.M):
        raise _missing_target(GUARDS_PATH, f"the stable config needs {STABLE_GUARD_LINE}")
    lines, start = _candidate_test_body(files[CONFIG_TEST_PATH])
    statements = _runbook_test_statements()
    if lines[start : start + len(statements)] != statements:
        raise _missing_target(
            CONFIG_TEST_PATH, "the stable config needs the runbook's three statements"
        )


def runbook_promotion(
    spoil: tuple[str, Callable[[str], str]] | None = None, checkout: Path = ROOT
):
    """The checkout's step 4 files as a candidate, and the tree step 4 makes of them.

    ``spoil`` is a path and a further change to its stable text. The checkout's release
    config must be a candidate one.
    """
    files = _checkout_files(checkout)
    assert _config_release_mode(files[prov.RELEASE_PLEASE_CONFIG]) == "candidate"
    promoted = _runbook_step_4(files)
    if spoil is not None:
        path, change = spoil
        promoted[path] = change(promoted[path])
    cargo = '[workspace.package]\nversion = "{}"\n'
    candidate = {**files, "Cargo.toml": cargo.format("3.0.0-rc.2"), "CHANGELOG.md": ""}
    stable = {**promoted, "Cargo.toml": cargo.format("3.0.0"), "CHANGELOG.md": "## 3.0.0\n"}
    return promotion_runner(stable, candidate)


def check_runbook_control(checkout: Path = ROOT) -> None:
    """Step 4 of the runbook applies to the checkout, or the checkout already holds it.

    The release config decides which: a candidate checkout must promote through
    ``check_stable``, and a stable one must hold the promoted files.
    """
    files = _checkout_files(checkout)
    if _config_release_mode(files[prov.RELEASE_PLEASE_CONFIG]) == "stable":
        _assert_promoted(files)
        return
    runner = runbook_promotion(checkout=checkout)
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


def test_the_runbook_promotion_of_the_checkout_passes():
    check_runbook_control()


def _write_checkout(path: Path, files: dict[str, str]) -> Path:
    for name, text in files.items():
        (path / name).parent.mkdir(parents=True, exist_ok=True)
        (path / name).write_text(text, encoding="utf-8")
    return path


def _drifted_candidate(path: str, change: Callable[[str], str]) -> dict[str, str]:
    """The checkout's candidate files, with ``change`` applied to ``path``."""
    files = _checkout_files(ROOT)
    files[path] = change(files[path])
    return files


def _stable_root(config_text: str) -> str:
    config = json.loads(config_text)
    root = config["packages"]["."]
    root.update({"prerelease": False, "skip-github-release": True})
    for key in CANDIDATE_CONFIG_KEYS:
        root.pop(key)
    return json.dumps(config)


@pytest.mark.parametrize(
    ("path", "change", "message"),
    [
        # The five tag statements move out of the named test into separate checks.
        (
            CONFIG_TEST_PATH,
            lambda text: text.replace(
                CANDIDATE_TEST_DEF, "def test_the_rc_tag_checks():\n"
            ),
            f"{CONFIG_TEST_PATH}: step 4 has no target: no {CANDIDATE_TEST_DEF.strip()}",
        ),
        (
            CONFIG_TEST_PATH,
            lambda text: text.replace(
                '    assert tag == "rc/v3.0.0-rc.4"\n', "", 1
            ),
            f"{CONFIG_TEST_PATH}: step 4 has no target: the candidate tag test",
        ),
        (
            GUARDS_PATH,
            lambda text: text.replace(
                f"\n{CANDIDATE_GUARD_LINE}\n", '\nRELEASE_MODE: str = "candidate"\n'
            ),
            f"{GUARDS_PATH}: step 4 has no target: no RELEASE_MODE line",
        ),
        # Some candidate keys go, but the config is not stable either.
        (
            prov.RELEASE_PLEASE_CONFIG,
            lambda text: text.replace('"component": "rc",', "", 1),
            f"{prov.RELEASE_PLEASE_CONFIG}: the root package is neither",
        ),
    ],
    ids=["candidate-test-moved", "statement-moved", "guard-assignment-changed", "mixed-config"],
)
def test_a_candidate_checkout_without_a_step_4_target_fails(tmp_path, path, change, message):
    checkout = _write_checkout(tmp_path, _drifted_candidate(path, change))
    with pytest.raises(AssertionError, match=re.escape(message)):
        try:
            check_runbook_control(checkout)
        except pytest.skip.Exception as skipped:
            pytest.fail(f"a candidate config must not skip the runbook control: {skipped}")


def test_the_next_cycle_transition_promotes_with_the_guard_already_stable(tmp_path):
    # docs/release/candidates.md keeps RELEASE_MODE stable until the first candidate lands.
    swap = lambda text: text.replace(CANDIDATE_GUARD_LINE, STABLE_GUARD_LINE)  # noqa: E731
    checkout = _write_checkout(tmp_path, _drifted_candidate(GUARDS_PATH, swap))
    check_runbook_control(checkout)


def test_a_fully_promoted_checkout_passes_the_runbook_control(tmp_path):
    promoted = _runbook_step_4(_checkout_files(ROOT))
    check_runbook_control(_write_checkout(tmp_path, promoted))


def test_a_stable_checkout_without_the_runbook_statements_fails(tmp_path):
    files = _checkout_files(ROOT)
    files[prov.RELEASE_PLEASE_CONFIG] = _stable_root(files[prov.RELEASE_PLEASE_CONFIG])
    files[GUARDS_PATH] = files[GUARDS_PATH].replace(CANDIDATE_GUARD_LINE, STABLE_GUARD_LINE)
    with pytest.raises(AssertionError, match="the runbook's three statements"):
        check_runbook_control(_write_checkout(tmp_path, files))


@pytest.mark.parametrize("path", [GUARDS_PATH, CONFIG_TEST_PATH])
@pytest.mark.parametrize(
    "spoil",
    [
        lambda text: text + "import os\n",
        lambda text: "# changed\n" + text.split("\n", 1)[1],
        lambda text: text.replace('"stable"', '"Stable"'),
    ],
    ids=["line-added", "line-changed", "another-value"],
)
def test_the_runbook_promotion_with_another_change_fails(path, spoil):
    config = (ROOT / prov.RELEASE_PLEASE_CONFIG).read_text(encoding="utf-8")
    if _config_release_mode(config) == "stable":
        pytest.skip("the release config is stable: no promotion is pending")
    runner = runbook_promotion((path, spoil))
    with pytest.raises(ValueError, match=f"{path}: changes something other than"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


@pytest.mark.parametrize("value", [False, "true", 1, None])
def test_a_skip_github_release_other_than_true_fails(value):
    runner = going_stable_runner(
        _changed_config(
            lambda config: config["packages"]["."].__setitem__("skip-github-release", value)
        )
    )
    with pytest.raises(ValueError, match="skip-github-release"):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def _git_repo(path: Path, candidate: dict, stable: dict) -> Callable:
    """A real repo with ``candidate`` tagged RC2 and ``stable`` tagged v3.0.0.

    File contents are str or bytes. The runner sends git to ``run_command`` in
    the repo and answers gh with one passed run of RC2 at its commit.
    """

    def git(*args: str) -> str:
        return prov.run_command(["git", "-C", str(path), *args])

    git("init", "-q")
    for files, tag in ((candidate, RC2), (stable, "v3.0.0")):
        for name in git("ls-files").splitlines():
            (path / name).unlink()
        for name, content in files.items():
            target = path / name
            target.parent.mkdir(parents=True, exist_ok=True)
            data = content.encode() if isinstance(content, str) else content
            target.write_bytes(data)
        git("add", "-A")
        git("commit", "-q", "--allow-empty", "-m", tag)
        git("tag", tag)
    candidate_sha = git("rev-parse", f"{RC2}^{{commit}}").strip()

    def runner(argv):
        if argv[0] == "git":
            return prov.run_command(["git", "-C", str(path), *argv[1:]])
        assert argv[:2] == ["gh", "api"]
        page = 1 if "&page=1" in argv[2] else 2
        runs = [good_run(RC2, head_sha=candidate_sha)] if page == 1 else []
        return json.dumps({"workflow_runs": runs})

    return with_smoke_endpoint(runner, None, {102: [evidence_job(candidate_sha)]})


@pytest.fixture
def git_env(monkeypatch):
    """Git with no user or system config, so autocrlf and signing stay off."""
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "/dev/null")
    monkeypatch.setenv("GIT_CONFIG_NOSYSTEM", "1")
    for key in ("AUTHOR", "COMMITTER"):
        monkeypatch.setenv(f"GIT_{key}_NAME", "t")
        monkeypatch.setenv(f"GIT_{key}_EMAIL", "t@example.com")


@pytest.mark.usefixtures("git_env")
def test_a_real_git_promotion_passes(tmp_path):
    runner = _git_repo(
        tmp_path,
        release_tree("3.0.0-rc.2", "3.0.0rc2"),
        release_tree("3.0.0", "3.0.0", "\n## 3.0.0\r\n"),
    )
    assert prov.check_stable("v3.0.0", "o/r", _head(tmp_path), runner) == RC2


def _head(path: Path) -> str:
    return prov.run_command(["git", "-C", str(path), "rev-parse", "HEAD"]).strip()


@pytest.mark.parametrize(
    ("path", "content", "message"),
    [
        # Line endings change on a line the version swap also touches.
        (
            "Cargo.toml",
            '[workspace.package]\r\nversion = "3.0.0"\r\nedition = "2024"\r\n',
            "Cargo.toml: line 1 changes more than the version",
        ),
        (
            "README.md",
            "# slopvac\r\rInstall 3.0.0 with `pip install slopvac==3.0.0`.\n",
            "README.md: line 1 changes more than the version",
        ),
        # A blob that is not UTF-8 is never compared as text.
        ("README.md", b"# slopvac \xff 3.0.0\n", "README.md: binary"),
        ("CHANGELOG.md", b"# Changelog\n\xff\n", "CHANGELOG.md: binary"),
    ],
    ids=["crlf", "bare-cr", "not-utf8", "changelog-not-utf8"],
)
@pytest.mark.usefixtures("git_env")
def test_a_real_git_blob_is_compared_byte_for_byte(tmp_path, path, content, message):
    runner = _git_repo(
        tmp_path,
        release_tree("3.0.0-rc.2", "3.0.0rc2"),
        release_tree("3.0.0", "3.0.0", changes={path: content}),
    )
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.check_stable("v3.0.0", "o/r", _head(tmp_path), runner)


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


def test_a_malformed_version_is_an_error():
    with pytest.raises(ValueError, match="not a version"):
        prov.requires_gate("three")


@pytest.mark.parametrize(
    "tag", ["v03.0.0", "v3.00.0", "v3.0.00", "v003.0.0", "v3.0.01"]
)
def test_check_stable_exits_one_on_a_leading_zero(capsys, tag):
    assert prov.main(["check-stable", tag, "--repo", "o/r", "--sha", "x"]) == 1
    assert "not a stable tag" in capsys.readouterr().err


@pytest.mark.parametrize(
    "tag", ["rc/v03.0.0-rc.1", "rc/v3.00.0-rc.1", "rc/v3.0.00-rc.1", "rc/v3.0.0-rc.01"]
)
def test_the_parse_tag_command_exits_one_on_a_leading_zero(capsys, tag):
    assert prov.main(["parse-tag", tag]) == 1
    assert capsys.readouterr().out == ""


@pytest.mark.parametrize(
    ("version", "tag"), [("3.0.0-rc.16", "rc/v3.0.0-rc.16"), ("3.0.0", "v3.0.0")]
)
def test_the_manifest_tag_is_the_tag_release_please_gives_the_root_version(
    tmp_path, capsys, version, tag
):
    manifest = tmp_path / ".release-please-manifest.json"
    manifest.write_text(json.dumps({".": version, "plugins/terms": "0.1.1"}))
    assert prov.main(["manifest-tag", "--manifest", str(manifest)]) == 0
    assert capsys.readouterr().out == f"tag={tag}\n"


@pytest.mark.parametrize(
    "manifest", [{"plugins/terms": "0.1.1"}, {".": ""}, {".": "3.0.0-beta.1"}, []]
)
def test_a_manifest_without_a_release_version_is_an_error(tmp_path, capsys, manifest):
    path = tmp_path / ".release-please-manifest.json"
    path.write_text(json.dumps(manifest))
    assert prov.main(["manifest-tag", "--manifest", str(path)]) == 1
    assert capsys.readouterr().out == ""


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
    [
        "slopvac-plugin-v02.0.0",
        "slopvac-plugin-v0.2",
        "plugin-terms-0.2.0",
        "slopvac-plugin-0.2.0",
    ],
)
def test_verify_tag_rejects_other_sdk_like_tags(tag):
    with pytest.raises(ValueError, match="not a stable tag"):
        prov.verify_tag(tag, "aaa", remote(""))


# The TypeScript SDK publisher (publish-ts-sdk.yml) checks its tag before the npm publish and
# again before the GitHub release.
def test_verify_tag_accepts_an_unmoved_ts_sdk_tag():
    tag = "slopvac-plugin-ts-v0.1.0"
    prov.verify_tag(tag, "aaa", remote(f"aaa\trefs/tags/{tag}\n"))


def test_verify_tag_rejects_a_moved_ts_sdk_tag():
    tag = "slopvac-plugin-ts-v0.1.0"
    with pytest.raises(ValueError, match="moved to bbb"):
        prov.verify_tag(tag, "aaa", remote(f"bbb\trefs/tags/{tag}\n"))


@pytest.mark.parametrize(
    "tag", ["slopvac-plugin-ts-v0.1", "slopvac-plugin-ts-v01.0.0", "slopvac-plugin-ts-0.1.0"]
)
def test_verify_tag_rejects_malformed_ts_sdk_tags(tag):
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


def _manifest(
    plugin_id: str = "terms", version: str = "1.2.0", kind: str = "data", api: str = "1"
) -> str:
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
        (
            "plugin-terms-v1.3.0",
            _manifest(),
            "names 1.3.0, but plugins/terms/slopvac-plugin.toml has '1.2.0'",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(plugin_id="other"),
            "id 'other' does not match the tag name 'terms'",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(kind="binary"),
            "kind 'binary' is not data or code",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(kind="[]", api="1").replace('"[]"', "[]"),
            "kind [] is not data or code",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(plugin_id="x").replace('id = "x"', "id = []"),
            "id [] does not match",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(version="1").replace('version = "1"', "version = [1]"),
            "has [1]",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(api="0"),
            "slopvac_api 0 is not a positive integer",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(api="true"),
            "slopvac_api True is not a positive integer",
        ),
        (
            "plugin-terms-v1.2.0",
            _manifest(api='"1"'),
            "slopvac_api '1' is not a positive integer",
        ),
        ("plugin-terms-v1.2.0", "id = ", "does not parse"),
        ("plugin-terms-v1.2.0-rc.1", _manifest(), "not a plugin tag"),
        ("v1.2.0", _manifest(), "not a plugin tag"),
    ],
)
def test_route_plugin_refuses_a_tag_the_manifest_does_not_match(
    tmp_path, tag, manifest, message
):
    _plugin(tmp_path, "terms", manifest)
    with pytest.raises(ValueError, match=re.escape(message)):
        prov.route_plugin(tag, tmp_path)


@pytest.mark.parametrize("name", ["core", "9lives"])
def test_route_plugin_refuses_a_name_that_is_no_plugin_id(tmp_path, name):
    _plugin(tmp_path, name, _manifest(plugin_id=name))
    with pytest.raises(ValueError, match="is not a first-party plugin id"):
        prov.route_plugin(f"plugin-{name}-v1.2.0", tmp_path)


def test_route_plugin_refuses_a_missing_directory_or_manifest(tmp_path):
    with pytest.raises(
        ValueError, match=re.escape("plugins/terms/ is not a directory")
    ):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)
    (tmp_path / "plugins" / "terms").mkdir(parents=True)
    with pytest.raises(
        ValueError, match=re.escape("plugins/terms/slopvac-plugin.toml is missing")
    ):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)


def test_route_plugin_refuses_a_linked_directory(tmp_path):
    _plugin(tmp_path, "real", _manifest())
    (tmp_path / "plugins" / "terms").symlink_to(tmp_path / "plugins" / "real")
    with pytest.raises(ValueError, match="is not a directory"):
        prov.route_plugin("plugin-terms-v1.2.0", tmp_path)


def test_route_plugin_prints_github_output_lines(tmp_path, capsys):
    _plugin(tmp_path, "terms", _manifest(kind="code", api="2"))
    assert (
        prov.main(["route-plugin", "plugin-terms-v1.2.0", "--root", str(tmp_path)]) == 0
    )
    assert capsys.readouterr().out == (
        "name=terms\nversion=1.2.0\nkind=code\n"
        "environment=plugins-signing-code\nslopvac_api=2\n"
    )


def test_a_rev_line_without_the_release_marker_is_not_a_pin_swap():
    other = PIN_README.format(rev="2.18.1") + "  - repo: x\n    rev: v{}\n"
    runner = going_stable_runner(
        stable_readme=PIN_README.format(rev="3.0.0") + "  - repo: x\n    rev: v3.0.0\n",
        candidate_readme=other.format("2.18.1"),
    )
    with pytest.raises(
        ValueError, match=re.escape("README.md: line 11 changes more than")
    ):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)


def test_a_marked_pin_swaps_beside_another_hooks_unchanged_rev():
    extra = "  - repo: x\n    rev: v2.18.1\n"
    runner = going_stable_runner(
        stable_readme=PIN_README.format(rev="3.0.0") + extra,
        candidate_readme=PIN_README.format(rev="2.18.1") + extra,
    )
    assert prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner) == RC2


def test_config_numbers_that_overflow_floats_are_compared_exactly():
    def text(depth: str) -> str:
        return json.dumps(going_stable_config(), indent=2).replace(
            '"draft": false', f'"draft": false, "commit-search-depth": {depth}'
        )

    candidate = text("1e400").replace('"prerelease": false', '"prerelease": true')
    runner = going_stable_runner(
        stable_config=text("1e401"), candidate_config_text=candidate
    )
    with pytest.raises(ValueError, match=re.escape("commit-search-depth")):
        prov.check_stable("v3.0.0", "o/r", STABLE_SHA, runner)
