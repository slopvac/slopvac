"""Runner, corpus-digest and label tests for the eval harness."""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

import pytest

from evals import __main__ as cli
from evals import ab, runner, scoring

FAKE_ENGINE = """\
import json, os, sys
argv = sys.argv[1:]
paths = [a for a in argv if a.endswith((".md", ".txt", ".rs", ".rst"))]
log = os.environ["FAKE_ENGINE_LOG"]
with open(log, "a") as fh:
    fh.write(json.dumps({"argv": argv, "cwd": os.getcwd()}) + "\\n")
docs = [{"path": p, "words": 7, "findings": [
    {"rule_id": "cat.one", "line": 3, "severity": "warning", "matched_text": "t"}]}
    for p in paths]
print(json.dumps({"slopvac_version": "9.9.9", "documents": docs}))
sys.exit(1)
"""


def make_doc(doc_id, fmt, *, origin="human", committed=False):
    return {
        "id": doc_id,
        "origin": origin,
        "format": fmt,
        "committed": committed,
        "source": {},
    }


def write_cache(cache: Path, doc, folder="docs"):
    target = cache / folder / f"{doc['id']}.txt"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text("text\n")


@pytest.fixture
def fake(tmp_path, monkeypatch):
    script = tmp_path / "fake.py"
    script.write_text(FAKE_ENGINE)
    log = tmp_path / "log.jsonl"
    monkeypatch.setenv("FAKE_ENGINE_LOG", str(log))

    def calls():
        return [json.loads(line) for line in log.read_text().splitlines()]

    return runner.Engine("fake", (sys.executable, str(script))), calls


def test_documents_are_staged_with_extensions_and_engine_sees_a_neutral_cwd(
    tmp_path, fake
):
    engine, calls = fake
    cache = tmp_path / "cache"
    manifest = {
        "documents": [
            make_doc("a", "markdown"),
            make_doc("b", "commit-message"),
            make_doc("c", "rust"),
        ]
    }
    for d in manifest["documents"]:
        write_cache(cache, d)
    out = runner.run_engine(engine, manifest, cache)
    assert sorted(out["documents"]) == ["a", "b", "c"]
    argv = [c["argv"] for c in calls()]
    suffixes = sorted(
        Path(p).suffix for a in argv for p in a if p.endswith((".md", ".txt", ".rs"))
    )
    assert suffixes == [".md", ".rs", ".txt"]
    code_calls = [a for a in argv if "code-comments" in a]
    assert len(code_calls) == 1
    assert code_calls[0][code_calls[0].index("--mode") + 1] == "code-comments"
    assert code_calls[0][1].endswith(".rs")
    repo = Path(runner.REPO_ROOT).resolve()
    assert all(repo not in Path(c["cwd"]).resolve().parents for c in calls())


def test_a_committed_corpus_file_is_staged_under_its_real_extension(
    tmp_path, fake, monkeypatch
):
    engine, calls = fake
    source = tmp_path / "x.corpus"
    source.write_text("text\n")
    monkeypatch.setattr(runner.lib, "committed_file", lambda doc: source)
    manifest = {"documents": [make_doc("a", "markdown", committed=True)]}
    runner.run_engine(engine, manifest, tmp_path)
    assert calls()[0]["argv"][1].endswith(".md")


def test_formats_the_engine_cannot_read_are_recorded_as_skipped(tmp_path, fake):
    engine = runner.Engine("fake", fake[0].command, unsupported=frozenset({"drawio"}))
    cache = tmp_path / "cache"
    manifest = {"documents": [make_doc("a", "markdown"), make_doc("d", "drawio")]}
    write_cache(cache, manifest["documents"][0])
    out = runner.run_engine(engine, manifest, cache)
    assert list(out["documents"]) == ["a"]
    assert "drawio" in out["skipped"]["d"]


def test_generated_twins_are_read_from_the_twins_folder(tmp_path, fake):
    engine, _ = fake
    twin = make_doc("t", "markdown", origin="model-twin")
    twin["status"] = "generated"
    write_cache(tmp_path, twin, folder="twins")
    out = runner.run_engine(engine, {"documents": [twin]}, tmp_path)
    assert list(out["documents"]) == ["t"]


@pytest.mark.parametrize(
    ("doc", "hint"),
    [
        ({"id": "d", "origin": "human", "committed": False}, "evals.fetch"),
        ({"id": "t", "origin": "model-twin", "committed": False}, "evals.twins"),
    ],
)
def test_missing_text_names_the_remedy(tmp_path, doc, hint):
    with pytest.raises(runner.MissingText, match=hint):
        runner.text_path(doc, tmp_path)


def test_pending_twins_are_not_linted():
    assert not runner.default_selector({"origin": "model-twin", "status": "pending"})
    assert runner.default_selector({"origin": "model-twin", "status": "generated"})


def test_engine_exit_two_is_an_error(tmp_path):
    script = tmp_path / "bad.py"
    script.write_text("import sys; sys.exit(2)")
    engine = runner.Engine("bad", (sys.executable, str(script)))
    with pytest.raises(runner.EngineError, match="exited 2"):
        engine.lint([tmp_path / "a.md"])


