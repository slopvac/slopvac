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
//!   engine on each fixture and writes `preserve/migration-e2e.json`. A rule that 3.0 removed
//!   reports at no level, and every `KNOWN_GAPS` entry names a measured document.
//!   `tests/contract/test_migrate_fixtures.py` fails when that file is stale.
//! - `migrate --restore` returns the project root and the cache root (`SLOPVAC_CACHE_DIR`)
//!   entry for entry and byte for byte, apart from an empty record directory in the cache, and
//!   keeps another project's record in that cache.
//! - A layout that `migrate` refuses exits 2 and writes nothing to either root.
//!
//! The `repo-config` fixture takes its config from `slopvac-migrate`'s copy of this repository's
//! 2.x config, `crates/slopvac-migrate/tests/fixtures/repo-2x.toml`, so the two cannot drift.

#[allow(
    clippy::module_inception,
    reason = "the release gate and the nextest profiles select these tests by the module name"
)]
mod migration_e2e {
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Output;

    use rstest::rstest;
    use serde_json::Value;
    use snapbox::cmd::{Command, cargo_bin};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// The backup directory that `migrate --write` creates, which holds a timestamp.
    const BACKUP: &str = ".slopvac";
    /// The subtree below [`BACKUP`] that holds the backup of one write.
    const BACKUP_TREE: &str = ".slopvac/migrate-backup";
    /// The directory below the cache root that holds one restore record per project.
    const RECORD_DIR: &str = "migrate-backups";

    /// The fixtures that `migration-e2e.json` measures: the cases of the level test.
    const MEASURED: &[&str] = &[
        "blocklist-guard",
        "directives-steering",
        "pyproject",
        "refused-duplicate-guard",
    ];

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

    /// Rules whose legacy-style level 3.x changed on purpose, as `(3.x id, 2.x level, 3.x
    /// level)` (docs/contract/profiles.md, section 1). Not a gap: no bead closes it.
    const LEVEL_CHANGED_IN_3: [(&str, &str, &str); 1] = [(
        "core:ai-tells-content-shape.superficial-ing-analysis",
        "error",
        "warning",
    )];

    /// The measured 2.x level of `rule`, or the level 3.x set in its place.
    fn expected_3x(rule: &str, level_2x: &str) -> String {
        LEVEL_CHANGED_IN_3
            .iter()
            .find(|(id, was, _)| *id == rule && *was == level_2x)
            .map_or(level_2x, |(_, _, now)| *now)
            .to_owned()
    }

    /// The known gaps, one entry per fixture, document and rule. None is known.
    const KNOWN_GAPS: &[KnownGap] = &[];

