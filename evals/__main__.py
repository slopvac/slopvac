"""Command line for the eval harness: python -m evals <command>.

run     lint the corpus with an engine and store the results
score   score stored results (the offline tier; starts no engine)
ab      paired comparison of two stored results
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import math
import os
import shutil
import sys
import tempfile
from collections import Counter
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from . import ab as ab_mod
from . import check as check_mod
from . import claims as claims_mod
from . import corpuslib as lib
from . import differential, gate, labelling, models, procs, runner, scoring


def _cache(args: argparse.Namespace) -> Path:
    return Path(
        args.cache or os.environ.get("SLOPVAC_EVALS_CACHE") or lib.DEFAULT_CACHE
    )


def _emit(data: object, out: str | None) -> None:
    text = json.dumps(data, indent=1, sort_keys=True) + "\n"
    if out:
        Path(out).write_text(text, encoding="utf-8")
    else:
        sys.stdout.write(text)


def cmd_run(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    try:
        engine = runner.Engine.parse(args.engine, Path(args.cwd) if args.cwd else None)
    except runner.EngineError as exc:
        print(f"evals run: {exc}", file=sys.stderr)
        return 2
    if args.skip_format:
        engine = dataclasses.replace(
            engine, unsupported=engine.unsupported | frozenset(args.skip_format)
        )
    wanted = set(args.only or ())
    if args.available:
        base = runner.available_selector(_cache(args))
    else:
        by_id = {d["id"]: d for d in manifest["documents"]}
        missing = set(runner.missing_twins(manifest, _cache(args)))
        # Only a twin the engine can lint is excluded here; an unsupported one
        # stays for staging, which records its documented skip reason.
        skipped = {
            i for i in missing if isinstance(runner.classify(by_id[i], engine), tuple)
        }
        # Only a twin this run would stage counts: selected by --only and lintable.
        counted = {
            i for i in skipped if not wanted or by_id[i]["origin"] in wanted
        }
        if counted:
            shown = ", ".join(sorted(counted)[:3])
            print(
                f"evals run: skipping {len(counted)} generated twins with no text in "
                f"the cache (for example {shown}); restore the recorded twin cache "
                "to run them, or pass `--available` to skip every missing text",
                file=sys.stderr,
            )

        def without_skipped(doc: Mapping[str, Any]) -> bool:
            return runner.default_selector(doc) and doc["id"] not in skipped

        base = without_skipped

    config = Path(args.config) if args.config else None

    def select(doc):
        return base(doc) and (not wanted or doc["origin"] in wanted)

    try:
        results = runner.run_engine(
            engine, manifest, _cache(args), select=select, config=config
        )
    except runner.EngineError as exc:
        print(f"evals run: {exc}", file=sys.stderr)
        return 2
    runner.dump_results(results, Path(args.out))
    return 0


def cmd_score(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    results = runner.load_results(Path(args.results))
    try:
        runner.check_corpus(results, manifest)
    except runner.EngineError as exc:
        print(f"evals score: {exc}", file=sys.stderr)
        return 2
    try:
        labels = scoring.load_verdicts(Path(args.labels)) if args.labels else None
        card = scoring.score(
            manifest,
            results,
            split=args.split,
            labels=labels,
            items=scoring.load_items(Path(args.labels)) if args.labels else (),
            resamples=args.resamples,
        )
    except (ValueError, OSError) as exc:  # RuleAliasConflict and LabelsNeedMigration
        print(f"evals score: {exc}", file=sys.stderr)
        return 2
    _emit(card, args.out)
    return 0


def _split_cards(args: argparse.Namespace, manifest: dict) -> dict[str, dict]:
    results = runner.load_results(Path(args.results))
    runner.check_corpus(results, manifest)
    labels = scoring.load_verdicts(Path(args.labels)) if args.labels else None
    items = scoring.load_items(Path(args.labels)) if args.labels else ()
    return {
        split: scoring.score(manifest, results, split=split, labels=labels, items=items)
        for split in gate.SPLITS
    }


def cmd_baseline(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    try:
        cards = _split_cards(args, manifest)
    except (runner.EngineError, ValueError, OSError) as exc:
        print(f"evals baseline: {exc}", file=sys.stderr)
        return 2
    scored = runner.load_results(Path(args.results))["documents"]
    gate.dump_baseline(gate.make_baseline(cards, list(scored)), Path(args.out))
    return 0


def cmd_gate(args: argparse.Namespace) -> int:
    mode = args.mode or os.environ.get("SLOPVAC_EVALS_GATE", "report")
    if mode not in ("report", "enforce"):
        print(
            f"evals gate: mode must be report or enforce, not {mode!r}", file=sys.stderr
        )
        return 2
    manifest = lib.load_manifest()
    try:
        baseline = gate.load_baseline(Path(args.baseline))
        runner.check_corpus({"corpus": baseline.get("corpus")}, manifest)
        cards = _split_cards(args, manifest)
        runner.check_staging(
            (baseline.get("staging") or {}).get("ui_strings_extractor"),
            ((cards[gate.SPLITS[0]].get("staging")) or {}).get("ui_strings_extractor"),
            what="baseline and the run",
        )
        verdicts = (
            scoring.canonical_labels(scoring.load_verdicts(Path(args.labels)))
            if args.labels
            else {}
        )
    except (OSError, ValueError, runner.EngineError) as exc:
        print(f"evals gate: {exc}", file=sys.stderr)
        return 2
    rows = [{"rule": key[1], "label": label} for key, label in verdicts.items()]
    result = gate.compare(baseline, cards, labels=rows)
    text = gate.markdown(result, mode)
    if args.out:
        Path(args.out).write_text(text, encoding="utf-8")
    sys.stdout.write(text)
    return 1 if not result["passed"] and mode == "enforce" else 0


def cmd_claims(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    try:
        engine = runner.Engine.parse(args.engine, Path(args.cwd) if args.cwd else None)
        data = claims_mod.run_claims(engine, manifest, _cache(args))
    except (runner.EngineError, OSError) as exc:
        print(f"evals claims: {exc}", file=sys.stderr)
        return 2
    claims_mod.dump_claims(data, Path(args.out))
    return 0


def _incomplete(message: str) -> int:
    print(f"evals check: {message}", file=sys.stderr)
    return 2


def cmd_check(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    try:
        thresholds = check_mod.load_thresholds()
        check_mod.validate_allow(thresholds["allow"], manifest)
        for flag, value in (
            ("--labels", args.labels),
            ("--claims", args.claims),
            ("--baseline", args.baseline),
            ("--previous", args.previous),
        ):
            if not value:
                return _incomplete(f"{flag} is required")
        results = check_mod.load_results(Path(args.results))
        check_mod.validate_results(results, args.results)
        runner.check_corpus(results, manifest)
        runner.check_config_current(results, args.results)
        labels_path = Path(args.labels)
        check_mod.validate_labels(labels_path)
        labels = scoring.canonical_labels(scoring.load_verdicts(labels_path))
        if not labels:
            return _incomplete(f"{labels_path} holds no labels")
        if args.final:
            problems = check_mod.spot_check_problems(labels_path)
            if problems:
                return _incomplete("; ".join(problems))
        claims = claims_mod.load_claims(Path(args.claims))
        claims_mod.check_identity(claims, results)
        meta = check_mod.rule_metadata(claims.get("rules"), str(args.claims))
        baseline = gate.load_baseline(Path(args.baseline))
        check_mod.validate_baseline(baseline, args.baseline)
        runner.check_corpus({"corpus": baseline.get("corpus")}, manifest)
        shared, _ = check_mod.ratchet_population(manifest, results, baseline)
        runner.check_staging(
            (baseline.get("staging") or {}).get("ui_strings_extractor"),
            runner.strings_staging(shared, manifest),
            what="baseline and the run's shared population",
        )
        previous = check_mod.load_results(Path(args.previous))
        check_mod.validate_results(previous, args.previous)
        runner.check_corpus(previous, manifest)
        problems = check_mod.coverage_problems(manifest, results, thresholds["allow"])
        if problems:
            text = check_mod.incomplete_markdown(problems)
            sys.stdout.write(text)
            if args.out:
                Path(args.out).write_text(text, encoding="utf-8")
            return 2
        rows = check_mod.evaluate(
            manifest,
            results,
            labels,
            thresholds,
            meta,
            claims,
            baseline=baseline,
            previous=previous,
            items=scoring.load_items(labels_path),
        )
    except (
        OSError,
        ValueError,
        KeyError,
        runner.EngineError,
        scoring.RuleAliasConflict,
    ) as exc:
        return _incomplete(f"{type(exc).__name__}: {exc}")
    text = check_mod.markdown(rows)
    if args.out:
        Path(args.out).write_text(text, encoding="utf-8")
    sys.stdout.write(text)
    return check_mod.exit_code(rows)


def _model_tasks(args: argparse.Namespace) -> tuple[list[dict], list[dict]]:
    models.select_tasks([], args.task or [])  # a typo is named before the corpus is read
    notes = {}
    rules_dir = Path(args.rules_dir)
    if rules_dir.is_dir():
        notes = labelling.rule_notes(rules_dir)
    tasks = models.build_tasks(
        lib.load_manifest(), _cache(args), per_type=args.per_type, notes=notes
    )
    tasks = models.select_tasks(tasks, args.task or [])
    return tasks, models.load_models(Path(args.models))


def _builder_inputs(args: argparse.Namespace) -> dict[str, Path]:
    """Every file the default task builder reads: manifest, rule files, corpus texts."""
    inputs = {"manifest": Path(lib.MANIFEST_PATH)}
    rules_dir = Path(args.rules_dir)
    if rules_dir.is_dir():
        for path in sorted(rules_dir.glob("*.yml")):
            inputs[f"rule file {path.name}"] = path
    cache = _cache(args)
    for doc in lib.load_manifest(lib.MANIFEST_PATH).get("documents", []):
        if doc.get("committed"):
            path = lib.committed_file(doc)
        else:
            folder = "twins" if doc.get("origin") == "model-twin" else "docs"
            path = cache / folder / f"{doc['id']}.txt"
        inputs[f"corpus file of {doc['id']}"] = path
    return inputs


def _names_one_file(out: Path, path: Path) -> bool:
    """True when `out` resolves to `path`, through links and `..`, existing or not."""
    if out.resolve() == path.resolve():
        return True
    return out.exists() and path.exists() and models.same_file(out, path)


def _rescore(args: argparse.Namespace) -> int:
    """`models rescore`: score an archived run again, asking no model."""
    given = Path(args.path)
    if given.name.endswith(".journal.jsonl"):
        journal_path = given
        results_path = given.with_name(given.name.removesuffix(".journal.jsonl") + ".json")
    else:
        results_path = given
        journal_path = given.with_suffix(".journal.jsonl")
    out = Path(args.out)
    inputs = {"results": results_path, "journal": journal_path}
    if args.candidates_from:
        inputs["candidates journal"] = Path(args.candidates_from)
    if args.tasks:
        inputs["task set"] = Path(args.tasks)
    else:
        inputs.update(_builder_inputs(args))
    for role, path in inputs.items():
        if _names_one_file(out, path):
            raise models.model_error("rescore-alias", out=out.name, role=role)
    results = models.load(results_path)
    journal = models.ArchivedJournal(journal_path)
    candidates = (
        models.ArchivedJournal(Path(args.candidates_from))
        if args.candidates_from
        else None
    )
    if args.tasks:
        tasks = json.loads(Path(args.tasks).read_text("utf-8"))
    else:
        notes = {}
        rules_dir = Path(args.rules_dir)
        if rules_dir.is_dir():
            notes = labelling.rule_notes(rules_dir)
        tasks = models.build_tasks(
            lib.load_manifest(lib.MANIFEST_PATH),
            _cache(args),
            per_type=args.per_type,
            notes=notes,
        )
        tasks = models.select_tasks(tasks, results.get("task_filter") or [])
    engine, fingerprint = models.memory_engine(args.engine)
    rescored = models.rescore(
        results,
        journal,
        tasks,
        models.make_linter(engine),
        engine=fingerprint,
        candidates=candidates,
    )
    models.dump(rescored, out)
    return 0


def cmd_models(args: argparse.Namespace) -> int:
    try:
        if args.models_command == "rescore":
            return _rescore(args)
        if args.models_command == "summarize":
            docs = [models.load(Path(path)) for path in args.results]
            summary = models.summarize(
                models.merge_results(*docs) if len(docs) > 1 else docs[0]
            )
            _emit(summary, args.out)
            return 0
        if args.models_command == "recommend":
            docs = [models.load(Path(path)) for path in args.results]
            _emit(
                models.combined_recommendations(
                    docs,
                    publish=args.publish,
                    rescored=args.rescored,
                    separated=args.separated,
                ),
                args.out,
            )
            return 0
        if args.models_command == "cost":
            report = models.estimate_cost(
                models.load_usage_records(Path(args.path)),
                models.load_prices(Path(args.prices)),
            )
            _emit(report, args.out)
            return 0
        tasks, roster = _model_tasks(args)
        if bool(args.only_model) != bool(args.candidates_from):
            raise models.ModelEvalError(
                "--only-model and --candidates-from go together"
            )
        candidates = (
            models.Journal(Path(args.candidates_from)) if args.candidates_from else None
        )
        counted = models.plan(tasks, roster, args.repeats, args.only_model)
        if args.task:
            counted["task_filter"] = sorted(set(args.task))
        models.frozen_candidates(  # fail before any call if a candidate is missing
            tasks, roster, args.repeats, args.only_model, candidates
        )
        if args.models_command == "plan":
            _emit(counted, None)
            return 0
        if args.task and not args.out:
            print(
                "evals models run: --task needs --out, so a filtered run cannot "
                "reuse the dated output of a full run",
                file=sys.stderr,
            )
            return 2
        if args.confirm_calls != counted["total_calls"]:
            print(
                f"evals models run: the plan is {counted['total_calls']} calls; "
                "pass that number to --confirm-calls to approve it",
                file=sys.stderr,
            )
            return 2
        out = Path(args.out) if args.out else models.default_output(models.today())
        journal_path = out.with_suffix(".journal.jsonl")
        ledger_path = out.with_suffix(".ledger.jsonl")
        if args.candidates_from:
            models.reject_aliases(
                Path(args.candidates_from),
                out=out,
                journal=journal_path,
                ledger=ledger_path,
                lock=Path(str(ledger_path) + ".lock"),
            )
        if (
            args.task
            and not (journal_path.is_file() and journal_path.stat().st_size)
            and (
                out.exists()
                or (ledger_path.is_file() and ledger_path.stat().st_size)
            )
        ):
            print(
                f"evals models run: {out.name} or {ledger_path.name} exists without "
                f"{journal_path.name}, so a filtered run could overwrite an earlier run; "
                "choose a fresh --out path",
                file=sys.stderr,
            )
            return 2
        if (
            journal_path.is_file()
            and journal_path.stat().st_size
            and not ledger_path.is_file()
        ):
            print(
                f"evals models run: {journal_path.name} exists without {ledger_path.name}, "
                "so its spent invocations are unknown; start with a fresh --out path",
                file=sys.stderr,
            )
            return 2
        # Refuse before any model call: the engine, the journal's identity and the
        # baseline's identity.
        engine, fingerprint = models.memory_engine(args.engine)
        if candidates is not None:
            candidates.require_baseline(models.SCORER_VERSION, fingerprint)
        try:
            with models.Budget(args.max_invocations, ledger_path) as budget:
                journal = models.Journal(
                    journal_path,
                    task_filter=sorted(set(args.task)) if args.task else None,
                )
                journal.require_identity(models.SCORER_VERSION, fingerprint)
                results = models.execute(
                    tasks,
                    roster,
                    args.repeats,
                    models.make_linter(engine),
                    workers=args.workers,
                    budget=budget,
                    journal=journal,
                    only_model=args.only_model,
                    candidates=candidates,
                    engine=fingerprint,
                )
                models.dump(
                    {**results, "task_filter": sorted(set(args.task))}
                    if args.task
                    else results,
                    out,
                )
        except models.BudgetExceeded as exc:
            print(
                f"evals models run: {exc}; {journal_path} keeps the finished calls",
                file=sys.stderr,
            )
            return 2
        return 0
    except (
        models.ModelEvalError,
        runner.EngineError,
        procs.UnsupportedPlatform,
    ) as exc:
        print(f"evals models: {exc}", file=sys.stderr)
        return 2


def cmd_ab(args: argparse.Namespace) -> int:
    manifest = lib.load_manifest()
    try:
        report = ab_mod.ab(
            manifest,
            runner.load_results(Path(args.a)),
            runner.load_results(Path(args.b)),
            split=args.split,
            resamples=args.resamples,
        )
    except runner.EngineError as exc:
        print(f"evals ab: {exc}", file=sys.stderr)
        return 2
    report["regressions"] = ab_mod.regressions(report)
    _emit(report, args.out)
    return 1 if report["regressions"] and args.fail_on_regression else 0


DEFAULT_RULES_DIR = lib.EVALS_DIR.parent / "tests/fixtures/rules-2x"


def _paths(args: argparse.Namespace) -> dict[str, Path]:
    d = Path(args.dir)
    return {
        "items": d / "items.jsonl",
        "resampled": d / "resampled.jsonl",
        "judgments": d / "judgments",
        "human": d / "human.jsonl",
        "labels": d / "labels.jsonl",
        "revisions": d / "revisions.jsonl",
        "disputes": d / "disputes.jsonl",
        "spot": d / "spot-check.json",
        "stats": d / "stats.json",
    }


def cmd_label_sample(args: argparse.Namespace) -> int:
    p = _paths(args)
    existing = labelling.read_jsonl(p["items"])
    manifest = lib.load_manifest()
    results = runner.load_results(Path(args.results))
    try:
        labelling.check_unique_ids(existing)
        runner.check_corpus(results, manifest)
    except (runner.EngineError, ValueError) as exc:
        print(f"evals label sample: {exc}", file=sys.stderr)
        return 2
    try:
        new = labelling.sample_items(
            manifest,
            results,
            per_rule=args.per_rule,
            origins=args.origins,
            existing=existing,
        )
    except ValueError as exc:
        print(f"evals label sample: {exc}", file=sys.stderr)
        return 2
    if args.dry_run:
        per_rule = Counter(i["rule"] for i in new)
        for rule in sorted(per_rule):
            print(f"{rule}\t{per_rule[rule]}")
        print(f"total\t{len(new)}")
        return 0
    labelling.write_jsonl(p["items"], [*existing, *new])
    print(f"{len(new)} new items, {len(existing) + len(new)} total")
    return 0


def _replace_pair(first: tuple[Path, list], second: tuple[Path, list]) -> None:
    """Write both files to temporaries, then rename both; a failure changes neither.

    A rename that fails after the first one restores the first file from a copy
    of its original (or removes it when there was none) before the error rises.
    """
    staged: list[tuple[Path, Path]] = []
    backups: list[tuple[Path, Path | None]] = []
    created: list[Path] = []

    def reserve(path: Path, tag: str) -> Path:
        """Exclusively create a uniquely named sibling; only this call's files are cleaned up."""
        fd, name = tempfile.mkstemp(dir=path.parent, prefix=f"{path.name}.", suffix=f".{tag}")
        os.close(fd)
        made = Path(name)
        created.append(made)
        return made

    try:
        for path, rows in (first, second):
            path.parent.mkdir(parents=True, exist_ok=True)
            tmp = reserve(path, "tmp")
            labelling.write_jsonl(tmp, rows)
            os.chmod(tmp, path.stat().st_mode & 0o7777 if path.exists() else 0o644)
            staged.append((tmp, path))
        for _, path in staged:
            if path.exists():
                bak = reserve(path, "bak")
                shutil.copy2(path, bak)
                backups.append((path, bak))
            else:
                backups.append((path, None))
        done = []
        try:
            for tmp, path in staged:
                os.replace(tmp, path)
                done.append(path)
        except BaseException:
            for path, bak in backups:
                if path in done:
                    if bak is None:
                        path.unlink(missing_ok=True)
                    else:
                        os.replace(bak, path)
            raise
    finally:
        for made in created:
            made.unlink(missing_ok=True)


