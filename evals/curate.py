"""Build `manifest.json` from `sources.toml` (maintainers only; needs network).

    python -m evals.curate                 # discover, hash, write manifest + files
    python -m evals.curate --dry-run       # print counts only
    python -m evals.curate --only NAME     # re-curate matching sources, keep the rest

Selection is deterministic for a given upstream state: every random choice
seeds from `SEED` plus the source identity, and every source is pinned to the
last commit before the cutoff. Re-running does not move a pin. Derived
documents (`seeded-defect`, `clean-control`, `rewrite-pair`, `model-twin`) are
added by `evals.build_derived`, not here.
"""

from __future__ import annotations

import argparse
import base64
import datetime
import hashlib
import json
import random
import re
import sys
import time
import tomllib
import urllib.parse
from concurrent.futures import ThreadPoolExecutor
from typing import Any

from . import corpuslib as lib

SEED = "slopvac-evals-1"
CUTOFF_ISO = lib.HUMAN_CUTOFF + "T00:00:00Z"
API = "https://api.github.com"
SOURCES = lib.EVALS_DIR / "sources.toml"
DIAGRAM_CANDIDATES = lib.EVALS_DIR / "candidates-diagrams.json"
CORPUS = lib.EVALS_DIR / "corpus"
DERIVED_ORIGINS = ("seeded-defect", "clean-control", "rewrite-pair", "model-twin")

TOKEN: str | None = None


def api(endpoint: str, **params: Any) -> Any:
    query = urllib.parse.urlencode(params)
    url = f"{API}/{endpoint}" + (f"?{query}" if query else "")
    return json.loads(lib.http_get(url, TOKEN))


def slug(text: str, limit: int = 48) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")[:limit].strip("-")


def doc_id(genre: str, repo: str, key: str) -> str:
    digest = hashlib.sha256(f"{repo}|{key}".encode()).hexdigest()[:6]
    return f"{genre}.{slug(repo.replace('/', '-'), 40)}.{slug(key)}.{digest}"


def spdx_or_none(value: str | None) -> str | None:
    return None if value in (None, "NOASSERTION", "other") else value


def pin_repo(
    repo: str, repos: dict[str, Any], *, latest: bool = False
) -> dict[str, Any]:
    """Resolve the pin, licence and copyright line once per repo.

    Human sources pin the last commit before the cutoff. Stated-LLM sources
    postdate it by design and pin the latest commit.
    """
    if repo in repos:
        return repos[repo]
    public = public_check(repo)
    params: dict[str, Any] = {"per_page": 1}
    if not latest:
        params["until"] = CUTOFF_ISO
    commits = api(f"repos/{repo}/commits", **params)
    if not commits:
        raise RuntimeError(f"{repo}: no commit before {CUTOFF_ISO}")
    sha = commits[0]["sha"]
    date = commits[0]["commit"]["committer"]["date"][:10]
    licence, content = license_at(repo, sha)
    copyright_line = None
    for line in (content or "").splitlines():
        if re.match(r"\s*(copyright|\(c\))", line, re.IGNORECASE) and len(line) < 200:
            copyright_line = line.strip()
            break
    repos[repo] = {
        "url": f"https://github.com/{repo}",
        "commit": sha,
        "commit_date": date,
        "license": licence,
        "license_revision": sha,
        "copyright": copyright_line or f"The {repo} authors",
        **public,
    }
    return repos[repo]


def today() -> str:
    return datetime.datetime.now(datetime.UTC).date().isoformat()


def public_check(repo: str) -> dict[str, Any]:
    """Check at curation time that `repo` is public; raise before anything is read."""
    return lib.public_record(repo, api(f"repos/{repo}"), today())


def license_at(repo: str, sha: str) -> tuple[str | None, str | None]:
    """Return the SPDX id and licence text at commit `sha`, never at HEAD.

    A repository with no licence file at that commit gives (None, None); the
    caller must then supply a licence in `sources.toml` or drop the source.
    """
    try:
        info = api(f"repos/{repo}/license", ref=sha)
    except lib.FetchError:
        return None, None
    content = base64.b64decode(info["content"]).decode("utf-8", "replace")
    return spdx_or_none(info["license"]["spdx_id"]), content


def provenance(spec: dict[str, Any], revision: str, date_source: str) -> dict[str, str]:
    """The per-document record of where the licence and date came from."""
    return {
        "date_source": date_source,
        "license_revision": revision,
        "license_basis": "sources.toml override"
        if spec.get("license")
        else "github license API at the revision",
    }


