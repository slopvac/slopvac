//! The property of the `lint_document` and `fix_document` targets as plain functions, so the
//! cargo-fuzz targets and the proptest properties below run one body.
//!
//! The properties run under `cargo test`: the committed seeds of both targets and a bounded
//! run of generated texts in every form, each checked by the same assertions the fuzzer uses.
//! They need no nightly toolchain and no corpus.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use slopvac_config::{Code, ConfigError, PluginFile, Presets, Setting, load};
use slopvac_engine::{FixReport, Input, fix_document};
use slopvac_model::Document;

use crate::budget::{CONFIG_FILE_BYTES, Expect, Shape, survey};
use crate::bundle::Bundle;
use crate::document::{Case, Form, assert_fix_not_a_bug, assert_spans_inside, lint, within_cap};
use crate::extends::{Fill, pad, writable};

/// Every edit of every fix lies inside the byte range of its finding.
fn assert_edits_inside_findings(document: &Document) {
    for finding in &document.findings {
        let Some(fix) = finding.fix() else { continue };
        let extent = finding.extent();
        assert!(extent.is_some(), "a fix without a range: {finding:?}");
        let Some(extent) = extent else { continue };
        for edit in fix.edits() {
            assert!(
                extent.span.start() <= edit.span.start() && edit.span.end() <= extent.span.end(),
                "an edit outside its finding: {finding:?}"
            );
        }
    }
}

/// Lint and fix `input`, checking the spans and edits of the lint. `None` when the engine or
/// the fixer refused the text with a typed error.
fn lint_and_fix(form: Form, input: &Input<'_>) -> Option<FixReport> {
    let document = lint(form, input)?;
    assert_spans_inside(input.source, &document);
    assert_edits_inside_findings(&document);
    match fix_document(form.engine(), input, &document, None) {
        Ok(report) => Some(report),
        Err(err) => {
            assert_fix_not_a_bug(&err);
            None
        }
    }
}

/// The `lint_document` property: every finding's byte range lies inside the text.
pub fn lint_document(case: &Case<'_>) {
    if !within_cap(case.text) {
        return;
    }
    let form = Form::from_byte(case.form);
    let input = form.input(case.text);
    if let Some(document) = lint(form, &input) {
        assert_spans_inside(case.text, &document);
    }
}

/// The `fix_document` property: edits stay inside their findings and a second fix changes
/// nothing. Returns the number of edits the first fix applied, 0 when it applied none or the
/// text was refused.
pub fn fix_document_case(case: &Case<'_>) -> usize {
    if !within_cap(case.text) {
        return 0;
    }
    let form = Form::from_byte(case.form);
    let Some(first) = lint_and_fix(form, &form.input(case.text)) else {
        return 0;
    };
    if first.applied == 0 {
        return 0;
    }
    if !within_cap(&first.text) {
        return first.applied;
    }
    let Some(second) = lint_and_fix(form, &form.input(&first.text)) else {
        return first.applied;
    };
    assert_eq!(second.text, first.text, "a second fix changed the text");
    first.applied
}

/// No plugins behind the loader: the target fuzzes the file graph alone.
struct NoPresets;

impl Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
        None
    }
}

/// The codes of a refusal, as text.
fn codes(err: &ConfigError) -> Vec<&'static str> {
    match err {
        // `crates/slopvac-config/src/error.rs`: the root file over the cap.
        ConfigError::TooLarge { .. } => vec![Code::TooLarge.as_str()],
        ConfigError::Rejected(r) => r.diagnostics.iter().map(|d| d.code.as_str()).collect(),
        _ => vec!["other"],
    }
}