def _canonical(rows: list[dict]) -> dict[str, list[str]]:
    """Old id to its sorted new ids: row order and id order carry no meaning."""
    return {r["old"]: sorted(r["new"]) for r in rows}


def cmd_label_resample(args: argparse.Namespace) -> int:
    p = _paths(args)
    existing = labelling.read_jsonl(p["items"])
    recorded = labelling.read_jsonl(p["resampled"])
    try:
        labelling.check_unique_ids(existing)
        results = runner.load_results(Path(args.results))
        runner.check_corpus(results, lib.load_manifest())
        new, mapping = labelling.recover_items(
            lib.load_manifest(),
            results,
            lost=labelling.lost_old_ids(Path(args.dir)),
            existing=existing,
        )
        done: dict[str, list[str]] = {}
        for n, row in enumerate(recorded, 1):
            old, ids = row.get("old"), row.get("new")
            if (
                set(row) != {"old", "new"}
                or not isinstance(old, str)
                or not isinstance(ids, list)
                or not all(isinstance(i, str) for i in ids)
                or old not in mapping
                or old in done
            ):
                raise ValueError(f"resampled.jsonl row {n} is not a mapping of a lost id")
            if sorted(ids) != sorted(mapping[old]):
                raise ValueError(
                    f"resampled.jsonl already maps {old} to {ids}; this report gives "
                    f"{mapping[old]}, and a recorded id is never remapped"
                )
            done[old] = ids
    except (runner.EngineError, ValueError) as exc:
        print(f"evals label resample: {exc}", file=sys.stderr)
        return 2
    rows = [{"old": old, "new": mapping[old]} for old in sorted(mapping)]
    changed = bool(new) or _canonical(rows) != _canonical(recorded)
    if args.dry_run:
        print(f"{len(new)} new items for {len(mapping)} old ids")
        return 0
    if changed:
        _replace_pair((p["items"], [*existing, *new]), (p["resampled"], rows))
    print(f"{len(new)} new items for {len(mapping)} old ids")
    return 0