def make_doc(
    *,
    genre: str,
    origin: str,
    fmt: str,
    repo: str,
    licence: str | None,
    key: str,
    source: dict[str, Any],
    text: str,
    date: str,
    prov: dict[str, str],
) -> dict[str, Any]:
    if licence is None:
        raise RuntimeError(f"{repo}: no SPDX licence; set license in sources.toml")
    ident = doc_id(genre, repo, key)
    size = len(lib.normalise(text).encode())
    committed = lib.may_commit(licence, genre) and size <= lib.MAX_COMMITTED_BYTES
    doc: dict[str, Any] = {
        "id": ident,
        "genre": genre,
        "origin": origin,
        "format": fmt,
        "license": licence,
        "date": date,
        "provenance": prov,
        "source": source,
        "sha256": lib.sha256_text(text),
        "bytes": size,
        "words": len(text.split()),
        "committed": committed,
    }
    if committed:
        doc["path"] = f"corpus/{genre}/{ident}.corpus"
    return doc


def write_committed(doc: dict[str, Any], text: str) -> None:
    if doc["committed"]:
        path = lib.committed_file(doc)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(lib.normalise(text), encoding="utf-8")


Curated = list[tuple[dict[str, Any], str]]


def _candidate_entries(spec: dict[str, Any], tree: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The blobs of `tree` that the spec names or its filters keep."""
    suffixes = tuple(spec.get("suffix", [".md"]))
    must = re.compile(spec["must"]) if "must" in spec else None
    skip = re.compile(spec["skip"]) if "skip" in spec else None
    if "paths" in spec:
        return [t for t in tree if t["path"] in spec["paths"] and t["type"] == "blob"]
    return [
        t
        for t in tree
        if t["type"] == "blob"
        and t["path"].startswith(spec.get("prefix", ""))
        and t["path"].endswith(suffixes)
        and spec.get("min_bytes", 2500) <= t.get("size", 0) <= spec.get("max_bytes", 400_000)
        and (not must or must.search(t["path"]))
        and not (skip and skip.search(t["path"]))
    ]


def _line_range(spec: dict[str, Any], text: str, rng: random.Random) -> list[int] | None:
    """The 1-based line window to keep when the spec caps lines or bytes, else None."""
    max_lines = spec.get("max_lines")
    trunc = spec.get("trunc_bytes")
    all_lines = text.split("\n")
    if max_lines and len(all_lines) > max_lines:
        start = rng.randint(1, len(all_lines) - max_lines + 1)
        return [start, start + max_lines - 1]
    if trunc and len(text.encode()) > trunc:
        used = n = 0
        for n, line in enumerate(all_lines, 1):
            used += len(line.encode()) + 1
            if used > trunc:
                n -= 1
                break
        return [1, max(n, 1)]
    return None


def curate_files(spec: dict[str, Any], repos: dict[str, Any]) -> Curated:
    repo = spec["repo"]
    info = pin_repo(repo, repos)
    if "copyright" in spec:
        # The licence file holds no usable line, or names the prose licence's
        # holder but not the one the code licence names; NOTICE prints this.
        info["copyright"] = spec["copyright"]
    tree = api(f"repos/{repo}/git/trees/{info['commit']}", recursive=1)["tree"]
    entries = _candidate_entries(spec, tree)
    entries.sort(key=lambda t: t["path"])
    # `contains` keeps only files whose text matches it. It joins the seed, so a
    # filtered source draws apart from an unfiltered one over the same tree.
    contains = re.compile(spec["contains"]) if "contains" in spec else None
    seed = f"{SEED}|{repo}|{spec.get('prefix', '')}|{spec['genre']}"
    rng = random.Random(seed + (f"|{spec['contains']}" if contains else ""))
    rng.shuffle(entries)
    per_dir: dict[str, int] = {}
    out: Curated = []
    for entry in entries:
        if len(out) >= spec.get("count", 5):
            break
        parent = entry["path"].rsplit("/", 1)[0]
        if per_dir.get(parent, 0) >= spec.get("per_dir", 3):
            continue
        url = lib.raw_url(repo, info["commit"], entry["path"])
        try:
            text = lib.normalise(lib.http_get(url).decode("utf-8"))
        except (lib.FetchError, UnicodeDecodeError):
            continue
        lines_range = _line_range(spec, text, rng)
        cut: dict[str, Any] = {"lines": lines_range}
        if lines_range and spec.get("close_json"):
            cut["close_json"] = True
        if lines_range:
            text = lib.slice_text(text, cut)
        if len(text.split()) < spec.get("min_words", 150):
            continue
        if contains and not contains.search(text):
            continue
        per_dir[parent] = per_dir.get(parent, 0) + 1
        source: dict[str, Any] = {
            "type": "github-file",
            "repo": repo,
            "commit": info["commit"],
            "path": entry["path"],
            "url": url,
        }
        if lines_range:
            source.update(cut)
        key = entry["path"] + (f"-{lines_range[0]}" if lines_range else "")
        doc = make_doc(
            genre=spec["genre"],
            origin="human",
            fmt=spec["format"],
            repo=repo,
            licence=spec.get("license") or info["license"],
            key=key,
            source=source,
            text=text,
            date=info["commit_date"],
            prov=provenance(spec, info["license_revision"], "commit.committer.date"),
        )
        out.append((doc, text))
    return out


def curate_commits(spec: dict[str, Any], repos: dict[str, Any]) -> Curated:
    repo = spec["repo"]
    pin_repo(repo, repos)
    pool: list[dict[str, Any]] = []
    for page in range(1, spec.get("pages", 4) + 1):
        batch = api(f"repos/{repo}/commits", until=CUTOFF_ISO, per_page=100, page=page)
        pool.extend(batch)
        if len(batch) < 100:
            break
    keep = []
    for item in pool:
        message = item["commit"]["message"]
        body = message.partition("\n")[2].strip()
        author = (item.get("author") or {}).get("type")
        if (
            len(item["parents"]) == 1
            and author != "Bot"
            and spec.get("min_body", 300) <= len(body) <= spec.get("max_body", 3000)
        ):
            keep.append(item)
    keep.sort(key=lambda i: i["sha"])
    random.Random(f"{SEED}|{repo}|commits").shuffle(keep)
    out: Curated = []
    for item in keep[: spec.get("count", 8)]:
        text = lib.normalise(item["commit"]["message"]).rstrip("\n") + "\n"
        source = {
            "type": "github-commit",
            "repo": repo,
            "commit": item["sha"],
            "url": f"{API}/repos/{repo}/git/commits/{item['sha']}",
            "html_url": f"https://github.com/{repo}/commit/{item['sha']}",
        }
        licence, _ = license_at(repo, item["sha"])  # at the document's own commit
        doc = make_doc(
            genre="commits",
            origin="human",
            fmt="commit-message",
            repo=repo,
            licence=spec.get("license") or licence,
            key=item["sha"][:12],
            source=source,
            text=text,
            date=item["commit"]["committer"]["date"][:10],
            prov=provenance(spec, item["sha"], "commit.committer.date"),
        )
        out.append((doc, text))
    return out


def curate_prs(spec: dict[str, Any], repos: dict[str, Any]) -> Curated:
    repo = spec["repo"]
    info = pin_repo(repo, repos)
    query = f"repo:{repo} is:pr is:merged created:{spec.get('since', '2021-01-01')}..2022-10-31"
    time.sleep(2.5)  # the search API allows 30 requests a minute
    result = api("search/issues", q=query, sort="comments", order="desc", per_page=100)
    keep = []
    for item in result["items"]:
        body = (item.get("body") or "").strip()
        if item["user"]["type"] != "Bot" and (
            spec.get("min_body", 500) <= len(body) <= spec.get("max_body", 5000)
        ):
            keep.append(item)
    keep.sort(key=lambda i: i["number"])
    random.Random(f"{SEED}|{repo}|prs").shuffle(keep)
    out: Curated = []
    for item in keep[: spec.get("count", 8)]:
        text = (
            lib.normalise(item["title"])
            + "\n\n"
            + lib.normalise(item["body"]).strip()
            + "\n"
        )
        source = {
            "type": "github-pr",
            "repo": repo,
            "number": item["number"],
            "url": f"{API}/repos/{repo}/pulls/{item['number']}",
            "html_url": item["html_url"],
        }
        doc = make_doc(
            genre="prs",
            origin="human",
            fmt="pull-request",
            repo=repo,
            licence=spec.get("license") or info["license"],
            key=f"pr-{item['number']}",
            source=source,
            text=text,
            date=item["created_at"][:10],
            prov=provenance(spec, info["license_revision"], "pull_request.created_at"),
        )
        out.append((doc, text))
    return out


def curate_stated_llm(spec: dict[str, Any], repos: dict[str, Any]) -> Curated:
    """Model outputs that their publisher labels with the producing model."""
    repo = spec["repo"]
    info = pin_repo(repo, repos, latest=True)
    out: Curated = []
    for model in spec["models"]:
        path = spec["path"].format(model=model)
        url = lib.raw_url(repo, info["commit"], path)
        data = json.loads(lib.http_get(url))
        idx = [
            i
            for i, row in enumerate(data)
            if len(row["output"].split()) >= spec.get("min_words", 150)
            and len(row["output"].encode()) <= 6000
        ]
        random.Random(f"{SEED}|{repo}|{model}").shuffle(idx)
        for i in sorted(idx[: spec.get("count", 12)]):
            text = lib.normalise(data[i]["output"]).rstrip("\n") + "\n"
            source = {
                "type": "json-field",
                "repo": repo,
                "commit": info["commit"],
                "path": path,
                "url": url,
                "json_path": [i, "output"],
                "model": data[i].get("generator", model),
                "stated_by": "publisher",
            }
            doc = make_doc(
                genre="assistant-answers",
                origin="stated-llm",
                fmt="markdown",
                repo=repo,
                licence=spec.get("license") or info["license"],
                key=f"{model}-{i}",
                source=source,
                text=text,
                date=info["commit_date"],
                prov=provenance(
                    spec, info["license_revision"], "commit.committer.date"
                ),
            )
            out.append((doc, text))
    return out


def curate_diagrams(spec: dict[str, Any], repos: dict[str, Any]) -> Curated:
    """Diagram files from the candidate list, each pinned at its own last pre-cutoff commit."""
    candidates = [
        c for c in json.loads(DIAGRAM_CANDIDATES.read_text()) if c[0] == spec["kind"]
    ]
    candidates.sort()
    random.Random(f"{SEED}|diagrams|{spec['kind']}").shuffle(candidates)
    repo_meta: dict[str, tuple[bool, dict[str, Any] | None]] = {}

    def probe(cand: list[str]) -> tuple[dict[str, Any], str] | None:
        _, repo, path = cand
        try:
            if repo not in repo_meta:
                meta = api(f"repos/{repo}")
                try:
                    public = lib.public_record(repo, meta, today())
                except lib.NotPublicError:
                    public = None
                repo_meta[repo] = (meta["fork"], public)
            fork, public = repo_meta[repo]
            if fork or public is None:
                return None
            commits = api(
                f"repos/{repo}/commits", path=path, until=CUTOFF_ISO, per_page=1
            )
            if not commits:
                return None
            sha = commits[0]["sha"]
            date = commits[0]["commit"]["committer"]["date"][:10]
            licence, _ = license_at(repo, sha)  # at the content revision
            if licence not in lib.PERMISSIVE:
                return None
            url = lib.raw_url(repo, sha, path)
            text = lib.normalise(lib.http_get(url).decode("utf-8"))
        except (lib.FetchError, UnicodeDecodeError, KeyError, OSError):
            return None
        if len(text) > spec.get("max_bytes", 200_000):
            return None
        if spec["kind"] == "md":
            if "```mermaid" not in text or len(text.split()) < 80:
                return None
        elif "mxfile" not in text and "mxGraphModel" not in text:
            return None
        source = {
            "type": "github-file",
            "repo": repo,
            "commit": sha,
            "path": path,
            "url": url,
        }
        doc = make_doc(
            genre="diagrams",
            origin="human",
            fmt="mermaid-markdown" if spec["kind"] == "md" else "drawio",
            repo=repo,
            licence=licence,
            key=path + "-" + sha[:7],
            source=source,
            text=text,
            date=date,
            prov=provenance({}, sha, "commit.committer.date"),
        )
        return doc, text

    out: Curated = []
    perrepo: dict[str, int] = {}
    with ThreadPoolExecutor(max_workers=6) as pool:
        for result in pool.map(probe, candidates[: spec.get("probe", 260)]):
            if result is None:
                continue
            doc, text = result
            repo = doc["source"]["repo"]
            if (
                perrepo.get(repo, 0) >= spec.get("per_repo", 2)
                or len(out) >= spec["count"]
            ):
                continue
            perrepo[repo] = perrepo.get(repo, 0) + 1
            repos.setdefault(
                repo,
                {
                    "url": f"https://github.com/{repo}",
                    "license": doc["license"],
                    "copyright": f"The {repo} authors",
                    **(repo_meta[repo][1] or {}),
                },
            )
            out.append((doc, text))
    return out


HANDLERS = {
    "files": curate_files,
    "commits": curate_commits,
    "prs": curate_prs,
    "stated-llm": curate_stated_llm,
    "diagrams": curate_diagrams,
}


def fresh_manifest(
    final: Curated, repos: dict[str, Any], kept: list[dict[str, Any]]
) -> dict[str, Any]:
    """The manifest of a full run: the curated documents plus the derived ones kept."""
    return {
        "schema": lib.SCHEMA_VERSION,
        "human_cutoff": lib.HUMAN_CUTOFF,
        "seed": SEED,
        "repos": dict(sorted(repos.items())),
        "documents": [d for d, _ in final] + kept,
    }


def clear_committed() -> None:
    """Remove every committed copy, so documents a full run drops leave no files."""
    for stale in CORPUS.rglob("*.corpus"):
        stale.unlink()


def merge_only(
    old: dict[str, Any], final: Curated, repos: dict[str, Any]
) -> dict[str, Any]:
    """Merge a `--only` run into the existing manifest.

    Records and repositories of the sources that did not run stay as they
    were, and so do their committed files. A record the selected sources
    produce again replaces the old one with the same id. A record they no
    longer produce stays; a full run drops it.
    """
    fresh = {doc["id"]: doc for doc, _ in final}
    manifest = dict(old)
    manifest["repos"] = dict(sorted({**old.get("repos", {}), **repos}.items()))
    manifest["documents"] = [
        d for d in old["documents"] if d["id"] not in fresh
    ] + list(fresh.values())
    return manifest


def uncommitted_by(old: dict[str, Any], final: Curated) -> list[dict[str, Any]]:
    """Old committed records that the run now keeps in the cache only."""
    fresh = {doc["id"]: doc for doc, _ in final}
    return [
        doc
        for doc in old["documents"]
        if doc["id"] in fresh
        and doc.get("committed")
        and not fresh[doc["id"]]["committed"]
    ]


def close_json_error(item: dict[str, Any]) -> str | None:
    """Why a source's `close_json` cannot apply, or None when it can."""
    if "close_json" not in item:
        return None
    if not isinstance(item["close_json"], bool):
        return "close_json must be a TOML boolean"
    trunc = item.get("trunc_bytes")
    if item["close_json"] and not (
        item.get("type", "files") == "files"
        and item.get("format") == "json"
        and type(trunc) is int
        and trunc > 0
        and "max_lines" not in item
    ):
        return (
            "close_json = true needs a json files source whose slice is a positive"
            " integer trunc_bytes, without max_lines"
        )
    return None


def main(argv: list[str] | None = None) -> int:
    global TOKEN
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--only", help="substring of the source name to run")
    args = parser.parse_args(argv)
    TOKEN = lib.github_token(allow_gh_cli=True)
    if not TOKEN:
        print("curation needs GITHUB_TOKEN or an authenticated gh CLI", file=sys.stderr)
        return 2

    if args.only and not lib.MANIFEST_PATH.exists():
        # A merge needs the manifest it merges into; without one the result would
        # hold only the selected sources and none of the manifest header.
        print("--only merges into manifest.json, which does not exist", file=sys.stderr)
        return 2
    spec = tomllib.loads(SOURCES.read_text())
    for item in spec["source"]:
        error = close_json_error(item)
        if error:
            # Refuse before any fetch: a coerced or ignored flag would curate a
            # slice the manifest records differently from what was asked.
            name = item.get("name") or item.get("repo", "")
            print(f"STOP {name}: {error}", file=sys.stderr)
            return 1
    old = lib.load_manifest() if lib.MANIFEST_PATH.exists() else {"documents": []}
    kept = [d for d in old["documents"] if d["origin"] in DERIVED_ORIGINS]
    repos: dict[str, Any] = {}
    docs: Curated = []
    for item in spec["source"]:
        name = item.get("name") or item.get("repo", "")
        if args.only and args.only not in name:
            continue
        try:
            got = HANDLERS[item.get("type", "files")](item, repos)
        except lib.CloseJsonError as exc:
            # A slice that does not close stops the run: skipping the source
            # would delete its committed files. Nothing has been written yet.
            print(f"STOP {name}: {exc}", file=sys.stderr)
            return 1
        except Exception as exc:
            print(f"SKIP {name}: {exc}", file=sys.stderr)
            continue
        print(f"{name:60s} {len(got)}")
        docs.extend(got)

    seen: set[str] = set()
    final: Curated = []
    for doc, text in docs:
        if doc["id"] not in seen:
            seen.add(doc["id"])
            final.append((doc, text))
    print(f"{len(final)} documents")
    if args.dry_run:
        return 0

    if args.only:
        manifest = merge_only(old, final, repos)
    else:
        manifest = fresh_manifest(final, repos, kept)
    # Validate before anything is written, so a bad run leaves the tree as it was.
    errors = lib.validate_manifest(manifest)
    for error in errors[:20]:
        print(error, file=sys.stderr)
    if errors:
        return 1
    if args.only:
        for doc in uncommitted_by(old, final):
            lib.committed_file(doc).unlink(missing_ok=True)
    else:
        clear_committed()
    for doc, text in final:
        write_committed(doc, text)
    lib.dump_manifest(manifest)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