/// The `config_extends` property over one input, with `scratch` the case-sensitive private
/// directory of the process. The project sits in `scratch/proj/`, which is the root of the
/// escape check, and each input removes and rebuilds it.
pub fn config_extends_case(data: &[u8], scratch: &Path) {
    crate::budget::check_pins();
    let Some((&first, rest)) = data.split_first() else {
        return;
    };
    let fill = Fill::from_byte(first);
    let Some(files) = bundle_files(&Bundle::decode(rest)) else {
        return;
    };
    // A TOML comment line is ignored, but the newline in front of it ends an open line, so
    // the guard below runs on the filled bytes. `pad` spends a bounded number of files on the
    // ones the loader reaches.
    let mut files = pad(files, fill);
    // Skip an input whose `extends` could reach a host file. The guard reads the final bytes of
    // every file, after the fill and the renaming, and nothing changes them before the write.
    if crate::extends::escapes(&files) {
        return;
    }
    let proj = scratch.join("proj");
    let _ = fs::remove_dir_all(&proj);
    write_tree(&proj, &mut files);
    if !files.contains_key(Path::new(ROOT_FILE)) {
        return;
    }
    let result = load(&proj.join(ROOT_FILE), &NoPresets);
    let _ = fs::remove_dir_all(&proj);
    assert_load_outcome(&result, &files, fill);
}

/// The project config of every case.
const ROOT_FILE: &str = "slopvac.toml";

/// The files of a bundle by relative path. The first file is the project config whatever its
/// name, and a file of that name cannot be a second one. `None` when nothing is left to load.
fn bundle_files(bundle: &Bundle) -> Option<BTreeMap<PathBuf, Vec<u8>>> {
    let root_name = bundle.files().first()?.0.clone();
    let mut files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    for (name, content) in bundle.files() {
        let rel = if *name == root_name {
            PathBuf::from(ROOT_FILE)
        } else {
            match writable(name) {
                Some(p) if p != Path::new(ROOT_FILE) => p,
                _ => continue,
            }
        };
        files.insert(rel, content.clone());
    }
    files.contains_key(Path::new(ROOT_FILE)).then_some(files)
}

/// Write `files` below `proj`. A name that the operating system refuses (a NUL, a file below a
/// file, a long name) is left out, so the oracle only sees files that exist.
fn write_tree(proj: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
    files.retain(|rel, content| {
        let path = proj.join(rel);
        path.parent().is_none_or(|p| fs::create_dir_all(p).is_ok())
            && fs::write(&path, content).is_ok()
    });
}

/// The loader's result against the oracle of `crate::budget`.
fn assert_load_outcome(
    result: &Result<slopvac_config::LoadedConfig, ConfigError>,
    files: &BTreeMap<PathBuf, Vec<u8>>,
    fill: Fill,
) {
    let root = PathBuf::from(ROOT_FILE);
    let seen = result.as_ref().err().map(codes);
    let only = |code: Code| {
        seen.as_ref()
            .is_some_and(|c| !c.is_empty() && c.iter().all(|x| *x == code.as_str()))
    };
    // The project config is read first, and over the cap it is `config-too-large` whatever
    // it extends (`docs/contract/policies.md:211`).
    if files[&root].len() as u64 > CONFIG_FILE_BYTES {
        let err = result.as_ref().expect_err("a root over 1 MiB is refused");
        assert!(
            matches!(err, ConfigError::TooLarge { .. }),
            "{:?}",
            codes(err)
        );
        return;
    }
    if let Ok(config) = result {
        assert_no_oversized_file_read(config, files, &root);
    }
    match survey(files, &root) {
        // Every limit as `budget` counts it: depth over 32, files over 256 (each
        // application counted), bytes read over 8 MiB or bytes applied over 64 MiB are
        // `config-budget-exceeded`; one file over 1 MiB is `config-too-large`.
        Shape::Valid(counts) => match counts.expected() {
            Expect::Loads => assert!(result.is_ok(), "{counts:?}: {seen:?}"),
            Expect::Budget => assert!(only(Code::BudgetExceeded), "{counts:?}: {seen:?}"),
            Expect::TooLarge => assert!(only(Code::TooLarge), "{counts:?}: {seen:?}"),
            Expect::Unknown => assert!(result.is_err(), "{counts:?}"),
        },
        Shape::Missing => assert!(result.is_err(), "an extended file is missing"),
        // A cycle is refused, never followed. A budget can trip before the loop shows, and a
        // file over the cap before either.
        Shape::Cycle => assert!(
            only(Code::ExtendsCycle)
                || only(Code::BudgetExceeded)
                || (fill != Fill::None && result.is_err()),
            "{seen:?}"
        ),
        // The loader runs `validate_config` on a file when it enters it (`load.rs:481-524`), so a
        // file that does not parse or does not validate refuses the load, before or after any
        // other refusal.
        Shape::Invalid => assert!(result.is_err(), "an invalid file was loaded"),
        // A valid file with more than `schema_version` and `extends`: no outcome is predicted.
        Shape::Impure => {}
    }
}