def _judge_start_refusal(judgments: Path, out: Path, ledger: Path) -> str | None:
    """Why a judge run must not start, or None. The ledger holds the spent count.

    Every artifact an earlier run leaves (the judgments file of any size and the
    ledger lock) with no ledger would let a fresh ledger reset the ceiling.
    """
    wanted = {out.name, ledger.name, ledger.name + ".lock"}
    folded = {w.lower() for w in wanted}
    if judgments.is_dir():
        strays = sorted(
            f.name
            for f in judgments.iterdir()
            if f.name not in wanted and f.name.lower() in folded
        )
        if strays:
            return (
                f"{', '.join(strays)} differs from the family files only in letter "
                "case, so a ledger could fork; rename or remove it"
            )
    if not ledger.exists():
        lock = ledger.with_name(ledger.name + ".lock")
        left = [f.name for f in (out, lock) if f.exists()]
        if left:
            return (
                f"{' and '.join(left)} exists without {ledger.name}, so its spent "
                "invocations are unknown; start with a fresh --dir"
            )
    return None


MAX_WORKERS = 32


def _positive_seconds(text: str) -> float:
    try:
        value = float(text)
    except ValueError:
        value = math.nan
    if not math.isfinite(value) or value <= 0:
        raise argparse.ArgumentTypeError(f"{text!r} is not a finite number above zero")
    return value