def test_a_report_with_paths_relative_to_the_engine_directory_is_matched(
    tmp_path, monkeypatch
):
    script = tmp_path / "rel.py"
    script.write_text(
        "import json, os, sys\n"
        "docs = [{'path': os.path.relpath(p), 'words': 4, 'findings': []}\n"
        "        for p in sys.argv[1:] if p.endswith('.md')]\n"
        "print(json.dumps({'documents': docs}))\n"
    )
    engine = runner.Engine("rel", (sys.executable, str(script)))
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    out = runner.run_engine(engine, {"documents": [d]}, cache)
    assert out["documents"]["a"]["words"] == 4


def test_run_skip_format_skips_that_format_and_still_runs_the_other_documents(
    tmp_path, fake, monkeypatch
):
    engine, calls = fake
    cache = tmp_path / "cache"
    manifest = {
        "documents": [make_doc("a", "markdown"), make_doc("b", "commit-message")]
    }
    for d in manifest["documents"]:
        write_cache(cache, d)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: manifest)
    out = tmp_path / "out.json"
    code = cli.main(
        [
            "run",
            "--engine",
            " ".join(engine.command),
            "--cache",
            str(cache),
            "--skip-format",
            "markdown",
            "--out",
            str(out),
        ]
    )
    assert code == 0
    results = json.loads(out.read_text())
    assert sorted(results["documents"]) == ["b"]
    assert list(results["skipped"]) == ["a"]
    linted = [p for c in calls() for p in c["argv"] if p.endswith((".md", ".txt"))]
    assert [Path(p).suffix for p in linted] == [".txt"]


def test_run_skips_a_generated_twin_with_no_text_and_names_it(
    tmp_path, fake, monkeypatch, capsys
):
    engine, _ = fake
    cache = tmp_path / "cache"
    human = make_doc("a", "markdown")
    twin = make_doc("t-missing", "markdown", origin="model-twin")
    twin["status"] = "generated"
    write_cache(cache, human)
    manifest = {"documents": [human, twin]}
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: manifest)
    out = tmp_path / "out.json"
    code = cli.main(
        [
            "run",
            "--engine",
            " ".join(engine.command),
            "--cache",
            str(cache),
            "--out",
            str(out),
        ]
    )
    assert code == 0
    assert sorted(json.loads(out.read_text())["documents"]) == ["a"]
    err = capsys.readouterr().err
    assert "skipping 1 generated twins" in err and "t-missing" in err
    # `twins generate` only visits pending slots, so it must not be the advice.
    assert "twins generate" not in err and "restore the recorded twin cache" in err


def _run_cli(tmp_path, monkeypatch, engine, docs, extra):
    cache = tmp_path / "cache"
    cache.mkdir(exist_ok=True)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": docs})
    argv = ["run", "--engine", " ".join(engine.command), "--cache", str(cache)]
    argv += ["--out", str(tmp_path / "out.json"), *extra]
    return cli.main(argv)


def _missing_twin(name, fmt="markdown"):
    twin = make_doc(name, fmt, origin="model-twin")
    twin["status"] = "generated"
    return twin


def test_only_suppresses_the_warning_for_twins_it_does_not_select(
    tmp_path, fake, monkeypatch, capsys
):
    human = make_doc("a", "markdown")
    write_cache(tmp_path / "cache", human)
    docs = [human, _missing_twin("t-missing")]
    assert _run_cli(tmp_path, monkeypatch, fake[0], docs, ["--only", human["origin"]]) == 0
    assert "skipping" not in capsys.readouterr().err


def test_a_twin_the_engine_cannot_read_is_not_counted(
    tmp_path, fake, monkeypatch, capsys
):
    human = make_doc("a", "markdown")
    write_cache(tmp_path / "cache", human)
    docs = [human, _missing_twin("t-skip")]
    extra = ["--skip-format", "markdown", "--only", "model-twin"]
    _run_cli(tmp_path, monkeypatch, fake[0], docs, extra)
    assert "skipping" not in capsys.readouterr().err


def test_an_unsupported_missing_twin_keeps_its_recorded_skip_reason(
    tmp_path, fake, monkeypatch
):
    human = make_doc("a", "markdown")
    write_cache(tmp_path / "cache", human)
    docs = [human, _missing_twin("t-skip")]
    extra = ["--skip-format", "markdown", "--only", "model-twin"]
    assert _run_cli(tmp_path, monkeypatch, fake[0], docs, extra) == 0
    saved = json.loads((tmp_path / "out.json").read_text())
    assert "has no extractor" in saved["skipped"][docs[1]["id"]]


def test_available_stays_quiet_about_missing_twins(
    tmp_path, fake, monkeypatch, capsys
):
    human = make_doc("a", "markdown")
    write_cache(tmp_path / "cache", human)
    docs = [human, _missing_twin("t-missing")]
    assert _run_cli(tmp_path, monkeypatch, fake[0], docs, ["--available"]) == 0
    assert "skipping" not in capsys.readouterr().err


def test_an_incomplete_run_with_a_report_keeps_its_findings(tmp_path):
    script = tmp_path / "inc.py"
    script.write_text(
        "import json, sys\n"
        "print(json.dumps({'documents': [{'path': sys.argv[2], 'words': 3,"
        " 'findings': [], 'unchecked': [{'code': 'a', 'level': 'warning'},"
        " {'code': 'b', 'level': 'warning'}]}]}))\n"
        "sys.exit(2)\n"
    )
    engine = runner.Engine("inc", (sys.executable, str(script)))
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    out = runner.run_engine(engine, {"documents": [d]}, cache)
    assert out["documents"]["a"]["unchecked"] == 2
    manifest = {"documents": [d]}
    assert scoring.score(manifest, out, resamples=5)["incomplete_documents"] == 1


