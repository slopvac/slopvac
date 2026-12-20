"""Offline tests for the document-producing curation handlers.

`curate.api` and `lib.http_get` are replaced with a fake GitHub, so nothing
touches the network. Expected values are worked out by hand from the fixture.
"""

from __future__ import annotations

import base64
import hashlib
import json

import pytest

from evals import corpuslib as lib
from evals import curate

REPO = "o/r"
PIN = "a" * 40  # last commit before the cutoff; the repository licence is read here
OTHER = "b" * 40  # a different commit in the same repository
PIN_DATE = "2022-10-29"
BASIS = "github license API at the revision"
WORDS = " ".join(["word"] * 200)


def _commit(sha, date, message="x", parents=1):
    return {
        "sha": sha,
        "commit": {"committer": {"date": f"{date}T10:00:00Z"}, "message": message},
        "parents": [{}] * parents,
        "author": {"type": "User"},
    }


class FakeGitHub:
    """Canned GitHub API. `licences` maps a commit to its SPDX id at that commit."""

    def __init__(self, licences, *, private=False, repo_license="GPL-3.0-only"):
        self.licences = licences
        self.private = private
        self.repo_license = repo_license
        self.commits = [_commit(PIN, PIN_DATE)]
        self.path_commits = []
        self.tree = []
        self.issues = []
        self.raw: dict[str, bytes] = {}
        self.calls: list[str] = []

    def api(self, endpoint, **params):
        self.calls.append(endpoint)
        if endpoint == f"repos/{REPO}":
            return {
                "private": self.private,
                "visibility": "private" if self.private else "public",
                "fork": False,
                "license": {"spdx_id": self.repo_license},
            }
        if endpoint == f"repos/{REPO}/license":
            spdx = self.licences.get(params["ref"])
            if spdx is None:
                raise lib.FetchError("GET license failed: HTTP Error 404")
            body = base64.b64encode(b"Copyright (c) 2020 Example").decode()
            return {"license": {"spdx_id": spdx}, "content": body}
        if endpoint == f"repos/{REPO}/commits":
            if "path" in params:
                return self.path_commits
            if params.get("per_page") == 1:
                return self.commits[:1]
            return self.commits if params.get("page", 1) == 1 else []
        if endpoint.startswith(f"repos/{REPO}/git/trees/"):
            return {"tree": self.tree}
        if endpoint == "search/issues":
            return {"items": self.issues}
        raise AssertionError(f"unexpected endpoint {endpoint}")

    def http_get(self, url, token=None, retries=4):
        return self.raw[url]


def install(monkeypatch, fake):
    monkeypatch.setattr(curate, "api", fake.api)
    monkeypatch.setattr(lib, "http_get", fake.http_get)
    monkeypatch.setattr(curate.time, "sleep", lambda _s: None)


def prov(revision, date_source="commit.committer.date", basis=BASIS):
    return {
        "date_source": date_source,
        "license_revision": revision,
        "license_basis": basis,
    }


# --- files -----------------------------------------------------------------


def files_fixture(monkeypatch, licences):
    fake = FakeGitHub(licences)
    fake.tree = [{"path": "docs/a.md", "type": "blob", "size": 5000}]
    fake.raw[lib.raw_url(REPO, PIN, "docs/a.md")] = WORDS.encode()
    install(monkeypatch, fake)
    return fake


SPEC_FILES = {"repo": REPO, "genre": "readmes", "format": "markdown", "min_bytes": 1}


def test_files_record_the_repository_licence_at_the_pinned_revision(monkeypatch):
    files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    [(doc, _)] = curate.curate_files(SPEC_FILES, {})
    assert (doc["license"], doc["date"]) == ("Apache-2.0", PIN_DATE)
    assert doc["provenance"] == prov(PIN)


def test_a_source_override_is_recorded_as_the_licence_basis(monkeypatch):
    files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    [(doc, _)] = curate.curate_files({**SPEC_FILES, "license": "CC-BY-4.0"}, {})
    assert doc["license"] == "CC-BY-4.0"
    assert doc["provenance"]["license_basis"] == "sources.toml override"


