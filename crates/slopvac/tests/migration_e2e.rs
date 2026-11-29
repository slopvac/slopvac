//! The migration end-to-end suite: the built `slopvac` binary migrates each fixture repository
//! under `tests/fixtures/migration_e2e/` on a temporary copy, and the release gate selects these
//! tests by their `migration_e2e::` prefix (`docs/release/readiness-gate.md`).
//!
//! Each fixture is a 2.x project tree: a 2.x config, a few documents and the 2.x surfaces that
//! `migrate` rewrites. The tests check four things:
//!
//! - `migrate --write` writes the tree in the reviewed snapshot under `tests/snapshots/`.
//! - The migrated config gives each document the level of every rule that 2.x gave it. The 2.x
//!   levels come from `crates/slopvac-migrate/tests/fixtures/generate.py`, which runs the 2.x
//!   engine on each fixture and writes `preserve/migration-e2e.json`.
//!   `tests/contract/test_migrate_fixtures.py` fails when that file is stale.
//! - `migrate --restore` returns the tree byte for byte.
//! - A layout that `migrate` refuses exits 2 and writes nothing.
//!
//! The `repo-config` fixture takes its config from `slopvac-migrate`'s copy of this repository's
//! 2.x config, `crates/slopvac-migrate/tests/fixtures/repo-2x.toml`, so the two cannot drift.

mod migration_e2e {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Output;

    use rstest::rstest;
    use serde_json::Value;
    use snapbox::cmd::{Command, cargo_bin};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// The backup directory that `migrate --write` creates, which holds a timestamp.
    const BACKUP: &str = ".slopvac";

    /// One rule in one document whose 3.0 level after `migrate --preserve-behavior` differs from
    /// the level 2.x measured. Each entry is an rc.1 blocker that its bead tracks. The test fails
    /// when an entry stops holding exactly as written, so a fix or a different wrong level
    /// shows up and the entry is removed or updated.
    struct KnownGap {
        /// The bead that tracks the gap.
        bead: &'static str,
        fixture: &'static str,
        document: &'static str,
        rule: &'static str,
        /// The level 2.x measured.
        level_2x: &'static str,
        /// The level `lint --explain-config` reports, or `None` when it reports the rule at no
        /// level.
        level_3x: Option<&'static str>,
    }

    /// The known gaps, one entry per fixture, document and rule.
    ///
    /// - `slopvac-8l4.12.72`: lint never runs the generated `ste-words.spelling` rule, so the
    ///   rule has no 3.0 level.
    /// - `slopvac-8l4.16.55`: the built-in genre chain (layer 3) outranks the
    ///   `core:legacy-<profile>` style (layer 2), so a genre file's rule level replaces the
    ///   2.x level.
    const KNOWN_GAPS: &[KnownGap] = &[
        // `ste-words.spelling` has no 3.0 level: lint does not run the generated rule.
        gap(
            SPELLING,
            "blocklist-guard",
            "docs/guide.md",
            RULE_SPELLING,
            "off",
            None,
        ),
        gap(
            SPELLING,
            "blocklist-guard",
            "notes.md",
            RULE_SPELLING,
            "warning",
            None,
        ),
        gap(
            SPELLING,
            "directives-steering",
            "AGENTS.md",
            RULE_SPELLING,
            "error",
            None,
        ),
        gap(
            SPELLING,
            "directives-steering",
            "docs/notes.md",
            RULE_SPELLING,
            "error",
            None,
        ),
        gap(
            SPELLING,
            "pyproject",
            "README.md",
            RULE_SPELLING,
            "off",
            None,
        ),
        gap(
            SPELLING,
            "pyproject",
            "docs/api/reference.md",
            RULE_SPELLING,
            "error",
            None,
        ),
        gap(
            SPELLING,
            "pyproject",
            "docs/intro.md",
            RULE_SPELLING,
            "off",
            None,
        ),
        // The genre chain outranks the legacy style.
        gap(
            GENRE,
            "directives-steering",
            "AGENTS.md",
            RULE_HISTORY,
            "error",
            Some("warning"),
        ),
        gap(
            GENRE,
            "directives-steering",
            "AGENTS.md",
            RULE_NEGATIVE,
            "warning",
            Some("off"),
        ),
        gap(
            GENRE,
            "directives-steering",
            "docs/notes.md",
            RULE_HISTORY,
            "error",
            Some("warning"),
        ),
        gap(
            GENRE,
            "pyproject",
            "README.md",
            RULE_HISTORY,
            "off",
            Some("warning"),
        ),
        gap(
            GENRE,
            "pyproject",
            "docs/intro.md",
            RULE_HISTORY,
            "off",
            Some("warning"),
        ),
    ];