@pytest.mark.skipif(shutil.which("vale") is None, reason="needs vale on PATH")
def test_the_python_reference_lints_staged_corpus_files(tmp_path, monkeypatch):
    committed = tmp_path / "x.corpus"
    committed.write_text("We delve into the topic.\n")
    monkeypatch.setattr(runner.lib, "committed_file", lambda doc: committed)
    comment = tmp_path / "c.txt"
    comment.write_text("// We delve into the topic.\nfn main() {}\n")
    manifest = {
        "documents": [
            make_doc("prose", "markdown", committed=True),
            {**make_doc("code", "rust"), "committed": False},
        ]
    }
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    (cache / "docs" / "code.txt").write_text(comment.read_text())
    out = runner.run_engine(runner.Engine.parse("python"), manifest, cache)
    assert {f["rule"] for f in out["documents"]["prose"]["findings"]} >= {
        "prose-inflation.slop-lexicon"
    }
    assert "code" in out["documents"]


def labelled_manifest():
    return {
        "documents": [
            {**make_doc("h1", "markdown"), "source": {}},
            {**make_doc("h2", "markdown"), "source": {}},
        ]
    }


def results_for(manifest, documents):
    return {
        "schema": 1,
        "engine": {"name": "t"},
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": documents,
    }


R = "cat.rule"


def f(line):
    return {"rule": R, "line": line}


def test_adjudicated_positives_the_engine_misses_lower_recall_and_precision_uses_labels():
    manifest = labelled_manifest()
    results = results_for(
        manifest,
        {
            "h1": {"words": 10, "findings": [f(3), f(8)]},
            "h2": {"words": 10, "findings": [f(2)]},
        },
    )
    # Labelled true positives: h1 line 3 (found), h1 line 20 (missed), h2 line 2 (found).
    # Labelled false positive: h1 line 8 (found). Hand counts:
    #   recall = 2 of 3; precision = 2 of 3 (tp lines 3 and 2, fp line 8).
    labels = {
        ("h1", R, 3, scoring.item_id("h1", R, 3)): "tp",
        ("h1", R, 20, scoring.item_id("h1", R, 20)): "tp",
        ("h2", R, 2, scoring.item_id("h2", R, 2)): "tp",
        ("h1", R, 8, scoring.item_id("h1", R, 8)): "fp",
    }
    card = scoring.score(manifest, results, labels=labels, resamples=20)["rules"][R]
    assert (card["adjudicated_recall"]["hits"], card["adjudicated_recall"]["n"]) == (
        2,
        3,
    )
    assert (card["recall"]["hits"], card["recall"]["n"]) == (2, 3)
    assert (card["precision"]["tp"], card["precision"]["n"]) == (2, 3)


def test_score_command_reads_labels_from_a_file(tmp_path, monkeypatch):
    manifest = labelled_manifest()
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: manifest)
    results = tmp_path / "r.json"
    results.write_text(
        json.dumps(
            results_for(
                manifest,
                {
                    "h1": {"words": 5, "findings": [f(3), f(8)]},
                    "h2": {"words": 5, "findings": []},
                },
            )
        )
    )
    labels = tmp_path / "labels.jsonl"
    labels.write_text(
        "\n".join(
            json.dumps({"doc": "h1", "rule": R, "line": line, "item": scoring.item_id("h1", R, line), "label": label})
            for line, label in ((3, "tp"), (8, "fp"))
        )
        + "\n"
    )
    out = tmp_path / "card.json"
    code = cli.main(
        [
            "score",
            str(results),
            "--labels",
            str(labels),
            "--resamples",
            "10",
            "--out",
            str(out),
        ]
    )
    assert code == 0
    assert json.loads(out.read_text())["rules"][R]["precision"]["rate"] == 0.5


def test_score_rejects_results_from_another_manifest(tmp_path, monkeypatch):
    manifest = labelled_manifest()
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: manifest)
    stale = results_for({"documents": []}, {})
    path = tmp_path / "r.json"
    path.write_text(json.dumps(stale))
    assert cli.main(["score", str(path)]) == 2


def test_ab_rejects_arms_that_cover_different_documents():
    manifest = labelled_manifest()
    a = results_for(
        manifest,
        {"h1": {"words": 1, "findings": []}, "h2": {"words": 1, "findings": []}},
    )
    b = results_for(manifest, {"h1": {"words": 1, "findings": []}})
    with pytest.raises(runner.EngineError, match="different documents"):
        ab.ab(manifest, a, b, resamples=10)


def test_ab_lists_rules_that_only_appear_in_findings():
    manifest = labelled_manifest()
    quiet = {"h1": {"words": 100, "findings": []}, "h2": {"words": 100, "findings": []}}
    noisy = {
        "h1": {"words": 100, "findings": [f(1)] * 6},
        "h2": {"words": 100, "findings": [f(1)] * 6},
    }
    report = ab.ab(
        manifest,
        results_for(manifest, quiet),
        results_for(manifest, noisy),
        resamples=50,
    )
    assert R in report["rules"]
    assert report["rules"][R]["human_per_100_words"]["point"] == 6.0
    assert f"{R}:human_per_100_words" in ab.regressions(report)