def test_files_error_when_the_licence_lookup_at_the_pin_fails(monkeypatch):
    files_fixture(monkeypatch, {})  # no licence at the pin; HEAD must not be tried
    with pytest.raises(RuntimeError, match="no SPDX licence"):
        curate.curate_files(SPEC_FILES, {})


# --- commits ---------------------------------------------------------------


def commits_fixture(monkeypatch, licences):
    fake = FakeGitHub(licences)
    message = "Subject\n\n" + "b" * 400
    fake.commits = [_commit(PIN, PIN_DATE), _commit(OTHER, "2021-03-04", message)]
    install(monkeypatch, fake)
    return fake


def test_a_commit_takes_the_licence_and_date_of_its_own_commit(monkeypatch):
    commits_fixture(monkeypatch, {PIN: "Apache-2.0", OTHER: "MIT"})
    [(doc, _)] = curate.curate_commits({"repo": REPO, "count": 5}, {})
    assert (doc["license"], doc["date"]) == ("MIT", "2021-03-04")
    assert doc["provenance"] == prov(OTHER)


def test_a_commit_errors_when_the_lookup_at_its_commit_fails(monkeypatch):
    commits_fixture(monkeypatch, {PIN: "Apache-2.0"})  # the pin has one, OTHER none
    with pytest.raises(RuntimeError, match="no SPDX licence"):
        curate.curate_commits({"repo": REPO, "count": 5}, {})


# --- pull requests ---------------------------------------------------------


def test_a_pull_request_is_dated_by_creation_at_the_repository_pin(monkeypatch):
    fake = FakeGitHub({PIN: "MIT"})
    fake.issues = [
        {
            "number": 7,
            "title": "Title",
            "body": "body " * 20,
            "user": {"type": "User"},
            "html_url": f"https://github.com/{REPO}/pull/7",
            "created_at": "2022-05-06T01:02:03Z",
        }
    ]
    install(monkeypatch, fake)
    [(doc, _)] = curate.curate_prs({"repo": REPO, "min_body": 10}, {})
    assert (doc["license"], doc["date"]) == ("MIT", "2022-05-06")
    assert doc["provenance"] == prov(PIN, "pull_request.created_at")


# --- stated-LLM JSON -------------------------------------------------------


def test_stated_llm_documents_record_the_latest_pin_as_licence_revision(monkeypatch):
    fake = FakeGitHub({PIN: "MIT"})
    path = "d/m.json"
    fake.raw[lib.raw_url(REPO, PIN, path)] = json.dumps(
        [{"output": "one two three four five six", "generator": "m"}]
    ).encode()
    install(monkeypatch, fake)
    spec = {"repo": REPO, "path": "d/{model}.json", "models": ["m"], "min_words": 5}
    [(doc, _)] = curate.curate_stated_llm(spec, {})
    assert (doc["license"], doc["date"]) == ("MIT", PIN_DATE)
    assert doc["provenance"] == prov(PIN)


# --- diagrams --------------------------------------------------------------

DIAGRAM = "```mermaid\n" + WORDS + "\n"


def diagram_fixture(monkeypatch, tmp_path, licences, **kwargs):
    fake = FakeGitHub(licences, **kwargs)
    fake.path_commits = [_commit(OTHER, "2021-03-04")]
    fake.raw[lib.raw_url(REPO, OTHER, "a.md")] = DIAGRAM.encode()
    candidates = tmp_path / "candidates.json"
    candidates.write_text(json.dumps([["md", REPO, "a.md"]]))
    monkeypatch.setattr(curate, "DIAGRAM_CANDIDATES", candidates)
    install(monkeypatch, fake)
    return fake


SPEC_DIAGRAMS = {"kind": "md", "count": 5}


def test_a_diagram_takes_the_licence_at_its_own_commit_not_the_repository_one(
    monkeypatch, tmp_path
):
    # Repository metadata says GPL today; the file's commit carried MIT.
    diagram_fixture(monkeypatch, tmp_path, {OTHER: "MIT"})
    repos: dict = {}
    [(doc, _)] = curate.curate_diagrams(SPEC_DIAGRAMS, repos)
    assert (doc["license"], doc["date"]) == ("MIT", "2021-03-04")
    assert doc["provenance"] == prov(OTHER)
    assert repos[REPO]["public"] is True