/// An extended file over the cap is never read into a loaded config.
fn assert_no_oversized_file_read(
    config: &slopvac_config::LoadedConfig,
    files: &BTreeMap<PathBuf, Vec<u8>>,
    root: &Path,
) {
    let read_oversized = files
        .iter()
        .filter(|(p, c)| p.as_path() != root && c.len() as u64 > CONFIG_FILE_BYTES)
        .any(|(p, _)| config.dependencies().iter().any(|d| d.ends_with(p)));
    assert!(!read_oversized, "a file over the cap was read");
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use libfuzzer_sys::arbitrary::{Arbitrary, Unstructured};
    use proptest::prelude::*;

    use super::{Case, fix_document_case, lint_document};
    use crate::claims;
    use crate::pins;
    use crate::reply::judge;

    /// The committed inputs of `seeds/<name>/`, in a fixed order.
    fn seeds(name: &str) -> Vec<Vec<u8>> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds")
            .join(name);
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.expect("a readable entry").path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "{} holds no seed", dir.display());
        paths
            .iter()
            .map(|path| std::fs::read(path).expect("a readable seed"))
            .collect()
    }

    /// A seed with a few bytes changed and the tail cut: nearby inputs reach the checks that
    /// uniform random bytes never reach, such as a valid `extends` graph.
    ///
    /// Only seeds up to 64 KiB are mutated: the budget seeds are megabytes long and one
    /// replay of each, in the seed test of the target, already covers them.
    fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
        let seeds: Vec<Vec<u8>> = seeds.into_iter().filter(|s| s.len() <= 64 * 1024).collect();
        let count = seeds.len();
        (
            0..count,
            prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..8),
            any::<prop::sample::Index>(),
            any::<bool>(),
        )
            .prop_map(move |(which, edits, cut, truncate)| {
                let mut data = seeds[which].clone();
                for (at, byte) in edits {
                    if !data.is_empty() {
                        let i = at.index(data.len());
                        data[i] = byte;
                    }
                }
                if truncate && !data.is_empty() {
                    data.truncate(cut.index(data.len() + 1));
                }
                data
            })
    }

    /// The `config_extends` property needs a case-sensitive scratch directory, which
    /// `private_scratch` requires and refuses otherwise. Linux tmpfs and ext4 give one; the
    /// macOS default volume folds case, so these tests compile on Linux only.
    #[cfg(target_os = "linux")]
    mod extends_on_linux {
        use proptest::prelude::*;
        use proptest::test_runner::TestRunner;
        use tempfile::TempDir;

        use super::super::config_extends_case;
        use super::{mutated, seeds};

        /// The scratch directory of one test, which its cases share. Every case rebuilds
        /// `scratch/proj/`; the directory is removed when the test ends, by a panic too.
        fn scratch() -> TempDir {
            crate::extends::private_scratch("slopvac-fuzz-extends-")
                .expect("a case-sensitive scratch directory")
        }

        #[test]
        fn every_extends_seed_holds_the_property() {
            let dir = scratch();
            for seed in seeds("config_extends") {
                config_extends_case(&seed, dir.path());
            }
        }

        /// A test's scratch directory is gone once the test ends, by return or by a panic.
        #[test]
        fn the_scratch_directory_is_removed_when_its_test_ends() {
            let returned = {
                let dir = scratch();
                dir.path().to_path_buf()
            };
            assert!(!returned.exists(), "{} was left behind", returned.display());
            let mut unwound = None;
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let dir = scratch();
                unwound = Some(dir.path().to_path_buf());
                std::panic::resume_unwind(Box::new("a failing case"));
            }));
            assert!(panicked.is_err());
            let unwound = unwound.expect("the scratch directory");
            assert!(!unwound.exists(), "{} was left behind", unwound.display());
        }

        /// `load` over any near-seed tree loads or refuses it, and holds the `extends`
        /// budgets. The runner is explicit, not `proptest!`, so that one scratch directory
        /// serves every case of the test.
        #[test]
        fn config_extends_holds_for_nearby_trees() {
            crate::budget::check_pins();
            let dir = scratch();
            let mut runner = TestRunner::new(ProptestConfig {
                source_file: Some(file!()),
                ..ProptestConfig::with_cases(48)
            });
            let outcome = runner.run(&mutated(seeds("config_extends")), |data| {
                config_extends_case(&data, dir.path());
                Ok(())
            });
            if let Err(failure) = outcome {
                panic!("{failure}");
            }
        }
    }

    #[test]
    fn every_claims_seed_holds_the_property() {
        for seed in seeds("claims_compare") {
            let (original, revised) = claims::split(&seed);
            claims::check(original, revised);
        }
    }

    #[test]
    fn every_reply_seed_holds_the_property() {
        pins::extract_budgets();
        for seed in seeds("extract_reply") {
            if let Err(message) = judge(&String::from_utf8_lossy(&seed)) {
                panic!("{message}");
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        /// `compare` reports sound counts for any two texts.
        #[test]
        fn claims_compare_holds_for_any_two_texts(original in ".{0,200}", revised in ".{0,200}") {
            pins::claims_work();
            claims::check(&original, &revised);
        }

        /// The same holds for a near-seed pair, split at the NUL byte as the target did.
        #[test]
        fn claims_compare_holds_for_nearby_pairs(data in mutated(seeds("claims_compare"))) {
            pins::claims_work();
            let (original, revised) = claims::split(&data);
            claims::check(original, revised);
        }

        /// `validate` agrees with the oracle on any near-seed reply.
        #[test]
        fn extract_reply_agrees_with_the_oracle(data in mutated(seeds("extract_reply"))) {
            pins::extract_budgets();
            let text = String::from_utf8_lossy(&data);
            prop_assert_eq!(judge(&text), Ok(()));
        }
    }

    /// Decode raw bytes as the fuzz targets do. `None` when the bytes are no case.
    fn with_case<R>(data: &[u8], run: impl FnOnce(&Case<'_>) -> R) -> Option<R> {
        Case::arbitrary_take_rest(Unstructured::new(data))
            .ok()
            .map(|case| run(&case))
    }

    /// The committed `lint_document` seeds, each replayed once.
    #[test]
    fn every_lint_document_seed_holds_the_property() {
        for seed in seeds("lint_document") {
            assert!(
                with_case(&seed, lint_document).is_some(),
                "a seed is no case"
            );
        }
    }

    /// The committed `fix_document` seeds, replayed. At least one applies a fix, so the
    /// containment and idempotence checks run on real edits.
    #[test]
    fn every_fix_document_seed_holds_the_property_and_one_applies_a_fix() {
        let mut applied = 0;
        for seed in seeds("fix_document") {
            applied += with_case(&seed, fix_document_case).expect("a seed is a case");
        }
        assert!(applied > 0, "no fix_document seed applied a fix");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        /// Every finding of any text, in any form, lies inside the text.
        #[test]
        fn lint_document_holds_for_any_text(form in any::<u8>(), text in ".{0,1000}") {
            lint_document(&Case { form, text: &text });
        }

        /// A fix of any text, in any form, stays inside its findings and is idempotent.
        #[test]
        fn fix_document_holds_for_any_text(form in any::<u8>(), text in ".{0,1000}") {
            fix_document_case(&Case { form, text: &text });
        }
    }
}