def test_a_relative_engine_path_is_resolved_before_the_engine_changes_directory(
    tmp_path, monkeypatch
):
    script = tmp_path / "bin" / "engine.py"
    script.parent.mkdir()
    script.write_text(FAKE_ENGINE)
    script.chmod(0o755)
    monkeypatch.chdir(tmp_path)
    engine = runner.Engine.parse("./bin/engine.py")
    assert engine.command[0] == str(script.resolve())
    assert runner.Engine.parse("slopvac").command[0] == "slopvac"


def test_precision_interval_resamples_documents_not_findings():
    manifest = labelled_manifest()
    findings = [f(n) for n in range(1, 11)]
    results = results_for(
        manifest,
        {
            "h1": {"words": 10, "findings": findings},
            "h2": {"words": 10, "findings": findings},
        },
    )
    # h1: all 10 findings true, h2: all 10 false. Pooled precision is 10/20, but the
    # two documents are perfectly opposed, so resampling documents gives 0, 0.5 or 1.
    labels = {("h1", R, n, scoring.item_id("h1", R, n)): "tp" for n in range(1, 11)} | {
        ("h2", R, n, scoring.item_id("h2", R, n)): "fp" for n in range(1, 11)
    }
    card = scoring.score(manifest, results, labels=labels, resamples=400)["rules"][R]
    precision = card["precision"]
    assert (precision["tp"], precision["n"], precision["documents"]) == (10, 20, 2)
    assert precision["bootstrap"] == [0.0, 1.0]
    assert (
        precision["wilson"][0] > 0.27
    )  # a pooled interval alone would claim far more certainty


def test_a_report_naming_an_unknown_path_does_not_echo_it_to_stderr(
    tmp_path, monkeypatch, capsys
):
    doc = make_doc("d1", "markdown")
    cache = tmp_path / "cache"
    write_cache(cache, doc)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": [doc]})
    leaked = "/Users/alice/private-client/AKIAFAKEFAKEFAKE0000/notes.md"
    script = tmp_path / "wrong_path.py"
    script.write_text(
        "import json\n"
        f"print(json.dumps({{'documents': [{{'path': {leaked!r}, 'findings': []}}]}}))\n"
    )
    argv = [
        "run",
        "--engine",
        f"{sys.executable} {script}",
        "--cache",
        str(cache),
        "--out",
        str(tmp_path / "out.json"),
    ]
    assert cli.main(argv) == 2
    err = capsys.readouterr().err
    assert "unknown path" in err
    assert "alice" not in err
    assert "AKIAFAKE" not in err


COVERAGE_ENGINE = """\
import json, os, sys
argv = sys.argv[1:]
paths = [a for a in argv if a.endswith((".md", ".txt"))]
with open(os.environ["FAKE_ENGINE_LOG"], "a") as fh:
    fh.write(json.dumps({"argv": argv}) + "\\n")
docs = [{"path": p, "words": 4, "findings": [],
         "unchecked": [{"code": "comment-rules-not-run", "level": "warning",
                        "message": "secret text", "data": {"rules": ["z.b", "a.a"]}},
                       {"code": "diagram-unchecked", "level": "warning"}]}
        for p in paths]
notices = [{"code": "extract-unsupported", "level": "info", "message": "m",
            "data": {"document": p, "kind": "gitgraph"}} for p in paths]
notices.append({"code": "rules-budget-exceeded", "level": "warning", "message": "m"})
print(json.dumps({"documents": docs, "notices": notices}))
sys.exit(2)
"""


def coverage_engine(tmp_path, monkeypatch):
    script = tmp_path / "cov.py"
    script.write_text(COVERAGE_ENGINE)
    log = tmp_path / "log.jsonl"
    monkeypatch.setenv("FAKE_ENGINE_LOG", str(log))
    return runner.Engine("cov", (sys.executable, str(script))), log


def test_the_run_keeps_unchecked_codes_rules_notices_and_batch_status(
    tmp_path, monkeypatch
):
    engine, _ = coverage_engine(tmp_path, monkeypatch)
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    manifest = {"documents": [d]}
    out = runner.run_engine(engine, manifest, cache)
    doc = out["documents"]["a"]
    assert doc["unchecked"] == 2
    assert doc["unchecked_entries"] == [
        {"code": "comment-rules-not-run", "rules": ["a.a", "z.b"]},
        {"code": "diagram-unchecked", "rules": []},
    ]
    assert "secret text" not in json.dumps(out)
    (batch,) = out["batches"]
    assert (batch["kind"], batch["exit"], batch["documents"]) == ("prose", 2, ["a"])
    assert batch["notices"] == [
        {
            "code": "extract-unsupported",
            "level": "info",
            "document": "a",
            "kind": "gitgraph",
        },
        {
            "code": "rules-budget-exceeded",
            "level": "warning",
            "document": None,
            "kind": None,
        },
    ]
    assert out["schema"] == runner.RESULTS_SCHEMA == 2
    assert scoring.score(manifest, out, resamples=5)["incomplete_documents"] == 1
    runner.check_corpus(out, manifest)