def _worker_count(text: str) -> int:
    try:
        value = int(text)
    except ValueError:
        value = 0
    if not 1 <= value <= MAX_WORKERS:
        raise argparse.ArgumentTypeError(f"{text!r} is not a whole number from 1 to {MAX_WORKERS}")
    return value


def cmd_label_judge(args: argparse.Namespace) -> int:
    p = _paths(args)
    out = p["judgments"] / f"{args.family}.jsonl"
    try:
        labelling.check_identity(args.family, args.model)  # before any ledger exists
    except runner.EngineError as exc:
        print(f"evals label judge: {exc}", file=sys.stderr)
        return 2
    ledger = out.with_suffix(".ledger.jsonl")
    try:
        items = labelling.read_jsonl(p["items"])
        labelling.check_unique_ids(items)
        if args.items:
            chosen = Path(args.items)
            if not chosen.is_file():
                raise ValueError(f"--items {chosen} is not a file")
            items = labelling.select_items(items, labelling.read_jsonl(chosen))
    except (ValueError, OSError) as exc:
        print(f"evals label judge: {exc}", file=sys.stderr)
        return 2
    try:
        procs.require_noreap_wait()
        refusal = _judge_start_refusal(p["judgments"], out, ledger)
        if refusal:
            print(f"evals label judge: {refusal}", file=sys.stderr)
            return 2
        live = procs.LiveGroups()
        with models.Budget(args.max_invocations, ledger) as budget:
            # Read the file only once the ledger lock is held, so the attempt counts are current.
            saved = labelling.read_jsonl(out)
            rows = labelling.judge_items(
                items,
                labelling.command_asker(args.provider_cmd, args.timeout, live),
                family=args.family,
                model=args.model,
                manifest=lib.load_manifest(),
                cache=_cache(args),
                notes=labelling.rule_notes(Path(args.rules_dir)),
                done=labelling.completed(saved, args.model),
                failed=labelling.failed_attempts(saved, args.model),
                sink=lambda row: labelling.append_jsonl(out, [row]),
                budget=budget,
                workers=args.workers,
                live=live,
            )
        skipped = labelling.skipped_pairs(labelling.read_jsonl(out), args.model)
    except models.BudgetExceeded as exc:
        print(
            f"evals label judge: {exc}; {out} keeps the finished judgments",
            file=sys.stderr,
        )
        return 2
    except (
        models.ModelEvalError,
        runner.EngineError,
        procs.UnsupportedPlatform,
        OSError,
    ) as exc:
        print(f"evals label judge: {exc}", file=sys.stderr)
        return 2
    failed = sum(1 for r in rows if labelling.is_failed(r))
    print(f"{len(rows) - failed} judgments and {failed} failed calls written to {out}")
    for item, order in skipped:
        print(
            f"skipped {item} {order}: {labelling.MAX_ATTEMPTS} provider calls failed",
            file=sys.stderr,
        )
    return 0