    const SPELLING: &str = "slopvac-8l4.12.72";
    const GENRE: &str = "slopvac-8l4.16.55";
    const RULE_SPELLING: &str = "core:ste-words.spelling";
    const RULE_HISTORY: &str = "core:docs-discipline.history-internal-reference";
    const RULE_NEGATIVE: &str = "core:prose-craft.negative-requirement";

    const fn gap(
        bead: &'static str,
        fixture: &'static str,
        document: &'static str,
        rule: &'static str,
        level_2x: &'static str,
        level_3x: Option<&'static str>,
    ) -> KnownGap {
        KnownGap {
            bead,
            fixture,
            document,
            rule,
            level_2x,
            level_3x,
        }
    }

    /// A rule in a document whose 3.0 level differs from 2.x.
    #[derive(Debug, PartialEq, Eq)]
    struct Mismatch {
        document: String,
        rule: String,
        level_2x: Option<String>,
        level_3x: Option<String>,
    }

    impl Mismatch {
        fn describe(&self) -> String {
            format!(
                "{}: {}: 2.x {:?}, 3.0 {:?}",
                self.document, self.rule, self.level_2x, self.level_3x
            )
        }
    }

    impl From<&KnownGap> for Mismatch {
        fn from(gap: &KnownGap) -> Self {
            Self {
                document: gap.document.to_owned(),
                rule: gap.rule.to_owned(),
                level_2x: Some(gap.level_2x.to_owned()),
                level_3x: gap.level_3x.map(str::to_owned),
            }
        }
    }

    /// How a test runs `migrate`.
    #[derive(Debug, Clone, Copy)]
    enum Mode {
        /// `migrate --write`: the profile name and the default 3.0 styles.
        Plain,
        /// `migrate --write --preserve-behavior`: the 2.x gates.
        Preserve,
    }