def test_a_results_file_of_the_older_schema_still_scores(tmp_path):
    d = make_doc("a", "markdown")
    manifest = {"documents": [d]}
    old = {
        "schema": 1,
        "engine": {"name": "t"},
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": {"a": {"words": 3, "findings": [], "unchecked": 1}},
    }
    path = tmp_path / "old.json"
    runner.dump_results(old, path)
    loaded = runner.load_results(path)
    runner.check_corpus(loaded, manifest)
    assert scoring.score(manifest, loaded, resamples=5)["incomplete_documents"] == 1
    bad = tmp_path / "bad.json"
    bad.write_text(json.dumps({"schema": 3}))
    with pytest.raises(runner.EngineError):
        runner.load_results(bad)


def test_config_is_passed_to_lint_and_recorded(tmp_path, monkeypatch):
    engine, log = coverage_engine(tmp_path, monkeypatch)
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    out = runner.run_engine(engine, {"documents": [d]}, cache, config=config)
    argv = json.loads(log.read_text().splitlines()[0])["argv"]
    assert argv[argv.index("--config") + 1] == str(config.resolve())
    assert out["config"] == {
        "name": "eval.toml",
        "sha256": runner.lib.sha256_text("schema_version = 3\n"),
        "blocklists": [],
    }
    plain = runner.run_engine(engine, {"documents": [d]}, cache)
    assert plain["config"] is None
    assert "--config" not in json.loads(log.read_text().splitlines()[-1])["argv"]


def test_the_config_record_gives_the_digest_of_each_blocklist(tmp_path):
    words = "schema_version = 3\n[[entries]]\nword = \"commence\"\npos = \"verb\"\nreason = \"r\"\n"
    (tmp_path / "lists").mkdir()
    (tmp_path / "lists" / "words.toml").write_text(words)
    config = tmp_path / "eval.toml"
    config.write_text('schema_version = 3\n[terms]\nblocklists = ["lists/words.toml"]\n')
    record = runner.config_record(config)
    assert record is not None
    assert record["blocklists"] == [
        {"name": "lists/words.toml", "sha256": runner.lib.sha256_text(words)}
    ]


def _symlinked_config(tmp_path):
    """A config in `real/` with a blocklist beside it, reached through a symlink."""
    real = tmp_path / "real"
    real.mkdir()
    (real / "words.toml").write_text("schema_version = 3\n")
    (real / "eval.toml").write_text('schema_version = 3\n[terms]\nblocklists = ["words.toml"]\n')
    (tmp_path / "link").mkdir()
    link = tmp_path / "link" / "eval.toml"
    link.symlink_to(real / "eval.toml")
    return link, real


def test_a_symlinked_config_is_resolved_for_lint_and_the_record(tmp_path, monkeypatch):
    engine, log = coverage_engine(tmp_path, monkeypatch)
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    link, real = _symlinked_config(tmp_path)
    out = runner.run_engine(engine, {"documents": [d]}, cache, config=link)
    argv = json.loads(log.read_text().splitlines()[0])["argv"]
    assert argv[argv.index("--config") + 1] == str((real / "eval.toml").resolve())
    assert out["config"]["blocklists"] == [
        {"name": "words.toml", "sha256": runner.lib.sha256_text("schema_version = 3\n")}
    ]


@pytest.mark.parametrize(
    "text",
    [
        'schema_version = 3\nextends = ["base.toml"]\n',
        'schema_version = 3\n[terms]\nblocklists = ["missing.toml"]\n',
        'schema_version = 3\n[[overrides]]\nfiles = ["*.md"]\nterms.blocklists = ["w.toml"]\n',
        'schema_version = 3\n[[genres]]\nfiles = ["**"]\ngenre = "internal"\n'
        '[genres.terms]\nblocklists = ["w.toml"]\n',
    ],
    ids=["extends", "missing-list", "override-list", "genre-list"],
)
def test_a_config_that_is_not_self_contained_is_refused(tmp_path, text):
    config = tmp_path / "eval.toml"
    config.write_text(text)
    with pytest.raises(runner.EngineError, match="self-contained"):
        runner.config_record(config)


def test_a_blocklist_edited_during_the_run_fails_it(tmp_path, monkeypatch):
    engine, _ = coverage_engine(tmp_path, monkeypatch)
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    link, real = _symlinked_config(tmp_path)
    lint_run = runner.Engine.lint_run

    def edit_then_lint(self, *args, **kwargs):
        (real / "words.toml").write_text("schema_version = 3\n# edited\n")
        return lint_run(self, *args, **kwargs)

    monkeypatch.setattr(runner.Engine, "lint_run", edit_then_lint)
    with pytest.raises(runner.EngineError, match="changed during the run"):
        runner.run_engine(engine, {"documents": [d]}, cache, config=link)


def test_the_gate_checks_a_stored_config_record_against_the_current_files(
    tmp_path, monkeypatch
):
    link, real = _symlinked_config(tmp_path)
    monkeypatch.setattr(runner.lib, "EVALS_DIR", real)
    results = {"config": runner.config_record(real / "eval.toml")}
    runner.check_config_current(results, "r.json")
    runner.check_config_current({"config": None}, "r.json")
    (real / "words.toml").write_text("schema_version = 3\n# edited\n")
    with pytest.raises(runner.EngineError, match="r.json"):
        runner.check_config_current(results, "r.json")