    #[expect(
        dead_code,
        reason = "no gap is known now; the helper writes the next one"
    )]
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
    ///
    /// A fixture stores its 2.x config as `<name>.2x`, so that discovery in this repository
    /// does not find it. The copy restores the real name.
    fn copy_tree(from: &Path, to: &Path) -> TestResult {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let dest = to.join(name.strip_suffix(".2x").unwrap_or(&name));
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
            self.migrate_in(self.cache.path(), args)
        }

        /// `migrate` with `cache` as the per-user cache directory.
        fn migrate_in(&self, cache: &Path, args: &[&str]) -> TestResult<Output> {
            Ok(slopvac(cache)
                .arg("migrate")
                .arg(self.path())
                .args(args)
                .output()?)
        }

        /// Every file of the project, keyed by its path relative to the root.
        fn files(&self) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
            let mut out = BTreeMap::new();
            collect(self.path(), self.path(), &mut out)?;
            Ok(out)
        }

        /// Every entry of the project root and of the cache root, empty directories included.
        fn roots(&self) -> TestResult<Roots> {
            Ok(Roots {
                project: entries(self.path())?,
                cache: entries(self.cache.path())?,
            })
        }
    }

    /// One entry of a tree: a directory, or a file and its bytes.
    #[derive(Debug, PartialEq, Eq)]
    enum Entry {
        Dir,
        File(Vec<u8>),
    }

    /// The two roots that `migrate` writes to: the project, and the per-user cache directory
    /// (`SLOPVAC_CACHE_DIR`) that holds the restore record.
    struct Roots {
        project: BTreeMap<PathBuf, Entry>,
        cache: BTreeMap<PathBuf, Entry>,
    }

    impl Roots {
        /// Each path, in either root, whose entry differs between `self` and `other`.
        fn diff(&self, other: &Self) -> Vec<String> {
            let mut out = diff(&self.project, &other.project, |_| true)
                .into_iter()
                .map(|path| format!("project: {}", path.display()))
                .collect::<Vec<_>>();
            out.extend(
                diff(&self.cache, &other.cache, |_| true)
                    .into_iter()
                    .map(|path| format!("cache: {}", path.display())),
            );
            out
        }
    }

    /// Each path that `keep` accepts whose entry differs between `a` and `b`.
    fn diff(
        a: &BTreeMap<PathBuf, Entry>,
        b: &BTreeMap<PathBuf, Entry>,
        keep: impl Fn(&Path) -> bool,
    ) -> Vec<PathBuf> {
        a.keys()
            .chain(b.keys())
            .filter(|path| keep(path) && a.get(*path) != b.get(*path))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect()
    }

    /// Whether `path` lies outside the backup that `migrate --write` makes.
    fn outside_backup(path: &Path) -> bool {
        path != Path::new(BACKUP)
            && path != Path::new(BACKUP_TREE)
            && !path.starts_with(BACKUP_TREE)
    }

    /// Every entry below `root`, keyed by its path relative to `root`.
    fn entries(root: &Path) -> TestResult<BTreeMap<PathBuf, Entry>> {
        let mut out = BTreeMap::new();
        walk(root, root, &mut out)?;
        Ok(out)
    }

    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Entry>) -> TestResult {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let rel = path.strip_prefix(root)?.to_path_buf();
            if entry.file_type()?.is_dir() {
                out.insert(rel, Entry::Dir);
                walk(root, &path, out)?;
            } else {
                out.insert(rel, Entry::File(fs::read(&path)?));
            }
        }
        Ok(())
    }

    fn collect(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) -> TestResult {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                collect(root, &path, out)?;
            } else {
                out.insert(path.strip_prefix(root)?.to_path_buf(), fs::read(&path)?);
            }
        }
        Ok(())
    }

    /// The files of a tree as one text, each under a `==> <path> <==` heading. The files below
    /// `backup`, the directory that the run made for its backup, are left out, because its name
    /// holds the time of the run; every other file below [`BACKUP`] shows.
    fn render_tree(files: &BTreeMap<PathBuf, Vec<u8>>, backup: &Path) -> TestResult<String> {
        let mut out = String::new();
        for (path, bytes) in files {
            if path.starts_with(backup) {
                continue;
            }
            out.push_str("==> ");
            out.push_str(&path.to_string_lossy().replace('\\', "/"));
            out.push_str(" <==\n");
            out.push_str(std::str::from_utf8(bytes)?);
            out.push('\n');
        }
        Ok(out)
    }

    /// The names of the direct children of [`BACKUP_TREE`] in `root`, none when it is absent.
    fn backup_children(root: &Path) -> TestResult<BTreeSet<OsString>> {
        let dir = root.join(BACKUP_TREE);
        if !dir.exists() {
            return Ok(BTreeSet::new());
        }
        fs::read_dir(dir)?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }

    /// The backup directory that one `migrate --write` made: the one new direct child of
    /// [`BACKUP_TREE`] between `before` and now, which must be a directory and not a link. The
    /// names stay as the file system gives them, so a name that is not valid text never merges
    /// with another; they become text only in a message. The result is the path below `root`.
    fn made_backup(root: &Path, before: &BTreeSet<OsString>, what: &str) -> TestResult<PathBuf> {
        let new: Vec<OsString> = backup_children(root)?.difference(before).cloned().collect();
        let [name] = new.as_slice() else {
            return Err(format!(
                "{what}: the write made {} entries below {BACKUP_TREE}, not one: {new:?}",
                new.len()
            )
            .into());
        };
        let path = Path::new(BACKUP_TREE).join(name);
        if !fs::symlink_metadata(root.join(&path))?.file_type().is_dir() {
            return Err(format!("{what}: {} is not a directory", path.display()).into());
        }
        Ok(path)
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

    /// The case of [`write_produces_the_reviewed_tree`] that takes 1 s or more, for the merge queue.
    #[rstest]
    #[case::blocklist_guard("blocklist-guard", Mode::Preserve)]
    fn heavy_write_produces_the_reviewed_tree(
        #[case] name: &str,
        #[case] mode: Mode,
    ) -> TestResult {
        write_produces_the_reviewed_tree(name, mode)
    }

    /// `migrate --write` writes the reviewed 3.0 tree: the config, the rewritten documents and
    /// blocklists, and no 2.x config left behind.
    #[rstest]
    #[case::repo_config("repo-config", Mode::Plain)]
    #[case::directives_steering("directives-steering", Mode::Preserve)]
    #[case::pyproject("pyproject", Mode::Preserve)]
    fn write_produces_the_reviewed_tree(#[case] name: &str, #[case] mode: Mode) -> TestResult {
        let project = Project::of(name)?;
        let before = backup_children(project.path())?;
        expect_success(&project.migrate(mode.args())?, name);
        let backup = made_backup(project.path(), &before, name)?;
        // The expression text stays as the reviewed snapshots record it.
        let render = |files: &BTreeMap<PathBuf, Vec<u8>>| render_tree(files, &backup);
        insta::assert_snapshot!(format!("tree_{name}"), render(&project.files()?)?);
        Ok(())
    }

    /// After `migrate --write --preserve-behavior`, every document reports every rule at the
    /// level the 2.x engine gave it.
    #[rstest]
    #[case::blocklist_guard("blocklist-guard")]
    #[case::directives_steering("directives-steering")]
    #[case::pyproject("pyproject")]
    fn nightly_preserve_keeps_the_2x_level_of_every_rule_in_each_document(
        #[case] name: &str,
    ) -> TestResult {
        assert!(MEASURED.contains(&name), "{name} is not in MEASURED");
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
        let mut revived: Vec<String> = Vec::new();
        for (file, measured) in files {
            let want: BTreeMap<String, String> = measured["levels"]
                .as_object()
                .ok_or("no measured levels")?
                .iter()
                .map(|(id, level)| {
                    Ok((
                        id.clone(),
                        expected_3x(id, level.as_str().ok_or("a level")?),
                    ))
                })
                .collect::<TestResult<_>>()?;
            let have = got
                .get(file)
                .ok_or_else(|| format!("{name}: no explain record for {file}"))?;
            let ids: BTreeSet<&String> = want.keys().chain(have.keys()).collect();
            for id in ids {
                // A rule 2.x never had (such as core:terms.casing, which the legacy styles
                // set off) is reported by neither side, so 3.0 listing it at off still matches.
                let absent_in_2x_and_off =
                    !want.contains_key(id) && have.get(id).map(String::as_str) == Some("off");
                if want.get(id) != have.get(id) && !absent_in_2x_and_off {
                    found.push(Mismatch {
                        document: file.clone(),
                        rule: id.clone(),
                        level_2x: want.get(id).cloned(),
                        level_3x: have.get(id).cloned(),
                    });
                }
            }
            // A rule that 3.0 removed (docs/contract/compat/removed-rules.toml) has no 3.0 id,
            // so 3.0 reports it at no level, under any plugin.
            let removed = measured["removed"]
                .as_object()
                .ok_or("no measured removed rules")?;
            for legacy in removed.keys() {
                for (id, level) in have {
                    if id.split_once(':').map_or(id.as_str(), |(_, bare)| bare) == legacy {
                        revived.push(format!(
                            "{file}: removed rule {legacy} reports as {id} at {level}"
                        ));
                    }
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
            new.is_empty() && changed.is_empty() && revived.is_empty(),
            "{name}: levels that differ from 2.x and are not in KNOWN_GAPS:\n{}\n\
             KNOWN_GAPS entries that no longer hold as listed; remove the entry if its gap is \
             fixed, or update it if the 3.0 level changed:\n{}\n\
             rules that 3.0 removed but reports at a level:\n{}",
            new.join("\n"),
            changed.join("\n"),
            revived.join("\n"),
        );
        Ok(())
    }

    /// The ids of the 2.x rules that 3.0 removed, from their source of truth.
    fn removed_rules() -> TestResult<BTreeSet<String>> {
        let path = manifest_dir().join("../../docs/contract/compat/removed-rules.toml");
        let doc: toml::Table = fs::read_to_string(path)?.parse()?;
        doc.get("rules")
            .and_then(toml::Value::as_array)
            .ok_or("removed-rules.toml has no `rules` list")?
            .iter()
            .map(|rule| {
                Ok(rule
                    .get("id")
                    .and_then(toml::Value::as_str)
                    .ok_or("a removed rule has no id")?
                    .to_owned())
            })
            .collect()
    }

    /// `migration-e2e.json` measures exactly the [`MEASURED`] fixtures, each with documents,
    /// each document with levels and with the 2.x level of every removed rule. Every
    /// `KNOWN_GAPS` entry names a measured fixture and one of its documents, so a misspelt
    /// entry cannot drop out of every case unseen.
    #[test]
    fn known_gaps_and_measurements_name_measured_documents() -> TestResult {
        let data = measured()?;
        let fixtures = data["fixtures"].as_object().ok_or("no measured fixtures")?;
        let removed = removed_rules()?;
        let mut problems: Vec<String> = Vec::new();
        let names: BTreeSet<&str> = fixtures.keys().map(String::as_str).collect();
        if names != MEASURED.iter().copied().collect() {
            problems.push(format!(
                "measured fixtures {names:?}, MEASURED {MEASURED:?}"
            ));
        }
        for (name, fixture) in fixtures {
            let files = fixture["files"].as_object();
            if files.is_none_or(serde_json::Map::is_empty) {
                problems.push(format!("{name}: no measured documents"));
            }
            for (document, measured) in files.into_iter().flatten() {
                if measured["levels"]
                    .as_object()
                    .is_none_or(serde_json::Map::is_empty)
                {
                    problems.push(format!("{name}: {document}: no measured levels"));
                }
                let have: Option<BTreeSet<String>> = measured["removed"]
                    .as_object()
                    .map(|map| map.keys().cloned().collect());
                if have.as_ref() != Some(&removed) {
                    problems.push(format!(
                        "{name}: {document}: removed rules {have:?}, removed-rules.toml {removed:?}"
                    ));
                }
            }
        }
        for gap in KNOWN_GAPS {
            if !MEASURED.contains(&gap.fixture) {
                problems.push(format!(
                    "KNOWN_GAPS ({}): {} is not a measured fixture",
                    gap.bead, gap.fixture
                ));
            } else if fixtures
                .get(gap.fixture)
                .and_then(|fixture| fixture["files"].get(gap.document))
                .is_none()
            {
                problems.push(format!(
                    "KNOWN_GAPS ({}): {} has no measured document {}",
                    gap.bead, gap.fixture, gap.document
                ));
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
        Ok(())
    }

    /// `migrate --restore` after `migrate --write` gives back the project root and the cache
    /// root entry for entry and byte for byte: it removes the files and directories the write
    /// created, the backup and its record included. The one exception is the record directory
    /// in the cache, which may stay behind empty.
    #[rstest]
    #[case::repo_config("repo-config", Mode::Plain)]
    #[case::blocklist_guard("blocklist-guard", Mode::Preserve)]
    #[case::directives_steering("directives-steering", Mode::Preserve)]
    #[case::pyproject("pyproject", Mode::Preserve)]
    fn heavy_restore_returns_the_tree_byte_for_byte(
        #[case] name: &str,
        #[case] mode: Mode,
    ) -> TestResult {
        let project = Project::of(name)?;
        let before = project.roots()?;
        expect_success(&project.migrate(mode.args())?, name);
        let written = project.roots()?;
        assert!(
            !diff(&before.project, &written.project, outside_backup).is_empty(),
            "{name}: the write changed nothing outside its backup"
        );
        expect_success(&project.migrate(&["--restore"])?, name);
        let mut after = project.roots()?;
        // Restore leaves an empty record directory in the cache: removing it could race the
        // write of another project that shares the cache. Only that directory, only empty.
        if !before.cache.contains_key(Path::new(RECORD_DIR))
            && after.cache.get(Path::new(RECORD_DIR)) == Some(&Entry::Dir)
            && !after
                .cache
                .keys()
                .any(|path| path.starts_with(RECORD_DIR) && path != Path::new(RECORD_DIR))
        {
            after.cache.remove(Path::new(RECORD_DIR));
        }
        let differ = before.diff(&after);
        assert!(
            differ.is_empty(),
            "{name}: changed by the round trip: {differ:?}"
        );
        Ok(())
    }

    /// Two projects share one cache directory. `migrate --restore` in the second removes only
    /// its own record: the record directory and the first project's record stay byte for byte.
    #[test]
    fn nightly_restore_keeps_the_record_of_another_project() -> TestResult {
        let first = Project::of("blocklist-guard")?;
        let second = Project::of("pyproject")?;
        let cache = first.cache.path();
        expect_success(&first.migrate(Mode::Preserve.args())?, "blocklist-guard");
        let with_first = entries(cache)?;
        assert!(
            with_first
                .iter()
                .any(|(path, entry)| path.components().count() > 1
                    && matches!(entry, Entry::File(_))),
            "the first write left no record: {:?}",
            with_first.keys().collect::<Vec<_>>()
        );
        expect_success(
            &second.migrate_in(cache, Mode::Preserve.args())?,
            "pyproject",
        );
        assert_ne!(
            entries(cache)?,
            with_first,
            "the second write added no record"
        );
        expect_success(&second.migrate_in(cache, &["--restore"])?, "pyproject");
        let differ = diff(&with_first, &entries(cache)?, |_| true);
        assert!(
            differ.is_empty(),
            "the restore changed the shared cache: {differ:?}"
        );
        Ok(())
    }

    /// A layout that `migrate --preserve-behavior` cannot keep stops with exit 2 and its code,
    /// and leaves the project root and the cache root as they were: no file, directory, backup
    /// or record.
    #[rstest]
    // A word blocklist with a profile switch in an override (docs/contract/profiles.md, section 4).
    #[case::blocklist_with_a_profile_switch(
        "refused-blocklist-switch",
        "migrate-output-invalid",
        ""
    )]
    // An E4 guard for `docs/guide.md` cannot merge into the earlier block with those files,
    // because a later `docs/**` block sets the guarded rule (docs/contract/profiles.md, E4).
    #[case::guard_repeating_the_files_of_a_block(
        "refused-duplicate-guard",
        "migrate-output-invalid",
        "config-duplicate-scope"
    )]
    // This repository's 2.x config: `**/README.md` is outside the override glob grammar.
    #[case::repo_config_override_glob("repo-config", "migrate-override-overlap", "")]
    fn a_refused_layout_exits_2_and_writes_nothing(
        #[case] name: &str,
        #[case] code: &str,
        #[case] cause: &str,
    ) -> TestResult {
        let project = Project::of(name)?;
        let before = project.roots()?;
        let out = project.migrate(Mode::Preserve.args())?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{name}: {stderr}");
        assert!(
            stderr.contains(&format!("error[{code}]")),
            "{name}: {stderr}"
        );
        assert!(stderr.contains(cause), "{name}: {stderr}");
        let differ = before.diff(&project.roots()?);
        assert!(differ.is_empty(), "{name}: the refusal wrote: {differ:?}");
        Ok(())
    }

    /// Two entry names that differ only in a byte that is not valid text stay two keys, so a change
    /// to one of them shows in the comparison.
    // Linux only: macOS APFS refuses a directory name that is not valid UTF-8.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_walk_keeps_names_that_differ_only_in_an_invalid_byte_apart() -> TestResult {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir()?;
        fs::write(root.path().join("\u{FFFD}"), b"a")?;
        fs::write(root.path().join(OsStr::from_bytes(b"\xff")), b"b")?;
        let before = entries(root.path())?;
        assert_eq!(before.len(), 2, "the walk merged two names: {before:?}");
        fs::write(root.path().join(OsStr::from_bytes(b"\xff")), b"c")?;
        let changed = diff(&before, &entries(root.path())?, |_| true);
        assert_eq!(changed, [PathBuf::from(OsStr::from_bytes(b"\xff"))]);
        Ok(())
    }

    /// A new backup name that is not valid text still counts as one new entry, even when an old
    /// name holds the replacement character: the two names differ, so the set difference keeps
    /// both apart.
    // Linux only: macOS APFS refuses a directory name that is not valid UTF-8.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_backup_name_with_an_invalid_byte_is_not_merged_with_a_replacement_character_name()
    -> TestResult {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir()?;
        let tree = root.path().join(BACKUP_TREE);
        fs::create_dir_all(tree.join("\u{FFFD}"))?;
        let before = backup_children(root.path())?;
        fs::create_dir(tree.join(OsStr::from_bytes(b"\xff")))?;
        let made = made_backup(root.path(), &before, "bytes")?;
        assert_eq!(
            made,
            Path::new(BACKUP_TREE).join(OsStr::from_bytes(b"\xff"))
        );
        Ok(())
    }

    /// The migration guide says what `slopvac migrate` prints for a 3.0 config, so a reader
    /// expecting "already migrated" is not misled.
    #[test]
    fn the_guide_states_what_migrate_prints_for_a_schema_version_3_config() -> TestResult {
        const NOTHING: &str = "Nothing to migrate.";
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("slopvac.toml"), "schema_version = 3\n")?;
        let cache = tempfile::tempdir()?;
        slopvac(cache.path())
            .arg("migrate")
            .arg(root.path())
            .assert()
            .success()
            .stdout_eq(format!("{NOTHING}\n"));
        let guide = slopvac_migrate::guide_doc();
        assert!(
            guide.contains(&format!("`schema_version = 3` alone prints `{NOTHING}`")),
            "the guide does not quote the printed message"
        );
        assert!(
            !guide.to_lowercase().contains("already migrated"),
            "the CLI never says `already migrated` for this case"
        );
        Ok(())
    }
}