def test_a_diagram_with_no_licence_at_its_commit_is_skipped(monkeypatch, tmp_path):
    diagram_fixture(monkeypatch, tmp_path, {}, repo_license="MIT")
    assert curate.curate_diagrams(SPEC_DIAGRAMS, {}) == []


def test_a_diagram_from_a_private_repository_is_denied(monkeypatch, tmp_path):
    fake = diagram_fixture(monkeypatch, tmp_path, {OTHER: "MIT"}, private=True)
    repos: dict = {}
    assert curate.curate_diagrams(SPEC_DIAGRAMS, repos) == []
    assert repos == {}
    assert f"repos/{REPO}/commits" not in fake.calls


# --- --only merges into the existing manifest ------------------------------


def test_only_keeps_unselected_records_files_and_repos(monkeypatch, tmp_path):
    files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    corpus = tmp_path / "corpus"
    kept_file = corpus / "readmes" / "kept.corpus"
    kept_file.parent.mkdir(parents=True)
    kept_file.write_text("kept\n")
    kept_doc = {
        "id": "readmes.x.kept.000000",
        "origin": "human",
        "committed": True,
        "path": "corpus/readmes/kept.corpus",
        "source": {"repo": "x/y"},
    }
    old = {
        "schema": 1,
        "derived": {"bank_sha256": "d"},
        "repos": {"x/y": {"url": "https://github.com/x/y"}},
        "documents": [kept_doc],
    }
    sources = tmp_path / "sources.toml"
    sources.write_text(
        '[[source]]\nname = "new one"\nrepo = "o/r"\ngenre = "readmes"\n'
        'format = "markdown"\nmin_bytes = 1\n'
        '[[source]]\nname = "other"\nrepo = "x/y"\ngenre = "readmes"\nformat = "markdown"\n'
    )
    written: dict = {}
    monkeypatch.setattr(curate, "SOURCES", sources)
    monkeypatch.setattr(curate, "CORPUS", corpus)
    monkeypatch.setattr(lib, "EVALS_DIR", tmp_path)
    monkeypatch.setattr(lib, "MANIFEST_PATH", tmp_path / "manifest.json")
    (tmp_path / "manifest.json").write_text("{}")
    monkeypatch.setattr(lib, "load_manifest", lambda *a: json.loads(json.dumps(old)))
    monkeypatch.setattr(lib, "dump_manifest", lambda m, *a: written.update(m))
    monkeypatch.setattr(lib, "validate_manifest", lambda m: [])
    monkeypatch.setattr(lib, "github_token", lambda **k: "t")

    assert curate.main(["--only", "new one"]) == 0

    assert kept_file.read_text() == "kept\n"
    assert written["derived"] == old["derived"]
    assert written["repos"]["x/y"] == old["repos"]["x/y"]
    assert REPO in written["repos"]
    ids = [d["id"] for d in written["documents"]]
    assert kept_doc in written["documents"]
    assert len(ids) == 2
    new = next(d for d in written["documents"] if d["id"] != kept_doc["id"])
    assert (tmp_path / new["path"]).exists()


def test_contains_keeps_only_files_whose_text_matches(monkeypatch):
    fake = files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    fake.tree.append({"path": "docs/b.md", "type": "blob", "size": 5000})
    fake.raw[lib.raw_url(REPO, PIN, "docs/b.md")] = (
        WORDS + " Value-Added Reseller"
    ).encode()
    got = curate.curate_files({**SPEC_FILES, "contains": r"Value-Added"}, {})
    assert [doc["source"]["path"] for doc, _ in got] == ["docs/b.md"]
    assert len(curate.curate_files(SPEC_FILES, {})) == 2


def test_a_source_copyright_replaces_the_line_from_the_licence_file(monkeypatch):
    files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    repos: dict = {}
    curate.curate_files(
        {**SPEC_FILES, "copyright": "Copyright (c) Example Inc."}, repos
    )
    assert repos[REPO]["copyright"] == "Copyright (c) Example Inc."