def _cmd_run_with_config(tmp_path, monkeypatch, config):
    """Run `evals run` with the coverage engine on one cached document."""
    engine, _ = coverage_engine(tmp_path, monkeypatch)
    cache = tmp_path / "cache"
    d = make_doc("a", "markdown")
    write_cache(cache, d)
    monkeypatch.setattr(runner.lib, "load_manifest", lambda: {"documents": [d]})
    out = tmp_path / "o.json"
    out.write_text("old\n")
    argv = ["run", "--engine", " ".join(engine.command), "--cache", str(cache)]
    code = cli.main([*argv, "--available", "--config", str(config), "--out", str(out)])
    return code, out


def test_cmd_run_exits_2_for_a_config_that_does_not_parse(tmp_path, monkeypatch, capsys):
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = \n")
    code, out = _cmd_run_with_config(tmp_path, monkeypatch, config)
    assert code == 2
    assert "cannot be read" in capsys.readouterr().err
    assert out.read_text() == "old\n"


@pytest.mark.parametrize(
    "text",
    [
        "schema_version = 3\nterms = false\n",
        'schema_version = 3\n[terms]\nblocklists = "words.toml"\n',
        "schema_version = 3\noverrides = 1\n",
    ],
    ids=["terms-not-table", "blocklists-not-array", "overrides-not-array"],
)
def test_cmd_run_exits_2_for_a_config_of_the_wrong_shape(tmp_path, monkeypatch, capsys, text):
    config = tmp_path / "eval.toml"
    config.write_text(text)
    code, out = _cmd_run_with_config(tmp_path, monkeypatch, config)
    assert code == 2
    assert "must be" in capsys.readouterr().err
    assert out.read_text() == "old\n"


def test_cmd_run_leaves_out_untouched_after_a_mid_run_blocklist_edit(
    tmp_path, monkeypatch, capsys
):
    link, real = _symlinked_config(tmp_path)
    lint_run = runner.Engine.lint_run

    def edit_then_lint(self, *args, **kwargs):
        (real / "words.toml").write_text("schema_version = 3\n# edited\n")
        return lint_run(self, *args, **kwargs)

    monkeypatch.setattr(runner.Engine, "lint_run", edit_then_lint)
    code, out = _cmd_run_with_config(tmp_path, monkeypatch, link)
    assert code == 2
    assert "changed during the run" in capsys.readouterr().err
    assert out.read_text() == "old\n"


def test_the_python_engine_refuses_a_config(tmp_path):
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    engine = runner.Engine.parse("python")
    with pytest.raises(runner.EngineError, match="cannot read a 3.x config"):
        runner.run_engine(engine, {"documents": []}, tmp_path, config=config)


def test_cmd_run_exits_2_for_the_python_engine_with_a_config(tmp_path, capsys):
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    code = cli.main(
        [
            "run",
            "--engine",
            "python",
            "--config",
            str(config),
            "--out",
            str(tmp_path / "o.json"),
        ]
    )
    assert code == 2
    assert "cannot read a 3.x config" in capsys.readouterr().err


def test_the_committed_eval_config_turns_on_the_diagram_category():
    import tomllib

    data = tomllib.loads((runner.lib.EVALS_DIR / "eval.toml").read_text("utf-8"))
    assert data["schema_version"] == 3
    assert data["categories"]["core:diagram"] != "off"


def run_script(tmp_path, monkeypatch, body, docs=("a",), batch=50):
    script = tmp_path / "eng.py"
    script.write_text("import json, os, sys\nargv = sys.argv[1:]\n" + body)
    engine = runner.Engine("eng", (sys.executable, str(script)))
    cache = tmp_path / "cache"
    manifest = {"documents": [make_doc(i, "markdown") for i in docs]}
    for d in manifest["documents"]:
        write_cache(cache, d)
    return lambda **kw: runner.run_engine(engine, manifest, cache, batch=batch, **kw)


ECHO_ALL = """\
paths = [a for a in argv if a.endswith(".md")]
rows = [{"path": p, "words": 1, "findings": []} for p in paths]
"""


def test_batch_membership_comes_from_the_submitted_chunk(tmp_path, monkeypatch):
    body = ECHO_ALL + "print(json.dumps({'documents': rows}))\nsys.exit(2)\n"
    out = run_script(tmp_path, monkeypatch, body, docs=("a", "b", "c"), batch=2)()
    assert [b["documents"] for b in out["batches"]] == [["a", "b"], ["c"]]


def test_a_row_outside_its_chunk_is_rejected_without_a_path(tmp_path, monkeypatch):
    # Every batch reports the first file it ever saw, so batch 2 repeats batch 1.
    body = (
        "import pathlib\n"
        "seen = pathlib.Path('first.txt')\n"
        "if not seen.exists():\n"
        "    seen.write_text([a for a in argv if a.endswith('.md')][0])\n"
        "row = {'path': seen.read_text(), 'words': 1, 'findings': []}\n"
        "print(json.dumps({'documents': [row]}))\n"
    )
    run = run_script(tmp_path, monkeypatch, body, docs=("a", "b"), batch=1)
    with pytest.raises(runner.EngineError, match="unknown path") as err:
        run()
    assert str(tmp_path) not in str(err.value)


