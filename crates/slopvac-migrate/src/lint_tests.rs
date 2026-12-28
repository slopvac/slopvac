use super::*;

/// The comparison's lookup for one document ends after the home directory, as lint's does:
/// a config above the home directory never covers a document below it, the settings of such
/// a document come from the home directory and not from the migration root, and the home
/// directory's own config still covers it.
#[test]
fn the_per_document_lookup_ends_after_the_home_directory() {
    let base = Path::new("/t");
    let home = Path::new("/t/home");
    let doc = Path::new("/t/home/project/doc.md");
    let configs = |dirs: &[&str]| -> HashMap<PathBuf, String> {
        dirs.iter()
            .map(|d| (Path::new(d).join(CONFIG_NAME), String::new()))
            .collect()
    };
    // A config above the home directory does not cover the document, and the lookup ended
    // there, so no config above the root applies either.
    let above = configs(&["/t"]);
    assert_eq!(nearest_config(base, doc, Some(home), &above), None);
    assert!(capped_by_home(doc, base, Some(home)));
    assert_eq!(uncovered_dir(base, doc, Some(home)), home);
    // The home directory's own config covers it.
    let own = configs(&["/t", "/t/home"]);
    assert_eq!(
        nearest_config(base, doc, Some(home), &own),
        Some(home.to_owned())
    );
    // With no ceiling the config above applies, and the settings come from the root.
    assert_eq!(
        nearest_config(base, doc, None, &above),
        Some(base.to_owned())
    );
    assert!(!capped_by_home(doc, base, None));
    assert_eq!(uncovered_dir(base, doc, None), base);
    // A home directory above the root caps no lookup below it.
    assert!(!capped_by_home(doc, base, Some(Path::new("/"))));
}

/// `n` sibling projects, each with a config that re-includes its own `vendor/` and not its
/// `node_modules/`, and a document in both.
fn sibling_projects(n: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..n {
        let project = dir.path().join(format!("p{i:03}"));
        for held in ["vendor", "node_modules"] {
            std::fs::create_dir_all(project.join(held)).unwrap();
            std::fs::write(project.join(held).join("a.md"), "Text\n").unwrap();
        }
        std::fs::write(
            project.join(CONFIG_NAME),
            "schema_version = 3\nexclude = [\"!/vendor/\"]\n",
        )
        .unwrap();
    }
    dir
}

/// The held-directory checks of the plan of [`sibling_projects`] and of the comparison's walk
/// of the documents it selects. Both must read the `vendor/` document of every project.
fn reopening_work(n: usize) -> (usize, usize) {
    let dir = sibling_projects(n);
    let root = dir.path();
    let base = canonical(root);
    let expected: Vec<PathBuf> = (0..n)
        .map(|i| PathBuf::from(format!("p{i:03}/vendor/a.md")))
        .collect();
    let _ = crate::walk::take_held_checks();
    let plan = crate::plan_in_home(
        root,
        &crate::RenameTable::bundled(),
        crate::Options::default(),
        "",
        Limits::default(),
        Some(&base),
    )
    .unwrap();
    let planned = crate::walk::take_held_checks();
    assert_eq!(plan.documents, expected);
    let mut budget = Budget::new(Limits::default());
    let tree = walk_of(root, Some(&plan.documents), &mut budget).unwrap();
    let compared = crate::walk::take_held_checks();
    let walked: HashSet<&Path> = tree
        .docs
        .iter()
        .filter_map(|(doc, _)| doc.strip_prefix(root).ok())
        .collect();
    for doc in &expected {
        assert!(walked.contains(doc.as_path()), "{doc:?} not walked");
    }
    (planned, compared)
}

/// Reopening held directories does work linear in the tree: twice as many sibling projects,
/// each holding a selected document in `vendor/`, cost the plan and the comparison each at
/// most twice as many checks of a held directory.
#[test]
fn reopening_held_directories_does_work_linear_in_the_tree() {
    let (planned, compared) = reopening_work(64);
    let (planned_twice, compared_twice) = reopening_work(128);
    assert!(planned > 0 && compared > 0, "{planned} {compared}");
    assert!(
        planned_twice <= 2 * planned,
        "plan: {planned} checks for 64 projects, {planned_twice} for 128"
    );
    assert!(
        compared_twice <= 2 * compared,
        "comparison: {compared} checks for 64 projects, {compared_twice} for 128"
    );
}