    impl Mode {
        fn args(self) -> &'static [&'static str] {
            match self {
                Self::Plain => &["--write"],
                Self::Preserve => &["--write", "--preserve-behavior"],
            }
        }
    }

    fn manifest_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn slopvac(cache: &Path) -> Command {
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd.env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("SLOPVAC_CACHE_DIR", cache)
    }

    /// Copy every file under `from` to `to`, keeping the relative paths.
    fn copy_tree(from: &Path, to: &Path) -> TestResult {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let dest = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                fs::create_dir(&dest)?;
                copy_tree(&entry.path(), &dest)?;
            } else {
                fs::copy(entry.path(), dest)?;
            }
        }
        Ok(())
    }

    /// A temporary copy of the fixture repository `name`, and a cache directory for the run.
    struct Project {
        root: tempfile::TempDir,
        cache: tempfile::TempDir,
    }

    impl Project {
        fn of(name: &str) -> TestResult<Self> {
            let root = tempfile::tempdir()?;
            copy_tree(
                &manifest_dir()
                    .join("tests/fixtures/migration_e2e")
                    .join(name),
                root.path(),
            )?;
            if name == "repo-config" {
                fs::copy(
                    manifest_dir().join("../slopvac-migrate/tests/fixtures/repo-2x.toml"),
                    root.path().join("slopvac.toml"),
                )?;
            }
            Ok(Self {
                root,
                cache: tempfile::tempdir()?,
            })
        }

        fn path(&self) -> &Path {
            self.root.path()
        }

        fn migrate(&self, args: &[&str]) -> TestResult<Output> {
            Ok(slopvac(self.cache.path())
                .arg("migrate")
                .arg(self.path())
                .args(args)
                .output()?)
        }

        /// Every file of the project, keyed by its path relative to the root.
        fn files(&self) -> TestResult<BTreeMap<String, Vec<u8>>> {
            let mut out = BTreeMap::new();
            collect(self.path(), self.path(), &mut out)?;
            Ok(out)
        }
    }

    fn collect(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> TestResult {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                collect(root, &path, out)?;
            } else {
                let rel = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&path)?);
            }
        }
        Ok(())
    }

    /// The files of a tree as one text, each under a `==> <path> <==` heading, with the backup
    /// directory left out because its name holds the time of the run.
    fn render(files: &BTreeMap<String, Vec<u8>>) -> TestResult<String> {
        let mut out = String::new();
        for (path, bytes) in files {
            if path.starts_with(&format!("{BACKUP}/")) {
                continue;
            }
            out.push_str("==> ");
            out.push_str(path);
            out.push_str(" <==\n");
            out.push_str(std::str::from_utf8(bytes)?);
            out.push('\n');
        }
        Ok(out)
    }

    fn expect_success(out: &Output, what: &str) {
        assert_eq!(
            out.status.code(),
            Some(0),
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The 2.x measurements of the fixture repositories.
    fn measured() -> TestResult<Value> {
        let path =
            manifest_dir().join("../slopvac-migrate/tests/fixtures/preserve/migration-e2e.json");
        Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
    }

    /// The level of every configured rule in each of `files`, as
    /// `lint --explain-config --format json` reports the level lint applies.
    fn levels_3x(
        project: &Project,
        files: &[&str],
    ) -> TestResult<BTreeMap<String, BTreeMap<String, String>>> {
        let out = slopvac(project.cache.path())
            .current_dir(project.path())
            .args(["lint", "--explain-config", "--format", "json"])
            .args(files)
            .output()?;
        expect_success(&out, "lint --explain-config");
        let doc: Value = serde_json::from_slice(&out.stdout)?;
        let mut levels = BTreeMap::new();
        for input in doc["inputs"].as_array().ok_or("no `inputs` list")? {
            let path = input["path"].as_str().ok_or("an input has no path")?;
            let mut rules = BTreeMap::new();
            for rule in input["configured_rules"]
                .as_array()
                .ok_or("no `configured_rules` list")?
            {
                rules.insert(
                    rule["id"].as_str().ok_or("a rule has no id")?.to_owned(),
                    rule["level"]
                        .as_str()
                        .ok_or("a rule has no level")?
                        .to_owned(),
                );
            }
            levels.insert(path.to_owned(), rules);
        }
        Ok(levels)
    }

    /// `migrate --write` writes the reviewed 3.0 tree: the config, the rewritten documents and
    /// blocklists, and no 2.x config left behind.
    #[rstest]
    #[case::repo_config("repo-config", Mode::Plain)]
    #[case::blocklist_guard("blocklist-guard", Mode::Preserve)]
    #[case::directives_steering("directives-steering", Mode::Preserve)]
    #[case::pyproject("pyproject", Mode::Preserve)]
    fn write_produces_the_reviewed_tree(#[case] name: &str, #[case] mode: Mode) -> TestResult {
        let project = Project::of(name)?;
        expect_success(&project.migrate(mode.args())?, name);
        insta::assert_snapshot!(format!("tree_{name}"), render(&project.files()?)?);
        Ok(())
    }

    /// After `migrate --write --preserve-behavior`, every document reports every rule at the
    /// level the 2.x engine gave it.
    #[rstest]
    #[case::blocklist_guard("blocklist-guard")]
    #[case::directives_steering("directives-steering")]
    #[case::pyproject("pyproject")]
    fn preserve_keeps_the_2x_level_of_every_rule_in_each_document(
        #[case] name: &str,
    ) -> TestResult {
        let data = measured()?;
        let fixture = data["fixtures"][name]
            .as_object()
            .ok_or_else(|| format!("migration-e2e.json does not measure {name}"))?;
        let files = fixture["files"].as_object().ok_or("no measured files")?;
        let project = Project::of(name)?;
        expect_success(&project.migrate(Mode::Preserve.args())?, name);

        let paths: Vec<&str> = files.keys().map(String::as_str).collect();
        let got = levels_3x(&project, &paths)?;
        let mut found: Vec<Mismatch> = Vec::new();
        for (file, measured) in files {
            let want: BTreeMap<String, String> = measured["levels"]
                .as_object()
                .ok_or("no measured levels")?
                .iter()
                .map(|(id, level)| Ok((id.clone(), level.as_str().ok_or("a level")?.to_owned())))
                .collect::<TestResult<_>>()?;
            let have = got
                .get(file)
                .ok_or_else(|| format!("{name}: no explain record for {file}"))?;
            let ids: BTreeSet<&String> = want.keys().chain(have.keys()).collect();
            for id in ids {
                if want.get(id) != have.get(id) {
                    found.push(Mismatch {
                        document: file.clone(),
                        rule: id.clone(),
                        level_2x: want.get(id).cloned(),
                        level_3x: have.get(id).cloned(),
                    });
                }
            }
        }

        let known: Vec<Mismatch> = KNOWN_GAPS
            .iter()
            .filter(|gap| gap.fixture == name)
            .map(Mismatch::from)
            .collect();
        let new: Vec<String> = found
            .iter()
            .filter(|m| !known.contains(m))
            .map(Mismatch::describe)
            .collect();
        let changed: Vec<String> = KNOWN_GAPS
            .iter()
            .filter(|gap| gap.fixture == name && !found.contains(&Mismatch::from(*gap)))
            .map(|gap| format!("{} ({})", Mismatch::from(gap).describe(), gap.bead))
            .collect();
        assert!(
            new.is_empty() && changed.is_empty(),
            "{name}: levels that differ from 2.x and are not in KNOWN_GAPS:\n{}\n\
             KNOWN_GAPS entries that no longer hold as listed; remove the entry if its gap is \
             fixed, or update it if the 3.0 level changed:\n{}",
            new.join("\n"),
            changed.join("\n"),
        );
        Ok(())
    }

    /// `migrate --restore` after `migrate --write` gives back every file byte for byte, and
    /// removes the files the write created.
    #[rstest]
    #[case::repo_config("repo-config", Mode::Plain)]
    #[case::blocklist_guard("blocklist-guard", Mode::Preserve)]
    #[case::directives_steering("directives-steering", Mode::Preserve)]
    #[case::pyproject("pyproject", Mode::Preserve)]
    fn restore_returns_the_tree_byte_for_byte(
        #[case] name: &str,
        #[case] mode: Mode,
    ) -> TestResult {
        let project = Project::of(name)?;
        let before = project.files()?;
        expect_success(&project.migrate(mode.args())?, name);
        assert_ne!(
            project.files()?,
            before,
            "{name}: the write changed nothing"
        );
        expect_success(&project.migrate(&["--restore"])?, name);
        let after = project.files()?;
        let differ: Vec<&String> = before
            .keys()
            .chain(after.keys())
            .filter(|path| before.get(*path) != after.get(*path))
            .collect();
        assert!(
            differ.is_empty(),
            "{name}: changed by the round trip: {differ:?}"
        );
        Ok(())
    }

    /// A layout that `migrate --preserve-behavior` cannot keep stops with exit 2 and its code,
    /// and leaves every file as it was, with no backup.
    #[rstest]
    // A word blocklist with a profile switch in an override (docs/contract/profiles.md, section 4).
    #[case::blocklist_with_a_profile_switch("refused-blocklist-switch", "migrate-output-invalid")]
    // This repository's 2.x config: `**/README.md` is outside the override glob grammar.
    #[case::repo_config_override_glob("repo-config", "migrate-override-overlap")]
    fn a_refused_layout_exits_2_and_writes_nothing(
        #[case] name: &str,
        #[case] code: &str,
    ) -> TestResult {
        let project = Project::of(name)?;
        let before = project.files()?;
        let out = project.migrate(Mode::Preserve.args())?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{name}: {stderr}");
        assert!(
            stderr.contains(&format!("error[{code}]")),
            "{name}: {stderr}"
        );
        assert_eq!(project.files()?, before, "{name}: the refusal wrote");
        Ok(())
    }
}