def test_a_duplicate_row_is_rejected(tmp_path, monkeypatch):
    body = (
        "p = [a for a in argv if a.endswith('.md')][0]\n"
        "r = {'path': p, 'words': 1, 'findings': []}\n"
        "print(json.dumps({'documents': [r, r]}))\n"
    )
    run = run_script(tmp_path, monkeypatch, body)
    with pytest.raises(runner.EngineError, match="twice") as err:
        run()
    assert str(tmp_path) not in str(err.value)


NOTICE_BODY = (
    "p = [a for a in argv if a.endswith('.md')][0]\n"
    "r = {'path': p, 'words': 1, 'findings': []}\n"
    "print(json.dumps({'documents': [r], 'notices': [%s]}))\n"
)


@pytest.mark.parametrize(
    "notice",
    [
        "{'code': 'x', 'level': 'info', 'data': 'oops'}",
        "{'code': 'x', 'level': 'info', 'data': ['/home/u/secret']}",
        "{'code': 'x', 'level': 3}",
        "{'code': {'p': '/home/u/secret'}, 'level': 'info'}",
        "{'code': 'x', 'level': 'info', 'data': {'kind': ['/home/u/s']}}",
        "{'code': 'x', 'level': 'info', 'data': {'document': 7}}",
        "'/home/u/secret'",
    ],
)
def test_a_malformed_notice_is_a_path_free_engine_error(tmp_path, monkeypatch, notice):
    run = run_script(tmp_path, monkeypatch, NOTICE_BODY % notice)
    with pytest.raises(runner.EngineError) as err:
        run()
    assert "/home/u" not in str(err.value)


def test_only_documented_notice_fields_are_stored(tmp_path, monkeypatch):
    body = NOTICE_BODY % (
        "{'code': 'x', 'level': 'info', 'message': '/home/u/secret', 'path': '/home/u/p',"
        " 'data': {'document': '/home/u/other.md', 'kind': 'mermaid', 'extra': '/home/u'}}"
    )
    out = run_script(tmp_path, monkeypatch, body)()
    (batch,) = out["batches"]
    assert batch["notices"] == [
        {"code": "x", "level": "info", "document": None, "kind": "mermaid"}
    ]
    assert "/home/u" not in json.dumps(out)


@pytest.mark.parametrize("flags", [[], ["--skip-format", "drawio"]])
def test_config_support_follows_the_engine_not_skip_format(tmp_path, monkeypatch, flags):
    config = tmp_path / "eval.toml"
    config.write_text("schema_version = 3\n")
    out = tmp_path / "o.json"
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": []})
    fake = tmp_path / "e.py"
    fake.write_text("import json\nprint(json.dumps({'documents': []}))\n")
    common = ["--config", str(config), "--out", str(out), *flags]
    assert cli.main(["run", "--engine", "python", *common]) == 2
    assert cli.main(["run", "--engine", f"{sys.executable} {fake}", *common]) == 0


@pytest.mark.parametrize(
    "kind",
    [
        "/etc/x",
        "\\x",
        "C:\\x",
        "c:x",
        "a\\b",
        "a/../b",
        "..",
        "~/x",
        "a\x00b",
        "a\nb",
        "k" * 257,
    ],
)
def test_a_kind_that_can_hold_a_path_is_rejected(tmp_path, monkeypatch, kind):
    notice = f"{{'code': 'x', 'level': 'info', 'data': {{'kind': {kind!r}}}}}"
    run = run_script(tmp_path, monkeypatch, NOTICE_BODY % notice)
    with pytest.raises(runner.EngineError) as err:
        run()
    assert kind not in str(err.value)


@pytest.mark.parametrize("kind", ["mermaid", "word/embeddings/oleObject1.bin", "k" * 256])
def test_a_diagram_format_or_container_member_kind_is_kept(tmp_path, monkeypatch, kind):
    notice = f"{{'code': 'extract-unsupported', 'level': 'info', 'data': {{'kind': {kind!r}}}}}"
    out = run_script(tmp_path, monkeypatch, NOTICE_BODY % notice)()
    assert out["batches"][0]["notices"][0]["kind"] == kind


def test_a_nul_in_the_notice_document_is_an_engine_error_and_exit_2(
    tmp_path, monkeypatch, capsys
):
    notice = "{'code': 'x', 'level': 'info', 'data': {'document': 'a\\x00b.md'}}"
    run = run_script(tmp_path, monkeypatch, NOTICE_BODY % notice)
    with pytest.raises(runner.EngineError):
        run()
    fake = tmp_path / "e.py"
    fake.write_text(
        "import json, sys\\n"
        "p = [a for a in sys.argv if a.endswith('.md')]\\n"
        "r = [{'path': x, 'words': 1, 'findings': []} for x in p]\\n"
        "n = [{'code': 'x', 'level': 'info', 'data': {'document': 'a\\x00b'}}]\\n"
        "print(json.dumps({'documents': r, 'notices': n}))\\n"
    )
    cache = tmp_path / "cache"
    doc = make_doc("a", "markdown")
    write_cache(cache, doc)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": [doc]})
    code = cli.main(
        ["run", "--engine", f"{sys.executable} {fake}", "--cache", str(cache)]
        + ["--out", str(tmp_path / "o.json")]
    )
    assert code == 2