def test_only_refuses_without_a_manifest_and_writes_nothing(monkeypatch, tmp_path):
    files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    monkeypatch.setattr(lib, "MANIFEST_PATH", tmp_path / "manifest.json")
    monkeypatch.setattr(curate, "CORPUS", tmp_path / "corpus")
    monkeypatch.setattr(lib, "github_token", lambda **k: "t")
    assert curate.main(["--only", "x"]) == 2
    assert list(tmp_path.iterdir()) == []


def test_an_invalid_manifest_is_not_written(monkeypatch, tmp_path):
    # Real validation: a document with no SPDX licence fails, so nothing is written.
    fake = files_fixture(monkeypatch, {PIN: "Apache-2.0"})
    sources = tmp_path / "sources.toml"
    sources.write_text(
        '[[source]]\nname = "s"\nrepo = "o/r"\ngenre = "poetry"\n'
        'format = "markdown"\nmin_bytes = 1\n'
    )
    monkeypatch.setattr(curate, "SOURCES", sources)
    monkeypatch.setattr(curate, "CORPUS", tmp_path / "corpus")
    monkeypatch.setattr(lib, "EVALS_DIR", tmp_path)
    monkeypatch.setattr(lib, "MANIFEST_PATH", tmp_path / "manifest.json")
    monkeypatch.setattr(lib, "github_token", lambda **k: "t")
    assert fake.tree
    assert curate.main([]) == 1
    assert sorted(p.name for p in tmp_path.iterdir()) == ["sources.toml"]


# --- JSON line slices ------------------------------------------------------

FLAT = (
    "{\n" + "".join(f'    "k{i}": "{WORDS[:60]} {i}",\n' for i in range(40)) + '    "end": "x"\n}\n'
)
SPEC_JSON = {
    "repo": REPO,
    "genre": "ui-strings",
    "format": "json",
    "min_bytes": 1,
    "min_words": 1,
    "paths": ["i18n/en.json"],
    "trunc_bytes": 1000,
}


def json_fixture(monkeypatch):
    fake = FakeGitHub({PIN: "Apache-2.0"})
    fake.tree = [{"path": "i18n/en.json", "type": "blob", "size": len(FLAT)}]
    fake.raw[lib.raw_url(REPO, PIN, "i18n/en.json")] = FLAT.encode()
    install(monkeypatch, fake)
    return fake


def test_a_truncated_json_slice_does_not_parse_without_close_json(monkeypatch):
    json_fixture(monkeypatch)
    [(doc, text)] = curate.curate_files(SPEC_JSON, {})
    assert "close_json" not in doc["source"]
    with pytest.raises(json.JSONDecodeError):
        json.loads(text)


def test_close_json_closes_the_slice_after_its_last_complete_entry(monkeypatch):
    json_fixture(monkeypatch)
    [(doc, text)] = curate.curate_files({**SPEC_JSON, "close_json": True}, {})
    first, last = doc["source"]["lines"]
    assert first == 1 and last < FLAT.count("\n")
    assert doc["source"]["close_json"] is True
    data = json.loads(text)
    kept = FLAT.split("\n")[first - 1 : last]
    # Only the last comma goes and one brace comes: every kept entry, nothing else.
    assert len(data) == len(kept) - 1
    assert text == "\n".join(kept)[:-1] + "\n}\n"
    assert doc["sha256"] == lib.sha256_text(text)


def test_fetch_cuts_the_recorded_close_json_text_from_upstream_bytes(
    monkeypatch, tmp_path
):
    json_fixture(monkeypatch)
    [(doc, text)] = curate.curate_files({**SPEC_JSON, "close_json": True}, {})
    # Fake upstream bytes in the raw cache, keyed as `_cached_get` keys them.
    url = doc["source"]["url"]
    (tmp_path / hashlib.sha256(url.encode()).hexdigest()).write_bytes(FLAT.encode())
    fetched = lib.fetch_text(doc, None, tmp_path)
    assert lib.sha256_text(fetched) == doc["sha256"]