def _merge_options(args: argparse.Namespace) -> dict:
    """The merge options `label merge` and `label worksheet` share, so their queues agree."""
    return {
        "tiebreak": args.tiebreak,
        "primary": args.primary,
        "severities": labelling.rule_severities(Path(args.rules_dir)),
        "spot_cap": args.spot_cap,
    }


def cmd_label_merge(args: argparse.Namespace) -> int:
    p = _paths(args)
    try:
        judgments, ignored = labelling.usable_judgments(
            [
                r
                for f in sorted(p["judgments"].glob("*.jsonl"))
                for r in labelling.read_jsonl(f)
            ]
        )
    except runner.EngineError as exc:
        print(f"evals label merge: {exc}", file=sys.stderr)
        return 2
    if ignored:
        print(
            f"evals label merge: ignored {ignored} judgments without a model, "
            "from another prompt version or from an older model",
            file=sys.stderr,
        )
    before = labelling.read_jsonl(p["labels"])
    previous = {r["item"]: r["label"] for r in before}
    previous_sources = {r["item"]: r["source"] for r in before if "source" in r}
    try:
        merged = labelling.merge(
            labelling.read_jsonl(p["items"]),
            judgments,
            labelling.read_jsonl(p["human"]),
            **_merge_options(args),
        )
    except ValueError as exc:
        print(f"evals label merge: {exc}", file=sys.stderr)
        return 2
    p["spot"].parent.mkdir(parents=True, exist_ok=True)
    p["spot"].write_text(
        json.dumps(merged["spot_check"], indent=1) + "\n", encoding="utf-8"
    )
    # Both queues go out before a pending spot check can stop the merge: the
    # tie-break judge reads disputes.jsonl, and a human answers the spot check.
    labelling.write_jsonl(p["disputes"], merged["disputes"])
    if merged["spot_pending"]:
        waiting = (
            f"{len(merged['spot_pending'])} of {len(merged['spot_check'])} "
            "spot-check items have no human verdict"
        )
        if not args.spot_pending_ok:
            print(
                f"evals label merge: {waiting}; record them with `label resolve` "
                f"(see {p['spot']}), then merge again",
                file=sys.stderr,
            )
            return 2
        print(
            f"evals label merge: {waiting}; writing the labels anyway "
            "(--spot-pending-ok), and stats.json counts them",
            file=sys.stderr,
        )
    labelling.write_jsonl(p["labels"], merged["labels"])
    labelling.append_jsonl(
        p["revisions"],
        labelling.revisions_for_merge(
            previous,
            merged["labels"],
            args.date or labelling.today(),
            labelling.read_jsonl(p["human"]),
            previous_sources,
        ),
    )
    p["stats"].write_text(
        json.dumps(merged["stats"], indent=1, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        json.dumps(
            {
                k: v
                for k, v in merged["stats"].items()
                if k not in ("positives_by_rule", "uncertain_by_rule")
            }
        )
    )
    return 0


def cmd_label_resolve(args: argparse.Namespace) -> int:
    p = _paths(args)
    if args.item not in {i["id"] for i in labelling.read_jsonl(p["items"])}:
        print(f"evals label resolve: unknown item {args.item}", file=sys.stderr)
        return 2
    try:
        row = labelling.record_human(
            item=args.item,
            label=args.verdict,
            reviewer=args.reviewer,
            reason=args.reason,
            date=args.date or labelling.today(),
        )
    except ValueError as exc:
        print(f"evals label resolve: {exc}", file=sys.stderr)
        return 2
    labelling.append_jsonl(p["human"], [row])
    return 0


def cmd_label_worksheet(args: argparse.Namespace) -> int:
    p = _paths(args)
    try:
        judgments, _ = labelling.usable_judgments(
            [
                r
                for f in sorted(p["judgments"].glob("*.jsonl"))
                for r in labelling.read_jsonl(f)
            ]
        )
        docs = {d["id"]: d for d in lib.load_manifest()["documents"]}
        cache = _cache(args)
        families, rows = labelling.worksheet_rows(
            labelling.read_jsonl(p["items"]),
            judgments,
            labelling.read_jsonl(p["human"]),
            doc_text=lambda doc: runner.text_path(docs[doc], cache).read_text("utf-8"),
            notes=labelling.rule_notes(Path(args.rules_dir)),
            **_merge_options(args),
        )
        labelling.write_worksheet(Path(args.out), families, rows)
    except (runner.EngineError, ValueError, OSError) as exc:
        print(f"evals label worksheet: {exc}", file=sys.stderr)
        return 2
    print(f"{len(rows)} rows written to {args.out}")
    return 0


def cmd_label_import_worksheet(args: argparse.Namespace) -> int:
    p = _paths(args)
    try:
        rows = labelling.worksheet_verdicts(
            Path(args.csv),
            {i["id"] for i in labelling.read_jsonl(p["items"])},
            labelling.read_jsonl(p["human"]),
            reviewer=args.reviewer,
            date=args.date or labelling.today(),
        )
        labelling.append_jsonl(p["human"], rows)
    except (ValueError, OSError) as exc:
        print(f"evals label import-worksheet: {exc}", file=sys.stderr)
        return 2
    print(f"{len(rows)} human verdicts recorded")
    return 0


def _origins(value: str) -> tuple[str, ...]:
    chosen = tuple(dict.fromkeys(v.strip() for v in value.split(",") if v.strip()))
    unknown = [o for o in chosen if o not in labelling.SAMPLE_ORIGINS]
    if not chosen or unknown:
        raise argparse.ArgumentTypeError(
            f"pick from {', '.join(labelling.SAMPLE_ORIGINS)}"
            + (f", not {', '.join(unknown)}" if unknown else "")
        )
    return chosen


def _family(value: str) -> str:
    if value not in labelling.FAMILY_PATTERNS:
        raise argparse.ArgumentTypeError(
            f"unknown judge family {value!r}; "
            f"pick from {', '.join(labelling.FAMILY_PATTERNS)}"
        )
    return value


def _families(value: str) -> tuple[str, ...]:
    names = dict.fromkeys(v.strip() for v in value.split(",") if v.strip())
    return tuple(_family(n) for n in names)


def _count(value: str) -> int:
    n = int(value)
    if n < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return n


def _add_merge_options(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--rules-dir", default=str(DEFAULT_RULES_DIR))
    parser.add_argument(
        "--tiebreak",
        type=_family,
        help="family whose stable verdict labels a dispute of the primary families",
    )
    parser.add_argument(
        "--primary",
        type=_families,
        help="comma-separated primary families (default: "
        f"{','.join(labelling.PRIMARY_FAMILIES)})",
    )
    parser.add_argument(
        "--spot-cap",
        type=_count,
        default=labelling.SPOT_CAP,
        help="the most automatic and tie-break labels to spot-check",
    )


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog="python -m evals", description=__doc__)
    sub = p.add_subparsers(dest="command", required=True)

    r = sub.add_parser("run", help="lint the corpus and store results")
    r.add_argument("--engine", default="slopvac", help="a slopvac command")
    r.add_argument("--cwd", help="working directory for the engine")
    r.add_argument("--cache", help="corpus cache directory")
    r.add_argument("--only", action="append", help="limit to an origin class")
    r.add_argument(
        "--available", action="store_true", help="skip documents with no local text"
    )
    r.add_argument(
        "--skip-format",
        action="append",
        help="skip a document format, for a run that must not depend on installed converters",
    )
    r.add_argument(
        "--config",
        help="3.x config file for the engine's lint; the python engine refuses it",
    )
    r.add_argument("--out", required=True)
    r.set_defaults(func=cmd_run)

    s = sub.add_parser("score", help="score stored results")
    s.add_argument("results")
    s.add_argument("--split", default="all", choices=("all", "tuning", "holdout"))
    s.add_argument(
        "--labels", help="adjudicated labels (JSON Lines) for precision and recall"
    )
    s.add_argument("--resamples", type=int, default=1000)
    s.add_argument("--out")
    s.set_defaults(func=cmd_score)

    cl = sub.add_parser("claims", help="run `slopvac claims` on the rewrite pairs")
    cl.add_argument("--engine", required=True, help="a slopvac command")
    cl.add_argument("--cwd", help="working directory for the engine")
    cl.add_argument("--cache", help="corpus cache directory")
    cl.add_argument("--out", required=True)
    cl.set_defaults(func=cmd_claims)

    ck = sub.add_parser(
        "check", help="apply the release-validation thresholds to stored results"
    )
    ck.add_argument("results", help="results of `evals run`")
    ck.add_argument("--labels", help="labels.jsonl; spot-check files sit beside it (required)")
    ck.add_argument("--claims", help="output of `evals claims` (required)")
    ck.add_argument("--baseline", help="2.x baseline for the ratchet (required)")
    ck.add_argument("--previous", help="results of the previous candidate (required)")
    ck.add_argument(
        "--final", action="store_true", help="exit 2 while a spot-check item is open"
    )
    ck.add_argument("--out", help="also write the report here")
    ck.set_defaults(func=cmd_check)

    lab = sub.add_parser("label", help="build and maintain adjudicated labels")
    lab.add_argument(
        "--dir", default=str(labelling.LABELS_DIR), help="labels directory"
    )
    lsub = lab.add_subparsers(dest="label_command", required=True)

    ls = lsub.add_parser("sample", help="pick findings to label")
    ls.add_argument("results")
    ls.add_argument("--per-rule", type=int, default=40)
    ls.add_argument(
        "--origins",
        type=_origins,
        default=labelling.DEFAULT_ORIGINS,
        help="comma-separated origins to sample, from "
        f"{', '.join(labelling.SAMPLE_ORIGINS)} "
        f"(default {','.join(labelling.DEFAULT_ORIGINS)})",
    )
    ls.add_argument(
        "--dry-run",
        action="store_true",
        help="print the new item count per rule and in total; write nothing",
    )
    ls.set_defaults(func=cmd_label_sample)

    lr = lsub.add_parser(
        "resample",
        help="re-sample the findings the id migration removed, from a report with columns",
    )
    lr.add_argument("results")
    lr.add_argument(
        "--dry-run", action="store_true", help="print the new item count; write nothing"
    )
    lr.set_defaults(func=cmd_label_resample)

    lj = lsub.add_parser("judge", help="ask one model family about every pending item")
    lj.add_argument("--family", required=True)
    lj.add_argument("--model", required=True)
    lj.add_argument("--provider-cmd", required=True, help="reads a prompt on stdin")
    lj.add_argument(
        "--max-invocations",
        type=int,
        required=True,
        help="hard cap on provider calls, counted in the family ledger across resumes",
    )
    lj.add_argument(
        "--timeout",
        type=_positive_seconds,
        default=procs.OUTER_TIMEOUT,
        help="seconds one provider call may run before it counts as failed "
        f"(default {procs.OUTER_TIMEOUT}, above the adapter's credential wait)",
    )
    lj.add_argument(
        "--workers",
        type=_worker_count,
        default=1,
        help=f"provider calls to run at once, 1 to {MAX_WORKERS} (default 1)",
    )
    lj.add_argument("--rules-dir", default=str(DEFAULT_RULES_DIR))
    lj.add_argument("--cache")
    lj.add_argument(
        "--items",
        help="judge only the items this JSON Lines file names, such as disputes.jsonl",
    )
    lj.set_defaults(func=cmd_label_judge)

    lm = lsub.add_parser("merge", help="combine judgments into labels and disputes")
    lm.add_argument("--date", default=None)
    _add_merge_options(lm)
    lm.add_argument(
        "--spot-pending-ok",
        action="store_true",
        help="write the labels while spot-check items wait for a human verdict",
    )
    lm.set_defaults(func=cmd_label_merge)

    lr = lsub.add_parser("resolve", help="record a human verdict")
    lr.add_argument("item")
    lr.add_argument("verdict", choices=("tp", "fp"))
    lr.add_argument("--reviewer", required=True)
    lr.add_argument("--reason", required=True)
    lr.add_argument("--date", default=None)
    lr.set_defaults(func=cmd_label_resolve)

    lw = lsub.add_parser(
        "worksheet", help="write the disputes and spot-check items as one CSV"
    )
    lw.add_argument("--out", required=True)
    lw.add_argument("--cache")
    _add_merge_options(lw)
    lw.set_defaults(func=cmd_label_worksheet)

    li = lsub.add_parser(
        "import-worksheet", help="record the tp and fp rows of a filled worksheet"
    )
    li.add_argument("csv")
    li.add_argument("--reviewer", required=True)
    li.add_argument("--date", default=None)
    li.set_defaults(func=cmd_label_import_worksheet)

    b = sub.add_parser("baseline", help="write a ratchet baseline from stored results")
    b.add_argument("results")
    b.add_argument("--labels")
    b.add_argument("--out", required=True)
    b.set_defaults(func=cmd_baseline)

    g = sub.add_parser("gate", help="compare stored results with a baseline")
    g.add_argument("results")
    g.add_argument("--baseline", required=True)
    g.add_argument("--labels")
    g.add_argument(
        "--mode",
        choices=("report", "enforce"),
        help="default: SLOPVAC_EVALS_GATE, else report",
    )
    g.add_argument("--out", help="write the markdown summary here")
    g.set_defaults(func=cmd_gate)
    mo = sub.add_parser("models", help="compare models per review type")
    msub = mo.add_subparsers(dest="models_command", required=True)
    for name in ("plan", "run"):
        sp = msub.add_parser(name, help=f"{name} the model runs")
        sp.add_argument(
            "--models", required=True, help="JSON file naming a command per model"
        )
        sp.add_argument("--repeats", type=int, default=models.MIN_REPEATS)
        sp.add_argument("--per-type", type=int, default=12)
        sp.add_argument("--cache")
        sp.add_argument(
            "--only-model",
            help="run only the jobs this model adds to an earlier run",
        )
        sp.add_argument(
            "--candidates-from",
            help="journal of the earlier run, read-only; supplies the other "
            "models' rewrites for --only-model",
        )
        sp.add_argument("--rules-dir", default=str(DEFAULT_RULES_DIR))
        sp.add_argument(
            "--task",
            action="append",
            metavar="TYPE:ROLE",
            help="run only these tasks, for example mechanical:reviewer; "
            "repeatable; rewrite:reviewer selects the planted rewrite reviews",
        )
        sp.set_defaults(func=cmd_models)
    run_parser = msub.choices["run"]
    run_parser.add_argument(
        "--engine",
        help="a 3.x slopvac command that reads stdin in memory; defaults to "
        "target/release/slopvac. The python engine is refused.",
    )
    run_parser.add_argument("--confirm-calls", type=int, required=True)
    run_parser.add_argument("--workers", type=int, default=4)
    run_parser.add_argument(
        "--max-invocations",
        type=int,
        required=True,
        help="ceiling on model-command spawns, retries included, across resumes",
    )
    run_parser.add_argument("--out")
    sm = msub.add_parser("summarize", help="summarise a results file")
    sm.add_argument(
        "results", nargs="+", help="results files of one task set, joined in order"
    )
    sm.add_argument("--out")
    sm.set_defaults(func=cmd_models)
    rc = msub.add_parser(
        "recommend",
        help="write the reviewer rows that feed the agents crate and the docs",
    )
    rc.add_argument(
        "results",
        nargs="+",
        help="results files; files of one task set are joined, and each review type "
        "takes the rows of the newest run that measured it (files of one run that measured other jobs are merged)",
    )
    rc.add_argument(
        "--publish",
        action="store_true",
        help="write the rows; without it the file is pending re-evaluation, with no rows",
    )
    rc.add_argument(
        "--rescored",
        metavar="DATE",
        help="the date the rescored files were rescored; recorded for the types "
        "measured only by rescored files",
    )
    rc.add_argument(
        "--separated",
        action="append",
        default=[],
        metavar="TYPE:HIGHER>LOWER",
        help="a reviewer pair whose gap a paired resample puts outside noise; repeatable",
    )
    rc.add_argument("--out")
    rc.set_defaults(func=cmd_models)
    rs = msub.add_parser(
        "rescore",
        help="score an earlier run again from its archived answers; asks no model",
    )
    rs.add_argument(
        "path", help="the run's results .json or its .journal.jsonl (the other is its sibling)"
    )
    rs.add_argument("--out", required=True, help="the new results file")
    rs.add_argument(
        "--tasks",
        help="JSON list of the run's task set; default: built from the corpus, "
        "which must hash to the run's tasks_sha256",
    )
    rs.add_argument(
        "--candidates-from",
        help="journal of the earlier run that an --only-model run took its rewrites from",
    )
    rs.add_argument("--per-type", type=int, default=12)
    rs.add_argument("--cache")
    rs.add_argument("--rules-dir", default=str(DEFAULT_RULES_DIR))
    rs.add_argument(
        "--engine",
        help="a 3.x slopvac command that reads stdin in memory; defaults to "
        "target/release/slopvac",
    )
    rs.set_defaults(func=cmd_models)
    cs = msub.add_parser(
        "cost",
        help="tokens and estimated cost per model from a results file or journal",
    )
    cs.add_argument("path", help="a results .json or a .journal.jsonl")
    cs.add_argument("--prices", default=str(models.PRICES_PATH))
    cs.add_argument("--out")
    cs.set_defaults(func=cmd_models)

    a = sub.add_parser("ab", help="paired comparison of two stored results")
    a.add_argument("a")
    a.add_argument("b")
    a.add_argument("--split", default="all", choices=("all", "tuning", "holdout"))
    a.add_argument("--resamples", type=int, default=1000)
    a.add_argument("--fail-on-regression", action="store_true")
    a.add_argument("--out")
    a.set_defaults(func=cmd_ab)
    differential.register(sub)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