def unchecked_body(data):
    return (
        "p = [a for a in argv if a.endswith('.md')][0]\n"
        "u = {'code': 'comment-rules-not-run', 'level': 'warning'" + data + "}\n"
        "print(json.dumps({'documents': [{'path': p, 'words': 1, 'findings': [],"
        " 'unchecked': [u]}]}))\n"
    )


@pytest.mark.parametrize(
    "data",
    [
        ", 'data': {'rules': 'a.b'}",
        ", 'data': {'rules': [1]}",
        ", 'data': {'rules': null}".replace("null", "None"),
        ", 'data': ['/home/u/x']",
    ],
)
def test_malformed_unchecked_rules_are_an_engine_error(tmp_path, monkeypatch, data):
    run = run_script(tmp_path, monkeypatch, unchecked_body(data))
    with pytest.raises(runner.EngineError) as err:
        run()
    assert "/home/u" not in str(err.value)


@pytest.mark.parametrize("data", ["", ", 'data': {}", ", 'data': {'rules': []}"])
def test_an_absent_or_empty_rules_list_names_no_rules(tmp_path, monkeypatch, data):
    out = run_script(tmp_path, monkeypatch, unchecked_body(data))()
    assert out["documents"]["a"]["unchecked_entries"] == [
        {"code": "comment-rules-not-run", "rules": []}
    ]


@pytest.mark.parametrize(
    "entry",
    [
        "{'code': 'Bad_Code', 'level': 'warning'}",
        "{'code': 'a--b', 'level': 'warning'}",
        "{'code': '/home/u/x', 'level': 'warning'}",
        "{'code': 'ok', 'level': 'error'}",
        "{'code': 'ok'}",
        "'plain string'",
        "{'code': 'ok', 'level': 'info', 'data': {'rules': ['/home/u/x']}}",
        "{'code': 'ok', 'level': 'info', 'data': {'rules': ['a:b:c']}}",
        "{'code': 'ok', 'level': 'info', 'data': {'rules': ['Core:x.y']}}",
        "{'code': 'ok', 'level': 'info', 'data': {'rules': ['']}}",
    ],
)
def test_a_malformed_unchecked_entry_is_a_path_free_engine_error(
    tmp_path, monkeypatch, entry
):
    body = (
        "p = [a for a in argv if a.endswith('.md')][0]\n"
        f"u = {entry}\n"
        "print(json.dumps({'documents': [{'path': p, 'words': 1, 'findings': [],"
        " 'unchecked': [u]}]}))\n"
    )
    with pytest.raises(runner.EngineError) as err:
        run_script(tmp_path, monkeypatch, body)()
    assert "/home/u" not in str(err.value)


@pytest.mark.parametrize(
    "notice",
    [
        "{'code': 'Bad_Code', 'level': 'info'}",
        "{'code': 'x', 'level': 'error'}",
        "{'code': 'x', 'level': None}",
        "{'code': '/home/u/x', 'level': 'info'}",
    ],
)
def test_a_notice_code_or_level_outside_the_schema_is_rejected(
    tmp_path, monkeypatch, notice
):
    with pytest.raises(runner.EngineError) as err:
        run_script(tmp_path, monkeypatch, NOTICE_BODY % notice)()
    assert "/home/u" not in str(err.value)


@pytest.mark.parametrize(
    "rule", ["core:ai-residue.chat-leakage", "acme:style.one", "ai-residue.chat-leakage"]
)
def test_supported_rule_id_forms_are_kept(tmp_path, monkeypatch, rule):
    out = run_script(tmp_path, monkeypatch, unchecked_body(f", 'data': {{'rules': ['{rule}']}}"))()
    assert out["documents"]["a"]["unchecked_entries"][0]["rules"] == [rule]


@pytest.mark.parametrize("notices", ["{}", "None", "'oops'", "3"])
def test_notices_must_be_an_array_and_the_cli_exits_2(
    tmp_path, monkeypatch, capsys, notices
):
    body = (
        "p = [a for a in argv if a.endswith('.md')][0]\n"
        "r = {'path': p, 'words': 1, 'findings': []}\n"
        f"print(json.dumps({{'documents': [r], 'notices': {notices}}}))\n"
    )
    with pytest.raises(runner.EngineError, match="not an array"):
        run_script(tmp_path, monkeypatch, body)()
    fake = tmp_path / "e.py"
    fake.write_text("import json, sys\n" + body.replace("argv", "sys.argv"))
    cache = tmp_path / "cache"
    doc = make_doc("a", "markdown")
    write_cache(cache, doc)
    monkeypatch.setattr(cli.lib, "load_manifest", lambda: {"documents": [doc]})
    code = cli.main(
        ["run", "--engine", f"{sys.executable} {fake}", "--cache", str(cache)]
        + ["--out", str(tmp_path / "o.json")]
    )
    assert code == 2
    assert not (tmp_path / "o.json").exists()


def test_an_absent_notices_key_is_an_empty_list(tmp_path, monkeypatch):
    body = (
        "p = [a for a in argv if a.endswith('.md')][0]\n"
        "print(json.dumps({'documents': [{'path': p, 'words': 1, 'findings': []}]}))\n"
    )
    assert run_script(tmp_path, monkeypatch, body)()["batches"][0]["notices"] == []
