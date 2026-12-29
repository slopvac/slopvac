//! The offline accuracy ratchet: per-rule recall, false positives, human-text findings and
//! precision of the core rules, compared with a committed baseline.
//!
//! It ports the semantics of `evals/gate.py` (see `stats.rs`) and reads only committed files:
//! the eval corpus, `evals/defect-bank.json` and the hand-judged labels. It blocks a rule
//! getting worse. It is not an absolute accuracy bar. It also fails when a rule moved beyond the
//! noise in the improving direction, because a stale baseline hides a later regression inside
//! the slack: record it again then.
//!
//! Record the baseline with `task accuracy-baseline`.
//!
//! # Inputs
//!
//! A corpus document runs as `lint` runs a file with no config: its upstream
//! `source.path` is its relative path, its own `slopvac:` front matter and inline directives
//! declare its genre (read through `slopvac_config::document`, as `lint` reads them), and the
//! engine detects the genre otherwise. The parser comes from the file kind of `source.path`, as
//! `lint` picks it: `.rst` is read through docutils, source files as comments, `.mdx` as MDX and
//! `.html` as HTML. The run fails when a document went unread, so a machine without docutils
//! cannot record or pass a baseline that read RST as Markdown. Point `SLOPVAC_RST_CONVERTER` at
//! an interpreter with the docutils that `tests/fixtures/rst/requirements-docutils.pip` pins.
//! Three limits remain:
//!
//! - `lint` reads `.txt` as Markdown, and so does the harness. A pathless entry (commit
//!   messages, pull requests) or one whose upstream file has no `lint` kind (JSON fields,
//!   diagram XML, SVG, `.drawio`, INI) is read as Markdown too.
//! - `lint` refuses a front-matter block that names an unknown category, and the block then
//!   declares no genre. The harness does not check the names against a catalogue.
//! - Project config (`[[genres]]` assignments, rule overrides) does not apply.
//!
//! A defect-bank snippet runs at the run's fixed genre: it has no genre of its own, and a
//! detected genre would silence the rule it exists to test.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

#[allow(
    clippy::module_inception,
    reason = "the release gate and the nextest profiles select these tests by the module name"
)]
mod accuracy {
    mod stats;

    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use sha2::{Digest, Sha256};
    use slopvac_comments::Language;
    use slopvac_config::document::Blocks;
    use slopvac_config::frontmatter::Policy;
    use slopvac_engine::discover::FileKind;
    use slopvac_engine::{Engine, Input, Kind};
    use slopvac_fs::fork_fence::FencedCommand as _;
    use slopvac_model::{Document, PluginId};
    use slopvac_rules::{CompileOptions, RuleSet};
    use stats::{
        Comparison, Counts, RecordContext, Scorecard, check_baseline, check_gated, check_inputs,
        check_manifest, check_record_allowed, check_recordable, compare, recording_requested,
    };

    use crate::common::settings;

    const BASELINE_SCHEMA: u64 = 1;
    /// A finding counts for a label when it is this close to the labelled line.
    const LINE_SLACK: usize = 1;