def test_close_json_keeps_valid_trailing_whitespace_after_the_comma():
    assert lib.close_json('{\n    "a": "b", \t\r\n') == '{\n    "a": "b"\n}\n'


def test_close_json_refuses_a_non_breaking_space_after_the_comma():
    with pytest.raises(lib.CloseJsonError):
        lib.close_json('{\n    "a": "b",\u00a0\n')


JSON_SOURCE = (
    '[[source]]\nname = "j"\nrepo = "o/r"\ngenre = "ui-strings"\n'
    'format = "json"\nmin_bytes = 1\nmin_words = 1\n'
    'paths = ["i18n/en.json"]\n'
)


def run_main_untouched(monkeypatch, tmp_path, fake, toml):
    """Run `curate.main` over `toml`; it must fail and leave the tree as it was."""
    sources = tmp_path / "sources.toml"
    sources.write_text(toml)
    corpus = tmp_path / "corpus"
    kept = corpus / "ui-strings" / "old.corpus"
    kept.parent.mkdir(parents=True)
    kept.write_text("old\n")
    manifest = tmp_path / "manifest.json"
    manifest.write_text('{"documents": []}')
    monkeypatch.setattr(curate, "SOURCES", sources)
    monkeypatch.setattr(curate, "CORPUS", corpus)
    monkeypatch.setattr(lib, "EVALS_DIR", tmp_path)
    monkeypatch.setattr(lib, "MANIFEST_PATH", manifest)
    monkeypatch.setattr(lib, "load_manifest", lambda *a: {"documents": []})
    monkeypatch.setattr(lib, "dump_manifest", lambda m, *a: manifest.write_text("new"))
    monkeypatch.setattr(lib, "github_token", lambda **k: "t")
    assert curate.main([]) == 1
    assert kept.read_text() == "old\n"
    assert manifest.read_text() == '{"documents": []}'
    assert sorted(p.name for p in corpus.rglob("*")) == ["old.corpus", "ui-strings"]


def test_a_close_json_failure_stops_curation_before_any_write(monkeypatch, tmp_path):
    fake = json_fixture(monkeypatch)
    nested = "{\n" + '    "n": {\n' + FLAT[2:].replace("\n}\n", "\n    }\n}\n")
    fake.raw[lib.raw_url(REPO, PIN, "i18n/en.json")] = nested.encode()
    toml = JSON_SOURCE + "trunc_bytes = 1000\nclose_json = true\n"
    run_main_untouched(monkeypatch, tmp_path, fake, toml)


def test_an_integer_past_the_digit_limit_stops_curation(monkeypatch, tmp_path):
    fake = json_fixture(monkeypatch)
    huge = "{\n" + f'    "n": {"1" * 4301},\n' + FLAT[2:]
    fake.raw[lib.raw_url(REPO, PIN, "i18n/en.json")] = huge.encode()
    toml = JSON_SOURCE + "trunc_bytes = 6000\nclose_json = true\n"
    run_main_untouched(monkeypatch, tmp_path, fake, toml)


@pytest.mark.parametrize(
    "extra",
    [
        'trunc_bytes = 1000\nclose_json = "false"\n',
        "close_json = true\n",
        'trunc_bytes = "1000"\nclose_json = true\n',
        "trunc_bytes = 1000\nmax_lines = 2\nclose_json = true\n",
    ],
    ids=["string-flag", "no-trunc-bytes", "string-trunc-bytes", "with-max-lines"],
)
def test_an_inapplicable_close_json_is_refused_before_any_fetch(
    monkeypatch, tmp_path, extra
):
    fake = json_fixture(monkeypatch)
    run_main_untouched(monkeypatch, tmp_path, fake, JSON_SOURCE + extra)
    assert fake.calls == []


def test_close_json_keeps_a_slice_without_a_trailing_comma_byte_for_byte():
    text = '{\n    "a": "b"  \n\n'
    assert lib.close_json(text) == text + "}\n"


def test_close_json_refuses_a_slice_that_ends_inside_a_value():
    with pytest.raises(lib.FetchError, match="close_json"):
        lib.close_json('{\n    "a": {\n        "b": "c",\n')