    fn evals() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals")
    }

    const CATEGORY_EXTENSIONS: [&str; 4] = ["json", "yaml", "yml", "toml"];

    fn is_category_file(path: &Path) -> bool {
        let extension = path.extension().and_then(|e| e.to_str());
        path.components().count() == 1
            && extension.is_some_and(|e| CATEGORY_EXTENSIONS.contains(&e))
    }

    /// The category files git tracks directly inside `dir`, in file-name order. An untracked
    /// file in the rule directory is never loaded, so a record cannot include a rule that the
    /// recorded commit lacks.
    fn tracked_category_files(checkout: Checkout, dir: &Path) -> Vec<PathBuf> {
        let mut files = tracked_files(checkout, dir, ".");
        files.retain(|p| is_category_file(p));
        files.sort();
        files
    }

    /// The repository a `git` command acts on.
    #[derive(Clone, Copy)]
    enum Checkout {
        /// The slopvac checkout. A hook's repository selectors (`GIT_DIR`, `GIT_INDEX_FILE`)
        /// name it, so the command keeps them.
        Own,
        /// A test's own repository. The command drops every `GIT_*` variable and the user's
        /// config: a selector that a hook sets would otherwise make it act on the caller's
        /// repository or index.
        Fixture,
    }

    impl Checkout {
        fn git(self, cwd: &Path) -> std::process::Command {
            let mut command = std::process::Command::new("git");
            command.current_dir(cwd);
            if let Self::Fixture = self {
                for (name, _) in std::env::vars_os() {
                    if name.to_string_lossy().starts_with("GIT_") {
                        command.env_remove(name);
                    }
                }
                command
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1");
            }
            command
        }
    }

    fn core_rules() -> RuleSet {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../slopvac-plugin-loader/core/categories");
        let sources: Vec<(PathBuf, String)> = tracked_category_files(Checkout::Own, &dir)
            .into_iter()
            .map(|f| {
                let path = dir.join(f);
                let text = read(&path);
                (path, text)
            })
            .collect();
        assert!(!sources.is_empty(), "no tracked core rule files");
        RuleSet::from_sources(
            &PluginId::new("core").unwrap(),
            sources,
            // The core patterns are trusted and match on the JIT, as in the embedded core load.
            &CompileOptions {
                trusted_patterns: true,
                jit: true,
                ..CompileOptions::default()
            },
        )
        .unwrap_or_else(|e| panic!("core rules must load:\n{e}"))
    }

    /// A committed baseline: the run it came from and the counts it recorded.
    #[derive(Debug, Serialize, Deserialize)]
    struct Baseline {
        schema: u64,
        /// The commit the checkout was at when the baseline was recorded.
        commit: String,
        /// SHA-256 of `evals/manifest.json` at that commit.
        manifest_sha256: String,
        #[serde(flatten)]
        card: Scorecard,
    }

    #[derive(Debug, Deserialize)]
    struct LabelRow {
        rule: String,
        document: String,
        line: usize,
        /// The matched text, or for older label sets the sentence. It picks which finding on
        /// the line the row judges when the line has several.
        #[serde(default)]
        text: String,
        verdict: String,
    }

    /// What one run measured.
    struct Run {
        manifest_sha256: String,
        card: Scorecard,
        /// Adjudicated true positives for each rule.
        positives: BTreeMap<String, u64>,
        /// Committed corpus documents and defect-bank entries read.
        documents: usize,
        bank_entries: usize,
    }

    /// `(rule, line, matched text)` for each finding of one document.
    type Found = Vec<(String, usize, String)>;

    /// Bank and label rule names may carry no plugin; findings do.
    fn qualified(rule: &str) -> String {
        if rule.contains(':') {
            rule.to_owned()
        } else {
            format!("core:{rule}")
        }
    }

    fn bump(counts: &mut Option<Counts>, hit: bool) {
        let c = counts.get_or_insert(Counts { hits: 0, n: 0 });
        c.n += 1;
        c.hits += u64::from(hit);
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The settings for the corpus documents.
    ///
    /// The engine chooses each document's genre (what it declares, a `[[genres]]` block, then
    /// detection) and applies the levels of that genre: the path `lint` takes with a config
    /// that has no `[[genres]]` blocks. `lint` gives `genre_assignments` the same way.
    fn corpus_settings() -> slopvac_engine::Settings {
        let mut corpus = settings();
        corpus.genre_assignments = Some(Vec::new());
        corpus
    }

    /// The engine for the corpus documents: `set` under [`corpus_settings`].
    fn corpus_engine(set: Arc<RuleSet>) -> Engine {
        Engine::new_shared(vec![set], corpus_settings()).unwrap()
    }

    /// A document of the run.
    struct Doc {
        id: String,
        text: String,
        /// The path it came from, which genre detection reads as `lint` reads the path of a
        /// file.
        rel: Option<String>,
        /// The genre its own `slopvac:` front matter or inline directives declare.
        declared: Option<String>,
        /// The parser `lint` picks for the file kind of `rel`.
        kind: Kind,
    }

    /// The parser kind `lint` picks for the file at `path`: the mapping of the CLI's
    /// `kind_of_file`. A path with no `lint` kind is read as Markdown, as a pathless entry is.
    fn kind_of_source_path(path: &str) -> Kind {
        let name = Path::new(path)
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match FileKind::from_file_name(&name) {
            Some(FileKind::Mdx) => Kind::Mdx,
            Some(FileKind::Rst) => Kind::Rst,
            Some(FileKind::Html) => Kind::Html,
            Some(FileKind::Toml) => Kind::Comments(Language::Toml),
            Some(FileKind::Source(language)) => Language::from_name(language)
                .map_or(Kind::Markdown, |l| Kind::Comments(l.refine(&name))),
            _ => Kind::Markdown,
        }
    }

    /// Refuse a report that says a document went unread. A missing or failing RST converter
    /// leaves the document empty, which would score as clean text; the gate fails instead.
    fn require_read(id: &str, report: &Document) {
        let unread: Vec<String> = report
            .unchecked
            .iter()
            .filter(|n| matches!(n.code.as_str(), "rst-converter-missing" | "rst-unchecked"))
            .map(|n| format!("{}: {}", n.code, n.message))
            .collect();
        assert!(
            unread.is_empty(),
            "{id} was not read: {}\nInstall the pinned docutils \
             (crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip) and point \
             SLOPVAC_RST_CONVERTER at its interpreter.",
            unread.join("; ")
        );
    }

    /// Lint each text by its parser kind and return the report of each.
    fn lint_documents(engine: &Engine, texts: &[Doc]) -> Vec<Document> {
        let inputs: Vec<Input<'_>> = texts
            .iter()
            .map(|doc| {
                let mut input = Input::new(&doc.id, &doc.text);
                input.kind = doc.kind;
                if let Some(rel) = &doc.rel {
                    input = input.with_relative_path(rel);
                }
                if let Some(genre) = &doc.declared {
                    input = input.with_declared_genre(genre);
                }
                input
            })
            .collect();
        engine
            .lint_all(&inputs)
            .into_iter()
            .zip(texts)
            .map(|(report, doc)| {
                let report = report.unwrap_or_else(|e| panic!("{}: {e}", doc.id));
                require_read(&doc.id, &report);
                report
            })
            .collect()
    }

    /// Lint each text by its parser kind and return the `(rule, line, matched text)` of its
    /// findings.
    fn lint_all(engine: &Engine, texts: &[Doc]) -> Vec<Found> {
        lint_documents(engine, texts)
            .iter()
            .map(|doc| {
                doc.findings
                    .iter()
                    .map(|f| {
                        (
                            f.rule_id().to_string(),
                            f.start().line(),
                            f.matched_text().to_owned(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    /// The files git tracks under `pathspec`, relative to `cwd`. Untracked files never reach
    /// the run, so a stray file cannot change a count under an unchanged commit. The record
    /// path and the compare path read this same set.
    fn tracked_files(checkout: Checkout, cwd: &Path, pathspec: &str) -> Vec<PathBuf> {
        let out = checkout
            .git(cwd)
            .args(["ls-files", "-z", "--", pathspec])
            .output_fenced()
            .unwrap_or_else(|e| panic!("git ls-files: {e}"));
        assert!(out.status.success(), "git ls-files {pathspec} failed");
        String::from_utf8(out.stdout)
            .unwrap()
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    fn fires(found: &Found, rule: &str, lo: usize, hi: usize) -> bool {
        found
            .iter()
            .any(|(r, line, _)| r == rule && (lo..=hi).contains(line))
    }

    /// Pair label rows with findings one to one. Each row takes at most one finding of its
    /// rule on its line, and no finding serves two rows. A row first takes a finding whose
    /// matched text equals its `text`; the rows left then take the remaining findings on
    /// their line in order. Returns, for each row, the index of its finding in `found`.
    fn pair_rows(found: &Found, rows: &[(&str, usize, &str)]) -> Vec<Option<usize>> {
        let mut taken = vec![false; found.len()];
        let mut paired = vec![None; rows.len()];
        for exact in [true, false] {
            for (slot, (rule, line, text)) in paired.iter_mut().zip(rows) {
                if slot.is_some() {
                    continue;
                }
                let pick = found.iter().enumerate().position(|(i, (r, l, m))| {
                    !taken[i] && r == rule && l == line && (!exact || m == text)
                });
                if let Some(i) = pick {
                    taken[i] = true;
                    *slot = Some(i);
                }
            }
        }
        paired
    }

    /// Hand-judged labels: precision of what the engine reports now, and recall of the true
    /// positives, which fold into the same recall as the seeded ones. Returns the adjudicated
    /// true positives for each rule.
    fn judge_labels(
        checkout: Checkout,
        dir: &Path,
        by_id: &BTreeMap<&str, &Found>,
        card: &mut Scorecard,
    ) -> BTreeMap<String, u64> {
        let mut positives: BTreeMap<String, u64> = BTreeMap::new();
        let mut label_files = tracked_files(checkout, dir, "labels/rule-accuracy");
        label_files.retain(|p| p.extension().is_some_and(|e| e == "jsonl"));
        label_files.sort();
        let mut rows: Vec<(LabelRow, bool)> = Vec::new();
        for file in label_files.iter().map(|f| dir.join(f)) {
            for line in read(&file).lines().filter(|l| !l.is_empty()) {
                let mut row: LabelRow = serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
                row.rule = qualified(&row.rule);
                let tp = match row.verdict.as_str() {
                    "tp" => true,
                    "fp" => false,
                    _ => continue,
                };
                rows.push((row, tp));
            }
        }
        // One pairing per document, over the rows of every rule, so each finding serves one row.
        let mut by_doc: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, (row, _)) in rows.iter().enumerate() {
            by_doc.entry(row.document.as_str()).or_default().push(i);
        }
        let mut reported = vec![false; rows.len()];
        for (doc, indices) in &by_doc {
            let found = by_id
                .get(doc)
                .unwrap_or_else(|| panic!("label for an unknown document {doc}"));
            let keys: Vec<(&str, usize, &str)> = indices
                .iter()
                .map(|&i| {
                    let row = &rows[i].0;
                    (row.rule.as_str(), row.line, row.text.as_str())
                })
                .collect();
            for (&i, pick) in indices.iter().zip(pair_rows(found, &keys)) {
                reported[i] = pick.is_some();
            }
        }
        for ((row, tp), reported) in rows.iter().zip(reported) {
            let found = by_id[row.document.as_str()];
            let rule_card = card.rules.entry(row.rule.clone()).or_default();
            if *tp {
                *positives.entry(row.rule.clone()).or_default() += 1;
                let hit = fires(
                    found,
                    &row.rule,
                    row.line.saturating_sub(LINE_SLACK),
                    row.line + LINE_SLACK,
                );
                bump(&mut rule_card.recall, hit);
            }
            rule_card.judge(u64::from(reported), *tp);
        }
        positives
    }

    /// The committed documents of `manifest`, in manifest order. The derived and downloaded
    /// ones are not in the checkout. Each must be tracked by git under `dir/corpus`.
    fn committed_documents<'m>(
        checkout: Checkout,
        dir: &Path,
        manifest: &'m Value,
    ) -> Vec<&'m Value> {
        let docs: Vec<&Value> = manifest["documents"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["committed"] == true)
            .collect();
        let tracked: std::collections::BTreeSet<PathBuf> =
            tracked_files(checkout, dir, "corpus").into_iter().collect();
        for d in &docs {
            let path = PathBuf::from(d["path"].as_str().unwrap());
            assert!(
                tracked.contains(&path),
                "{} is in the manifest but git does not track it",
                path.display()
            );
        }
        docs
    }

    /// The run's input for each manifest entry in `docs`: its id, the text of its corpus copy
    /// under `dir`, and its upstream `source.path`, which genre detection reads as `lint`
    /// reads the path of a file.
    fn corpus_inputs(dir: &Path, docs: &[&Value]) -> Vec<Doc> {
        docs.iter()
            .map(|d| {
                let id = d["id"].as_str().unwrap().to_owned();
                let text = read(&dir.join(d["path"].as_str().unwrap()));
                let rel = d["source"]["path"].as_str().map(str::to_owned);
                // As `lint` reads a file with no config: the core policy, the front matter
                // read, and the directive syntax of the file name. `lint` also refuses a
                // block that names an unknown category; the harness does not check names
                // against the catalogue.
                let shown = rel.as_deref().unwrap_or(&id);
                let declared = Blocks::read(&text, shown, true, &Policy::core()).declared_genre();
                let kind = rel.as_deref().map_or(Kind::Markdown, kind_of_source_path);
                Doc {
                    id,
                    text,
                    rel,
                    declared,
                    kind,
                }
            })
            .collect()
    }

    fn measure() -> Run {
        measure_in(Arc::new(core_rules()), Checkout::Own, &evals())
    }

    /// What `rules` measure on the eval inputs in `dir`, which `checkout` tracks: the corpus
    /// of `manifest.json`, `defect-bank.json` and the labels.
    fn measure_in(rules: Arc<RuleSet>, checkout: Checkout, dir: &Path) -> Run {
        // One compiled rule set serves both engines; only their settings differ.
        let engine = corpus_engine(Arc::clone(&rules));
        // A bank entry is a snippet with no genre of its own: it runs at the run's genre.
        let bank_engine = Engine::new_shared(vec![rules], settings()).unwrap();
        let manifest_bytes = std::fs::read(dir.join("manifest.json")).unwrap();
        let manifest_sha256 = format!("{:x}", Sha256::digest(&manifest_bytes));
        let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();

        let docs = committed_documents(checkout, dir, &manifest);
        let texts = corpus_inputs(dir, &docs);
        let findings = lint_all(&engine, &texts);
        let by_id: BTreeMap<&str, &Found> = texts
            .iter()
            .map(|doc| doc.id.as_str())
            .zip(&findings)
            .collect();

        let mut card = Scorecard::default();
        for (doc, found) in docs.iter().zip(&findings) {
            if doc["origin"] == "human" {
                card.human_words += doc["words"].as_u64().unwrap();
                for (rule, _, _) in found {
                    card.rules.entry(rule.clone()).or_default().human_findings += 1;
                }
            }
        }

        // Seeded positives and clean controls: each bank entry is one case.
        let bank: Value = serde_json::from_str(&read(&dir.join("defect-bank.json"))).unwrap();
        let entries = bank["entries"].as_array().unwrap();
        let sides: Vec<Doc> = entries
            .iter()
            .flat_map(|e| {
                ["bad", "good"].map(|side| Doc {
                    id: format!("bank:{}:{side}", e["rule"].as_str().unwrap()),
                    text: e[side].as_str().unwrap().to_owned(),
                    rel: None,
                    declared: None,
                    kind: Kind::Markdown,
                })
            })
            .collect();
        let bank_found = lint_all(&bank_engine, &sides);
        for (entry, pair) in entries.iter().zip(bank_found.chunks(2)) {
            let rule = qualified(entry["rule"].as_str().unwrap());
            let rule_card = card.rules.entry(rule.clone()).or_default();
            bump(&mut rule_card.recall, fires(&pair[0], &rule, 0, usize::MAX));
            bump(
                &mut rule_card.control_fpr,
                fires(&pair[1], &rule, 0, usize::MAX),
            );
        }

        let positives = judge_labels(checkout, dir, &by_id, &mut card);
        Run {
            manifest_sha256,
            card,
            positives,
            documents: docs.len(),
            bank_entries: entries.len(),
        }
    }

    fn baseline_path() -> PathBuf {
        evals().join("baselines/rust.json")
    }

    fn git(args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output_fenced()
            .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8(out.stdout).unwrap()
    }

    fn record(run: &Run) {
        let commit = std::env::var("ACCURACY_COMMIT").ok();
        let head = git(&["rev-parse", "HEAD"]);
        let ctx = RecordContext {
            ci: std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some(),
            tree_clean: git(&["status", "--porcelain", "--untracked-files=no"])
                .trim()
                .is_empty(),
            commit: commit.as_deref(),
            head: head.trim(),
        };
        if let Err(refusal) = check_record_allowed(&ctx) {
            panic!("refusing to record the baseline: {refusal:?}");
        }
        if let Err(why) =
            check_recordable(run.documents, run.bank_entries, &run.card, &run.positives)
        {
            panic!("refusing to record the baseline: {}", why.describe());
        }
        let baseline = Baseline {
            schema: BASELINE_SCHEMA,
            commit: ctx.head.to_owned(),
            manifest_sha256: run.manifest_sha256.clone(),
            card: run.card.clone(),
        };
        let text = serde_json::to_string_pretty(&baseline).unwrap() + "\n";
        std::fs::write(baseline_path(), text).unwrap();
        eprintln!("recorded {}", baseline_path().display());
    }

    /// The ratchet: no rule is worse than the committed baseline beyond sampling noise.
    ///
    /// With `ACCURACY_RECORD=1` it writes the baseline instead (`task accuracy-baseline`).
    #[test]
    fn no_rule_regressed_against_the_baseline() {
        let started = std::time::Instant::now();
        let run = measure();
        eprintln!("measured in {:.1?}", started.elapsed());
        if recording_requested(std::env::var("ACCURACY_RECORD").ok().as_deref()) {
            record(&run);
            return;
        }
        let path = baseline_path();
        let baseline: Baseline = serde_json::from_str(&read(&path))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        match decide(&baseline, &run) {
            Ok(result) => {
                eprintln!(
                    "{} rate(s) rest on too few cases or adjudicated positives and were not gated",
                    result.uncertain.len()
                );
                eprintln!(
                    "{} rule(s) are not in the baseline: {}",
                    result.new_rules.len(),
                    result.new_rules.join(", ")
                );
            }
            Err(why) => panic!("{why}"),
        }
    }

    /// The decision on one run against a baseline: `Ok` when no rule got worse, `Err` with the
    /// reason when the baseline or run cannot back the gate or a rule regressed.
    fn decide(baseline: &Baseline, run: &Run) -> Result<Comparison, String> {
        if baseline.schema != BASELINE_SCHEMA {
            return Err(format!(
                "unsupported baseline schema (found {}, expected {BASELINE_SCHEMA})",
                baseline.schema
            ));
        }
        if let Err(m) = check_manifest(&baseline.manifest_sha256, &run.manifest_sha256) {
            return Err(format!(
                "the baseline was recorded from another corpus manifest (baseline {}, current {}); \
                 record it again with `task accuracy-baseline`",
                m.baseline, m.current
            ));
        }
        check_baseline(&baseline.card)
            .map_err(|why| format!("the baseline is unusable: {}", why.describe()))?;
        check_inputs(run.documents, run.bank_entries, &run.card)
            .map_err(|why| format!("the run is unusable: {}", why.describe()))?;
        let result = compare(&baseline.card, &run.card, &run.positives);
        check_gated(&result)
            .map_err(|why| format!("the baseline cannot back the gate: {}", why.describe()))?;
        if result.regressions.is_empty() && result.stale.is_empty() {
            return Ok(result);
        }
        if result.regressions.is_empty() {
            return Err(format!(
                "the baseline recorded at {} is stale: {} rate(s) moved beyond the noise in the \
                 improving direction. Record it again with `task accuracy-baseline`:\n{}",
                baseline.commit,
                result.stale.len(),
                result
                    .stale
                    .iter()
                    .map(stats::Regression::describe)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        Err(format!(
            "{} regression(s) against the baseline recorded at {}:\n{}\n\
             {} rate(s) rest on too few cases or adjudicated positives and were not gated\n\
             {} rule(s) are not in the baseline: {}",
            result.regressions.len(),
            baseline.commit,
            result
                .regressions
                .iter()
                .map(stats::Regression::describe)
                .collect::<Vec<_>>()
                .join("\n"),
            result.uncertain.len(),
            result.new_rules.len(),
            result.new_rules.join(", "),
        ))
    }

    fn finding(rule: &str, line: usize, text: &str) -> (String, usize, String) {
        (rule.to_owned(), line, text.to_owned())
    }

    /// Run `git args` in the test repository `dir`, isolated from the caller's repository.
    fn fixture_git(dir: &Path, args: &[&str]) -> String {
        let out = Checkout::Fixture
            .git(dir)
            .args(args)
            .output_fenced()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// Lay out `dir` as `evals/` and make it a git repository: one committed human corpus
    /// copy for each `(source path, text)` of `entries`, the manifest that lists them, and an
    /// empty defect bank.
    fn corpus_fixture_in(dir: &Path, entries: &[(&str, &str)]) {
        std::fs::create_dir_all(dir.join("corpus")).unwrap();
        let mut documents = Vec::new();
        for (i, (source, text)) in entries.iter().enumerate() {
            let path = format!("corpus/{i}.corpus");
            std::fs::write(dir.join(&path), text).unwrap();
            documents.push(serde_json::json!({
                "id": format!("doc{i}"),
                "path": path,
                "committed": true,
                "origin": "human",
                "words": 4,
                "source": {"type": "github-file", "path": source},
            }));
        }
        let manifest = serde_json::json!({ "documents": documents });
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        std::fs::write(dir.join("defect-bank.json"), r#"{"entries": []}"#).unwrap();
        fixture_git(dir, &["init", "-q"]);
        fixture_git(dir, &["add", "corpus"]);
    }

    /// One `docs-discipline.history-internal-reference` rule that matches `refactored`. The
    /// change-comms genre turns that rule off.
    fn history_rules() -> Arc<RuleSet> {
        use crate::common::{category, ruleset, tokens};
        let rules = [tokens(
            "history-internal-reference",
            "refactored",
            &serde_json::json!({}),
        )];
        Arc::new(ruleset(vec![category("docs-discipline", &rules)]))
    }

    /// The human findings `measure` counts for each `(source path, text)` of `entries`, each
    /// measured as the only document of its own corpus.
    fn measured_findings(entries: &[(&str, &str)]) -> Vec<u64> {
        let rules = history_rules();
        entries
            .iter()
            .map(|entry| {
                let repo = tempfile::tempdir().unwrap();
                corpus_fixture_in(repo.path(), &[*entry]);
                let run = measure_in(Arc::clone(&rules), Checkout::Fixture, repo.path());
                assert_eq!(run.documents, 1);
                run.card.rules.values().map(|r| r.human_findings).sum()
            })
            .collect()
    }

    /// `measure` hands each corpus document's upstream path to genre detection. The same
    /// neutral Markdown is change-comms under `CHANGELOG.md`, where the genre turns the rule
    /// off, and a finding under `guide.md`.
    #[test]
    fn the_upstream_path_picks_the_genre_of_a_corpus_document() {
        let text = "We refactored the parser.\n";
        let found = measured_findings(&[("CHANGELOG.md", text), ("guide.md", text)]);
        assert_eq!(found, [0, 1]);
    }

    /// A corpus document's own declaration picks its genre in `measure`, as `lint` reads it:
    /// a `slopvac:` front-matter block or an inline directive makes `guide.md` change-comms,
    /// which turns the history rule off. The plain Markdown control under the same path
    /// reports the finding.
    #[test]
    fn a_declared_genre_reaches_the_engine_through_the_corpus_loader() {
        let body = "We refactored the parser.\n";
        let front_matter = format!("---\nslopvac: {{v: 3, genre: change-comms}}\n---\n\n{body}");
        let directive = format!("<!-- slopvac: genre=change-comms -->\n\n{body}");
        let found = measured_findings(&[
            ("guide.md", &front_matter),
            ("guide.md", &directive),
            ("guide.md", body),
        ]);
        assert_eq!(found, [0, 0, 1]);
    }

    /// `measure` parses a corpus document by the file kind of its upstream path. Under
    /// `src/parser.rs` the text is Rust: only the comment is prose, so the identifier in the
    /// code line reports nothing. Under `notes.md` the same bytes are Markdown, and both lines
    /// report.
    #[test]
    fn the_upstream_path_picks_the_parser_of_a_corpus_document() {
        let text = "// We refactored the parser.\nfn refactored() {}\n";
        let found = measured_findings(&[("src/parser.rs", text), ("notes.md", text)]);
        assert_eq!(found, [1, 2]);
    }

    /// Where [`a_fixture_repository_leaves_the_callers_index_alone`] has its child process
    /// build the fixture. Unset, the test does nothing.
    const FIXTURE_CHILD_DIR: &str = "SLOPVAC_TEST_ACCURACY_FIXTURE_DIR";

    /// The child of [`a_fixture_repository_leaves_the_callers_index_alone`]: it builds a
    /// corpus fixture in the directory that [`FIXTURE_CHILD_DIR`] names and reads the
    /// documents back.
    #[test]
    fn fixture_under_caller_selectors_child() {
        let Some(dir) = std::env::var_os(FIXTURE_CHILD_DIR) else {
            return;
        };
        let dir = PathBuf::from(dir);
        corpus_fixture_in(&dir, &[("guide.md", "text\n")]);
        let manifest: Value = serde_json::from_str(&read(&dir.join("manifest.json"))).unwrap();
        assert_eq!(
            committed_documents(Checkout::Fixture, &dir, &manifest).len(),
            1
        );
    }

    /// A hook that runs the tests sets `GIT_INDEX_FILE` to the caller's index. A corpus
    /// fixture built under it leaves that index byte for byte as it was and tracks its
    /// corpus in its own index.
    #[test]
    fn a_fixture_repository_leaves_the_callers_index_alone() {
        let scratch = tempfile::tempdir().unwrap();
        let caller = scratch.path().join("caller");
        std::fs::create_dir(&caller).unwrap();
        std::fs::write(caller.join("kept.txt"), "kept\n").unwrap();
        fixture_git(&caller, &["init", "-q"]);
        fixture_git(&caller, &["add", "kept.txt"]);
        let index = caller.join(".git/index");
        let before = std::fs::read(&index).unwrap();

        let fixture = scratch.path().join("fixture");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "accuracy::accuracy::fixture_under_caller_selectors_child",
                "--nocapture",
            ])
            .env("GIT_INDEX_FILE", &index)
            .env(FIXTURE_CHILD_DIR, &fixture)
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(shown.contains("1 passed"), "the child ran: {shown}");

        assert!(
            std::fs::read(&index).unwrap() == before,
            "the caller's index changed"
        );
        assert_eq!(
            fixture_git(&fixture, &["ls-files", "--", "corpus"])
                .lines()
                .collect::<Vec<_>>(),
            ["corpus/0.corpus"]
        );
    }

    /// Two findings of one rule on one line pair with two rows, one each, so neither row
    /// counts both findings.
    #[test]
    fn two_matches_on_one_line_pair_with_two_rows() {
        let found = vec![
            finding("core:r", 12, "leverage"),
            finding("core:r", 12, "powerful"),
            finding("core:other", 12, "powerful"),
        ];
        let rows = [("core:r", 12, "powerful"), ("core:r", 12, "leverage")];
        assert_eq!(pair_rows(&found, &rows), [Some(1), Some(0)]);
    }

    /// A row whose text matches no finding takes a free finding on its line, and a row with
    /// no free finding left is unmatched.
    #[test]
    fn rows_without_a_text_match_take_the_free_findings_in_order() {
        let found = vec![finding("core:r", 3, "a"), finding("core:r", 3, "b")];
        let rows = [
            ("core:r", 3, "the whole sentence"),
            ("core:r", 3, "b"),
            ("core:r", 3, "another sentence"),
            ("core:r", 4, "a"),
        ];
        assert_eq!(pair_rows(&found, &rows), [Some(0), Some(1), None, None]);
    }

    #[test]
    fn only_git_tracked_files_are_listed() {
        let repo = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| fixture_git(repo.path(), args);
        run(&["init", "-q"]);
        std::fs::create_dir(repo.path().join("labels")).unwrap();
        std::fs::write(repo.path().join("labels/tracked.jsonl"), "{}\n").unwrap();
        std::fs::write(repo.path().join("labels/stray.jsonl"), "{}\n").unwrap();
        run(&["add", "labels/tracked.jsonl"]);
        assert_eq!(
            tracked_files(Checkout::Fixture, repo.path(), "labels"),
            [PathBuf::from("labels/tracked.jsonl")]
        );
    }

    /// A rule file that git does not track is not loaded, so the recorded commit and the
    /// recorded counts agree. Only category files directly in the directory count.
    #[test]
    fn an_untracked_rule_file_is_not_loaded() {
        let repo = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| fixture_git(repo.path(), args);
        run(&["init", "-q"]);
        std::fs::create_dir(repo.path().join("nested")).unwrap();
        for name in ["a.json", "stray.json", "notes.txt", "nested/inner.json"] {
            std::fs::write(repo.path().join(name), "{}\n").unwrap();
        }
        run(&["add", "a.json", "notes.txt", "nested/inner.json"]);
        assert_eq!(
            tracked_category_files(Checkout::Fixture, repo.path()),
            [PathBuf::from("a.json")]
        );
    }

    /// The decision on small scorecards, with no corpus read.
    mod decision {
        use std::collections::BTreeMap;

        use super::{BASELINE_SCHEMA, Baseline, Run, Scorecard, decide};
        use crate::accuracy::accuracy::stats::{Counts, RuleCard};

        fn card(hits: u64, n: u64) -> Scorecard {
            let rule = RuleCard {
                recall: Some(Counts { hits, n }),
                ..RuleCard::default()
            };
            Scorecard {
                human_words: 10_000,
                rules: BTreeMap::from([("core/r".to_owned(), rule)]),
            }
        }

        fn baseline(card: Scorecard) -> Baseline {
            Baseline {
                schema: BASELINE_SCHEMA,
                commit: "abc".to_owned(),
                manifest_sha256: "m".to_owned(),
                card,
            }
        }

        fn run(card: Scorecard) -> Run {
            Run {
                manifest_sha256: "m".to_owned(),
                card,
                positives: BTreeMap::new(),
                documents: 1,
                bank_entries: 1,
            }
        }

        #[test]
        fn an_unchanged_run_passes_and_gates_the_rule() {
            let result = decide(&baseline(card(40, 40)), &run(card(40, 40))).unwrap();
            assert_eq!(result.gated, 1);
        }

        #[test]
        fn a_recall_drop_fails_with_the_baseline_commit_and_the_rule() {
            let why = decide(&baseline(card(40, 40)), &run(card(10, 40))).unwrap_err();
            assert!(why.contains("recorded at abc"), "{why}");
            assert!(why.contains("core/r"), "{why}");
            assert!(why.contains("not gated"), "{why}");
        }

        #[test]
        fn a_recall_gain_beyond_the_noise_makes_the_baseline_stale() {
            let why = decide(&baseline(card(10, 40)), &run(card(40, 40))).unwrap_err();
            let stale = "the baseline recorded at abc is stale: 1 rate(s) moved beyond the noise";
            assert!(why.starts_with(stale), "{why}");
            assert!(why.contains("core/r"), "{why}");
        }

        /// Recall of none or all of the cases, unchanged, is neither a regression nor stale.
        #[test]
        fn an_unchanged_run_at_none_or_all_hits_passes() {
            for n in [10, 12, 40] {
                for hits in [0, n] {
                    let result = decide(&baseline(card(hits, n)), &run(card(hits, n)));
                    assert_eq!(result.map(|r| r.gated), Ok(1), "{hits}/{n}");
                }
            }
        }

        #[test]
        fn another_manifest_asks_for_a_new_baseline() {
            let mut r = run(card(40, 40));
            r.manifest_sha256 = "other".to_owned();
            let why = decide(&baseline(card(40, 40)), &r).unwrap_err();
            assert!(why.contains("another corpus manifest"), "{why}");
        }

        #[test]
        fn another_schema_is_refused() {
            let mut b = baseline(card(40, 40));
            b.schema = BASELINE_SCHEMA + 1;
            let why = decide(&b, &run(card(40, 40))).unwrap_err();
            assert!(why.contains("unsupported baseline schema"), "{why}");
            assert!(
                why.contains(&format!("found {}", BASELINE_SCHEMA + 1))
                    && why.contains(&format!("expected {BASELINE_SCHEMA}")),
                "{why}"
            );
        }

        #[test]
        fn a_baseline_without_rules_or_a_run_without_documents_is_unusable() {
            let empty = Scorecard {
                human_words: 10_000,
                rules: BTreeMap::new(),
            };
            let why = decide(&baseline(empty), &run(card(40, 40))).unwrap_err();
            assert!(why.contains("baseline is unusable"), "{why}");
            let mut r = run(card(40, 40));
            r.documents = 0;
            let why = decide(&baseline(card(40, 40)), &r).unwrap_err();
            assert!(why.contains("run is unusable"), "{why}");
        }

        #[test]
        fn a_comparison_that_gates_nothing_cannot_back_the_gate() {
            let why = decide(&baseline(card(2, 3)), &run(card(2, 3))).unwrap_err();
            assert!(why.contains("cannot back the gate"), "{why}");
        }
    }
}
